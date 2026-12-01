use faustx_core::service::LookupRequest;
use faustx_core::{
    CoreService, GameVersion, Influence, ItemRarity, Locale, ParseError, ParseItemRequest,
    QueryOptions, SavedTradeBookmark, SavedTradeError, SavedTradeFolder, SavedTradeStore, StatKind,
    TradeQuery, TradeRarity, TradeStatus, detect_game_version, detect_locale, official_trade_url,
    parse_item_text,
};
use faustx_data::{Catalog, LocalizedText, LookupKind, StatEntry};
use serde_json::json;

#[test]
fn appraisal_filters_switch_between_exact_and_category_in_both_games() {
    let catalog = Catalog::builtin_seed();
    let influences = [
        (Influence::Shaper, "shaper_item"),
        (Influence::Elder, "elder_item"),
        (Influence::Crusader, "crusader_item"),
        (Influence::Hunter, "hunter_item"),
        (Influence::Redeemer, "redeemer_item"),
        (Influence::Warlord, "warlord_item"),
    ];
    for (game, base, currency) in [
        (GameVersion::Poe1, "Leather Belt", "chaos"),
        (GameVersion::Poe2, "Utility Belt", "exalted"),
    ] {
        let text = format!("Item Class: Belts\nRarity: Rare\nExample Belt\n{base}");
        let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
        let mut options = QueryOptions {
            price_currency: Some(currency.into()),
            influences: influences.iter().map(|(influence, _)| *influence).collect(),
            ..QueryOptions::default()
        };
        let exact = faustx_core::build_trade_query(&item, &options).to_official_payload(&catalog);
        assert_eq!(exact["query"]["type"], base);
        options.match_base_type = false;
        let broad = faustx_core::build_trade_query(&item, &options).to_official_payload(&catalog);
        assert!(broad["query"].get("type").is_none());
        let filters = &broad["query"]["filters"];
        assert_eq!(
            filters["type_filters"]["filters"]["category"]["option"],
            "accessory.belt"
        );
        assert_eq!(
            filters["trade_filters"]["filters"]["price"]["option"],
            currency
        );
        if game == GameVersion::Poe1 {
            for (_, key) in influences {
                assert_eq!(filters["misc_filters"]["filters"][key]["option"], "true");
            }
        } else {
            assert!(filters.get("misc_filters").is_none());
        }
        let text = format!("Item Class: Belts\nRarity: Unique\nHeadhunter\n{base}");
        let unique = parse_item_text(&text, &catalog, Some(game)).unwrap();
        assert!(faustx_core::build_trade_query(&unique, &options)
            .to_official_payload(&catalog)["query"].get("name").is_none());
        options.match_base_type = true;
        assert_eq!(
            faustx_core::build_trade_query(&unique, &options).to_official_payload(&catalog)["query"]
                ["name"],
            "Headhunter"
        );
    }
}

#[test]
fn legacy_trade_queries_and_options_keep_their_defaults() {
    let query: TradeQuery = serde_json::from_value(json!({
        "game":"poe1", "status":"available", "stats":[], "base_type":"Leather Belt"
    }))
    .unwrap();
    let options: QueryOptions = serde_json::from_value(json!({"status":"online"})).unwrap();
    assert!(options.match_base_type);
    assert!(options.price_currency.is_none() && options.influences.is_empty());
    assert!(query.price_currency.is_none() && query.influences.is_empty());
    assert_eq!(options.min_memory_strands, None);
    assert_eq!(query.min_memory_strands, None);
    let payload = query.to_official_payload(&Catalog::builtin_seed());
    assert_eq!(payload["query"]["type"], "Leather Belt");
    assert!(payload["query"].get("filters").is_none());
}

#[test]
fn trade_rarity_round_trips_in_saved_queries_and_official_payloads() {
    let catalog = Catalog::builtin_seed();
    for (wire, rarity) in [
        ("normal", TradeRarity::Normal),
        ("magic", TradeRarity::Magic),
        ("rare", TradeRarity::Rare),
        ("unique", TradeRarity::Unique),
        ("nonunique", TradeRarity::NonUnique),
    ] {
        let query: TradeQuery = serde_json::from_value(json!({
            "game": "poe1", "status": "available", "stats": [], "rarity": wire,
        }))
        .unwrap();
        assert_eq!(query.rarity, Some(rarity));
        assert_eq!(serde_json::to_value(&query).unwrap()["rarity"], wire);
        assert_eq!(
            query.to_official_payload(&catalog)["query"]["filters"]["type_filters"]["filters"]["rarity"]
                ["option"],
            wire
        );
    }
}

#[test]
fn clipboard_appraisal_maps_item_rarity_independently_of_selected_mods() {
    let catalog = Catalog::builtin_seed();
    let mut item = parse_item_text(
        "Item Class: Belts\nRarity: Unique\nHeadhunter\nLeather Belt",
        &catalog,
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let options = QueryOptions {
        selected_stat_ids: Some(Vec::new()),
        ..QueryOptions::default()
    };
    for rarity in [ItemRarity::Normal, ItemRarity::Magic, ItemRarity::Rare] {
        item.rarity = rarity;
        let query = faustx_core::build_trade_query(&item, &options);
        assert_eq!(query.rarity, Some(TradeRarity::NonUnique));
        assert!(query.stats.is_empty());
    }
    for rarity in [
        ItemRarity::Currency,
        ItemRarity::Gem,
        ItemRarity::DivinationCard,
        ItemRarity::Quest,
        ItemRarity::Unknown,
    ] {
        item.rarity = rarity;
        assert_eq!(faustx_core::build_trade_query(&item, &options).rarity, None);
    }
    item.rarity = ItemRarity::Unique;
    let query = faustx_core::build_trade_query(&item, &options);
    assert_eq!(query.rarity, Some(TradeRarity::Unique));
    assert_eq!(
        query.to_official_payload(&catalog)["query"]["name"],
        "Headhunter"
    );
}

#[test]
fn detects_locale_and_preserves_shared_game_ambiguity() {
    assert_eq!(
        detect_locale("Item Class: Rings\r\nRarity: Rare"),
        Some(Locale::En)
    );
    assert_eq!(
        detect_locale("アイテムクラス: 指輪\nレアリティ：レア"),
        Some(Locale::Ja)
    );
    assert_eq!(detect_locale("最大ライフ"), None);
    assert_eq!(
        detect_game_version("--------\r\nShaper Item"),
        Some(GameVersion::Poe1)
    );
    assert_eq!(
        detect_game_version("スピリット: 30"),
        Some(GameVersion::Poe2)
    );
    assert_eq!(detect_game_version("Rarity: Rare\nItem Level: 84"), None);
    assert_eq!(detect_game_version("Shaper Item\nSpirit: 30"), None);
}

#[test]
fn parses_poe1_english_and_japanese_rare_items_to_the_same_trade_payload() {
    let en = "Item Class: Rings\r\nRarity: Rare\r\nStorm Coil\r\nTwo-Stone Ring\r\n--------\r\nItem Level: 84\r\n--------\r\n+16% to Fire Resistance (implicit)\r\n--------\r\n+80 to maximum Life\r\n+20% to all Elemental Resistances (crafted)\r\n--------\r\nShaper Item\r\nCorrupted";
    let ja = "アイテムクラス: 指輪\nレアリティ：レア\n嵐の輪\n二つ石の指輪\n--------\nアイテムレベル：８４\n--------\n火耐性 +16% (暗黙)\n--------\n最大ライフ +80\n全ての元素耐性 +20% (クラフト)\n--------\nシェイパーアイテム\nコラプト済み";
    let service = CoreService::default();
    let mut items = [en, ja].map(|text| {
        service
            .parse_clipboard_item(&ParseItemRequest {
                text: text.to_owned(),
                game_hint: None,
            })
            .unwrap()
    });
    for item in &items {
        assert_eq!(item.game, GameVersion::Poe1);
        assert_eq!(item.category.as_deref(), Some("accessory.ring"));
        assert_eq!(item.rarity, ItemRarity::Rare);
        assert_eq!(item.item_level, Some(84));
        assert_eq!(item.modifiers[0].kind, StatKind::Implicit);
        assert_eq!(item.modifiers[2].kind, StatKind::Crafted);
        assert_eq!(item.flags.influences, vec![Influence::Shaper]);
        assert!(item.flags.corrupted);
        assert!((item.pseudos[0].value - 80.0).abs() < f64::EPSILON);
        assert!((item.pseudos[1].value - 76.0).abs() < f64::EPSILON);
    }
    assert_eq!(items[0].source_locale, Locale::En);
    assert_eq!(items[1].source_locale, Locale::Ja);
    assert_eq!(items[0].raw_text, en);
    assert_eq!(items[1].localized_name.take().unwrap().en, "Two-Stone Ring");
    let payloads = items.map(|item| {
        service
            .build_query(&item, &QueryOptions::default())
            .to_official_payload(service.catalog())
    });
    assert_eq!(payloads[0], payloads[1]);
    let payload = &payloads[0];
    assert_eq!(payload["query"]["status"]["option"], "available");
    assert_eq!(payload["query"]["type"], "Two-Stone Ring");
    assert_eq!(
        payload["query"]["filters"]["type_filters"]["filters"],
        json!({
            "rarity": { "option": "nonunique" }, "category": { "option": "accessory.ring" }
        })
    );
    assert!(
        payload["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .contains(&json!({"id": "explicit.stat_3299347043", "value": {"min": 72.0}}))
    );
}

#[test]
fn parses_poe2_bilingual_unique_and_rune_copies() {
    let en = "Item Class: Belts\nRarity: Unique\nIngenuity\nUtility Belt\n--------\nSpirit: 15\nRune Sockets: 1\n--------\n+10% to Cold Resistance (rune)\n--------\nMirrored";
    let ja = "アイテムクラス: ベルト\nレアリティ: ユニーク\n創造力\n実用的なベルト\n--------\nスピリット: 15\nルーンソケット: 1\n--------\n冷気耐性 +10% (ルーン)\n--------\nミラー済み";
    let catalog = Catalog::builtin_seed();
    for text in [en, ja] {
        let item = parse_item_text(text, &catalog, None).unwrap();
        assert_eq!(item.game, GameVersion::Poe2);
        assert_eq!(item.properties["rune_sockets"], "1");
        assert_eq!(item.properties["spirit"], "15");
        assert_eq!(
            item.modifiers[0].stat_id.as_deref(),
            Some("rune.stat_4220027924")
        );
        assert_eq!(item.modifiers[0].kind, StatKind::Rune);
        assert!(item.flags.mirrored);
        assert_eq!(item.localized_name.as_ref().unwrap().ja, "創造力");
        let service = CoreService::default();
        let payload = service
            .build_query(&item, &QueryOptions::default())
            .to_official_payload(&catalog);
        assert_eq!(payload["query"]["name"], "Ingenuity");
        assert_eq!(payload["query"]["type"], "Utility Belt");
        assert_eq!(payload["query"]["stats"][0]["filters"], json!([]));
    }
}

#[test]
fn parses_advanced_copies_and_prefers_local_attack_speed_on_weapons() {
    let en = "Item Class: Daggers\nRarity: Rare\nStorm Edge\nGlass Shank\n--------\nQuality: +20%\nPhysical Damage: 20-45\nSockets: G-G\n--------\n{ Prefix Modifier \"Healthy\" (Tier: 1) — Life }\n+78(70-79) to maximum Life\n{ Fractured Suffix Modifier \"Quick\" (Tier: 2) — Speed }\n12(11-13)% increased Attack Speed\n--------\nSplit";
    let ja = "アイテムクラス: 短剣\nレアリティ: レア\n嵐の刃\nガラスの短剣\n--------\n品質: ＋２０％\n物理ダメージ: 20-45\nソケット: S\n--------\n{ プレフィックスモッド「健康」 (ティア：1) }\n最大ライフ 78（70－79）\n{ フラクチャーサフィックスモッド「俊敏」 (ティア: 2) }\nアタックスピードが12(11-13)%増加する\n--------\n分割済み";
    let catalog = Catalog::builtin_seed();
    for (text, game, affix) in [
        (en, GameVersion::Poe1, "Healthy"),
        (ja, GameVersion::Poe2, "健康"),
    ] {
        let item = parse_item_text(text, &catalog, Some(game)).unwrap();
        assert_eq!(item.quality, Some(20));
        assert_eq!(item.properties["physical_damage"], "20-45");
        assert!(item.sockets.is_some());
        assert_eq!(item.modifiers.len(), 2);
        let life = &item.modifiers[0];
        assert_eq!(life.stat_id.as_deref(), Some("explicit.stat_3299347043"));
        assert_eq!(life.tier, Some(1));
        assert_eq!(life.affix.as_deref(), Some(affix));
        assert_eq!(life.values, [78.0]);
        assert_eq!((life.roll_min, life.roll_max), (Some(70.0), Some(79.0)));
        let speed = &item.modifiers[1];
        assert_eq!(speed.stat_id.as_deref(), Some("fractured.stat_210067635"));
        assert!(speed.is_local);
        assert!(item.flags.fractured && item.flags.split);
    }
}

#[test]
fn matches_multiline_mods_and_keeps_unknown_lines() {
    let mut catalog = Catalog::builtin_seed();
    catalog.stats.push(StatEntry {
        game: GameVersion::Poe1,
        stat_id: "explicit.stat_fixture".to_owned(),
        template: LocalizedText::new("筋力 +#\n知性 +#", "+# to Strength\n+# to Intelligence"),
        kind: StatKind::Explicit,
        local_categories: Vec::new(),
    });
    let text = "Rarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\n{ Prefix Modifier \"Rune Keeper\" (Tier: 3) }\n+17 to Strength\n+15 to Intelligence\nUnknown effect grants 5 stacks";
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    let known = &item.modifiers[0];
    assert_eq!(known.stat_id.as_deref(), Some("explicit.stat_fixture"));
    assert_eq!(known.kind, StatKind::Explicit);
    assert_eq!(known.tier, Some(3));
    assert_eq!(known.values, [17.0, 15.0]);
    assert_eq!(item.modifiers[1].values, [5.0]);
    assert!(item.modifiers[1].stat_id.is_none());
}

#[test]
fn parses_shared_currency_with_hint_and_omits_description_mods() {
    let catalog = Catalog::builtin_seed();
    let text = "Item Class: Stackable Currency\nRarity: Currency\nChaos Orb\n--------\nStack Size: 2/20\n--------\nReforges an item with new random modifiers";
    assert_eq!(
        parse_item_text(text, &catalog, None),
        Err(ParseError::AmbiguousGame)
    );
    let item = parse_item_text(text, &catalog, Some(GameVersion::Poe2)).unwrap();
    assert_eq!(item.properties["stack_size"], "2/20");
    assert_eq!(item.localized_name.as_ref().unwrap().ja, "カオスオーブ");
    assert!(item.modifiers.is_empty());
    assert_eq!(
        parse_item_text("random text", &catalog, None),
        Err(ParseError::MissingRarity)
    );
    assert_eq!(
        parse_item_text("Rarity: Rare\n--------", &catalog, None),
        Err(ParseError::MissingName)
    );
}

#[test]
fn allows_explicit_pseudo_selection_and_encodes_official_urls() {
    let service = CoreService::default();
    let text = "Item Class: Rings\nRarity: Rare\nA Ring\nRuby Ring\n--------\n-20% to Fire Resistance\n+40% to Cold Resistance";
    let item = parse_item_text(text, service.catalog(), Some(GameVersion::Poe1)).unwrap();
    let query = service.build_query(
        &item,
        &QueryOptions {
            status: TradeStatus::Instant,
            min_margin: 0.25,
            selected_stat_ids: Some(vec![
                "pseudo.pseudo_total_elemental_resistance".to_owned(),
                "explicit.stat_3372524247".to_owned(),
            ]),
            ..QueryOptions::default()
        },
    );
    let payload = query.to_official_payload(service.catalog());
    assert_eq!(payload["query"]["status"]["option"], "securable");
    assert_eq!(
        payload["query"]["stats"][0]["filters"],
        json!([
            {"id":"explicit.stat_3372524247","value":{"min":-25.0}},
            {"id":"pseudo.pseudo_total_elemental_resistance","value":{"min":15.0}}
        ])
    );
    for (game, locale, expected) in [
        (
            GameVersion::Poe1,
            Locale::En,
            "https://www.pathofexile.com/trade/search",
        ),
        (
            GameVersion::Poe1,
            Locale::Ja,
            "https://jp.pathofexile.com/trade/search",
        ),
        (
            GameVersion::Poe2,
            Locale::En,
            "https://www.pathofexile.com/trade2/search/poe2",
        ),
        (
            GameVersion::Poe2,
            Locale::Ja,
            "https://jp.pathofexile.com/trade2/search/poe2",
        ),
    ] {
        assert_eq!(
            official_trade_url(game, locale, "Hard Core/β", "abc#?"),
            format!("{expected}/Hard%20Core%2F%CE%B2/abc%23%3F")
        );
    }
}

#[test]
fn saved_trade_round_trips_through_json_and_checks_record_integrity() {
    let service = CoreService::default();
    let item = parse_item_text(
        "Rarity: Unique\nHeadhunter\nLeather Belt",
        service.catalog(),
        None,
    )
    .unwrap();
    let query = service.build_query(&item, &QueryOptions::default());
    let bookmark = SavedTradeBookmark {
        id: "head-1".to_owned(),
        title: "ヘッドハンター".to_owned(),
        game: GameVersion::Poe1,
        league: "Standard".to_owned(),
        query,
        tags: vec!["ベルト".to_owned()],
        appraisal: None,
        note: "比較用".to_owned(),
        target_price_note: "30 div".to_owned(),
        follow_active_league: false,
        target_price: None,
        alert_only_under_target: false,
    };
    let mut store = SavedTradeStore {
        folders: vec![SavedTradeFolder {
            id: "poe1".to_owned(),
            title: "PoE 1".to_owned(),
            bookmarks: vec![bookmark.clone()],
        }],
        ..SavedTradeStore::default()
    };
    let exported = store.export_json().unwrap();
    assert_eq!(SavedTradeStore::import_json(&exported).unwrap(), store);
    assert_eq!(
        SavedTradeStore::import_json(r#"{"schema_version":2,"folders":[]}"#),
        Err(SavedTradeError::UnsupportedVersion(2))
    );
    store.folders[0].bookmarks.push(bookmark);
    assert_eq!(
        store.validate(),
        Err(SavedTradeError::DuplicateBookmarkId("head-1".to_owned()))
    );
    let first = &mut store.folders[0].bookmarks[0];
    first.query.game = GameVersion::Poe2;
    assert_eq!(
        store.export_json(),
        Err(SavedTradeError::GameMismatch("head-1".to_owned()))
    );
}

#[test]
fn service_looks_up_both_languages_via_serde_dtos() {
    let service = CoreService::default();
    let hits = ["Mageblood", "メイジブラッド"].map(|query| {
        let request: LookupRequest = serde_json::from_value(json!({
            "query": query, "game": "poe2", "kind": LookupKind::Item, "limit": 1
        }))
        .unwrap();
        service.lookup_cross_locale(&request)
    });
    assert_eq!(hits[0], hits[1]);
    assert_eq!(hits[0][0].text.en, "Mageblood");
    assert_eq!(hits[0][0].text.ja, "メイジブラッド");
    assert_eq!(serde_json::to_value(&hits[0]).unwrap()[0]["game"], "poe2");
}
