use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::ParsedItem;
use crate::http::{HttpError, HttpTransport};
use crate::query::encode_segment;

const TTL: Duration = Duration::from_secs(600);
const MAX_ENTRIES: usize = 32;
pub(crate) const CURRENCY_TYPES: &[&str] = &["Currency", "Fragment"];
const UNIQUE_TYPES: &[&str] = &[
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
];
pub(crate) const ALL_TYPES: &[&str] = &[
    "Currency",
    "Fragment",
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
    "DivinationCard",
    "SkillGem",
];

pub(crate) fn unique_types(category: &str) -> &'static [&'static str] {
    match category.split('.').next().unwrap_or_default() {
        "weapon" => &["UniqueWeapon"],
        "armour" => &["UniqueArmour"],
        "accessory" => &["UniqueAccessory"],
        "jewel" => &["UniqueJewel"],
        "flask" => &["UniqueFlask"],
        "map" => &["UniqueMap"],
        _ => UNIQUE_TYPES,
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ReferenceTarget<'a> {
    Name(&'a str),
    Item(&'a ParsedItem),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    CustomRate,
    OfficialExchange,
    PoeNinja,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ReferencePrice {
    pub name: String,
    pub source: ReferenceSource,
    pub base_amount: f64,
    pub base_currency: String,
    pub divine_amount: Option<f64>,
    pub change_7d_percent: Option<f64>,
    pub listing_count: Option<u64>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceError {
    Unavailable,
    Http(HttpError),
    Status(u16),
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => {
                out.write_str("Reference price unavailable for this item or market")
            }
            Self::Http(error) => write!(out, "poe.ninja: {error}"),
            Self::Status(status) => write!(out, "poe.ninja HTTP {status}"),
        }
    }
}

impl std::error::Error for ReferenceError {}

#[derive(Deserialize)]
struct Overview {
    lines: Vec<OverviewRow>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverviewRow {
    #[serde(alias = "currencyTypeName")]
    name: String,
    #[serde(alias = "chaosEquivalent")]
    chaos_value: f64,
    divine_value: Option<f64>,
    listing_count: Option<u64>,
    spark_line: Option<SparkLine>,
    receive_spark_line: Option<SparkLine>,
    pay_spark_line: Option<SparkLine>,
    receive: Option<CurrencySide>,
    pay: Option<CurrencySide>,
    base_type: Option<String>,
    gem_level: Option<u32>,
    gem_quality: Option<u32>,
    corrupted: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparkLine {
    total_change: f64,
    data: Vec<Option<f64>>,
}

#[derive(Deserialize)]
struct CurrencySide {
    listing_count: Option<u64>,
}

#[derive(Deserialize)]
struct CardOverview {
    core: CardCurrencies,
    items: Vec<CardItem>,
    lines: Vec<CardTrade>,
}

#[derive(Deserialize)]
struct CardCurrencies {
    primary: String,
    rates: HashMap<String, f64>,
}

#[derive(Deserialize)]
struct CardItem {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardTrade {
    id: String,
    primary_value: f64,
    max_volume_currency: Option<String>,
    sparkline: Option<SparkLine>,
}

impl CardOverview {
    fn into_overview(self) -> Result<Overview, HttpError> {
        if self.core.primary != "chaos" {
            return Err(HttpError::Decode(
                "unexpected poe.ninja card price unit".into(),
            ));
        }
        let items: HashMap<_, _> = self
            .items
            .into_iter()
            .map(|item| (item.id, item.name))
            .collect();
        let divine_rate = self
            .core
            .rates
            .get("divine")
            .copied()
            .filter(|value| positive(*value));
        Ok(Overview {
            lines: self
                .lines
                .into_iter()
                .filter_map(|trade| {
                    Some(OverviewRow {
                        name: items.get(&trade.id)?.clone(),
                        chaos_value: trade.primary_value,
                        divine_value: divine_rate.map(|rate| trade.primary_value * rate),
                        // The trend uses the most traded pair; only show the Chaos trend.
                        spark_line: trade
                            .sparkline
                            .filter(|_| trade.max_volume_currency.as_deref() == Some("chaos")),
                        ..OverviewRow::default()
                    })
                })
                .collect(),
        })
    }
}

impl OverviewRow {
    fn listing_count(&self) -> Option<u64> {
        self.listing_count.or_else(|| {
            self.receive
                .iter()
                .chain(&self.pay)
                .find_map(|side| side.listing_count)
        })
    }

    fn change(&self) -> Option<f64> {
        [
            &self.spark_line,
            &self.receive_spark_line,
            &self.pay_spark_line,
        ]
        .into_iter()
        .flatten()
        .find(|trend| trend.data.iter().flatten().count() >= 2)
        .map(|trend| trend.total_change)
    }
}

struct CachedOverview {
    fetched_at: Instant,
    etag: Option<String>,
    overview: Overview,
}

pub struct PoeNinjaClient {
    transport: Arc<dyn HttpTransport>,
    cache: HashMap<String, CachedOverview>,
}

impl fmt::Debug for PoeNinjaClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PoeNinjaClient").finish_non_exhaustive()
    }
}

impl PoeNinjaClient {
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            transport,
            cache: HashMap::new(),
        }
    }

    pub(crate) fn lookup(
        &mut self,
        league: &str,
        name: &str,
        categories: &[&str],
        base_type: Option<&str>,
        item: Option<&ParsedItem>,
        offline: bool,
    ) -> Result<ReferencePrice, ReferenceError> {
        let name = normalize(name);
        let base_type = base_type.map(normalize);
        let mut divine_rate = None;
        for &category in categories {
            let Some(overview) = self.overview(league, category, offline, Instant::now())? else {
                continue;
            };
            if category == "Currency" {
                divine_rate = overview
                    .lines
                    .iter()
                    .find(|row| normalize(&row.name) == "divine orb" && positive(row.chaos_value))
                    .map(|row| row.chaos_value);
            }
            if let Some(line) = overview
                .lines
                .iter()
                .filter(|line| {
                    normalize(&line.name) == name
                        && positive(line.chaos_value)
                        && base_type.as_ref().is_none_or(|base| {
                            line.base_type
                                .as_deref()
                                .is_none_or(|value| normalize(value) == *base)
                        })
                        && (category != "SkillGem"
                            || item.is_none_or(|item| gem_matches(line, item)))
                })
                .max_by_key(|line| line.listing_count().unwrap_or_default())
            {
                return Ok(ReferencePrice {
                    name: line.name.clone(),
                    source: ReferenceSource::PoeNinja,
                    base_amount: line.chaos_value,
                    base_currency: "Chaos Orb".into(),
                    divine_amount: line.divine_value.filter(|value| positive(*value)).or_else(
                        || {
                            divine_rate
                                .map(|rate| line.chaos_value / rate)
                                .filter(|value| positive(*value))
                        },
                    ),
                    change_7d_percent: line.change(),
                    listing_count: line.listing_count(),
                    note: None,
                });
            }
        }
        Err(ReferenceError::Unavailable)
    }

    pub(crate) fn cached_currency_rate(&self, league: &str, name: &str) -> Option<f64> {
        let name = normalize(name);
        let now = Instant::now();
        ["Currency", "Fragment"].into_iter().find_map(|category| {
            let url = overview_url(league, category);
            self.cache
                .get(&url)
                .filter(|entry| now.saturating_duration_since(entry.fetched_at) < TTL)?
                .overview
                .lines
                .iter()
                .find(|row| normalize(&row.name) == name && positive(row.chaos_value))
                .map(|row| row.chaos_value)
        })
    }

    fn overview(
        &mut self,
        league: &str,
        category: &str,
        offline: bool,
        now: Instant,
    ) -> Result<Option<&Overview>, ReferenceError> {
        let url = overview_url(league, category);
        let cached = self.cache.get(&url);
        if cached.is_some_and(|entry| now.saturating_duration_since(entry.fetched_at) < TTL) {
            return Ok(self.cache.get(&url).map(|entry| &entry.overview));
        }
        if offline {
            return Ok(None);
        }
        let response = match cached.and_then(|entry| entry.etag.as_deref()) {
            Some(etag) => self.transport.get_if_changed(&url, etag),
            None => self.transport.get(&url),
        }
        .map_err(ReferenceError::Http)?;
        if response.status == 304
            && let Some(entry) = self.cache.get_mut(&url)
        {
            entry.fetched_at = now;
        } else {
            if !response.is_success() {
                return Err(ReferenceError::Status(response.status));
            }
            let decode = |error: serde_json::Error| {
                ReferenceError::Http(HttpError::Decode(error.to_string()))
            };
            let overview = if category == "DivinationCard" {
                serde_json::from_str::<CardOverview>(&response.body)
                    .map_err(decode)?
                    .into_overview()
                    .map_err(ReferenceError::Http)?
            } else {
                serde_json::from_str(&response.body).map_err(decode)?
            };
            if self.cache.len() >= MAX_ENTRIES
                && !self.cache.contains_key(&url)
                && let Some(oldest) = self
                    .cache
                    .iter()
                    .min_by_key(|(_, entry)| entry.fetched_at)
                    .map(|(key, _)| key.clone())
            {
                self.cache.remove(&oldest);
            }
            self.cache.insert(
                url.clone(),
                CachedOverview {
                    fetched_at: now,
                    etag: response.headers.get("etag").cloned(),
                    overview,
                },
            );
        }
        Ok(self.cache.get(&url).map(|entry| &entry.overview))
    }
}

fn overview_url(league: &str, category: &str) -> String {
    let endpoint = match category {
        "DivinationCard" => "exchange/current",
        "Currency" | "Fragment" => "stash/current/currency",
        _ => "stash/current/item",
    };
    let league = encode_segment(league);
    format!(
        "https://poe.ninja/poe1/api/economy/{endpoint}/overview?league={league}&type={category}"
    )
}

pub(crate) fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn gem_matches(line: &OverviewRow, item: &ParsedItem) -> bool {
    let level = item.properties.get("level").and_then(|value| {
        value
            .split(|ch: char| !ch.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    level.is_none_or(|level| line.gem_level == Some(level))
        && line.gem_quality.unwrap_or_default() == item.quality.unwrap_or_default()
        && line.corrupted.unwrap_or_default() == item.flags.corrupted
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::Value;

    use super::*;
    use crate::http::HttpResponse;

    #[derive(Default)]
    struct Transport {
        gets: AtomicUsize,
        conditional_gets: AtomicUsize,
    }

    impl HttpTransport for Transport {
        fn get(&self, _url: &str) -> Result<HttpResponse, HttpError> {
            self.gets.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::from([("etag".into(), "\"sample\"".into())]),
                body: r#"{"lines":[{"name":"Sample","chaosValue":1}]}"#.into(),
            })
        }

        fn get_if_changed(&self, _url: &str, etag: &str) -> Result<HttpResponse, HttpError> {
            assert_eq!(etag, "\"sample\"");
            self.conditional_gets.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 304,
                headers: BTreeMap::new(),
                body: String::new(),
            })
        }

        fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Transport("unexpected POST".into()))
        }
    }

    #[test]
    fn expires_overviews_revalidates_and_evicts_oldest_entry() -> Result<(), ReferenceError> {
        let transport = Arc::new(Transport::default());
        let mut client = PoeNinjaClient::new(transport.clone());
        let start = Instant::now();
        assert!(
            client
                .overview("First", "SkillGem", false, start)?
                .is_some()
        );
        let expiry = start + TTL;
        assert!(
            client
                .overview("First", "SkillGem", true, start + Duration::from_secs(599))?
                .is_some()
        );
        assert!(
            client
                .overview("First", "SkillGem", true, expiry)?
                .is_none()
        );
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
        let refreshed = client.overview("First", "SkillGem", false, expiry)?;
        assert_eq!(
            refreshed
                .and_then(|overview| overview.lines.first())
                .map(|row| row.name.as_str()),
            Some("Sample")
        );
        assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
        assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);

        let later = expiry + Duration::from_secs(1);
        for i in 0..MAX_ENTRIES {
            assert!(
                client
                    .overview(&format!("League {i}"), "SkillGem", false, later)?
                    .is_some()
            );
        }
        assert_eq!(client.cache.len(), MAX_ENTRIES);
        assert!(client.overview("First", "SkillGem", true, later)?.is_none());
        assert!(
            client
                .overview("League 0", "SkillGem", true, later)?
                .is_some()
        );
        Ok(())
    }
}
