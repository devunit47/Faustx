use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::http::{HttpError, HttpTransport};
use crate::query::encode_segment;
use crate::{GameVersion, MarketScope};

use super::overview::{Overview, decode_overview};
use super::{LookupMode, PoeNinjaClient, ReferenceError, positive};

#[cfg(test)]
mod tests;

const TTL: Duration = Duration::from_secs(600);
const MAX_ENTRIES: usize = 64;
const DISK_SCHEMA_VERSION: u32 = 1;
const DISK_RETENTION: Duration = Duration::from_hours(24);
const DISK_MAX_ENTRIES: usize = 128;

pub(super) struct CachedOverview {
    expires_at: Instant,
    pub(super) fetched_at_unix_secs: u64,
    refresh_id: Option<u64>,
    disk_body: Option<String>,
    etag: Option<String>,
    pub(super) overview: Overview,
}

#[derive(Deserialize, Serialize)]
struct DiskOverview {
    schema_version: u32,
    url: String,
    fetched_at_unix_secs: u64,
    etag: Option<String>,
    body: String,
}

pub(super) struct PoeNinjaDiskCache {
    directory: PathBuf,
}

impl PoeNinjaDiskCache {
    fn path(&self, url: &str) -> PathBuf {
        let hash = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        self.directory.join(format!("{hash:016x}.json"))
    }

    fn load(&self, url: &str) -> Option<(DiskOverview, Duration)> {
        let bytes = fs::read(self.path(url)).ok()?;
        let entry: DiskOverview = serde_json::from_slice(&bytes).ok()?;
        if entry.schema_version != DISK_SCHEMA_VERSION || entry.url != url {
            return None;
        }
        let age = unix_secs()?.checked_sub(entry.fetched_at_unix_secs)?;
        Some((entry, Duration::from_secs(age)))
    }

    fn save(&self, entry: &DiskOverview) -> Option<()> {
        let bytes = serde_json::to_vec(entry).ok()?;
        let path = self.path(&entry.url);
        fs::create_dir_all(&self.directory).ok()?;
        crate::atomic_file::write(&path, &bytes).ok()?;
        self.prune(&path);
        Some(())
    }

    fn files(&self) -> impl Iterator<Item = fs::DirEntry> {
        fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_file())
                    && entry.file_name().to_str().is_some_and(|name| {
                        name.strip_suffix(".json").is_some_and(|stem| {
                            stem.len() == 16 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
                        })
                    })
            })
    }

    fn prune(&self, saved_path: &Path) {
        let now = SystemTime::now();
        let mut retained = Vec::new();
        for entry in self.files() {
            let path = entry.path();
            if path == saved_path {
                continue;
            }
            let modified = entry.metadata().and_then(|meta| meta.modified());
            let modified = modified.unwrap_or(UNIX_EPOCH);
            if now
                .duration_since(modified)
                .is_ok_and(|age| age > DISK_RETENTION)
            {
                drop(fs::remove_file(path));
            } else {
                retained.push((modified, path));
            }
        }
        retained.sort_unstable();
        let excess = retained.len().saturating_sub(DISK_MAX_ENTRIES - 1);
        for (_, path) in retained.into_iter().take(excess) {
            drop(fs::remove_file(path));
        }
    }
}

fn unix_secs() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

impl PoeNinjaClient {
    #[must_use]
    pub fn with_cache_directory(
        transport: Arc<dyn HttpTransport>,
        directory: Option<PathBuf>,
    ) -> Self {
        Self {
            transport,
            cache: HashMap::new(),
            disk: directory.map(|directory| PoeNinjaDiskCache { directory }),
            retry_at: None,
            refresh_id: 0,
        }
    }

    pub(crate) fn set_cache_directory(&mut self, directory: Option<PathBuf>) {
        self.disk = directory.map(|directory| PoeNinjaDiskCache { directory });
    }

    /// Clears in-memory overviews and removes disk entries on a best-effort basis.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        if let Some(disk) = &self.disk {
            for entry in disk.files() {
                drop(fs::remove_file(entry.path()));
            }
        }
    }

    pub(crate) fn cached_currency_rate(&self, market: &MarketScope, name: &str) -> Option<f64> {
        let name = normalize(name);
        self.visit_cached_currency_overviews(market, |overview| {
            overview.lines.iter().find_map(|row| {
                (normalize(&row.name) == name && positive(row.base_value)).then_some(row.base_value)
            })
        })
    }

    pub(crate) fn cached_currency_rates(&self, market: &MarketScope) -> HashMap<String, f64> {
        let mut rates = HashMap::new();
        self.visit_cached_currency_overviews::<()>(market, |overview| {
            for row in &overview.lines {
                if positive(row.base_value) {
                    rates.entry(normalize(&row.name)).or_insert(row.base_value);
                }
            }
            None
        });
        rates
    }

    fn visit_cached_currency_overviews<T>(
        &self,
        market: &MarketScope,
        mut visit: impl FnMut(&Overview) -> Option<T>,
    ) -> Option<T> {
        let now = Instant::now();
        let categories = match market.game {
            GameVersion::Poe1 => &["Currency", "Fragment", "ExchangeFragment"][..],
            GameVersion::Poe2 => &["Currency", "Fragments"][..],
        };
        categories.iter().find_map(|category| {
            let (url, exchange) = overview_url(market, category);
            if let Some(entry) = self.fresh_overview(&url, now) {
                return visit(entry);
            }
            let (entry, age) = self.disk.as_ref()?.load(&url)?;
            if age >= TTL {
                return None;
            }
            visit(&decode_overview(&entry.body, market.game, category, exchange).ok()?)
        })
    }

    pub(super) fn overview(
        &mut self,
        market: &MarketScope,
        category: &str,
        mode: LookupMode,
        now: Instant,
    ) -> Result<Option<&CachedOverview>, ReferenceError> {
        let (url, exchange) = overview_url(market, category);
        let refresh_id = match mode {
            LookupMode::Refresh(id) => Some(id),
            LookupMode::Offline | LookupMode::Online => None,
        };
        if self.cache.get(&url).is_some_and(|entry| {
            now < entry.expires_at && refresh_id.is_none_or(|id| entry.refresh_id == Some(id))
        }) {
            return Ok(self.cache.get(&url));
        }

        let decode = |body: &str| decode_overview(body, market.game, category, exchange);
        let disk_entry = (!self.cache.contains_key(&url))
            .then(|| self.load_disk_overview(&url, now, decode))
            .flatten();
        if refresh_id.is_none()
            && disk_entry
                .as_ref()
                .is_some_and(|entry| now < entry.expires_at)
        {
            if let Some(entry) = disk_entry {
                self.insert_overview(url.clone(), entry, now);
            }
            return Ok(self.cache.get(&url));
        }
        if mode == LookupMode::Offline {
            return Ok(None);
        }
        if self.retry_at.is_some_and(|retry_at| now < retry_at) {
            return Err(ReferenceError::Status(429));
        }
        let previous = self.cache.get(&url).or(disk_entry.as_ref());
        let etag = previous.and_then(|entry| entry.etag.as_deref());
        let response = match etag {
            Some(etag) => self.transport.get_if_changed(&url, etag),
            None => self.transport.get(&url),
        }
        .map_err(ReferenceError::Http)?;
        let received_at = now.max(Instant::now());
        let timestamp = unix_secs();
        let entry = if response.status == 304 && etag.is_some() {
            let Some(mut entry) = self.cache.remove(&url).or(disk_entry) else {
                return Err(ReferenceError::Status(304));
            };
            entry.expires_at = now + TTL;
            entry.fetched_at_unix_secs = timestamp.unwrap_or(entry.fetched_at_unix_secs);
            entry.refresh_id = refresh_id;
            if let Some(etag) = response.headers.get("etag") {
                entry.etag = Some(etag.clone());
            }
            entry
        } else {
            if !response.is_success() {
                if response.status == 429 {
                    let delay = response
                        .headers
                        .get("retry-after")
                        .and_then(|value| value.parse().ok())
                        .map_or(TTL, Duration::from_secs);
                    self.retry_at = received_at
                        .checked_add(delay)
                        .or_else(|| received_at.checked_add(TTL));
                    let wait = self
                        .retry_at
                        .map_or(Duration::ZERO, |retry| retry - received_at);
                    log::warn!(
                        target: super::LOG_TARGET,
                        "HTTP 429 endpoint=poe.ninja/overview wait_s={}",
                        wait.as_secs()
                    );
                }
                return Err(ReferenceError::Status(response.status));
            }
            let overview = decode(&response.body)
                .map_err(|error| ReferenceError::Http(HttpError::Decode(error.to_string())))?;
            CachedOverview {
                expires_at: now + TTL,
                fetched_at_unix_secs: timestamp.unwrap_or_default(),
                refresh_id,
                disk_body: self.disk.as_ref().map(|_| response.body),
                etag: response.headers.get("etag").cloned(),
                overview,
            }
        };
        if let (Some(disk), Some(body)) = (&self.disk, &entry.disk_body) {
            let _ = disk.save(&DiskOverview {
                schema_version: DISK_SCHEMA_VERSION,
                url: url.clone(),
                fetched_at_unix_secs: entry.fetched_at_unix_secs,
                etag: entry.etag.clone(),
                body: body.clone(),
            });
        }
        self.insert_overview(url.clone(), entry, now);
        Ok(self.cache.get(&url))
    }

    fn load_disk_overview(
        &self,
        url: &str,
        now: Instant,
        decode: impl FnOnce(&str) -> serde_json::Result<Overview>,
    ) -> Option<CachedOverview> {
        let (entry, age) = self.disk.as_ref()?.load(url)?;
        let overview = decode(&entry.body).ok()?;
        Some(CachedOverview {
            expires_at: now + TTL.saturating_sub(age),
            fetched_at_unix_secs: entry.fetched_at_unix_secs,
            refresh_id: None,
            disk_body: Some(entry.body),
            etag: entry.etag,
            overview,
        })
    }

    fn fresh_overview(&self, url: &str, now: Instant) -> Option<&Overview> {
        self.cache
            .get(url)
            .filter(|entry| now < entry.expires_at)
            .map(|entry| &entry.overview)
    }

    fn insert_overview(&mut self, url: String, entry: CachedOverview, now: Instant) {
        self.cache.retain(|_, entry| now < entry.expires_at);
        if self.cache.len() >= MAX_ENTRIES
            && !self.cache.contains_key(&url)
            && let Some(oldest) = self
                .cache
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(key, _)| key.clone())
        {
            self.cache.remove(&oldest);
        }
        self.cache.insert(url, entry);
    }
}

fn overview_url(market: &MarketScope, category: &str) -> (String, bool) {
    let (game, endpoint) = match (market.game, category) {
        (GameVersion::Poe2, category) if category.starts_with("Unique") => {
            ("poe2", "stash/current/item")
        }
        (GameVersion::Poe2, _) => ("poe2", "exchange/current"),
        (GameVersion::Poe1, "Currency" | "Fragment") => ("poe1", "stash/current/currency"),
        (
            GameVersion::Poe1,
            "UniqueWeapon" | "UniqueArmour" | "UniqueAccessory" | "UniqueJewel" | "UniqueFlask"
            | "UniqueMap" | "SkillGem" | "Invitation",
        ) => ("poe1", "stash/current/item"),
        (GameVersion::Poe1, _) => ("poe1", "exchange/current"),
    };
    let league = encode_segment(&market.league);
    let category = if category == "ExchangeFragment" {
        "Fragment"
    } else {
        category
    };
    (
        format!(
            "https://poe.ninja/{game}/api/economy/{endpoint}/overview?league={league}&type={category}"
        ),
        endpoint == "exchange/current",
    )
}
