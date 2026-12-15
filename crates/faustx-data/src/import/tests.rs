use super::*;

#[test]
fn poe1_new_currency_fallbacks_fill_untranslated_static_data_and_keep_official_names()
-> serde_json::Result<()> {
    let en: Response<StaticEntry> = serde_json::from_str(
        r#"{"result":[{"id":"Currency","entries":[
            {"id":"primordial-exalted-orb","text":"Primordial Exalted Orb"},
            {"id":"originators-exalted-orb","text":"Originator's Exalted Orb"}
        ]}]}"#,
    )?;
    let ja: Response<StaticEntry> = serde_json::from_str(
        r#"{"result":[{"id":"Currency","entries":[
            {"id":"primordial-exalted-orb","text":""},
            {"id":"originators-exalted-orb","text":"Originator's Exalted Orb"}
        ]}]}"#,
    )?;
    let poe1 = import_currencies(GameVersion::Poe1, &en, &ja);
    assert_eq!(poe1[0].name.ja, "原初の高貴なオーブ");
    assert_eq!(poe1[1].name.ja, "オリジネーターの高貴なオーブ");
    let names = static_translations(GameVersion::Poe1, &en, &ja);
    for entry in &poe1 {
        assert_eq!(
            names.get(entry.name.en.as_str()),
            Some(&Some(entry.name.ja.as_str()))
        );
    }

    let poe2 = import_currencies(GameVersion::Poe2, &en, &ja);
    assert_eq!(poe2[0].name.ja, "");
    assert_eq!(poe2[1].name.ja, poe2[1].name.en);
    assert_eq!(static_translations(GameVersion::Poe2, &en, &ja).len(), 1);

    let official: Response<StaticEntry> = serde_json::from_str(
        r#"{"result":[{"id":"Currency","entries":[
            {"id":"primordial-exalted-orb","text":"公式の原初オーブ"},
            {"id":"originators-exalted-orb","text":"公式の創始者オーブ"}
        ]}]}"#,
    )?;
    let imported = import_currencies(GameVersion::Poe1, &en, &official);
    assert_eq!(imported[0].name.ja, "公式の原初オーブ");
    assert_eq!(imported[1].name.ja, "公式の創始者オーブ");
    let names = static_translations(GameVersion::Poe1, &en, &official);
    for entry in &imported {
        assert_eq!(
            names.get(entry.name.en.as_str()),
            Some(&Some(entry.name.ja.as_str()))
        );
    }
    Ok(())
}

#[test]
fn imports_currency_icon_and_accepts_catalogs_without_it() -> serde_json::Result<()> {
    let static_data: Response<StaticEntry> = serde_json::from_str(
        r#"{"result":[{"id":"Currency","entries":[{"id":"alchemy","text":"Orb of Alchemy","image":"/gen/image/token/Alchemy.png"}]}]}"#,
    )?;
    let imported = import_currencies(GameVersion::Poe1, &static_data, &static_data);
    assert_eq!(imported[0].category.as_deref(), Some("Currency"));
    assert_eq!(
        imported[0].icon_path.as_deref(),
        Some("/gen/image/token/Alchemy.png")
    );

    let mut json = serde_json::to_value(&imported[0])?;
    let object = json.as_object_mut().expect("serialized currency record");
    assert!(object.remove("icon_path").is_some());
    assert!(object.remove("category").is_some());
    let older: CurrencyEntry = serde_json::from_value(json)?;
    assert_eq!(older.icon_path, None);
    assert_eq!(older.category, None);
    assert!(serde_json::to_value(&older)?.get("icon_path").is_none());
    assert!(serde_json::to_value(&older)?.get("category").is_none());
    let mut merged = older.clone();
    merge_currency(&mut merged, imported[0].clone());
    merge_currency(&mut merged, older);
    assert_eq!(merged.icon_path, imported[0].icon_path);
    assert_eq!(merged.category, imported[0].category);
    let mut recategorized = imported[0].clone();
    recategorized.category = Some("Legacy".into());
    merge_currency(&mut merged, recategorized);
    assert_eq!(merged.category.as_deref(), Some("Legacy"));
    Ok(())
}

#[test]
fn imports_static_exchange_groups_without_matching_item_names() -> serde_json::Result<()> {
    for (game, included, excluded) in [
        (
            GameVersion::Poe1,
            &[
                ("Cards", "The Doctor"),
                ("Fragments", "Crimson Thread"),
                ("Fragments", "Sacrifice at Midnight"),
                ("Fragments", "Cosmic Astrolabe"),
                ("Fragments", "Allflame Ember of the Wildwood"),
                ("DeliriumOrbs", "Fine Delirium Orb"),
                ("Runegrafts", "Runegraft of the Warp"),
                ("Keepers", "Wombgift"),
                ("FuturePoE1Group", "Future Item"),
            ][..],
            &[
                "Sanctum",
                "Heist",
                "Beasts",
                "MapKey",
                "MapsSpecial",
                "MapsUnique",
                "Misc",
            ][..],
        ),
        (
            GameVersion::Poe2,
            &[
                ("UncutGems", "Uncut Skill Gem (Level 20)"),
                ("LineageSupportGems", "Lineage Support"),
                ("Fragments", "Ancient Crisis Fragment"),
                ("Expedition", "Exotic Coinage"),
                ("Delirium", "Simulacrum"),
                ("FuturePoE2Group", "Future Item"),
            ][..],
            &["Waystones", "Misc"][..],
        ),
    ] {
        let groups = included
            .iter()
            .map(|&(group, name)| (group, name))
            .chain(excluded.iter().map(|&group| (group, group)))
            .map(|(group, name)| {
                serde_json::json!({
                    "id": group,
                    "entries": [
                        {"id": name, "text": name},
                        {"id": "sep", "text": "Separator"},
                        {"id": "", "text": "Missing ID"},
                        {"id": "missing-name", "text": ""}
                    ]
                })
            })
            .collect::<Vec<_>>();
        let data = serde_json::from_value(serde_json::json!({"result": groups}))?;
        let imported = import_currencies(game, &data, &data);
        assert_eq!(
            imported
                .iter()
                .map(|entry| (
                    entry.category.as_deref().unwrap_or_default(),
                    entry.name.en.as_str()
                ))
                .collect::<Vec<_>>(),
            included
        );
    }
    Ok(())
}

#[test]
fn joins_both_games_uses_ids_and_preserves_seed_metadata() {
    let en = TradeData {
        items: r#"{"result":[{"id":"accessory","entries":[{"type":"Leather Belt","name":"Headhunter","flags":{"unique":true}}]},{"id":"gem","entries":[{"id":"skill-a","type":"Skill A"},{"id":"skill-b","type":"Skill B"}]}]}"#,
        stats: r##"{"result":[{"id":"rune","entries":[{"id":"rune.stat_1","text":"# to Strength","type":"augment"}]}]}"##,
        static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"chaos","text":"Chaos Orb"},{"id":"sep"}]}]}"#,
    };
    let ja = TradeData {
        items: r#"{"result":[{"id":"gem","entries":[{"id":"skill-b","type":"スキルB"},{"id":"skill-a","type":"スキルA"}]},{"id":"accessory","entries":[{"type":"革のベルト","name":"ヘッドハンター","flags":{"unique":true}}]}]}"#,
        stats: r#"{"result":[{"id":"rune","entries":[{"id":"rune.stat_1","text":"筋力 #"}]}]}"#,
        static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"chaos","text":"カオスオーブ"}]}]}"#,
    };
    let mut catalog = Catalog::builtin_seed();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let report = catalog.merge_trade_data(game, en, ja).unwrap();
        assert_eq!(
            report,
            ImportReport {
                items: 3,
                stats: 1,
                currencies: 1,
                unpaired_items: 0
            }
        );
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.game == game && item.id == "skill-a" && item.name.ja == "スキルA")
        );
        assert!(catalog.stats.iter().any(|stat| stat.game == game
            && stat.kind == StatKind::Rune
            && stat.template.ja == "筋力 #"));
    }
    assert!(
        catalog
            .currencies
            .iter()
            .filter(|currency| currency.id == "chaos")
            .all(|currency| !currency.metadata_id.is_empty())
    );
    assert!(
        catalog
            .items
            .iter()
            .any(|item| item.category == "accessory.belt" && item.name.en == "Headhunter")
    );
}

fn join_items(en: &str, ja: &str, en_static: &str, ja_static: &str) -> (Catalog, usize) {
    join_for_game(GameVersion::Poe1, en, ja, en_static, ja_static)
}

fn join_for_game(
    game: GameVersion,
    en: &str,
    ja: &str,
    en_static: &str,
    ja_static: &str,
) -> (Catalog, usize) {
    let mut catalog = Catalog::default();
    let report = catalog
        .merge_trade_data(
            game,
            TradeData {
                items: en,
                static_data: en_static,
                stats: EMPTY,
            },
            TradeData {
                items: ja,
                static_data: ja_static,
                stats: EMPTY,
            },
        )
        .unwrap();
    (catalog, report.unpaired_items)
}

const EMPTY: &str = r#"{"result":[]}"#;

#[test]
fn sync_replaces_numeric_labels_in_old_catalog_and_preserves_ids() {
    let legacy = r#"{"result":[
        {"id":"currency","entries":[{"type":"10021","disc":"scrying_orb"}]},
        {"id":"map","entries":[{"type":"10021","disc":"blighted"},{"type":"10021","disc":"uberblighted"}]}
    ]}"#;
    let en = r#"{"result":[
        {"id":"currency","entries":[{"type":"10021","text":"Scrying Orb (Strand)","disc":"scrying_orb"}]},
        {"id":"map","entries":[
            {"type":"10021","text":"Blighted Map (Strand)","disc":"blighted"},
            {"type":"10021","text":"Blight-ravaged Map (Strand)","disc":"uberblighted"}
        ]}
    ]}"#;
    let ja = r#"{"result":[
        {"id":"map","entries":[
            {"type":"10021","text":"荒廃に侵されたマップ (海岸)","disc":"uberblighted"},
            {"type":"10021","text":"荒廃したマップ (海岸)","disc":"blighted"}
        ]},
        {"id":"currency","entries":[{"type":"10021","text":"占術のオーブ (海岸)","disc":"scrying_orb"}]}
    ]}"#;
    let (old_catalog, _) = join_items(legacy, legacy, EMPTY, EMPTY);
    let mut old_json = serde_json::to_value(&old_catalog).unwrap();
    for row in old_json["items"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("trade_type");
    }
    let mut catalog = Catalog::read_json(old_json.to_string().as_bytes()).unwrap();

    let data = |items| TradeData {
        items,
        stats: EMPTY,
        static_data: EMPTY,
    };
    let report = catalog
        .merge_trade_data(GameVersion::Poe1, data(en), data(ja))
        .unwrap();
    assert_eq!(report.unpaired_items, 0);
    assert_eq!(catalog.items.len(), 3);
    let index = crate::CrossLocaleIndex::new(&catalog);
    for (group, disc, en, ja) in [
        (
            "currency",
            "scrying_orb",
            "Scrying Orb (Strand)",
            "占術のオーブ (海岸)",
        ),
        (
            "map",
            "blighted",
            "Blighted Map (Strand)",
            "荒廃したマップ (海岸)",
        ),
        (
            "map",
            "uberblighted",
            "Blight-ravaged Map (Strand)",
            "荒廃に侵されたマップ (海岸)",
        ),
    ] {
        let id = format!("{group}:5:10021:0::{disc}");
        let row = catalog.items.iter().find(|row| row.id == id).unwrap();
        assert_eq!(row.trade_type.as_deref(), Some("10021"));
        assert_eq!(row.discriminator.as_deref(), Some(disc));
        let name = LocalizedText::new(ja, en);
        assert_eq!(row.name, name);
        for query in [en, ja] {
            let hits = index.lookup(&crate::LookupRequest {
                query: query.into(),
                ..crate::LookupRequest::default()
            });
            assert!(hits.iter().any(|hit| hit.id == id && hit.text == name));
        }
    }
    assert_eq!(
        index.lookup(&crate::LookupRequest {
            query: "10021".into(),
            ..crate::LookupRequest::default()
        }),
        []
    );
    let mut saved = Vec::new();
    catalog.write_json(&mut saved).unwrap();
    assert_eq!(Catalog::read_json(saved.as_slice()).unwrap(), catalog);
}

#[test]
fn uses_text_only_for_unnamed_numeric_types_with_labels() {
    let items = r#"{"result":[{"id":"map","entries":[
        {"type":"Strand","text":"Map (Strand)"},
        {"type":"10021","name":"Unique Strand","text":"Map (Strand)"},
        {"type":"12635","text":" "},
        {"type":"","text":"Empty type"}
    ]}]}"#;
    let (catalog, missed) = join_items(items, items, EMPTY, EMPTY);
    assert_eq!(missed, 0);
    assert_eq!(
        catalog
            .items
            .iter()
            .map(|row| row.name.en.as_str())
            .collect::<Vec<_>>(),
        ["Strand", "Unique Strand", "12635", ""],
    );
}

#[test]
fn matches_static_ids_without_sliding_over_missing_or_reordered_cards() {
    let en = r#"{"result":[{"id":"card","entries":[{"type":"First"},{"type":"Second"},{"type":"Missing"},{"type":"Mystery"}]}]}"#;
    let ja = r#"{"result":[{"id":"card","entries":[{"type":"二番目"},{"type":"最初"},{"type":"別のカード"}]}]}"#;
    let en_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"First"},{"id":"2","text":"Second"},{"id":"3","text":"Missing"}]}]}"#;
    let ja_static = r#"{"result":[{"id":"Cards","entries":[{"id":"3","text":"欠落"},{"id":"2","text":"二番目"},{"id":"1","text":"最初"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, en_static, ja_static);
    assert_eq!(missed, 2);
    assert_eq!(
        catalog
            .items
            .iter()
            .map(|row| row.name.ja.as_str())
            .collect::<Vec<_>>(),
        ["最初", "二番目", "", ""],
    );
}

#[test]
fn recovers_unique_variants_and_aligned_base_runs_across_a_gap() {
    let en = r#"{"result":[{"id":"armour","entries":[{"type":"Head"},{"type":"Gloves"},{"type":"Body"},{"type":"Extra"},{"type":"Shield"},{"type":"Head","name":"A"},{"type":"Body","name":"A","disc":"legacy"},{"type":"Shield","name":"B"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[{"type":"兜"},{"type":"手袋"},{"type":"鎧"},{"type":"盾"},{"type":"兜","name":"甲"},{"type":"鎧","name":"甲","disc":"legacy"},{"type":"盾","name":"乙"}]}]}"#;
    let en_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"A"}]}]}"#;
    let ja_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"甲"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, en_static, ja_static);
    assert_eq!(missed, 1);
    assert_eq!(
        catalog
            .items
            .iter()
            .map(|row| row.name.ja.as_str())
            .collect::<Vec<_>>(),
        ["兜", "手袋", "鎧", "", "盾", "甲", "甲", "乙"],
    );
    assert_eq!(catalog.items[6].discriminator.as_deref(), Some("legacy"));
    assert_eq!(catalog.items[6].base_type.as_ref().unwrap().ja, "鎧");
}

#[test]
fn declines_ambiguous_ids_static_translations_and_variant_shapes() {
    let en = r#"{"result":[{"id":"gem","entries":[{"id":"duplicate","type":"Gem"},{"type":"Other","disc":"old"}]},{"id":"card","entries":[{"type":"A"},{"type":"B"}]}]}"#;
    let ja = r#"{"result":[{"id":"gem","entries":[{"id":"duplicate","type":"同じID"},{"id":"duplicate","type":"異なるジェム"},{"type":"その他","disc":"new"}]},{"id":"card","entries":[{"type":"甲"},{"type":"乙"}]}]}"#;
    let en_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"A"},{"id":"2","text":"A"},{"id":"3","text":"B"}]}]}"#;
    let ja_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"甲"},{"id":"2","text":"乙"},{"id":"3","text":"甲"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, en_static, ja_static);
    assert_eq!(missed, 4);
    assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));
}

#[test]
fn reordered_uniques_with_same_discriminator_require_pairing_evidence() {
    let en = r#"{"result":[{"id":"armour","entries":[{"type":"Helmet","name":"A","disc":"legacy"},{"type":"Gloves","name":"B","disc":"legacy"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[{"type":"手袋","name":"乙","disc":"legacy"},{"type":"兜","name":"甲","disc":"legacy"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 2);
    assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));

    let en_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"A"}]}]}"#;
    let ja_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"甲"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, en_static, ja_static);
    assert_eq!(missed, 0);
    assert_eq!(catalog.items[0].name.ja, "甲");
    assert_eq!(catalog.items[1].name.ja, "乙");
}

#[test]
fn shifted_unique_name_pattern_does_not_pair_despite_matching_counts_and_discs() {
    let en = r#"{"result":[{"id":"armour","entries":[{"type":"Helmet","name":"A"},{"type":"Gloves","name":"A"},{"type":"Body","name":"B"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[{"type":"手袋","name":"乙"},{"type":"鎧","name":"甲"},{"type":"兜","name":"甲"}]}]}"#;
    let (catalog, missed) = join_items(en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 3);
    assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));
}

#[test]
fn poe2_localizes_a_missing_base_even_when_group_totals_match() {
    let en = r#"{"result":[{"id":"weapon","entries":[
        {"type":"Basket Trap"},{"type":"Clay Trap"},{"type":"Urn Trap"},
        {"type":"Arced Blade"},{"type":"Flourished Longsword"},{"type":"Saw Blade"},
        {"type":"Arming Longsword"}]}]}"#;
    let ja = r#"{"result":[{"id":"weapon","entries":[
        {"type":"籠のトラップ"},{"type":"粘土のトラップ"},{"type":"壺のトラップ"},
        {"type":"アークドブレード"},{"type":"ソーブレード"},{"type":"アーミングロングソード"},
        {"type":"ソーブレード","name":"別のユニーク"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 1);
    assert_eq!(
        catalog
            .items
            .iter()
            .map(|item| item.name.ja.as_str())
            .collect::<Vec<_>>(),
        [
            "籠のトラップ",
            "粘土のトラップ",
            "壺のトラップ",
            "アークドブレード",
            "",
            "ソーブレード",
            "アーミングロングソード"
        ],
    );
    assert_eq!(join_items(en, ja, EMPTY, EMPTY).1, 7);
}

#[test]
fn poe2_pairs_shields_after_a_gap_and_resolves_aegis_by_base() {
    let en = r#"{"result":[{"id":"armour","entries":[
        {"type":"Missing Buckler"},{"type":"Splintered Tower Shield"},
        {"type":"Ancestor Tower Shield"},{"type":"Hardwood Targe"},
        {"type":"Blazon Crest Shield"},{"type":"Deified Crest Shield"},
        {"type":"Deified Crest Shield","name":"Aegis Aurora"},
        {"type":"Hardwood Targe","name":"Test Unique"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[
        {"type":"割れたタワーシールド"},{"type":"祖先のタワーシールド"},
        {"type":"堅木のタージ"},{"type":"家紋のクレストシールド"},
        {"type":"神聖なクレストシールド"},{"type":"堅木のタージ","name":"テスト"},
        {"type":"神聖なクレストシールド","name":"イージス・オーロラ"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 1);
    assert_eq!(catalog.items[0].name.ja, "");
    assert_eq!(catalog.items[2].name.ja, "祖先のタワーシールド");
    assert_eq!(catalog.items[3].name.ja, "堅木のタージ");
    assert_eq!(catalog.items[6].name.ja, "イージス・オーロラ");
    assert_eq!(
        catalog.items[6].base_type.as_ref().unwrap().ja,
        "神聖なクレストシールド"
    );
}

#[test]
fn poe2_skips_shifted_variants_and_preserves_an_unresolved_gem() {
    let en = r#"{"result":[{"id":"armour","entries":[
        {"type":"Boots"},{"type":"Runeforged Boots"},{"type":"Hunter Hood"}]},
        {"id":"gem","entries":[{"type":"Heavy Projectiles I"},
        {"type":"Heavy Projectiles II"},{"type":"Deep Cuts I"},{"type":"Deep Cuts II"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[
        {"type":"ルーンフォージのブーツ"},{"type":"ブーツ"},{"type":"狩人のフード"}]},
        {"id":"gem","entries":[{"type":"重量投射物 I"},{"type":"重出血 I"},{"type":"重出血 II"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 3);
    assert_eq!(
        catalog
            .items
            .iter()
            .map(|item| item.name.ja.as_str())
            .collect::<Vec<_>>(),
        [
            "",
            "",
            "狩人のフード",
            "重量投射物 I",
            "",
            "重出血 I",
            "重出血 II"
        ]
    );
}

#[test]
fn poe2_uses_confirmed_variant_names_on_shared_bases_in_any_order() {
    let en = r#"{"result":[{"id":"accessory","entries":[
        {"type":"Utility Belt"},{"type":"Linen Belt"},{"type":"Plate Belt"},
        {"type":"Linen Belt","name":"Midnight Braid"},{"type":"Linen Belt","name":"Other"},
        {"type":"Utility Belt","name":"Midnight Braid","disc":"legacy"},
        {"type":"Plate Belt","name":"A"},{"type":"Plate Belt","name":"B"}]}]}"#;
    let ja = r#"{"result":[{"id":"accessory","entries":[
        {"type":"実用的なベルト"},{"type":"リネンのベルト"},{"type":"プレートベルト"},
        {"type":"プレートベルト","name":"乙"},{"type":"プレートベルト","name":"甲"},
        {"type":"実用的なベルト","name":"真夜中の組紐","disc":"legacy"},
        {"type":"リネンのベルト","name":"その他"},{"type":"リネンのベルト","name":"真夜中の組紐"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 2);
    assert_eq!(catalog.items[3].name.ja, "真夜中の組紐");
    assert_eq!(
        catalog.items[3].base_type.as_ref().unwrap().ja,
        "リネンのベルト"
    );
    assert_eq!(catalog.items[4].name.ja, "その他");
    assert_eq!(catalog.items[5].name.ja, "真夜中の組紐");
    assert!(
        catalog.items[6..]
            .iter()
            .all(|item| item.name.ja.is_empty())
    );
}

#[test]
fn poe2_rejects_conflicting_unique_names_and_unmatched_ids() {
    let en = r#"{"result":[{"id":"weapon","entries":[
        {"type":"Glass Shank"},{"type":"Bow"},{"type":"Staff"},
        {"type":"Glass Shank","name":"Same"},{"type":"Bow","name":"Same"},
        {"type":"Staff","name":"Special","id":"one"}]}]}"#;
    let ja = r#"{"result":[{"id":"weapon","entries":[
        {"type":"ガラスの短剣"},{"type":"弓"},{"type":"杖"},
        {"type":"弓","name":"乙"},{"type":"ガラスの短剣","name":"甲"},
        {"type":"杖","name":"特別","id":"two"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 3);
    assert!(
        catalog.items[3..]
            .iter()
            .all(|item| item.name.ja.is_empty())
    );
}

#[test]
fn poe2_pairs_verified_uniques_without_guessing_ambiguous_bases() {
    let en = r#"{"result":[{"id":"accessory","entries":[
        {"type":"Plate Belt","name":"Goregirdle"},{"type":"Plate Belt","name":"Molten Tenet"}]},
        {"id":"armour","entries":[
        {"type":"Vagabond Armour"},{"type":"Wanderer Armour"},{"type":"Studded Boots"},
        {"type":"Rusted Greathelm","name":"Horns of Brynden"},
        {"type":"Runemastered Rusted Greathelm","name":"Horns of Brynden"},
        {"type":"Rusted Greathelm","name":"Wings of Caelyn"},
        {"type":"Runemastered Rusted Greathelm","name":"Wings of Caelyn"},
        {"type":"Vagabond Armour","name":"Irongrasp","disc":"legacy"},
        {"type":"Runemastered Vagabond Armour","name":"Irongrasp","disc":"legacy"},
        {"type":"Studded Boots","name":"Thunderstep"}]}]}"#;
    let ja = r#"{"result":[{"id":"accessory","entries":[
        {"type":"プレートベルト","name":"モルテンテネット"},{"type":"プレートベルト","name":"ゴアガードル"}]},
        {"id":"armour","entries":[
        {"type":"放浪者の鎧"},{"type":"スタッドブーツ"},{"type":"鋲付きのブーツ"},
        {"type":"スタッドブーツ","name":"サンダーステップ"},
        {"type":"ルーンマスターの放浪者の鎧","name":"アイアングラスプ","disc":"legacy"},
        {"type":"放浪者の鎧","name":"アイアングラスプ","disc":"legacy"},
        {"type":"錆びたグレートヘルム","name":"ケイリンの翼"},
        {"type":"ルーンマスターの錆びたグレートヘルム","name":"ケイリンの翼"},
        {"type":"ルーンマスターの錆びたグレートヘルム","name":"ブリンデンの角笛"},
        {"type":"錆びたグレートヘルム","name":"ブリンデンの角笛"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 7);
    for (index, name, base) in [
        (1, "モルテンテネット", "プレートベルト"),
        (5, "ブリンデンの角笛", "錆びたグレートヘルム"),
        (
            6,
            "ブリンデンの角笛",
            "ルーンマスターの錆びたグレートヘルム",
        ),
        (9, "アイアングラスプ", "放浪者の鎧"),
        (11, "サンダーステップ", "スタッドブーツ"),
    ] {
        let item = &catalog.items[index];
        assert_eq!(item.name.ja, name);
        assert_eq!(item.base_type.as_ref().unwrap().ja, base);
    }
    assert!(
        catalog.items[2..5]
            .iter()
            .all(|item| item.name.ja.is_empty())
    );
    assert_eq!(join_items(en, ja, EMPTY, EMPTY).1, 12);
}

#[test]
fn poe2_verified_uniques_require_exact_unambiguous_trade_rows() {
    let en = r#"{"result":[{"id":"armour","entries":[
        {"type":"Studded Boots","name":"Thunderstep"},
        {"type":"Vagabond Armour","name":"Irongrasp","disc":"legacy"},
        {"type":"Rusted Greathelm","name":"Horns of Brynden"},
        {"type":"Runemastered Rusted Greathelm","name":"Horns of Brynden"}]}]}"#;
    let ja = r#"{"result":[{"id":"armour","entries":[
        {"type":"鋲付きのブーツ","name":"サンダーステップ"},
        {"type":"放浪者の鎧","name":"アイアングラスプ"},
        {"type":"錆びたグレートヘルム","name":"ブリンデンの角笛"},
        {"type":"錆びたグレートヘルム","name":"ブリンデンの角笛"},
        {"id":"different","type":"ルーンマスターの錆びたグレートヘルム","name":"ブリンデンの角笛"}]}]}"#;
    let (catalog, missed) = join_for_game(GameVersion::Poe2, en, ja, EMPTY, EMPTY);
    assert_eq!(missed, 4);
    assert!(catalog.items.iter().all(|item| item.name.ja.is_empty()));
}

#[test]
fn reports_unaligned_groups_and_never_partially_applies_bad_json() {
    let empty = r#"{"result":[]}"#;
    let en = TradeData {
        items: r#"{"result":[{"id":"armour","entries":[{"type":"Heavy Armour"},{"type":"Light Armour"}]}]}"#,
        stats: empty,
        static_data: empty,
    };
    let ja = TradeData {
        items: r#"{"result":[{"id":"armour","entries":[{"type":"軽装鎧"}]}]}"#,
        ..en
    };
    let mut catalog = Catalog::default();
    let report = catalog.merge_trade_data(GameVersion::Poe1, en, ja).unwrap();
    assert_eq!(report.unpaired_items, 2);
    assert!(catalog.items.iter().all(|item| item.name.ja.is_empty()));
    let before = catalog.clone();
    assert!(
        catalog
            .merge_trade_data(
                GameVersion::Poe2,
                en,
                TradeData {
                    stats: "invalid",
                    ..ja
                }
            )
            .is_err()
    );
    assert_eq!(catalog, before);
}
