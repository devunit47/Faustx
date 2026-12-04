use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata};
use faustx_core::http::{HttpError, HttpResponse, HttpTransport};
use faustx_core::{
    CoreService, GameVersion, MarketScope, ParseItemRequest, ParsedItem, ReferenceError,
    ReferencePrice, ReferencePriceResult, ReferenceSource, ReferenceTarget, SyncExchangeRequest,
    unidentified_unique_candidates,
};
use faustx_data::{Catalog, CurrencyEntry, ItemEntry, ItemKind, LocalizedText};
use serde_json::{Value, json};

fn quote(result: ReferencePriceResult) -> ReferencePrice {
    match result {
        ReferencePriceResult::Quote(quote) => *quote,
        ReferencePriceResult::Unidentified { .. } => unreachable!("expected a one-unit quote"),
    }
}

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
        } else if url.contains("/poe2/api/economy/exchange/current/overview?") {
            let rows: &[(&str, &str, f64)] = if url.ends_with("&type=Currency") {
                &[
                    ("divine", "Divine Orb", 1.0),
                    ("exalted", "Exalted Orb", 0.005),
                ]
            } else if url.ends_with("&type=Fragments") {
                &[
                    ("ancient", "Ancient Crisis Fragment", 0.5),
                    ("faded", "Faded Crisis Fragment", 0.1),
                    ("weathered", "Weathered Crisis Fragment", 0.25),
                ]
            } else if url.ends_with("&type=Runes") {
                &[("greater-desert-rune", "Greater Desert Rune", 0.025)]
            } else if url.ends_with("&type=UncutGems") {
                &[("uncut-skill-gem-20", "Uncut Skill Gem (Level 20)", 0.2)]
            } else if url.ends_with("&type=LineageSupportGems") {
                &[("lineage", "Lineage Support", 0.1)]
            } else {
                &[]
            };
            exchange_overview("divine", &json!({"exalted":200.0}), rows)
        } else if url.contains("/poe2/api/economy/stash/current/item/overview?")
            && url.ends_with("&type=UniqueAccessories")
        {
            json!({"lines":[{"name":"Belt A","baseType":"Heavy Belt","primaryValue":0.75,"listingCount":55}]})
        } else if url.ends_with("&type=Currency") {
            json!({
                "lines":[{"currencyTypeName":"Divine Orb","chaosEquivalent":150.0,
                    "receive":{"listing_count":50},"receiveSparkLine":{"data":[0.0,4.2],"totalChange":4.2}},
                    {"currencyTypeName":"Vaal Orb","chaosEquivalent":2.0}],
                "currencyDetails":[{"id":1,"name":"Chaos Orb","icon":"https://web.poecdn.com/image/Chaos.png"}]
            })
        } else if url.contains("/stash/current/currency/") && url.ends_with("&type=Fragment") {
            json!({"lines":[{"currencyTypeName":"Sacrifice at Midnight","chaosEquivalent":3.0}]})
        } else if url.contains("/exchange/current/") && url.ends_with("&type=Fragment") {
            exchange_overview(
                "chaos",
                &json!({"divine":0.005}),
                &[("reliquary", "Shiny Reliquary Key", 10.0)],
            )
        } else if url.ends_with("&type=UniqueAccessory") {
            json!({"lines":[{"name":"Mageblood","baseType":"Heavy Belt","chaosValue":120.0,
                "divineValue":0.8,"listingCount":55,"sparkLine":{"data":[0.0,-4.2],"totalChange":-4.2}},
                {"name":"Belt A","baseType":"Heavy Belt","chaosValue":75.0},
                {"name":"Belt B","baseType":"Different Base","chaosValue":100.0}]})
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
        } else if url.contains("/poe1/api/economy/exchange/current/overview?")
            && let Some((category, name)) = EXTRA_CATEGORIES
                .iter()
                .find(|(category, _)| url.ends_with(&format!("&type={category}")))
        {
            exchange_overview("chaos", &json!({"divine":0.005}), &[(category, name, 10.0)])
        } else if url.contains("/poe1/api/economy/stash/current/item/overview?")
            && url.ends_with("&type=Invitation")
        {
            json!({"lines":[
                {"name":"Screaming Invitation","chaosValue":340.0,"divineValue":0.4},
                {"name":"Incandescent Invitation","chaosValue":279.0,"divineValue":0.3},
                {"name":"Writhing Invitation","chaosValue":4.0,"divineValue":0.005},
                {"name":"Polaric Invitation","chaosValue":4.0,"divineValue":0.005}
            ]})
        } else if url.contains("/poe1/api/economy/stash/current/item/overview?") {
            json!({"lines":[]})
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

const EXTRA_CATEGORIES: &[(&str, &str)] = &[
    ("Essence", "Deafening Essence of Fear"),
    ("Oil", "Amber Oil"),
    ("Fossil", "Bound Fossil"),
    ("Resonator", "Potent Chaotic Resonator"),
    ("DeliriumOrb", "Cartographer's Delirium Orb"),
    ("Omen", "Omen of Amelioration"),
    ("Tattoo", "Tattoo of the Arohongui Warmonger"),
    ("Thread", "Crimson Thread"),
    ("Astrolabe", "Cosmic Astrolabe"),
    ("AllflameEmber", "Allflame Ember of the Wildwood"),
    ("Runegraft", "Runegraft of the Warp"),
    ("EnshroudingCrystal", "Flawless Enshrouding Crystal"),
    ("Artifact", "Exotic Coinage"),
];

fn exchange_overview(primary: &str, rates: &Value, rows: &[(&str, &str, f64)]) -> Value {
    json!({
        "core":{"primary":primary,"rates":rates},
        "items":rows.iter().map(|(id,name,_)| json!({"id":id,"name":name})).collect::<Vec<_>>(),
        "lines":rows.iter().map(|(id,_,value)| json!({
            "id":id,"primaryValue":value,"maxVolumeCurrency":primary,
            "sparkline":{"data":[0.0,null,4.0],"totalChange":4.0}
        })).collect::<Vec<_>>()
    })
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

fn unidentified_catalog(game: GameVersion) -> Catalog {
    let mut catalog = Catalog::default();
    for name in ["Belt E", "Belt B", "Belt A", "Belt D", "Belt C", "Belt A"] {
        catalog.items.push(ItemEntry {
            game,
            id: name.into(),
            kind: ItemKind::Unique,
            category: "accessory.belt".into(),
            name: LocalizedText::new(format!("候補 {name}"), name),
            base_type: Some(LocalizedText::new(
                if matches!(name, "Belt A" | "Belt B") {
                    "ヘビーベルト"
                } else {
                    ""
                },
                "Heavy Belt",
            )),
            aliases: Vec::new(),
            discriminator: None,
            trade_type: None,
        });
    }
    let mut excluded = catalog.items[0].clone();
    excluded.name.en = "Another game".into();
    excluded.game = if game == GameVersion::Poe1 {
        GameVersion::Poe2
    } else {
        GameVersion::Poe1
    };
    catalog.items.push(excluded);
    let mut excluded = catalog.items[0].clone();
    excluded.name.en = "Another base".into();
    excluded.base_type = Some(LocalizedText::new("革のベルト", "Leather Belt"));
    catalog.items.push(excluded);
    catalog
}

#[test]
fn unidentified_candidates_are_scoped_capped_and_use_cached_quotes() {
    for (game, base_amount, base_currency) in [
        (GameVersion::Poe1, 75.0, "Chaos Orb"),
        (GameVersion::Poe2, 150.0, "Exalted Orb"),
    ] {
        let catalog = unidentified_catalog(game);
        let transport = Arc::new(MarketTransport::default());
        let mut core = CoreService::with_transport(catalog, transport.clone(), None);
        let market = MarketScope {
            game,
            league: "Standard".into(),
        };
        let item = core
            .parse_clipboard_item(&ParseItemRequest {
                text:
                    "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘビーベルト\n--------\n未鑑定"
                        .into(),
                game_hint: Some(game),
            })
            .unwrap();
        assert_eq!(
            unidentified_unique_candidates(core.catalog(), &item).len(),
            5
        );
        let target = ReferenceTarget::Item(&item);
        let cold = core.resolve_reference_price(&market, target, true).unwrap();
        let ReferencePriceResult::Unidentified {
            unidentified_candidates,
        } = cold
        else {
            unreachable!("expected candidates");
        };
        assert_eq!(unidentified_candidates.len(), 4);
        assert!(
            unidentified_candidates
                .iter()
                .all(|candidate| candidate.price.is_none())
        );
        assert!(transport.requests.lock().unwrap().is_empty());
        let live = core
            .resolve_reference_price(&market, target, false)
            .unwrap();
        let ReferencePriceResult::Unidentified {
            unidentified_candidates,
        } = &live
        else {
            unreachable!("expected priced candidates");
        };
        assert_eq!(
            unidentified_candidates
                .iter()
                .map(|candidate| candidate.name.en.as_str())
                .collect::<Vec<_>>(),
            ["Belt A", "Belt B", "Belt C", "Belt D"]
        );
        assert_eq!(unidentified_candidates[0].name.ja, "候補 Belt A");
        let price = unidentified_candidates[0].price.as_ref().unwrap();
        assert_eq!(price.base_currency, base_currency);
        near(Some(price.base_amount), base_amount);
        assert!(
            unidentified_candidates[1..]
                .iter()
                .all(|candidate| candidate.price.is_none())
        );
        assert_eq!(
            core.resolve_reference_price(&market, target, true).unwrap(),
            live
        );
        let requests = transport.requests.lock().unwrap();
        assert_eq!(
            requests.len(),
            if game == GameVersion::Poe1 { 1 } else { 2 }
        );
    }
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
fn prioritizes_synchronized_exchange_over_poe_ninja() {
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
        .map(quote)
        .unwrap();
    assert_eq!(price.source, ReferenceSource::PoeNinja);
    near(Some(price.base_amount), 150.0);
    near(
        core.convert_live_price(&market, 1.0, "divine", "chaos"),
        150.0,
    );
    near(price.divine_amount, 1.0);
    near(price.change_7d_percent, 4.2);
    assert_eq!(price.trend_currency.as_deref(), Some("Chaos Orb"));
    assert_eq!(price.sparkline_7d, [Some(0.0), Some(4.2)]);
    assert_eq!(price.listing_count, Some(50));
    assert_eq!(
        core.resolve_reference_price(&market, target, true)
            .map(quote)
            .unwrap(),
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
        .map(quote)
        .unwrap();
    assert_eq!(price.source, ReferenceSource::OfficialExchange);
    assert_eq!(price.fetched_at_unix_secs, Some(3_600));
    near(Some(price.base_amount), 200.0);
    near(
        core.convert_live_price_at(&market, 1.0, "divine", "chaos", 7_200),
        200.0,
    );
    near(
        core.convert_live_price_at(&market, 1.0, "divine", "chaos", 7_200 + 86_400),
        150.0,
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
}

#[test]
fn listing_rates_resolve_local_quotes_by_game_league_and_trade_id() {
    let transport = Arc::new(MarketTransport::default());
    let mut catalog = Catalog::builtin_seed();
    catalog.currencies.push(CurrencyEntry {
        game: GameVersion::Poe1,
        id: "vaal".into(),
        category: None,
        metadata_id: "Metadata/Items/Currency/CurrencyCorrupt".into(),
        exchange_icon_stem: None,
        icon_path: None,
        name: LocalizedText::new("ヴァールオーブ", "Vaal Orb"),
        aliases: Vec::new(),
    });
    let mut core = CoreService::with_transport(catalog, transport.clone(), None);
    let poe1 = market();
    let poe2 = MarketScope {
        game: GameVersion::Poe2,
        ..market()
    };
    for (market, base) in [(&poe1, "chaos"), (&poe2, "exalted")] {
        let cold = core.listing_price_rates_at(market, 7_200);
        near(cold.get(base).copied(), 1.0);
        assert_eq!(cold.len(), 1);
    }
    assert!(transport.requests.lock().unwrap().is_empty());
    for (market, expected) in [(&poe1, 150.0), (&poe2, 200.0)] {
        assert!(
            core.resolve_reference_price(market, ReferenceTarget::Name("Divine Orb"), false)
                .is_ok()
        );
        let local = core.listing_price_rates_at(market, 7_200);
        near(local.get("divine").copied(), expected);
        if market.game == GameVersion::Poe1 {
            near(local.get("vaal").copied(), 2.0);
        } else {
            assert!(!local.contains_key("vaal"));
        }
    }
    core.sync_exchange(&SyncExchangeRequest {
        market: poe1.clone(),
        hours: 1,
        now_unix_secs: 7_200,
    })
    .unwrap();
    let requests = transport.requests.lock().unwrap().len();
    let official = core.listing_price_rates_at(&poe1, 7_200);
    near(official.get("divine").copied(), 200.0);
    near(official.get("vaal").copied(), 2.0);
    let stale = core.listing_price_rates_at(&poe1, 10_800);
    near(stale.get("divine").copied(), 150.0);
    let other = MarketScope {
        league: "Other League".into(),
        ..poe1
    };
    assert_eq!(core.listing_price_rates_at(&other, 7_200).len(), 1);
    assert_eq!(transport.requests.lock().unwrap().len(), requests);
}

#[test]
fn primary_currencies_resolve_both_sides_from_one_overview_per_game() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport.clone(), None);
    for (game, name, divisor) in [
        (GameVersion::Poe1, "Chaos Orb", 150.0_f64),
        (GameVersion::Poe2, "Exalted Orb", 200.0),
    ] {
        let market = MarketScope { game, ..market() };
        let item = core
            .parse_clipboard_item(&ParseItemRequest {
                text: format!("Rarity: Currency\n{name}"),
                game_hint: Some(game),
            })
            .unwrap();
        let base = core
            .resolve_currency_appraisal(&market, &item)
            .map(quote)
            .unwrap();
        near(Some(base.base_amount), 1.0);
        near(base.divine_amount, divisor.recip());
        if game == GameVersion::Poe1 {
            assert_eq!(
                base.icon_url.as_deref(),
                Some("https://web.poecdn.com/image/Chaos.png")
            );
        }
        let divine = core
            .resolve_reference_price(&market, ReferenceTarget::Name("Divine Orb"), true)
            .map(quote)
            .unwrap();
        near(Some(divine.base_amount), divisor);
        near(divine.divine_amount, 1.0);
    }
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
        .map(quote)
        .unwrap();
    assert_eq!(price.name, "Mageblood");
    near(price.divine_amount, 0.8);
    near(price.change_7d_percent, -4.2);
    assert_eq!(
        core.resolve_reference_price(&market, target, false)
            .map(quote)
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
        .map(quote)
        .unwrap();
    near(Some(price.base_amount), 3.0);
    let fragment = parse(&core, "Rarity: Currency\nSacrifice at Midnight");
    let price = core
        .resolve_reference_price(&market, ReferenceTarget::Item(&fragment), false)
        .map(quote)
        .unwrap();
    near(price.divine_amount, 0.02);
    assert_eq!(transport.requests.lock().unwrap().len(), 4);

    let poe2 = MarketScope {
        game: GameVersion::Poe2,
        ..market
    };
    assert_eq!(
        core.resolve_reference_price(&poe2, ReferenceTarget::Name("Mageblood"), true),
        Err(ReferenceError::Unavailable)
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 4);
}

#[test]
fn values_extended_poe1_categories() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport.clone(), None);
    let market = market();
    for (_, name) in EXTRA_CATEGORIES {
        let price = core
            .resolve_reference_price(&market, ReferenceTarget::Name(name), false)
            .map(quote)
            .unwrap();
        assert_eq!(price.source, ReferenceSource::PoeNinja);
        near(Some(price.base_amount), 10.0);
        near(price.divine_amount, 0.05);
        assert_eq!(price.trend_currency.as_deref(), Some("Chaos Orb"));
        assert_eq!(price.sparkline_7d, [Some(0.0), None, Some(4.0)]);
    }
    assert_eq!(
        transport.requests.lock().unwrap().len(),
        EXTRA_CATEGORIES.len()
    );
}

#[test]
fn poe2_reference_translates_names_and_reuses_rates_and_related_quotes() {
    let transport = Arc::new(MarketTransport::default());
    let mut catalog = Catalog::builtin_seed();
    catalog.items.push(ItemEntry {
        game: GameVersion::Poe2,
        id: "test-faded".into(),
        kind: ItemKind::Currency,
        category: "currency".into(),
        name: LocalizedText::new("テスト用断片", "Faded Crisis Fragment"),
        base_type: None,
        aliases: Vec::new(),
        discriminator: None,
        trade_type: None,
    });
    let mut core = CoreService::with_transport(catalog, transport.clone(), None);
    let market = MarketScope {
        game: GameVersion::Poe2,
        ..market()
    };
    let divine = ReferenceTarget::Name("神のオーブ");
    let price = core
        .resolve_reference_price(&market, divine, false)
        .map(quote)
        .unwrap();
    near(Some(price.base_amount), 200.0);
    near(
        core.convert_live_price(&market, 2.0, "divine", "exalted"),
        400.0,
    );
    let other_game = MarketScope {
        game: GameVersion::Poe1,
        ..market.clone()
    };
    assert_eq!(
        core.resolve_reference_price(&other_game, divine, true),
        Err(ReferenceError::Unavailable)
    );
    let parsed = core
        .parse_clipboard_item(&ParseItemRequest {
            text: "Item Class: Map Fragments\nRarity: Normal\nAncient Crisis Fragment".into(),
            game_hint: Some(market.game),
        })
        .unwrap();
    let fragment = ReferenceTarget::Item(&parsed);
    let price = core
        .resolve_reference_price(&market, fragment, false)
        .map(quote)
        .unwrap();
    assert_eq!(price.base_currency, "Exalted Orb");
    near(Some(price.base_amount), 100.0);
    assert_eq!(price.related.len(), 2);
    assert_eq!(
        price.related[0]
            .localized_name
            .as_ref()
            .map(|name| name.ja.as_str()),
        Some("テスト用断片")
    );
    assert_eq!(
        core.resolve_reference_price(&market, fragment, true)
            .map(quote)
            .unwrap(),
        price
    );
}

#[test]
fn resolves_invitation_group_and_uncut_gem_clipboard_with_one_request_each() {
    let transport = Arc::new(MarketTransport::default());
    let mut core = CoreService::with_transport(Catalog::builtin_seed(), transport.clone(), None);
    let invitation = parse(
        &core,
        "Item Class: Misc Map Items\nRarity: Normal\nScreaming Invitation",
    );
    let price = core
        .resolve_reference_price(&market(), ReferenceTarget::Item(&invitation), false)
        .map(quote)
        .unwrap();
    near(Some(price.base_amount), 340.0);
    assert_eq!(price.related.len(), 3);
    assert_eq!(price.related[0].name, "Incandescent Invitation");
    assert_eq!(transport.requests.lock().unwrap().len(), 1);

    let market = MarketScope {
        game: GameVersion::Poe2,
        ..market()
    };
    let gem = core
        .parse_clipboard_item(&ParseItemRequest {
            text: "Item Class: Uncut Skill Gems\nRarity: Gem\nUncut Skill Gem\n--------\nLevel: 20"
                .into(),
            game_hint: Some(market.game),
        })
        .unwrap();
    let price = core
        .resolve_reference_price(&market, ReferenceTarget::Item(&gem), false)
        .map(quote)
        .unwrap();
    assert_eq!(price.name, "Uncut Skill Gem (Level 20)");
    near(Some(price.base_amount), 40.0);
    assert_eq!(transport.requests.lock().unwrap().len(), 2);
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
        .map(quote)
        .unwrap();
    assert_eq!(price.name, "The Doctor");
    near(Some(price.base_amount), 1200.0);
    near(price.divine_amount, 12.0);
    assert!(price.listing_count.is_none());
    assert!(price.change_7d_percent.is_none());
    assert_eq!(price.trend_currency.as_deref(), Some("Divine Orb"));
    assert_eq!(price.sparkline_7d, [Some(0.0), Some(4.2)]);
}

#[test]
fn watched_and_localized_exchange_quotes_request_only_the_matching_overview() {
    use GameVersion::{Poe1, Poe2};
    for (game, group, name, overview) in [
        (Poe1, Some("Cards"), "The Doctor", "DivinationCard"),
        (Poe1, Some("Fragments"), "Crimson Thread", "Thread"),
        (Poe1, Some("Fragments"), "Shiny Reliquary Key", "Fragment"),
        (Poe1, Some("Fragments"), "Cosmic Astrolabe", "Astrolabe"),
        (
            Poe1,
            Some("Fragments"),
            "Allflame Ember of the Wildwood",
            "AllflameEmber",
        ),
        (
            Poe1,
            Some("DeliriumOrbs"),
            "Cartographer's Delirium Orb",
            "DeliriumOrb",
        ),
        (
            Poe1,
            Some("Runegrafts"),
            "Runegraft of the Warp",
            "Runegraft",
        ),
        (
            Poe1,
            Some("EnshroudingCrystals"),
            "Flawless Enshrouding Crystal",
            "EnshroudingCrystal",
        ),
        (Poe1, Some("Expedition"), "Exotic Coinage", "Artifact"),
        (Poe1, None, "Runegraft of the Warp", "Runegraft"),
        (Poe1, Some("FutureGroup"), "Exotic Coinage", "Artifact"),
        (
            Poe2,
            Some("UncutGems"),
            "Uncut Skill Gem (Level 20)",
            "UncutGems",
        ),
        (
            Poe2,
            Some("LineageSupportGems"),
            "Lineage Support",
            "LineageSupportGems",
        ),
        (
            Poe2,
            Some("Fragments"),
            "Ancient Crisis Fragment",
            "Fragments",
        ),
    ] {
        let market = MarketScope { game, ..market() };
        let (base, divine) = match overview {
            "DivinationCard" => (1200.0, 12.0),
            "UncutGems" => (40.0, 0.2),
            "LineageSupportGems" => (20.0, 0.1),
            "Fragments" => (100.0, 0.5),
            _ => (10.0, 0.05),
        };
        let mut catalog = Catalog::builtin_seed();
        catalog.currencies.push(CurrencyEntry {
            game,
            id: "test-exchange-item".into(),
            category: group.map(str::to_owned),
            metadata_id: String::new(),
            exchange_icon_stem: None,
            icon_path: None,
            name: LocalizedText::new("相場テスト", name),
            aliases: Vec::new(),
        });
        for by_id in [true, false] {
            let transport = Arc::new(MarketTransport::default());
            let mut core = CoreService::with_transport(catalog.clone(), transport.clone(), None);
            let price = if by_id {
                core.resolve_currency_reference(&market, "test-exchange-item")
            } else {
                core.resolve_reference_price(&market, ReferenceTarget::Name("相場テスト"), false)
                    .map(quote)
            }
            .expect(name);
            assert_eq!(price.name, name);
            assert_eq!(price.source, ReferenceSource::PoeNinja);
            near(Some(price.base_amount), base);
            near(price.divine_amount, divine);
            let requests = transport.requests.lock().unwrap();
            assert_eq!(requests.len(), 1, "{name}: {requests:?}");
            assert!(requests[0].contains("/exchange/current/overview?"));
            assert!(requests[0].ends_with(&format!("&type={overview}")));
        }
    }
}
