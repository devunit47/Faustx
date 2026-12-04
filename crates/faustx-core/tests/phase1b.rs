use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use faustx_core::exchange::{
    DIVINE_METADATA, ExchangeEngine, ExchangeError, RouteDecision, base_metadata,
    latest_completed_hour,
};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport, UreqTransport};
use faustx_core::trade_client::{
    GggRateLimits, PriceCheckResult, SellerStatus, TradeClient, TradeClientError,
};
use faustx_core::{
    ConvertCurrencyRequest, CoreService, GameVersion, Locale, MarketScope, PriceCheckRequest,
    SavedTradeBookmark, SavedTradeFolder, SavedTradeStore, SyncExchangeRequest, TradeQuery,
    TradeStatus, VisceraGrade,
};
use faustx_data::{Catalog, CrossLocaleIndex};
use serde_json::{Value, json};

const STANDARD: &str = "Standard";
const REGAL: &str = "Metadata/Items/Currency/CurrencyUpgradeMagicToRare";
const ALCH: &str = "Metadata/Items/Currency/CurrencyUpgradeToRare";
const MIRROR: &str = "Metadata/Items/Currency/CurrencyDuplicate";
const ESSENCE: &str = "Metadata/Items/Currency/Essence/EssenceExample";
const EN: &str = "https://www.pathofexile.com";
const JA: &str = "https://jp.pathofexile.com";

#[derive(Debug)]
struct Expected {
    url: String,
    payload: Option<Value>,
    response: HttpResponse,
}

impl Expected {
    fn get(url: impl Into<String>, body: &Value) -> Self {
        Self {
            url: url.into(),
            payload: None,
            response: HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: body.to_string(),
            },
        }
    }

    fn post(url: impl Into<String>, payload: Value, body: &Value) -> Self {
        let mut step = Self::get(url, body);
        step.payload = Some(payload);
        step
    }
}

#[derive(Debug)]
struct Mock(Mutex<VecDeque<Expected>>);

impl Mock {
    fn new(script: impl IntoIterator<Item = Expected>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(script.into_iter().collect())))
    }

    fn call(&self, url: &str, payload: Option<&Value>) -> Result<HttpResponse, HttpError> {
        let step = self
            .0
            .lock()
            .map_err(|error| HttpError::Transport(error.to_string()))?
            .pop_front()
            .ok_or_else(|| HttpError::Transport(format!("unexpected HTTP request: {url}")))?;
        assert_eq!(url, step.url);
        assert_eq!(payload, step.payload.as_ref());
        Ok(step.response)
    }

    fn done(&self) {
        assert!(self.0.lock().is_ok_and(|steps| steps.is_empty()));
    }
}

impl HttpTransport for Mock {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.call(url, None)
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<HttpResponse, HttpError> {
        self.call(url, Some(body))
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("faustx-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

fn market(currency: &str, reference: &str, traded: u64, low: u64, high: u64) -> Value {
    json!({
        "league": STANDARD,
        "market_pair": [reference, currency],
        "volume_traded": { (currency): 1, (reference): traded },
        "lowest_ratio": { (currency): 1, (reference): low },
        "highest_ratio": { (currency): 1, (reference): high },
        "lowest_stock": { (currency): 100, (reference): 100 },
        "highest_stock": { (currency): 100, (reference): 100 },
    })
}

fn digest(game: GameVersion, hour: u64, markets: Vec<Value>) -> Expected {
    let realm = if game == GameVersion::Poe2 {
        "poe2/"
    } else {
        ""
    };
    Expected::get(
        format!("https://web.poecdn.com/api/currency-exchange/{realm}{hour}"),
        &json!({"next_change_id": hour + 3600, "markets": Value::Array(markets)}),
    )
}

#[test]
fn exchange_filters_book_and_median_and_selects_routes() {
    let game = GameVersion::Poe1;
    let base = base_metadata(game);
    let hours = [14_400, 10_800, 7200, 3600, 0];
    let mock = Mock::new(hours.into_iter().enumerate().map(|(index, hour)| {
        let (price, low, high) = [
            (9, 9, 10),
            (10, 9, 10),
            (11, 10, 11),
            (100, 100, 100),
            (10, 1, 30),
        ][index];
        let mut mirror = market(MIRROR, base, 900, 900, 900);
        mirror["lowest_stock"][base] = json!(0);
        let mut other_league = market(REGAL, base, 900, 900, 900);
        other_league["league"] = json!("Hardcore");
        digest(
            game,
            hour,
            vec![
                other_league,
                market(REGAL, base, price, low, high),
                market(REGAL, DIVINE_METADATA, 1, 1, 1),
                market(DIVINE_METADATA, base, 100, 100, 100),
                market(ALCH, DIVINE_METADATA, 2, 2, 2),
                market(ALCH, base, 1000, 90, 100),
                mirror,
                json!({"market_pair": ["not a pair"]}),
            ],
        )
    }));
    let engine = ExchangeEngine::new(mock.clone(), None);
    let snapshot = engine.sync(game, STANDARD, 18_123, 5).unwrap();
    mock.done();
    assert_eq!(snapshot.latest_hour, 14_400);
    assert_eq!(snapshot.hours_available, 5);
    let regal = &snapshot.quotes[REGAL];
    assert_eq!(regal.route, RouteDecision::ViaDivine);
    close(regal.rate_in_base.unwrap(), 100.0);
    close(regal.direct.rate_in_base.unwrap(), 10.0);
    assert_eq!(regal.direct.samples, 3);
    assert_eq!(regal.direct.rejected_order_book, 1);
    assert_eq!(regal.direct.rejected_outliers, 1);
    let alch = &snapshot.quotes[ALCH];
    assert_eq!(alch.route, RouteDecision::ViaDivine);
    close(alch.rate_in_base.unwrap(), 200.0);
    assert_eq!(alch.direct.rejected_order_book, 5);
    assert_eq!(snapshot.quotes[MIRROR].route, RouteDecision::Unavailable);
    assert_eq!(snapshot.quotes[MIRROR].direct.rejected_order_book, 5);
    assert_eq!(
        snapshot.quotes[DIVINE_METADATA].route,
        RouteDecision::Direct
    );
    assert_eq!(snapshot.quotes[base].route, RouteDecision::Base);
    let catalog = Catalog::builtin_seed();
    let index = CrossLocaleIndex::new(&catalog);
    let converted = snapshot
        .convert_amount(&catalog, &index, "ｒｅｇａｌ", "錬金術のオーブ", 6.0)
        .unwrap();
    close(converted.amount, 3.0);
    close(converted.rate, 0.5);
}

#[test]
fn exchange_supports_poe2_direct_conversion_and_disk_cache_across_instances() {
    let directory = TempDir::new("exchange").unwrap();
    let game = GameVersion::Poe2;
    let base = base_metadata(game);
    let mock = Mock::new([digest(
        game,
        3600,
        vec![
            market(REGAL, base, 10, 10, 10),
            market(REGAL, DIVINE_METADATA, 1, 1, 1),
            market(DIVINE_METADATA, base, 100, 100, 100),
        ],
    )]);
    let engine = ExchangeEngine::new(mock.clone(), Some(directory.0.clone()));
    let snapshot = engine.sync(game, STANDARD, 7200, 1).unwrap();
    mock.done();
    let offline = Mock::new([]);
    let engine = ExchangeEngine::new(offline.clone(), Some(directory.0.clone()));
    assert_eq!(engine.sync(game, STANDARD, 7200, 1).unwrap(), snapshot);
    offline.done();
    assert_eq!(snapshot.quotes[REGAL].route, RouteDecision::Direct);
    let catalog = Catalog::builtin_seed();
    let index = CrossLocaleIndex::new(&catalog);
    for from in ["Regal Orb", "王者のオーブ", "regal", REGAL] {
        let converted = snapshot
            .convert_amount(&catalog, &index, from, "Exalted Orb", 3.0)
            .unwrap();
        assert_eq!(converted.to_metadata_id, base);
        close(converted.amount, 30.0);
    }
    assert!(matches!(
        snapshot.convert_amount(&catalog, &index, "reg", "exalted", 10.0),
        Err(ExchangeError::UnknownCurrency(_))
    ));
}

#[test]
fn exchange_prunes_only_old_hour_files_and_preserves_the_daily_series()
-> Result<(), Box<dyn std::error::Error>> {
    const HOUR: u64 = 3600;
    const NOW: u64 = 72 * HOUR;
    const HOURS: u8 = 24;
    let directory = TempDir::new("exchange-retention")?;
    let game = GameVersion::Poe1;
    let base = base_metadata(game);
    let mock = Mock::new((1..=u64::from(HOURS)).map(|offset| {
        let price = 10 + offset % 4;
        digest(
            game,
            NOW - offset * HOUR,
            vec![market(REGAL, base, price, price, price)],
        )
    }));
    let engine = ExchangeEngine::new(mock.clone(), Some(directory.0.clone()));
    let before = engine.sync(game, STANDARD, NOW, HOURS)?;
    mock.done();

    let old_files = ["poe1-82800.json", "poe2-0.json"];
    let preserved_files = [
        "poe1-86400.json", // Exactly at the 48-hour boundary.
        "poe2-90000.json",
        "poe1-259200.json", // Current hour.
        "poe1-03600.json",
        "poe1-+3600.json",
        "poe1-3601.json",
        "poe1-3600.json.bak",
        "poe3-3600.json",
    ];
    for name in old_files.into_iter().chain(preserved_files) {
        // New mtimes are irrelevant to retention.
        fs::write(directory.0.join(name), "{}")?;
    }
    let matching_directory = directory.0.join("poe1-3600.json");
    fs::create_dir(&matching_directory)?;

    let after = engine.sync(game, STANDARD, NOW + 1800, HOURS)?;
    mock.done();
    assert_eq!(before, after);
    assert_eq!(
        after.price_trend(REGAL).map(|trend| trend.points.len()),
        Some(usize::from(HOURS))
    );
    assert!(
        old_files
            .iter()
            .all(|name| !directory.0.join(name).exists())
    );
    assert!(
        preserved_files
            .iter()
            .all(|name| directory.0.join(name).is_file())
    );
    assert!(matching_directory.is_dir());
    Ok(())
}

#[test]
fn exchange_caps_window_and_rechecks_unpublished_slot_at_next_hour() {
    let game = GameVersion::Poe1;
    let mut pending = digest(game, 3600, Vec::new());
    pending.response.body = json!({"next_change_id": 3600, "markets": []}).to_string();
    let mut missing = digest(game, 0, Vec::new());
    missing.response.status = 404;
    let directory = TempDir::new("missing").unwrap();
    let mock = Mock::new([
        pending,
        missing,
        digest(GameVersion::Poe2, 3600, Vec::new()),
        digest(game, 7200, Vec::new()),
        digest(game, 3600, Vec::new()),
    ]);
    let engine = ExchangeEngine::new(mock.clone(), Some(directory.0.clone()));
    assert_eq!(latest_completed_hour(7199), 0);
    assert_eq!(latest_completed_hour(7200), 3600);
    assert_eq!(
        engine
            .sync(game, STANDARD, 100, 24)
            .unwrap()
            .hours_available,
        0
    );
    let first = engine.sync(game, STANDARD, 7200, u8::MAX).unwrap();
    assert_eq!(first.hours_requested, 24);
    assert_eq!(first.hours_available, 0);
    assert_eq!(
        engine
            .sync(game, "Different League", 10_799, 1)
            .unwrap()
            .hours_available,
        0
    );
    assert_eq!(
        engine
            .sync(GameVersion::Poe2, STANDARD, 10_799, 1)
            .unwrap()
            .hours_available,
        1
    );
    assert_eq!(
        engine
            .sync(game, STANDARD, 10_800, 2)
            .unwrap()
            .hours_available,
        2
    );
    mock.done();
}

#[test]
fn exchange_retry_after_blocks_both_realms() {
    let mut limited = digest(GameVersion::Poe1, 3600, Vec::new());
    limited.response.status = 429;
    limited
        .response
        .headers
        .insert("retry-after".into(), "90".into());
    let mock = Mock::new([limited]);
    let engine = ExchangeEngine::new(mock.clone(), None);
    assert!(matches!(
        engine.sync(GameVersion::Poe1, STANDARD, 7200, 1),
        Err(ExchangeError::RateLimited { retry_after }) if retry_after == Duration::from_secs(90)
    ));
    assert!(matches!(
        engine.sync(GameVersion::Poe2, STANDARD, 7200, 1),
        Err(ExchangeError::RateLimited { retry_after }) if retry_after > Duration::from_secs(80)
    ));
    mock.done();
}

#[test]
fn exchange_bridge_uses_only_matched_hourly_samples() {
    let game = GameVersion::Poe1;
    let base = base_metadata(game);
    let mock = Mock::new([
        digest(
            game,
            14_400,
            vec![
                market(REGAL, DIVINE_METADATA, 2, 2, 2),
                market(ALCH, DIVINE_METADATA, 1, 1, 1),
            ],
        ),
        digest(
            game,
            10_800,
            vec![
                market(REGAL, DIVINE_METADATA, 2, 2, 2),
                market(DIVINE_METADATA, base, 100, 100, 100),
            ],
        ),
        digest(
            game,
            7200,
            vec![
                market(REGAL, base, 9, 9, 9),
                market(DIVINE_METADATA, base, 140, 140, 140),
            ],
        ),
        digest(game, 3600, vec![market(REGAL, base, 10, 10, 10)]),
    ]);
    let engine = ExchangeEngine::new(mock.clone(), None);
    let snapshot = engine.sync(game, STANDARD, 18_000, 4).unwrap();
    let regal = &snapshot.quotes[REGAL];
    assert_eq!(regal.route, RouteDecision::Direct);
    assert_eq!(regal.via_divine.samples, 1);
    close(regal.via_divine.rate_in_base.unwrap(), 200.0);
    assert_eq!(snapshot.quotes[ALCH].route, RouteDecision::Unavailable);
    assert_eq!(snapshot.quotes[ALCH].via_divine.samples, 0);
    mock.done();
}

fn query(game: GameVersion) -> TradeQuery {
    TradeQuery {
        base_type: Some("Example Base".to_owned()),
        ..TradeQuery::empty(game)
    }
}

#[test]
fn viscera_search_and_additional_pages_exclude_other_grades_before_summarizing() {
    let game = GameVersion::Poe1;
    let catalog = Arc::new(Catalog::default());
    for (locale, host, selector, base_row, type_row, other_row) in [
        (
            Locale::En,
            EN,
            "Templar Banner",
            "Greater Templar Banner",
            "Lesser Templar Banner",
            "Templar Banner",
        ),
        (
            Locale::Ja,
            JA,
            "テンプラーの旗",
            "テンプラーの旗（上級）",
            "テンプラーの旗 (下級)",
            "テンプラーの旗",
        ),
    ] {
        for (grade, expected_id, expected_price, more_id, more_price) in [
            (VisceraGrade::Greater, "g", 10., "g2", 14.),
            (VisceraGrade::Lesser, "l", 1., "l2", 3.),
        ] {
            let query = TradeQuery {
                base_type: Some(selector.into()),
                category: Some("viscera.body".into()),
                viscera_grade: Some(grade),
                ..TradeQuery::empty(game)
            };
            let listing = |id: &str, amount: f64, item: Value| json!({"id":id, "listing":{"price":{"amount": amount,"currency":"chaos"}}, "item":item});
            let mock = Mock::new([
                Expected::post(
                    format!("{host}/api/trade/search/Standard"),
                    query.to_official_payload(&*catalog),
                    &json!({"id":"search", "result":["g","l","g2","l2","ungraded"], "total":5}),
                ),
                Expected::get(
                    format!("{host}/api/trade/fetch/g,l?query=search"),
                    &json!({"result":[
                        listing("l", 1., json!({"baseType":selector, "typeLine":type_row})),
                        listing("g", 10., json!({"baseType":base_row})),
                    ]}),
                ),
                Expected::get(
                    format!("{host}/api/trade/fetch/g2,l2,ungraded?query=search"),
                    &json!({"result":[
                        listing("l2", 3., json!({"baseType":type_row})),
                        listing("ungraded", 100., json!({"typeLine":other_row})),
                        listing("g2", 14., json!({"baseType":selector, "typeLine":base_row})),
                    ]}),
                ),
            ]);
            let client = TradeClient::new(mock.clone(), catalog.clone());
            let mut result = client.search_prices(&query, STANDARD, locale, 2).unwrap();
            assert!(result.official_trade_url.starts_with(host));
            assert_eq!(result.listings.len(), 1);
            assert_eq!(result.listings[0].id, expected_id);
            assert!((result.summary.by_currency["chaos"].median - expected_price).abs() < 1e-9);
            let more = client
                .fetch_more_listings_with_grade(
                    game,
                    &result.search_id,
                    &result.remaining_ids,
                    locale,
                    query.viscera_grade,
                )
                .unwrap();
            assert_eq!(more.len(), 1);
            assert_eq!(more[0].id, more_id);
            result.append_listings(more, 3);
            assert_eq!(result.summary.count, 2);
            assert!(
                (result.summary.by_currency["chaos"].median
                    - f64::midpoint(expected_price, more_price))
                .abs()
                    < 1e-9
            );
            assert_eq!(result.remaining_ids, [] as [String; 0]);
            mock.done();
        }
    }
}

#[test]
fn trade_search_fetches_top_ten_and_caches_payload_and_url() {
    let catalog = Arc::new(Catalog::builtin_seed());
    let game = GameVersion::Poe2;
    let mut query = query(game);
    query.base_type = Some("Two-Stone Ring".into());
    let league = "A/B League";
    let url = format!("{EN}/api/trade2/search/poe2/A%2FB%20League");
    let ids: Vec<_> = (0..105).map(|i| format!("r{i}")).collect();
    let search = Expected::post(
        &url,
        query.to_official_payload(&catalog),
        &json!({"id":"test-id", "result":ids, "total":150}),
    );
    let fetch = Expected::get(
        format!(
            "{JA}/api/trade2/fetch/{}?query=test-id&realm=poe2",
            ids[..10].join(",")
        ),
        &json!({"result":[
            {"id":"r1","listing":{"price":{"amount":2,"currency":"exalted"}},"item":{"name":"Unique Fixture"}},
            {"id":"r0","listing":{"price":{"amount":4,"currency":"exalted"},"account":{"name":"FixtureSeller","online":{"status":"AFK"}},"stash":{"name":"~price 4 exalted"},"indexed":"2026-01-01T00:00:00Z"},"item":{"name":"","typeLine":"Two-Stone Ring","ilvl":86}},
            {"id":"r2","listing":{"price":{"amount":1,"currency":"divine"}},"item":{"baseType":"Fallback Base"}},
            {"id":"r3","listing":{"price":null},"item":{}},
            null
        ]}),
    );
    let mut changed = query.clone();
    changed.status = TradeStatus::Online;
    let changed_search = Expected::post(
        url,
        changed.to_official_payload(&catalog),
        &json!({"id":"other-id", "result":[], "total":0}),
    );
    let mock = Mock::new([search, fetch, changed_search]);
    let service = CoreService::with_transport((*catalog).clone(), mock.clone(), None);
    let request = PriceCheckRequest {
        query,
        league: league.to_owned(),
        result_locale: Locale::Ja,
        max_fetch: 100,
        bypass_cache: false,
    };
    let result = service.search_prices(&request).unwrap();
    assert_eq!(result.total, Some(150));
    assert_eq!(result.remaining_ids, ids[10..100]);
    assert_eq!(result.summary.count, 3);
    let group = &result.summary.by_currency["exalted"];
    assert_eq!(group.count, 2);
    close(group.median, 3.0);
    close(group.minimum, 2.0);
    assert_eq!(
        result.listings[0].account_name.as_deref(),
        Some("FixtureSeller")
    );
    assert_eq!(
        result.listings[0].indexed_at.as_deref(),
        Some("2026-01-01T00:00:00Z")
    );
    assert_eq!(result.listings[0].item_name, "Two-Stone Ring");
    assert_eq!(result.listings[0].item_level, Some(86));
    assert_eq!(result.listings[0].seller_status, SellerStatus::Afk);
    assert!(result.listings[0].tab_wide_price);
    assert_eq!(result.listings[1].item_name, "Unique Fixture");
    assert_eq!(result.listings[1].item_level, None);
    let mut old_listing = serde_json::to_value(&result.listings[0]).unwrap();
    assert!(
        old_listing
            .as_object_mut()
            .unwrap()
            .remove("item_level")
            .is_some()
    );
    let old_listing: faustx_core::trade_client::PriceListing =
        serde_json::from_value(old_listing).unwrap();
    assert_eq!(old_listing.item_level, None);
    let mut ja_payload = request.query.to_official_payload(&catalog);
    ja_payload["query"]["type"] = json!("ツーストーンリング");
    assert_eq!(
        result.official_trade_url,
        faustx_core::query::official_trade_query_url(game, Locale::Ja, league, &ja_payload)
    );
    assert_eq!(service.search_prices(&request).unwrap(), result);
    assert_eq!(
        service
            .search_prices(&PriceCheckRequest {
                query: changed,
                ..request
            })
            .unwrap()
            .summary
            .count,
        0
    );
    mock.done();
}

#[test]
fn fetches_two_more_pages_for_the_same_search_and_recalculates_summary() {
    let catalog = Catalog::builtin_seed();
    let game = GameVersion::Poe2;
    let mut query = query(game);
    query.raw_official_payload = Some(json!({"query": {"type": "指輪"}}));
    let ids: Vec<_> = (1..=25).map(|number| format!("r{number}")).collect();
    let search = Expected::post(
        format!("{JA}/api/trade2/search/poe2/{STANDARD}"),
        query.to_official_payload(&catalog),
        &json!({"id": "paged", "result": ids, "total": 25}),
    );
    let fetch = |host: &str, start: usize, end: usize| {
        let listings: Vec<_> = (start..end)
            .rev()
            .map(|index| {
                json!({
                    "id": ids[index],
                    "item": {"name": "Fixture"},
                    "listing": {"price": {"amount": index + 1, "currency": "exalted"}},
                })
            })
            .collect();
        Expected::get(
            format!(
                "{host}/api/trade2/fetch/{}?query=paged&realm=poe2",
                ids[start..end].join(",")
            ),
            &json!({"result": listings}),
        )
    };
    let mock = Mock::new([
        search,
        fetch(JA, 0, 10),
        fetch(EN, 10, 20),
        fetch(JA, 20, 25),
    ]);
    let service = CoreService::with_transport(catalog, mock.clone(), None);
    let mut result = service
        .search_prices(&PriceCheckRequest {
            query,
            league: STANDARD.to_owned(),
            result_locale: Locale::Ja,
            max_fetch: 10,
            bypass_cache: false,
        })
        .unwrap();
    assert_eq!(result.listings.len(), 10);
    assert_eq!(result.remaining_ids, ids[10..]);
    close(result.summary.by_currency["exalted"].median, 5.5);

    for (locale, consumed, count, median) in [(Locale::En, 10, 20, 10.5), (Locale::Ja, 5, 25, 13.0)]
    {
        let mut listings = service
            .fetch_more_prices(game, &result.search_id, &result.remaining_ids, locale)
            .unwrap();
        assert_eq!(listings.len(), consumed);
        assert_eq!(
            service
                .fetch_more_prices(game, &result.search_id, &result.remaining_ids, locale)
                .unwrap(),
            listings
        );
        listings.push(listings[0].clone());
        listings.push(result.listings[0].clone());
        result.append_listings(listings, consumed);
        assert_eq!(result.remaining_ids, ids[count..]);
        assert_eq!(
            result
                .listings
                .iter()
                .map(|listing| &listing.id)
                .collect::<Vec<_>>(),
            ids[..count].iter().collect::<Vec<_>>()
        );
        assert_eq!(result.summary.count, count);
        let summary = &result.summary.by_currency["exalted"];
        assert_eq!(summary.count, count);
        close(summary.minimum, 1.0);
        close(summary.median, median);
    }
    mock.done();
}

#[test]
fn poe1_fetch_caches_each_display_language_separately() {
    let catalog = Arc::new(Catalog::builtin_seed());
    let query = query(GameVersion::Poe1);
    let search = Expected::post(
        format!("{EN}/api/trade/search/{STANDARD}"),
        query.to_official_payload(&catalog),
        &json!({"id":"localized","result":["r1"]}),
    );
    let fetch = |host: &str, name: &str| {
        Expected::get(
            format!("{host}/api/trade/fetch/r1?query=localized"),
            &json!({"result":[{"id":"r1","listing":{"price":{"amount":1,"currency":"chaos"}},"item":{"typeLine":name}}]}),
        )
    };
    let mock = Mock::new([search, fetch(JA, "指輪"), fetch(EN, "Ring")]);
    let client = TradeClient::new(mock.clone(), catalog);
    for (locale, name) in [
        (Locale::Ja, "指輪"),
        (Locale::En, "Ring"),
        (Locale::Ja, "指輪"),
    ] {
        let result = client.search_prices(&query, STANDARD, locale, 1).unwrap();
        assert_eq!(result.listings[0].item_name, name);
    }
    mock.done();
}

#[test]
fn localized_fetch_falls_back_to_search_host_on_bad_request_or_not_found() {
    let catalog = Arc::new(Catalog::builtin_seed());
    let game = GameVersion::Poe2;
    let mut query = query(game);
    query.raw_official_payload = Some(json!({"query": {"type": "指輪"}}));
    let search = Expected::post(
        format!("{JA}/api/trade2/search/poe2/{STANDARD}"),
        query.to_official_payload(&catalog),
        &json!({"id":"fallback","result":["r1","r2"]}),
    );
    let fetch = |host: &str, id: &str, status| {
        let mut step = Expected::get(
            format!("{host}/api/trade2/fetch/{id}?query=fallback&realm=poe2"),
            &json!({"result":[{"id":id,"listing":{"price":{"amount":1,"currency":"exalted"}},"item":{"typeLine":"指輪"}}]}),
        );
        step.response.status = status;
        step
    };
    let mock = Mock::new([
        search,
        fetch(EN, "r1", 404),
        fetch(JA, "r1", 200),
        fetch(EN, "r2", 403),
        fetch(EN, "r2", 400),
        fetch(JA, "r2", 200),
    ]);
    let client = TradeClient::new(mock.clone(), catalog);
    let result = client
        .search_prices(&query, STANDARD, Locale::En, 1)
        .unwrap();
    assert_eq!(result.listings[0].id, "r1");
    assert!(matches!(
        client.fetch_more_listings(game, &result.search_id, &result.remaining_ids, Locale::En),
        Err(TradeClientError::Api { status: 403, .. })
    ));
    let listings = client
        .fetch_more_listings(game, &result.search_id, &result.remaining_ids, Locale::En)
        .unwrap();
    assert_eq!(listings[0].id, "r2");
    mock.done();
}

#[test]
fn price_result_json_without_remaining_ids_is_compatible() {
    let old_json = json!({
        "search_id": "old",
        "total": 0,
        "listings": [],
        "summary": {"count": 0, "by_currency": {}},
        "official_trade_url": "https://www.pathofexile.com/trade/search/Standard/old",
    });
    let result: PriceCheckResult = serde_json::from_value(old_json.clone()).unwrap();
    assert_eq!(result.remaining_ids, [] as [String; 0]);
    assert_eq!(serde_json::to_value(result).unwrap(), old_json);
}

#[test]
fn live_bypass_refreshes_cached_search_and_fetch_responses() {
    let catalog = Catalog::builtin_seed();
    let query = query(GameVersion::Poe1);
    let search = |total| {
        Expected::post(
            format!("{EN}/api/trade/search/Standard"),
            query.to_official_payload(&catalog),
            &json!({"id":"same-search","result":["same-listing"],"total":total}),
        )
    };
    let fetch = |amount| {
        Expected::get(
            format!("{EN}/api/trade/fetch/same-listing?query=same-search"),
            &json!({"result":[{"id":"same-listing","listing":{"price":{"amount":amount,"currency":"chaos"}},"item":{}}]}),
        )
    };
    let mock = Mock::new([search(1), fetch(2), search(2), fetch(4)]);
    let service = CoreService::with_transport(catalog, mock.clone(), None);
    let request: PriceCheckRequest = serde_json::from_value(json!({
        "query":query,"league":STANDARD,"result_locale":"en","max_fetch":1
    }))
    .unwrap();
    assert!(!request.bypass_cache);
    let first = service.search_prices(&request).unwrap();
    assert_eq!(service.search_prices(&request).unwrap(), first);
    let live = service
        .search_prices(&PriceCheckRequest {
            bypass_cache: true,
            ..request.clone()
        })
        .unwrap();
    assert_eq!(live.total, Some(2));
    close(live.listings[0].amount, 4.0);
    assert_eq!(service.search_prices(&request).unwrap(), live);
    mock.done();
}

#[test]
fn trade_429_is_returned_and_does_not_cache_the_error() {
    let catalog = Arc::new(Catalog::builtin_seed());
    let query = query(GameVersion::Poe1);
    let url = format!("{EN}/api/trade/search/Standard");
    let payload = query.to_official_payload(&catalog);
    let mut limited = Expected::post(&url, payload.clone(), &json!({"error":{"code":3}}));
    limited.response.status = 429;
    limited
        .response
        .headers
        .insert("retry-after".to_owned(), "0".to_owned());
    let search = Expected::post(url, payload, &json!({"id":"retried","result":["r1"]}));
    let fetch = Expected::get(
        format!("{EN}/api/trade/fetch/r1?query=retried"),
        &json!({"result":[]}),
    );
    let mock = Mock::new([limited, search, fetch]);
    let client = TradeClient::new(mock.clone(), catalog);
    assert!(
        matches!(client.search_prices(&query, STANDARD, Locale::En, 1),
        Err(TradeClientError::RateLimited { retry_after }) if retry_after.is_zero())
    );
    assert_eq!(
        client
            .search_prices(&query, STANDARD, Locale::En, 1)
            .unwrap()
            .search_id,
        "retried"
    );
    mock.done();
}

#[test]
fn malformed_imported_query_is_rejected_when_saving_and_before_sending() {
    let game = GameVersion::Poe1;
    let mut query = query(game);
    query.raw_official_payload = Some(json!({
        "query":{"type":"Example Base","stats":[{"type":"and","filters":[{"id":42}]}]},
        "sort":{"price":"asc"}
    }));
    let mut store = SavedTradeStore::default();
    let bookmark = SavedTradeBookmark {
        id: "legacy".into(),
        title: "Fixture".into(),
        game,
        league: STANDARD.into(),
        query: query.clone(),
        appraisal: None,
        tags: vec![],
        note: String::new(),
        target_price_note: String::new(),
        follow_active_league: false,
        target_price: None,
        alert_only_under_target: false,
    };
    assert!(
        store
            .add_to_folder(None, "Fixture", bookmark.clone())
            .is_err()
    );
    assert_eq!(store.folders, []);
    store.folders.push(SavedTradeFolder {
        id: "legacy-folder".into(),
        title: "Legacy".into(),
        bookmarks: vec![bookmark],
    });
    let legacy = serde_json::to_string(&store).unwrap();
    assert!(SavedTradeStore::import_json(&legacy).is_ok());

    let mock = Mock::new([]);
    let client = TradeClient::new(mock.clone(), Arc::new(Catalog::builtin_seed()));
    assert!(matches!(
        client.search_prices(&query, STANDARD, Locale::En, 10),
        Err(TradeClientError::InvalidQuery)
    ));
    mock.done();
}

#[test]
fn trade_clients_share_retry_after_by_host_across_endpoints() {
    let mut limited = Expected::get(format!("{EN}/api/trade/data/leagues"), &json!({}));
    limited.response.status = 429;
    limited
        .response
        .headers
        .insert("retry-after".into(), "90".into());
    let japanese = Expected::get(
        format!("{JA}/api/trade/fetch/listing?query=search"),
        &json!({"result":[]}),
    );
    let mock = Mock::new([limited, japanese]);
    let limits = GggRateLimits::default();
    let catalog = Arc::new(Catalog::builtin_seed());
    let discovery =
        TradeClient::new(mock.clone(), catalog.clone()).with_rate_limits(limits.clone());
    let appraisal = TradeClient::new(mock.clone(), catalog).with_rate_limits(limits);
    let game = GameVersion::Poe1;
    assert!(matches!(
        discovery.fetch_leagues(game),
        Err(TradeClientError::RateLimited { retry_after }) if retry_after == Duration::from_secs(90)
    ));
    assert!(matches!(
        appraisal.search_prices(&query(game), STANDARD, Locale::En, 10),
        Err(TradeClientError::RateLimited { retry_after }) if retry_after > Duration::from_secs(80)
    ));
    assert!(
        appraisal
            .fetch_more_listings(game, "search", &["listing".into()], Locale::Ja)
            .is_ok()
    );
    mock.done();
}

#[test]
fn dynamic_policy_rules_prevent_another_clients_request_before_429() {
    let game = GameVersion::Poe1;
    let catalog = Arc::new(Catalog::builtin_seed());
    let query = query(game);
    let mut leagues = Expected::get(
        format!("{EN}/api/trade/data/leagues"),
        &json!({"result":[{"id":"Standard"}]}),
    );
    let mut search = Expected::post(
        format!("{EN}/api/trade/search/Standard"),
        query.to_official_payload(&catalog),
        &json!({"id":"search","result":[]}),
    );
    for (step, state) in [(&mut leagues, "1:30:0"), (&mut search, "2:30:0")] {
        for (key, value) in [
            ("x-rate-limit-policy", "shared"),
            ("x-rate-limit-rules", "proxy"),
            ("x-rate-limit-proxy", "2:30:60"),
            ("x-rate-limit-proxy-state", state),
        ] {
            step.response.headers.insert(key.into(), value.into());
        }
    }
    let mock = Mock::new([leagues, search]);
    let limits = GggRateLimits::default();
    let discovery =
        TradeClient::new(mock.clone(), catalog.clone()).with_rate_limits(limits.clone());
    let appraisal = TradeClient::new(mock.clone(), catalog).with_rate_limits(limits);
    assert!(discovery.fetch_leagues(game).is_ok());
    assert!(
        appraisal
            .search_prices(&query, STANDARD, Locale::En, 10)
            .is_ok()
    );
    assert!(matches!(
        appraisal.fetch_leagues(game),
        Err(TradeClientError::RateLimited { retry_after }) if retry_after > Duration::from_secs(20)
    ));
    mock.done();
}

#[test]
fn trade_loads_league_shapes_and_uses_fallbacks() -> Result<(), TradeClientError> {
    let mut poe1_unavailable = Expected::get(format!("{EN}/api/trade/data/leagues"), &json!({}));
    poe1_unavailable.response.status = 404;
    let poe1 = Expected::get(
        format!("{EN}/api/leagues?type=main&realm=pc"),
        &json!([
            {"id":"Standard","name":"Standard","realm":"pc"},
            {"id":"Event","rules":[{"id":"NoParties"}]}
        ]),
    );
    let url = format!("{EN}/api/trade2/data/leagues");
    let mut unavailable = Expected::get(format!("{url}?realm=poe2"), &json!({}));
    unavailable.response.status = 404;
    let fallback = Expected::get(
        url,
        &json!({"result":[
            {"id":"Standard","text":"Standard","realm":"poe2"},
            {"id":"Hardcore SSF"}
        ]}),
    );
    let mock = Mock::new([poe1_unavailable, poe1, unavailable, fallback]);
    let client = TradeClient::new(mock.clone(), Arc::new(Catalog::builtin_seed()));
    let leagues = client.fetch_leagues(GameVersion::Poe1)?;
    assert_eq!(leagues.len(), 1);
    assert_eq!(leagues[0].realm.as_deref(), Some("pc"));
    let leagues = client.fetch_leagues(GameVersion::Poe2)?;
    assert_eq!(leagues.len(), 1);
    assert_eq!(leagues[0].name.as_deref(), Some("Standard"));
    assert_eq!(leagues[0].realm.as_deref(), Some("poe2"));
    mock.done();
    Ok(())
}

#[test]
fn trade_filters_leagues_for_both_games() -> Result<(), TradeClientError> {
    for (game, realm, path) in [
        (GameVersion::Poe1, "pc", "/api/trade/data/leagues"),
        (
            GameVersion::Poe2,
            "poe2",
            "/api/trade2/data/leagues?realm=poe2",
        ),
    ] {
        let body = json!({"result": [
            {"id":"Standard","realm":realm},
            {"id":"Hardcore","realm":realm},
            {"id":"Current","realm":realm},
            {"id":"Hardcore Current","realm":realm},
            {"id":"Ruthless","rules":[{"id":"Ruthless"}]},
            {"id":"SSF Standard","realm":realm},
            {"id":"HC sSf Current","realm":realm},
            {"id":"SSF Ruthless","realm":realm},
            {"id":"Event 1","text":"Hardcore Solo Self-Found","realm":realm},
            {"id":"Event 2","rules":[{"id":"NoParties"}],"realm":realm},
            {"id":"Event 3","rules":[{"id":"Solo"}],"realm":realm},
            {"id":"PlayStation","realm":"sony"},
            {"id":"Xbox","realm":"xbox"},
            {"id":"Other Game","realm":if game == GameVersion::Poe1 {"poe2"} else {"pc"}}
        ]});
        let mock = Mock::new([Expected::get(format!("{EN}{path}"), &body)]);
        let client = TradeClient::new(mock.clone(), Arc::new(Catalog::builtin_seed()));
        let ids: Vec<_> = client
            .fetch_leagues(game)?
            .into_iter()
            .map(|league| league.id)
            .collect();
        assert_eq!(
            ids,
            [
                "Standard",
                "Hardcore",
                "Current",
                "Hardcore Current",
                "Ruthless"
            ]
        );
        mock.done();
    }
    Ok(())
}

#[test]
fn service_merges_bilingual_catalog_and_uses_observed_exchange_metadata() {
    let game = GameVersion::Poe1;
    let mut steps = Vec::new();
    for (host, name) in [(EN, "Example Essence"), (JA, "例のエッセンス")] {
        for endpoint in ["items", "stats", "static"] {
            let body = match endpoint {
                "static" => json!({"result":[{"id":"Currency","entries":[
                    {"id":"example","text":name,"image":"/gen/image/Example/EssenceExample.png"}
                ]}]}),
                _ => json!({"result":[]}),
            };
            steps.push(Expected::get(
                format!("{host}/api/trade/data/{endpoint}"),
                &body,
            ));
        }
    }
    steps.push(digest(
        game,
        3600,
        vec![market(ESSENCE, base_metadata(game), 30, 30, 30)],
    ));
    let mock = Mock::new(steps);
    let mut service = CoreService::with_transport(Catalog::builtin_seed(), mock.clone(), None);
    let scope = MarketScope {
        game,
        league: STANDARD.to_owned(),
    };
    let convert = ConvertCurrencyRequest {
        market: scope.clone(),
        from: "例のエッセンス".to_owned(),
        to: "chaos".to_owned(),
        amount: 2.0,
    };
    assert!(matches!(
        service.convert_currency(&convert),
        Err(ExchangeError::NotSynchronized)
    ));
    assert_eq!(service.sync_official_catalog(game).unwrap().currencies, 1);
    service
        .sync_exchange(&SyncExchangeRequest {
            market: scope,
            now_unix_secs: 7200,
            hours: 1,
        })
        .unwrap();
    let result = service.convert_currency(&convert).unwrap();
    assert_eq!(result.from_metadata_id, ESSENCE);
    close(result.amount, 60.0);
    mock.done();
}

#[test]
fn saved_trade_replaces_existing_file_and_rejects_invalid_data_before_writing() {
    let directory = TempDir::new("saved").unwrap();
    let path = directory.0.join("bookmarks.json");
    let empty = SavedTradeStore::default();
    empty.save_to_path(&path).unwrap();
    let store = SavedTradeStore {
        folders: vec![SavedTradeFolder {
            id: "test".to_owned(),
            title: "保存".to_owned(),
            bookmarks: vec![SavedTradeBookmark {
                id: "bookmark".to_owned(),
                title: "価格確認".to_owned(),
                game: GameVersion::Poe1,
                league: STANDARD.to_owned(),
                query: query(GameVersion::Poe1),
                appraisal: None,
                tags: vec!["テスト".to_owned()],
                note: String::new(),
                target_price_note: String::new(),
                follow_active_league: false,
                target_price: None,
                alert_only_under_target: false,
            }],
        }],
        ..empty
    };
    let mut service = CoreService::default();
    service.save_saved_trades(&path, store.clone()).unwrap();
    assert_eq!(service.saved_trades(), &store);
    let invalid = SavedTradeStore {
        schema_version: 99,
        ..store.clone()
    };
    assert!(service.save_saved_trades(&path, invalid).is_err());
    assert_eq!(SavedTradeStore::load_from_path(&path).unwrap(), store);
    assert_eq!(service.load_saved_trades(&path).unwrap(), &store);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[test]
fn ureq_returns_error_status_headers_and_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        assert!(String::from_utf8(request).unwrap().lines().any(|line| {
            line.eq_ignore_ascii_case(concat!("user-agent: Faustx/", env!("CARGO_PKG_VERSION")))
        }));
        socket.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 42\r\nContent-Length: 6\r\nConnection: close\r\n\r\n\xE5\xBE\x85\xE6\xA9\x9F").unwrap();
    });
    let response = UreqTransport::default().get(&url).unwrap();
    assert_eq!(response.status, 429);
    assert_eq!(response.headers["retry-after"], "42");
    assert_eq!(response.body, "待機");
    server.join().unwrap();
}
