use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport};
use faustx_core::{
    CoreService, CustomRateEntry, GameVersion, ItemComparison, MarketScope, ParseItemRequest,
    ParsedItem, ReferenceError, ReferenceSource, ReferenceTarget, SyncExchangeRequest,
};
use faustx_data::Catalog;
use serde_json::{Value, json};

#[derive(Default)]
struct MarketTransport {
    requests: Mutex<Vec<String>>,
}

impl HttpTransport for MarketTransport {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.requests
            .lock()
            .map_err(|error| HttpError::Transport(error.to_string()))?
            .push(url.into());
        let body = if url == "https://web.poecdn.com/api/currency-exchange/3600" {
            let divine = DIVINE_METADATA;
            let base = base_metadata(GameVersion::Poe1);
            json!({"markets": [{
                "league":"Hardcore Standard", "market_pair":[divine, base],
                "volume_traded":{(divine):4,(base):800},
                "lowest_ratio":{(divine):1,(base):200},
                "highest_ratio":{(divine):1,(base):200},
                "lowest_stock":{(divine):5,(base):5},
                "highest_stock":{(divine):5,(base):5}
            }]})
        } else if url.ends_with("&type=Currency") {
            json!({"lines":[{"currencyTypeName":"Divine Orb","chaosEquivalent":150.0,
                "receive":{"listing_count":50},"receiveSparkLine":{"data":[0.0,4.2],"totalChange":4.2}}]})
        } else if url.ends_with("&type=Fragment") {
            json!({"lines":[{"currencyTypeName":"Sacrifice at Midnight","chaosEquivalent":3.0}]})
        } else if url.ends_with("&type=UniqueAccessory") {
            json!({"lines":[{"name":"Mageblood","baseType":"Heavy Belt","chaosValue":120.0,
                "divineValue":0.8,"listingCount":55,"sparkLine":{"data":[0.0,-4.2],"totalChange":-4.2}}]})
        } else if url.ends_with("&type=SkillGem") {
            json!({"lines":[
                {"name":"Fireball","gemLevel":20,"gemQuality":20,"corrupted":true,"chaosValue":99.0,"listingCount":200},
                {"name":"Fireball","gemLevel":20,"gemQuality":19,"corrupted":true,"chaosValue":3.0,"listingCount":10}
            ]})
        } else if url.contains("/exchange/current/overview?")
            && url.ends_with("&type=DivinationCard")
        {
            json!({
                "core":{"primary":"chaos","rates":{"divine":0.01}},
                "items":[{"id":"the-doctor","name":"The Doctor"}],
                "lines":[{"id":"the-doctor","primaryValue":1200.0,"maxVolumeCurrency":"divine",
                    "sparkline":{"data":[0.0,4.2],"totalChange":4.2}}]
            })
        } else {
            return Err(HttpError::Transport(format!("unexpected URL {url}")));
        };
        Ok(HttpResponse {
            status: 200,
            body: body.to_string(),
            headers: BTreeMap::new(),
        })
    }

    fn post_json(&self, _url: &str, _body: &Value) -> Result<HttpResponse, HttpError> {
        Err(HttpError::Transport("unexpected POST".into()))
    }
}

fn market() -> MarketScope {
    MarketScope {
        game: GameVersion::Poe1,
        league: "Hardcore Standard".into(),
    }
}

fn near(actual: Option<f64>, expected: f64) {
    assert!(
        actual.is_some_and(|value| (value - expected).abs() < 1e-9),
        "{actual:?} != {expected}"
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "Assertion helper requires valid item fixtures."
)]
fn parse(core: &CoreService, text: &str) -> ParsedItem {
    core.parse_clipboard_item(&ParseItemRequest {
        text: text.into(),
        game_hint: Some(GameVersion::Poe1),
    })
    .unwrap()
}

#[test]
fn prioritizes_custom_and_synchronized_exchange_over_poe_ninja() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport.clone(), None);
    let market = market();
    let target = ReferenceTarget::Name("神のオーブ");
    assert_eq!(
        core.resolve_reference_price(&market, target, true),
        Err(ReferenceError::Unavailable)
    );
    assert!(transport.requests.lock().unwrap().is_empty());
    assert!(
        core.convert_live_price(&market, 1.0, "divine", "chaos")
            .is_none()
    );
    let price = core
        .resolve_reference_price(&market, target, false)
        .unwrap();
    assert_eq!(price.source, ReferenceSource::PoeNinja);
    near(Some(price.base_amount), 150.0);
    near(
        core.convert_live_price(&market, 1.0, "divine", "chaos"),
        150.0,
    );
    near(price.divine_amount, 1.0);
    near(price.change_7d_percent, 4.2);
    assert_eq!(price.listing_count, Some(50));
    assert_eq!(
        core.resolve_reference_price(&market, target, true).unwrap(),
        price
    );
    assert!(transport.requests.lock().unwrap()[0].contains("league=Hardcore%20Standard"));

    core.sync_exchange(&SyncExchangeRequest {
        market: market.clone(),
        hours: 1,
        now_unix_secs: 7_200,
    })
    .unwrap();
    let price = core
        .resolve_reference_price(&market, target, false)
        .unwrap();
    assert_eq!(price.source, ReferenceSource::OfficialExchange);
    near(Some(price.base_amount), 200.0);
    near(
        core.convert_live_price(&market, 1.0, "divine", "chaos"),
        200.0,
    );
    core.set_custom_rate(CustomRateEntry {
        game: market.game,
        league: market.league.clone(),
        currency_id: "divine".into(),
        base_amount: 125.0,
        note: "manual".into(),
    })
    .unwrap();
    let price = core
        .resolve_reference_price(&market, target, false)
        .unwrap();
    assert_eq!(price.source, ReferenceSource::CustomRate);
    assert_eq!(price.note.as_deref(), Some("manual"));
    near(Some(price.base_amount), 125.0);
    near(
        core.convert_live_price(&market, 1.0, "divine", "chaos"),
        125.0,
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn finds_japanese_unique_and_exact_gem_variant_and_reuses_currency_overview() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport.clone(), None);
    let market = market();
    let item = parse(
        &core,
        "アイテムクラス: ベルト\nレアリティ: ユニーク\nメイジブラッド\nヘビーベルト",
    );
    let target = ReferenceTarget::Item(&item);
    let price = core
        .resolve_reference_price(&market, target, false)
        .unwrap();
    assert_eq!(price.name, "Mageblood");
    near(price.divine_amount, 0.8);
    near(price.change_7d_percent, -4.2);
    assert_eq!(
        core.resolve_reference_price(&market, target, false)
            .unwrap(),
        price
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 1);

    let gem = parse(
        &core,
        "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20 (Max)\nQuality: +19%\n--------\nCorrupted",
    );
    let price = core
        .resolve_reference_price(&market, ReferenceTarget::Item(&gem), false)
        .unwrap();
    near(Some(price.base_amount), 3.0);
    let fragment = parse(&core, "Rarity: Currency\nSacrifice at Midnight");
    let price = core
        .resolve_reference_price(&market, ReferenceTarget::Item(&fragment), false)
        .unwrap();
    near(price.divine_amount, 0.02);
    assert_eq!(transport.requests.lock().unwrap().len(), 4);

    let poe2 = MarketScope {
        game: GameVersion::Poe2,
        ..market
    };
    assert_eq!(
        core.resolve_reference_price(&poe2, ReferenceTarget::Name("Mageblood"), false),
        Err(ReferenceError::Unavailable)
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 4);
}

#[test]
fn compares_weapon_dps_and_sums_resolved_mods_and_pseudos() {
    let core = CoreService::default();
    let baseline = parse(
        &core,
        "Item Class: Bows\nRarity: Rare\nBaseline\nSpine Bow\n--------\nPhysical Damage: 10-20\nAttacks per Second: 2\n--------\n+40 to maximum Life\n+10 to maximum Life\n+20% to Fire Resistance",
    );
    let candidate = parse(
        &core,
        "Item Class: Bows\nRarity: Rare\nCandidate\nSpine Bow\n--------\nQuality: +20%\nPhysical Damage: 20-30\nElemental Damage: 10-20\nAttacks per Second: 2\n--------\n+55 to maximum Life\n+12% to Cold Resistance",
    );
    let comparison = core.compare_items(&baseline, &candidate);
    for (metric, from, to) in [
        ("physical_dps", 30.0, 50.0),
        ("total_dps", 30.0, 80.0),
        ("physical_dps_at_q20", 36.0, 50.0),
        ("total_dps_at_q20", 36.0, 80.0),
    ] {
        let row = comparison
            .metrics
            .iter()
            .find(|row| row.metric == metric)
            .unwrap();
        near(row.baseline, from);
        near(row.candidate, to);
        near(row.delta, to - from);
    }
    for (label, from, to, delta) in [
        ("+# to maximum Life", Some(50.0), Some(55.0), 5.0),
        ("+# total maximum Life", Some(50.0), Some(55.0), 5.0),
        ("+#% to Fire Resistance", Some(20.0), None, -20.0),
        ("+#% to Cold Resistance", None, Some(12.0), 12.0),
    ] {
        let row = comparison
            .stats
            .iter()
            .find(|row| row.label.en == label)
            .unwrap();
        from.map_or_else(
            || assert!(row.baseline_value.is_none()),
            |value| near(row.baseline_value, value),
        );
        to.map_or_else(
            || assert!(row.candidate_value.is_none()),
            |value| near(row.candidate_value, value),
        );
        near(Some(row.delta), delta);
    }
    let json = serde_json::to_string(&comparison).unwrap();
    assert_eq!(
        serde_json::from_str::<ItemComparison>(&json).unwrap(),
        comparison
    );
}

#[test]
fn resolves_card_from_exchange_overview_in_chaos_and_divines() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport, None);
    let item = parse(
        &core,
        "Item Class: Divination Cards\nRarity: Divination Card\nThe Doctor",
    );
    let price = core
        .resolve_reference_price(&market(), ReferenceTarget::Item(&item), false)
        .unwrap();
    assert_eq!(price.name, "The Doctor");
    near(Some(price.base_amount), 1200.0);
    near(price.divine_amount, 12.0);
    assert!(price.listing_count.is_none());
    assert!(price.change_7d_percent.is_none());
}

#[test]
fn compares_all_defences_with_q20() {
    let core = CoreService::default();
    let baseline = parse(
        &core,
        "Item Class: Helmets\nRarity: Normal\nHelmet\n--------\nArmour: 100\nEvasion Rating: 100\nEnergy Shield: 100\nWard: 100",
    );
    let candidate = parse(
        &core,
        "Item Class: Helmets\nRarity: Normal\nHelmet\n--------\nQuality: +20%\nArmour: 130\nEvasion Rating: 120\nEnergy Shield: 110\nWard: 100",
    );
    let comparison = core.compare_items(&baseline, &candidate);
    assert_eq!(comparison.metrics.len(), 8);
    for (metric, expected) in [
        ("armour", 10.0),
        ("evasion", 0.0),
        ("energy_shield", -10.0),
        ("ward", -20.0),
    ] {
        let key = format!("{metric}_at_q20");
        let row = comparison
            .metrics
            .iter()
            .find(|row| row.metric == key)
            .unwrap();
        near(row.baseline, 120.0);
        near(row.delta, expected);
    }
}
