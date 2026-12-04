use faustx_data::Catalog;

use crate::{
    GameVersion, Locale, ParsedItem, QueryOptions, SavedAppraisal, TradeQuery, VisceraGrade,
    build_trade_query, parse_item_text, query::official_trade_query_url,
};

#[test]
fn unpaired_viscera_use_the_copied_base_and_slot_in_trade_queries() {
    let catalog = Catalog::default();
    for (header, name, base, slots, locale) in [
        (
            "アイテムクラス: 臓器",
            "テンプラーの旗（上級）",
            "テンプラーの旗",
            ["頭部", "腕", "胴体", "脚"],
            Locale::Ja,
        ),
        (
            "Item Class: Viscera",
            "Greater Templar Banner",
            "Templar Banner",
            ["Head", "Upper Limb", "Torso", "Lower Limb"],
            Locale::En,
        ),
    ] {
        for (slot, category) in
            slots
                .into_iter()
                .zip(["viscera.head", "viscera.arm", "viscera.body", "viscera.leg"])
        {
            let text = format!("{header}\n{name}\n--------\n{slot}");
            let item = parse_item_text(&text, &catalog, None).unwrap();
            assert!(item.item_identity.is_none());
            let query = build_trade_query(&item, &QueryOptions::default());
            assert_eq!(query.base_type.as_deref(), Some(base));
            assert_eq!(query.viscera_grade, Some(VisceraGrade::Greater));
            assert_eq!(query.official_payload_locale(), locale);
            let payload = query.to_official_payload(&catalog);
            assert_eq!(payload["query"]["type"], base);
            assert_eq!(
                payload["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
                category
            );
            assert!(payload["query"]["filters"]["misc_filters"].is_null());
            assert_eq!(
                query.official_browser_url(&catalog, Locale::En, "Standard", None),
                official_trade_query_url(GameVersion::Poe1, locale, "Standard", &payload)
            );
            let by_slot = build_trade_query(
                &item,
                &QueryOptions {
                    match_base_type: false,
                    ..QueryOptions::default()
                },
            );
            assert!(by_slot.base_type.is_none());
            assert_eq!(by_slot.category, query.category);
            assert_eq!(by_slot.viscera_grade, query.viscera_grade);
        }
    }
}

#[test]
fn viscera_grade_survives_saved_appraisal_and_structured_restore() {
    let catalog = Catalog::default();
    let item = parse_item_text(
        "アイテムクラス: 臓器\nテンプラーの旗 (下級)\n--------\n胴体",
        &catalog,
        None,
    )
    .unwrap();
    let query = build_trade_query(&item, &QueryOptions::default());
    let query: TradeQuery = serde_json::from_value(serde_json::to_value(query).unwrap()).unwrap();
    let restored =
        SavedAppraisal::restore(&query, "テンプラーの旗 (低級)", None, Some(&catalog)).unwrap();
    assert_eq!(restored.item.source_locale, Locale::Ja);
    assert_eq!(restored.item.viscera_grade, Some(VisceraGrade::Lesser));
    assert_eq!(restored.item.viscera_slot(), item.viscera_slot());
    let saved: SavedAppraisal =
        serde_json::from_value(serde_json::to_value(restored).unwrap()).unwrap();
    assert_eq!(saved.options.viscera_grade, Some(VisceraGrade::Lesser));
    assert_eq!(saved.build_query(), query);

    let query: TradeQuery = serde_json::from_str(super::OLD_QUERY).unwrap();
    assert!(query.viscera_grade.is_none());
    assert!(
        serde_json::to_value(&query)
            .unwrap()
            .get("viscera_grade")
            .is_none()
    );
    let saved = SavedAppraisal::restore(&query, "Old search", None, Some(&catalog)).unwrap();
    let old = serde_json::to_value(&saved).unwrap();
    assert!(old["item"].get("viscera_grade").is_none());
    assert!(old["options"].get("viscera_grade").is_none());
    let restored: SavedAppraisal = serde_json::from_value(old).unwrap();
    assert_eq!(restored, saved);
    let old_item: ParsedItem =
        serde_json::from_value(serde_json::to_value(restored.item).unwrap()).unwrap();
    assert!(old_item.viscera_grade.is_none());
}
