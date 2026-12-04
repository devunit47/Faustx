#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use faustx_core::{
    AppraisalConditions, CorruptedFilter, Influence, SearchHistoryStore, StatFilter, TradeRarity,
};
use serde_json::{Value, json};

use super::*;

const RING: &str = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n+20 to maximum Life\n--------\nShaper Item\nElder Item";
const UNIQUE: &str = "アイテムクラス: ベルト\nレアリティ: ユニーク\nヘッドハンター\nヘビーベルト";
const GEM: &str =
    "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20\nQuality: +23%";
const FLASK: &str = include_str!("../../../faustx-core/tests/fixtures/divine_life_flask_ja.txt");
const JEWEL: &str = include_str!("../../../faustx-core/tests/fixtures/abyss_jewel_ja.txt");

fn selection(text: &str, game: GameVersion, catalog: &Catalog) -> ItemSelection {
    ItemSelection::new(
        parse_item_text(text, catalog, Some(game)).unwrap(),
        Some(catalog),
    )
}

fn output(query: &TradeQuery, catalog: &Catalog, locale: Locale) -> Value {
    json!({
        "query": query,
        "payload": query.to_official_payload(catalog),
        "official_trade_url": query.official_browser_url(catalog, locale, "Standard", None),
    })
}

type Cases = BTreeMap<&'static str, Value>;

fn unique_and_gem_cases(seed: &Catalog, cases: &mut Cases) {
    let mut unique = selection(UNIQUE, GameVersion::Poe2, seed);
    unique.set_all_filters(false);
    cases.insert(
        "poe2_unique_ja",
        json!({
            "mcp": {"text": UNIQUE, "game_hint": "poe2", "league": "Standard", "locale": "ja",
                "options": {"selected_stat_ids": []}},
            "output": output(&unique.query(), seed, Locale::Ja),
        }),
    );
    let mut gem = selection(GEM, GameVersion::Poe2, seed);
    gem.options.equipment.min_rune_sockets = Some(2);
    gem.options.corrupted = CorruptedFilter::No;
    cases.insert(
        "poe2_gem_en",
        json!({
            "mcp": {
                "text": GEM, "game_hint": "poe2", "league": "Standard", "locale": "en",
                "options": {"min_gem_level": 20, "min_quality": 23, "corrupted": "no",
                    "equipment": {"min_rune_sockets": 2}},
            },
            "output": output(&gem.query(), seed, Locale::En),
        }),
    );
    let gem = selection(GEM, GameVersion::Poe1, seed);
    cases.insert("poe1_gem_en", output(&gem.query(), seed, Locale::En));
}

fn rare_ring_cases(seed: &Catalog, cases: &mut Cases) -> ItemSelection {
    let mut ring = selection(RING, GameVersion::Poe1, seed);
    assert!(!ring.scope_base());
    // Keep the MCP case on its independently defined default.
    ring.set_scope_base(true);
    ring.set_all_filters(false);
    cases.insert(
        "poe1_rare_unchecked_en",
        json!({
            "mcp": {"text": RING, "game_hint": "poe1", "league": "Standard", "locale": "en",
                "options": {"selected_stat_ids": [], "not_catalysed": true}},
            "output": output(&ring.query(), seed, Locale::En),
        }),
    );
    ring.mods.fill(true);
    ring.pseudos.fill(true);
    ring.set_scope_base(false);
    ring.options.status = TradeStatus::Instant;
    ring.options.min_item_level = Some(84);
    ring.options.min_quality = Some(20);
    ring.options.min_memory_strands = Some(3);
    ring.options.fractured = FracturedFilter::Yes;
    ring.options.min_empty_prefixes = Some(1);
    ring.options.min_empty_suffixes = Some(2);
    ring.options.equipment.min_sockets = Some(6);
    ring.options.equipment.min_links = Some(5);
    ring.price_currency = Some("divine".into());
    assert!(ring.edit_price_range("1.5", "9"));
    let elder = ring
        .item
        .flags
        .influences
        .iter()
        .position(|&i| i == Influence::Elder)
        .unwrap();
    ring.influences[elder] = true;
    cases.insert(
        "poe1_rare_automatic_en",
        json!({
            "mcp": {
                "text": RING, "game_hint": "poe1", "league": "Standard", "locale": "en",
                "options": {
                    "match_base_type": false, "status": ring.options.status,
                    "min_item_level": 84,
                    "min_quality": 20, "not_catalysed": true, "min_memory_strands": 3,
                    "fractured": ring.options.fractured,
                    "min_empty_prefixes": 1, "min_empty_suffixes": 2,
                    "equipment": ring.options.equipment, "price_currency": "divine",
                    "price_range": ring.options.price_range, "influences": ["elder"],
                    "selected_stat_ids": ["explicit.stat_3299347043", "pseudo.pseudo_total_life"],
                },
            },
            "output": output(&ring.query(), seed, Locale::En),
        }),
    );
    assert!(ring.edit_bounds(ModRow::Modifier(0), "70", "90"));
    assert!(ring.edit_bounds(ModRow::Pseudo(0), "95", "120"));
    cases.insert(
        "poe1_rare_category_en",
        output(&ring.query(), seed, Locale::En),
    );

    ring
}

fn flask_jewel_equipment_cases(seed: &Catalog, cases: &mut Cases) -> (ItemSelection, Catalog) {
    let flask_catalog = Catalog::read_json(
        &include_bytes!("../../../faustx-core/tests/fixtures/divine_life_flask_catalog.json")[..],
    )
    .unwrap();
    let mut flask = selection(FLASK, GameVersion::Poe1, &flask_catalog);
    flask.set_all_filters(true);
    assert!(flask.edit_bounds(ModRow::Modifier(1), "", "35"));
    cases.insert(
        "poe1_magic_flask_ja",
        output(&flask.query(), &flask_catalog, Locale::Ja),
    );

    let jewel_catalog = Catalog::read_json(
        &include_bytes!("../../../faustx-core/tests/fixtures/duplicate_mod_catalog.json")[..],
    )
    .unwrap();
    let mut jewel = selection(JEWEL, GameVersion::Poe1, &jewel_catalog);
    assert!(!jewel.scope_base());
    jewel.set_all_filters(true);
    assert!(jewel.edit_bounds(ModRow::Modifier(1), "17", "19"));
    assert!(
        jewel
            .query()
            .stats
            .iter()
            .any(|stat| !stat.alternate_stat_ids.is_empty())
    );
    cases.insert(
        "poe1_jewel_ja",
        output(&jewel.query(), &jewel_catalog, Locale::Ja),
    );

    let mut bow = selection(
        "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 2",
        GameVersion::Poe2,
        seed,
    );
    bow.set_all_filters(true);
    assert!(bow.edit_bounds(ModRow::Equipment(0), "", "310"));
    cases.insert("poe2_equipment_en", output(&bow.query(), seed, Locale::En));

    (jewel, jewel_catalog)
}

fn saved_trade_case(ring: &ItemSelection, seed: &Catalog, cases: &mut Cases) {
    let query = ring.query();
    let snapshot = ring.snapshot();
    let saved_input = json!({"schema_version": 1, "folders": [{
        "id": "folder", "title": "Appraisals", "bookmarks": [{
            "id": "bookmark", "title": "Storm Coil", "game": "poe1", "league": "Standard",
            "query": query, "appraisal": snapshot,
        }]
    }]});
    let saved = SavedTradeStore::import_json(&saved_input.to_string()).unwrap();
    let saved: Value = serde_json::from_str(&saved.export_json().unwrap()).unwrap();
    let saved_appraisal: SavedAppraisal =
        serde_json::from_value(saved["folders"][0]["bookmarks"][0]["appraisal"].clone()).unwrap();
    let saved_appraisal =
        SavedAppraisal::restore(&query, "Storm Coil", Some(saved_appraisal), None).unwrap();
    let conditions = saved_appraisal.conditions();
    let round_tripped: AppraisalConditions =
        serde_json::from_value(serde_json::to_value(&conditions).unwrap()).unwrap();
    assert_eq!(round_tripped, conditions);
    assert_eq!(round_tripped.build_query(&saved_appraisal.item), query);
    let restored = ItemSelection::from_snapshot(saved_appraisal, Some(seed));
    assert_eq!(restored.query(), query);
    assert_eq!(restored.snapshot(), snapshot);
    cases.insert("saved_trade_v1", saved);
}

fn legacy_history_case(jewel: &ItemSelection, jewel_catalog: &Catalog, cases: &mut Cases) {
    let mut legacy_appraisal = jewel.snapshot();
    legacy_appraisal.scope_base = true;
    let mut legacy_query = legacy_appraisal.build_query();
    legacy_query.rarity = Some(TradeRarity::Rare);
    legacy_query.stats.reverse();
    let mut repeated = StatFilter {
        stat_id: "pseudo.pseudo_total_life".into(),
        alternate_stat_ids: vec!["pseudo.alt".into()],
        min: None,
        max: Some(120.0),
    };
    legacy_query.stats.push(repeated.clone());
    repeated.max = Some(140.0);
    legacy_query.stats.push(repeated);
    let history_input = json!({"schema_version": 1, "entries": [{
        "id": "old", "title": "Legacy", "game": "poe1", "league": "Standard",
        "query": legacy_query, "searched_at_unix_secs": 0,
    }]});
    let history_json = history_input.to_string();
    let history: SearchHistoryStore = serde_json::from_str(&history_json).unwrap();
    let history = serde_json::to_value(history).unwrap();
    let old_query = serde_json::from_value(history["entries"][0]["query"].clone()).unwrap();
    let appraisal =
        SavedAppraisal::restore(&old_query, "Legacy", None, Some(jewel_catalog)).unwrap();
    assert_eq!(appraisal.build_query(), old_query);
    let restored = ItemSelection::from_snapshot(appraisal, Some(jewel_catalog));
    assert_eq!(restored.query(), legacy_query);
    cases.insert(
        "legacy_history_v1",
        json!({
            "history": history,
            "restored": restored.snapshot(),
            "output": output(&restored.query(), jewel_catalog, Locale::Ja),
        }),
    );
}

#[test]
fn appraisal_query_characterization() {
    let seed = Catalog::builtin_seed();
    let mut cases = BTreeMap::new();
    unique_and_gem_cases(&seed, &mut cases);
    let ring = rare_ring_cases(&seed, &mut cases);
    let (jewel, jewel_catalog) = flask_jewel_equipment_cases(&seed, &mut cases);
    saved_trade_case(&ring, &seed, &mut cases);
    legacy_history_case(&jewel, &jewel_catalog, &mut cases);

    let expected: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("query_characterization.json")).unwrap();
    assert_eq!(cases.len(), expected.len());
    for (name, actual) in cases {
        assert_eq!(actual, expected[name], "{name}");
    }
}
