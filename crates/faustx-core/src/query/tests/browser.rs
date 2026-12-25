use faustx_data::Catalog;
use serde_json::json;

use super::OLD_QUERY;
use crate::model::{GameVersion, Locale, TradeQuery};
use crate::query::{
    QueryOptions, build_trade_query, official_trade_query_url, official_trade_url,
    query_from_lookup_hit,
};

#[test]
fn dictionary_searches_keep_numeric_type_in_api_and_japanese_browser_payloads() {
    let en = faustx_data::TradeData {
        items: r#"{"result":[{"id":"map","entries":[
                {"type":"10021","text":"Blighted Map (Strand)","disc":"blighted"}
            ]}]}"#,
        stats: r#"{"result":[]}"#,
        static_data: r#"{"result":[]}"#,
    };
    let ja = faustx_data::TradeData {
        items: r#"{"result":[{"id":"map","entries":[
                {"type":"10021","text":"荒廃したマップ (海岸)","disc":"blighted"}
            ]}]}"#,
        ..en
    };
    let mut catalog = Catalog::default();
    catalog.merge_trade_data(GameVersion::Poe1, en, ja).unwrap();
    let hits = faustx_data::CrossLocaleIndex::new(&catalog).lookup(&faustx_data::LookupRequest {
        query: "荒廃したマップ".into(),
        ..faustx_data::LookupRequest::default()
    });
    let query = query_from_lookup_hit(&hits[0], &catalog).unwrap();
    let payload = query.to_official_payload(&catalog);
    assert_eq!(
        payload["query"]["type"],
        json!({"option": "10021", "discriminator": "blighted"}),
    );
    assert_eq!(
        query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
        official_trade_query_url(GameVersion::Poe1, Locale::Ja, "Standard", &payload),
    );
}

#[test]
fn browser_links_use_japanese_selectors_and_preserve_filters_for_both_games() {
    let mut catalog = Catalog::builtin_seed();
    for item in &mut catalog.items {
        if item.name.en == "Headhunter" {
            item.discriminator = Some("variant".into());
        }
    }
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
    query.min_item_level = Some(84);
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        query.game = game;
        let ring = match game {
            GameVersion::Poe1 => "二つ石の指輪",
            GameVersion::Poe2 => "ツーストーンリング",
        };
        let (mageblood_base, headhunter_base) = match game {
            GameVersion::Poe1 => (
                ("Heavy Belt", "ヘビーベルト"),
                ("Leather Belt", "革のベルト"),
            ),
            GameVersion::Poe2 => (
                ("Utility Belt", "実用的なベルト"),
                ("Heavy Belt", "ヘビーベルト"),
            ),
        };
        for (english, selectors_en, selectors_ja) in [
            (
                "Two-Stone Ring",
                json!({"type": "Two-Stone Ring"}),
                json!({"type": ring}),
            ),
            (
                "Mageblood",
                json!({"name": "Mageblood", "type": mageblood_base.0}),
                json!({"name": "メイジブラッド", "type": mageblood_base.1}),
            ),
            (
                "Headhunter",
                json!({
                    "name": {"option": "Headhunter", "discriminator": "variant"},
                    "type": {"option": headhunter_base.0, "discriminator": "variant"},
                }),
                json!({
                    "name": {"option": "ヘッドハンター", "discriminator": "variant"},
                    "type": {"option": headhunter_base.1, "discriminator": "variant"},
                }),
            ),
        ] {
            let item = catalog
                .items
                .iter()
                .find(|entry| entry.game == game && entry.name.en == english)
                .unwrap();
            query.item_identity = Some(item.id.clone());
            let mut expected = query.to_official_payload(&catalog);
            for key in ["name", "type"] {
                assert_eq!(expected["query"].get(key), selectors_en.get(key));
            }
            assert_eq!(
                query.official_browser_url(&catalog, Locale::En, "A/B League", None),
                official_trade_query_url(game, Locale::En, "A/B League", &expected),
            );
            expected["query"]
                .as_object_mut()
                .unwrap()
                .extend(selectors_ja.as_object().unwrap().clone());
            assert_eq!(
                query.official_browser_url(&catalog, Locale::Ja, "A/B League", Some("www-id")),
                official_trade_query_url(game, Locale::Ja, "A/B League", &expected),
            );
        }
        let currency = catalog
            .currencies
            .iter()
            .find(|entry| entry.game == game && entry.name.en == "Chaos Orb")
            .unwrap();
        query.item_identity = Some(currency.id.clone());
        let mut expected = query.to_official_payload(&catalog);
        expected["query"]["type"] = json!("カオスオーブ");
        assert_eq!(
            query.official_browser_url(&catalog, Locale::Ja, "Standard", Some("www-id")),
            official_trade_query_url(game, Locale::Ja, "Standard", &expected),
        );
    }
}

#[test]
fn browser_links_choose_host_by_id_and_translation_availability() {
    let mut catalog = Catalog::builtin_seed();
    let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
    query.category = Some("accessory.belt".into());
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        query.game = game;
        query.item_identity = None;
        query.base_type = None;
        let payload = query.to_official_payload(&catalog);
        assert_eq!(
            query.official_browser_url(&catalog, Locale::Ja, "Standard", Some("www-id")),
            official_trade_query_url(game, Locale::Ja, "Standard", &payload),
        );
        let item = catalog
            .items
            .iter_mut()
            .find(|entry| entry.game == game && entry.name.en == "Headhunter")
            .unwrap();
        item.name.ja.clear();
        for (identity, base_type) in [
            (Some(item.id.clone()), None),
            (None, Some("An Uncatalogued Belt".into())),
        ] {
            query.item_identity = identity;
            query.base_type = base_type;
            let payload = query.to_official_payload(&catalog);
            for locale in [Locale::Ja, Locale::En] {
                assert_eq!(
                    query.official_browser_url(&catalog, locale, "Standard", Some("www-id")),
                    official_trade_url(game, Locale::En, "Standard", "www-id"),
                );
                for id in [None, Some("")] {
                    assert_eq!(
                        query.official_browser_url(&catalog, locale, "Standard", id),
                        official_trade_query_url(game, Locale::En, "Standard", &payload),
                    );
                }
            }
        }
    }
}

#[test]
fn browser_links_keep_both_english_selectors_if_a_unique_translation_is_missing() {
    let mut catalog = Catalog::builtin_seed();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let item = catalog
            .items
            .iter_mut()
            .find(|entry| entry.game == game && entry.name.en == "Headhunter")
            .unwrap();
        item.discriminator = Some("variant".into());
        let original = item.clone();
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
        query.game = game;
        query.item_identity = Some(original.id.clone());
        let expected = query.to_official_payload(&catalog);

        for missing_name in [true, false] {
            let item = catalog
                .items
                .iter_mut()
                .find(|item| item.id == original.id && item.game == game)
                .unwrap();
            *item = original.clone();
            if missing_name {
                item.name.ja.clear();
            } else {
                item.base_type.as_mut().unwrap().ja.clear();
            }
            assert_eq!(
                query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
                official_trade_query_url(game, Locale::En, "Standard", &expected),
            );
        }
    }
}

#[test]
fn uncatalogued_english_unique_keeps_both_selectors_and_localizes_them_together() {
    let item = crate::parse_item_text(
        "Item Class: Belts\nRarity: Unique\nHeadhunter\nLeather Belt",
        &Catalog::default(),
        Some(GameVersion::Poe1),
    )
    .unwrap();
    let mut query = build_trade_query(&item, &QueryOptions::default());
    assert!(query.item_identity.is_none());
    assert_eq!(query.name.as_deref(), Some("Headhunter"));
    assert_eq!(query.base_type.as_deref(), Some("Leather Belt"));

    let catalog = Catalog::builtin_seed();
    let mut expected = query.to_official_payload(&catalog);
    assert_eq!(expected["query"]["name"], "Headhunter");
    assert_eq!(expected["query"]["type"], "Leather Belt");
    expected["query"]["name"] = json!("ヘッドハンター");
    expected["query"]["type"] = json!("革のベルト");
    assert_eq!(
        query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
        official_trade_query_url(query.game, Locale::Ja, "Standard", &expected),
    );

    query.base_type = Some("An Uncatalogued Belt".into());
    assert_eq!(
        query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
        official_trade_query_url(
            query.game,
            Locale::En,
            "Standard",
            &query.to_official_payload(&catalog),
        ),
    );
}

#[test]
fn uncatalogued_japanese_unique_uses_the_japanese_trade_host_for_both_selectors() {
    let catalog = Catalog::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let text = "アイテムクラス: 指輪\nレアリティ: ユニーク\nアンドヴァリアス\n金の指輪";
        let item = crate::parse_item_text(text, &catalog, Some(game)).unwrap();
        let query = build_trade_query(&item, &QueryOptions::default());
        let payload = query.to_official_payload(&catalog);
        assert_eq!(payload["query"]["name"], "アンドヴァリアス");
        assert_eq!(payload["query"]["type"], "金の指輪");
        assert_eq!(query.official_payload_locale(), Locale::Ja);
        assert_eq!(
            query.official_browser_url(&catalog, Locale::En, "Standard", None),
            official_trade_query_url(game, Locale::Ja, "Standard", &payload),
        );
        let broad = build_trade_query(
            &item,
            &QueryOptions {
                match_base_type: false,
                ..QueryOptions::default()
            },
        );
        assert!(broad.name.is_none() && broad.base_type.is_none());
        let unknown = crate::parse_item_text(
            "アイテムクラス: 指輪\nレアリティ: ユニーク\n金の指輪\n--------\n未鑑定",
            &catalog,
            Some(game),
        )
        .unwrap();
        let query = build_trade_query(&unknown, &QueryOptions::default());
        assert!(query.name.is_none());
        assert_eq!(query.base_type.as_deref(), Some("金の指輪"));
    }
}
