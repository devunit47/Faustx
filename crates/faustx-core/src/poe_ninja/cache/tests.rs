use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use super::*;
use crate::ReferencePrice;
use crate::http::HttpResponse;

#[derive(Default)]
struct Transport {
    gets: AtomicUsize,
    conditional_gets: AtomicUsize,
    conditional_status: AtomicUsize,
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
        let status = self.conditional_status.load(Ordering::Relaxed);
        Ok(match status {
            200 => HttpResponse {
                status: 200,
                headers: BTreeMap::from([("etag".into(), r#""new""#.into())]),
                body: r#"{"lines":[{"name":"Sample","chaosValue":2}]}"#.into(),
            },
            429 => HttpResponse {
                status: 429,
                headers: BTreeMap::from([("retry-after".into(), "120".into())]),
                body: String::new(),
            },
            _ => HttpResponse {
                status: 304,
                headers: BTreeMap::new(),
                body: String::new(),
            },
        })
    }

    fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
        Err(HttpError::Transport("unexpected POST".into()))
    }
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> std::io::Result<Self> {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH);
        let path = std::env::temp_dir().join(format!(
            "faustx-poe-ninja-{}-{}-{}",
            std::process::id(),
            stamp.unwrap_or_default().as_nanos(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn client(&self, transport: &Arc<Transport>) -> PoeNinjaClient {
        PoeNinjaClient::with_cache_directory(transport.clone(), Some(self.0.clone()))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn disk_market() -> MarketScope {
    MarketScope {
        game: GameVersion::Poe1,
        league: "League: Example / 東京".into(),
    }
}

fn disk_quote(
    client: &mut PoeNinjaClient,
    offline: bool,
) -> Result<Option<&Overview>, ReferenceError> {
    client
        .overview(
            &disk_market(),
            "Currency",
            if offline {
                LookupMode::Offline
            } else {
                LookupMode::Online
            },
            Instant::now(),
        )
        .map(|entry| entry.map(|entry| &entry.overview))
}

#[test]
fn fresh_disk_cache_survives_restart_and_can_be_cleared() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let transport = Arc::new(Transport::default());
    assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
    for offline in [true, false] {
        let mut client = directory.client(&transport);
        assert_eq!(
            client.cached_currency_rate(&disk_market(), "sample"),
            Some(1.0)
        );
        assert!(disk_quote(&mut client, offline)?.is_some());
        assert_eq!(client.cache.len(), 1);
    }
    assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);

    let mut client = directory.client(&transport);
    assert!(disk_quote(&mut client, true)?.is_some());
    client.clear_cache();
    assert!(disk_quote(&mut client, true)?.is_none());
    assert!(disk_quote(&mut directory.client(&transport), true)?.is_none());
    assert!(disk_quote(&mut client, false)?.is_some());
    assert_eq!(transport.gets.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn stale_disk_cache_revalidates_and_refreshes_timestamp() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let transport = Arc::new(Transport::default());
    assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
    let disk = PoeNinjaDiskCache {
        directory: directory.0.clone(),
    };
    let url = overview_url(&disk_market(), "Currency").0;
    let path = disk.path(&url);
    let mut saved: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
    saved.fetched_at_unix_secs -= TTL.as_secs() + 1;
    fs::write(&path, serde_json::to_vec(&saved)?)?;

    let mut client = directory.client(&transport);
    assert!(disk_quote(&mut client, true)?.is_none());
    assert_eq!(client.cached_currency_rate(&disk_market(), "sample"), None);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
    let restored = disk_quote(&mut client, false)?.and_then(|overview| overview.lines.first());
    assert_eq!(restored.map(|row| row.name.as_str()), Some("Sample"));
    assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);
    let refreshed: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
    assert!(refreshed.fetched_at_unix_secs > saved.fetched_at_unix_secs);
    assert_eq!(refreshed.body, saved.body);
    assert_eq!(refreshed.etag, saved.etag);
    assert!(disk_quote(&mut directory.client(&transport), true)?.is_some());
    Ok(())
}

fn sample_quote(
    client: &mut PoeNinjaClient,
    mode: LookupMode,
) -> Result<ReferencePrice, ReferenceError> {
    client.lookup(&disk_market(), "Sample", &["Currency"], None, None, mode)
}

#[test]
fn force_refresh_revalidates_fresh_disk_and_memory_entries()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let transport = Arc::new(Transport::default());
    let mut client = directory.client(&transport);
    let first = sample_quote(&mut client, LookupMode::Online)?;
    let timestamp = first.fetched_at_unix_secs.unwrap_or_default();
    assert!(timestamp > 0);
    assert_eq!(sample_quote(&mut client, LookupMode::Offline)?, first);

    let disk = PoeNinjaDiskCache {
        directory: directory.0.clone(),
    };
    let url = overview_url(&disk_market(), "Currency").0;
    let path = disk.path(&url);
    let mut saved: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(saved.fetched_at_unix_secs, timestamp);
    saved.fetched_at_unix_secs -= 120;
    fs::write(&path, serde_json::to_vec(&saved)?)?;
    let mut restarted = directory.client(&transport);
    assert_eq!(
        sample_quote(&mut restarted, LookupMode::Offline)?.fetched_at_unix_secs,
        Some(saved.fetched_at_unix_secs)
    );

    // Use a client that has yet to load the still-fresh disk entry.
    let mut restarted = directory.client(&transport);
    let force = restarted.begin_refresh();
    let refreshed = sample_quote(&mut restarted, force)?;
    assert!((refreshed.base_amount - first.base_amount).abs() < f64::EPSILON);
    assert!(refreshed.fetched_at_unix_secs > Some(saved.fetched_at_unix_secs));
    assert_eq!(sample_quote(&mut restarted, force)?, refreshed);
    let revalidated: DiskOverview = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(
        Some(revalidated.fetched_at_unix_secs),
        refreshed.fetched_at_unix_secs
    );
    assert_eq!(revalidated.body, saved.body);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);

    transport.conditional_status.store(200, Ordering::Relaxed);
    let force = restarted.begin_refresh();
    let updated = sample_quote(&mut restarted, force)?;
    assert!((updated.base_amount - 2.0).abs() < f64::EPSILON);
    assert!(updated.fetched_at_unix_secs >= refreshed.fetched_at_unix_secs);
    assert_eq!(
        sample_quote(&mut directory.client(&transport), LookupMode::Offline)?,
        updated
    );
    assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn force_refresh_respects_rate_limit_and_leaves_cached_quote_available()
-> Result<(), ReferenceError> {
    let transport = Arc::new(Transport::default());
    let mut client = PoeNinjaClient::new(transport.clone());
    let first = sample_quote(&mut client, LookupMode::Online)?;
    transport.conditional_status.store(429, Ordering::Relaxed);
    for _ in 0..2 {
        let force = client.begin_refresh();
        assert_eq!(
            sample_quote(&mut client, force),
            Err(ReferenceError::Status(429))
        );
    }
    assert_eq!(sample_quote(&mut client, LookupMode::Online)?, first);
    assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);

    let url = overview_url(&disk_market(), "Currency").0;
    if let Some(entry) = client.cache.get_mut(&url) {
        entry.fetched_at_unix_secs -= 120;
    }
    client.retry_at = Some(Instant::now());
    transport.conditional_status.store(304, Ordering::Relaxed);
    let force = client.begin_refresh();
    let refreshed = sample_quote(&mut client, force)?;
    assert!((refreshed.base_amount - first.base_amount).abs() < f64::EPSILON);
    assert!(refreshed.fetched_at_unix_secs >= first.fetched_at_unix_secs);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn invalid_disk_entries_are_cache_misses() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let transport = Arc::new(Transport::default());
    assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
    let disk = PoeNinjaDiskCache {
        directory: directory.0.clone(),
    };
    let url = overview_url(&disk_market(), "Currency").0;
    let path = disk.path(&url);
    let valid: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for (key, invalid) in [
        ("schema_version", Value::from(DISK_SCHEMA_VERSION + 1)),
        ("url", Value::from("https://poe.ninja/other")),
        ("body", Value::from("invalid JSON")),
        ("fetched_at_unix_secs", Value::from(u64::MAX)),
        ("", Value::Null),
    ] {
        let mut corrupted = valid.clone();
        corrupted[key] = invalid;
        let bytes = if key.is_empty() {
            b"invalid JSON".to_vec()
        } else {
            serde_json::to_vec(&corrupted)?
        };
        fs::write(&path, bytes)?;
        let mut client = directory.client(&transport);
        assert!(disk_quote(&mut client, true)?.is_none(), "{key}");
        assert!(disk_quote(&mut client, false)?.is_some(), "{key}");
    }
    assert_eq!(transport.gets.load(Ordering::Relaxed), 6);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn writes_prune_old_and_excess_cache_files() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let transport = Arc::new(Transport::default());
    let disk = PoeNinjaDiskCache {
        directory: directory.0.clone(),
    };
    let old = disk.path("old");
    let excess = disk.path("excess");
    let unrelated = directory.0.join("unrelated.json");
    let now = SystemTime::now();
    for (path, age) in [
        (&old, DISK_RETENTION + Duration::from_secs(1)),
        (&excess, Duration::from_hours(1)),
        (&unrelated, DISK_RETENTION + Duration::from_secs(1)),
    ] {
        fs::File::create(path)?.set_modified(now - age)?;
    }
    for index in 0..DISK_MAX_ENTRIES - 1 {
        fs::File::create(disk.path(&index.to_string()))?;
    }
    assert!(disk_quote(&mut directory.client(&transport), false)?.is_some());
    assert!(!old.exists());
    assert!(!excess.exists());
    assert!(unrelated.exists());
    assert_eq!(disk.files().count(), DISK_MAX_ENTRIES);
    Ok(())
}

#[test]
fn expires_overviews_revalidates_and_evicts_oldest_entry() -> Result<(), ReferenceError> {
    let transport = Arc::new(Transport::default());
    let mut client = PoeNinjaClient::new(transport.clone());
    let start = Instant::now();
    let market = |league: &str| MarketScope {
        game: GameVersion::Poe1,
        league: league.into(),
    };
    assert!(
        client
            .overview(&market("First"), "SkillGem", LookupMode::Online, start)?
            .is_some()
    );
    let expiry = start + TTL;
    assert!(
        client
            .overview(
                &market("First"),
                "SkillGem",
                LookupMode::Offline,
                start + Duration::from_secs(599)
            )?
            .is_some()
    );
    assert!(
        client
            .overview(&market("First"), "SkillGem", LookupMode::Offline, expiry)?
            .is_none()
    );
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 0);
    let refreshed = client.overview(&market("First"), "SkillGem", LookupMode::Online, expiry)?;
    assert_eq!(
        refreshed
            .and_then(|entry| entry.overview.lines.first())
            .map(|row| row.name.as_str()),
        Some("Sample")
    );
    assert_eq!(transport.gets.load(Ordering::Relaxed), 1);
    assert_eq!(transport.conditional_gets.load(Ordering::Relaxed), 1);

    let later = expiry + Duration::from_secs(1);
    for i in 0..MAX_ENTRIES {
        assert!(
            client
                .overview(
                    &market(&format!("League {i}")),
                    "SkillGem",
                    LookupMode::Online,
                    later
                )?
                .is_some()
        );
    }
    assert_eq!(client.cache.len(), MAX_ENTRIES);
    assert!(
        client
            .overview(&market("First"), "SkillGem", LookupMode::Offline, later)?
            .is_none()
    );
    assert!(
        client
            .overview(&market("League 0"), "SkillGem", LookupMode::Offline, later)?
            .is_some()
    );
    Ok(())
}

#[test]
fn inserting_an_overview_reclaims_expired_entries_for_other_urls() -> Result<(), ReferenceError> {
    let mut client = PoeNinjaClient::new(Arc::new(Transport::default()));
    let start = Instant::now();
    let market = |league: &str| MarketScope {
        game: GameVersion::Poe1,
        league: league.into(),
    };
    client.overview(&market("Expired"), "SkillGem", LookupMode::Online, start)?;
    client.overview(
        &market("Fresh"),
        "SkillGem",
        LookupMode::Online,
        start + Duration::from_secs(1),
    )?;
    client.overview(&market("New"), "SkillGem", LookupMode::Online, start + TTL)?;

    assert_eq!(client.cache.len(), 2);
    assert!(
        !client
            .cache
            .contains_key(&overview_url(&market("Expired"), "SkillGem").0)
    );
    assert!(
        client
            .cache
            .contains_key(&overview_url(&market("Fresh"), "SkillGem").0)
    );
    Ok(())
}
