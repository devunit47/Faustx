use faustx_core::{
    AppraisalConditions, AppraisalRows, FracturedFilter, GameVersion, ParsedItem, QueryOptions,
    RangeFilter, StatKind, build_trade_query, parse_item_text,
};
use faustx_data::{Catalog, LocalizedText, StatEntry};
use serde_json::json;

fn catalog(entries: &[(&str, StatKind, &str, &str)]) -> Catalog {
    Catalog {
        stats: entries
            .iter()
            .map(|&(id, kind, ja, en)| StatEntry {
                game: GameVersion::Poe2,
                stat_id: id.into(),
                kind,
                template: LocalizedText::new(ja, en),
                local_categories: vec![],
            })
            .collect(),
        ..Catalog::default()
    }
}

fn parse(catalog: &Catalog, text: &str) -> Result<ParsedItem, faustx_core::ParseError> {
    parse_item_text(text, catalog, Some(GameVersion::Poe2))
}

#[test]
fn dagger_keeps_detailed_rolls_without_inventing_trade_bounds() {
    let data = catalog(&[
        (
            "implicit.stat_435806025",
            StatKind::Implicit,
            "この武器による奇襲ヒットは穢れを付与する",
            "Ambushing Hits with this Weapon are Corrupting",
        ),
        (
            "explicit.stat_2530234429",
            StatKind::Explicit,
            "奇襲ヒットは穢れを付与する",
            "Ambushing Hits are Corrupting",
        ),
        (
            "fractured.stat_2530234429",
            StatKind::Fractured,
            "奇襲ヒットは穢れを付与する",
            "Ambushing Hits are Corrupting",
        ),
    ]);
    let text = "アイテムクラス: 短剣
レアリティ: レア
試験
儀式の短剣
--------
{ 暗黙モッド }
この武器による奇襲ヒットはヒット時に
与えたダメージの36(21-37)%と同量の穢れた血を付与する
--------
{ フラクチャー サフィックスモッド 「血の」 (ティア: 1) }
奇襲ヒットはダメージの31(30-50)%と同量の穢れた血を付与する";
    let item = parse(&data, text).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    let (implicit, fractured) = (&item.modifiers[0], &item.modifiers[1]);
    assert_eq!(implicit.raw_text.lines().count(), 2);
    assert_eq!(implicit.values, [36.0]);
    assert_eq!(implicit.roll_ranges, [Some((21.0, 37.0))]);
    assert_eq!(fractured.values, [31.0]);
    assert_eq!(fractured.tier, Some(1));
    assert_eq!(
        fractured.stat_id.as_deref(),
        Some("fractured.stat_2530234429")
    );
    for (fractured, id) in [
        (FracturedFilter::Any, "explicit.stat_2530234429"),
        (FracturedFilter::Yes, "fractured.stat_2530234429"),
    ] {
        let query = build_trade_query(
            &item,
            &QueryOptions {
                fractured,
                ..QueryOptions::default()
            },
        );
        let payload = query.to_official_payload(&data);
        assert_eq!(
            payload["query"]["stats"][0]["filters"],
            json!([{"id":id},{"id":"implicit.stat_435806025"}])
        );
    }
    let incomplete = text.replace("この武器による奇襲ヒットはヒット時に\n", "");
    assert!(!parse(&data, &incomplete).unwrap().modifiers[0].is_matched());
    let english = "Item Class: Daggers\nRarity: Rare\nTest\nRitual Dagger\n--------\n{ Implicit Modifier }\nAmbushing Hits with this Weapon inflict Corrupted Blood on\nHit equal to 36(21-37)% of Damage dealt\n--------\nAmbushing Hits inflict Corrupted Blood equal to 31(30-50)% of Damage";
    let item = parse(&data, english).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    assert_eq!(item.modifiers[0].stat_id, implicit.stat_id);
    assert_eq!(
        item.modifiers[1].stat_id.as_deref(),
        Some("explicit.stat_2530234429")
    );
}

#[test]
fn ritual_tablet_distinguishes_fixed_and_numeric_trade_templates() {
    let data = catalog(&[
        (
            "explicit.stat_120737942",
            StatKind::Explicit,
            "マップのリチュアルの祭壇は恩寵を追加で1回リロールできる",
            "Ritual Altars in Map allow rerolling Favours an additional time",
        ),
        (
            "explicit.stat_1276056105",
            StatKind::Explicit,
            "マップで見つかるゴールドが#%増加する (金貨の山)",
            "#% increased Gold found in Map (Gold Piles)",
        ),
    ]);
    let text = "アイテムクラス: 石板\nレアリティ: レア\n試験\nリチュアルの石板\n--------\nマップのリチュアルの祭壇は恩寵を追加で3(1-3)回リロールできる\nマップで見つかるゴールドが31(25-35)%追加する";
    let item = parse(&data, text).unwrap();
    assert_eq!(item.modifiers[0].values, [3.0]);
    assert_eq!(item.modifiers[0].trade_value(), None);
    assert_eq!(item.modifiers[1].trade_value(), Some(31.0));
    let conditions = AppraisalConditions {
        rows: Some(AppraisalRows {
            modifiers: vec![
                Some(RangeFilter {
                    min: Some(3.0),
                    max: None,
                }),
                Some(RangeFilter::default()),
            ],
            ..AppraisalRows::default()
        }),
        options: QueryOptions {
            min_margin: 0.0,
            ..QueryOptions::default()
        },
        ..AppraisalConditions::default()
    };
    let payload = conditions.build_query(&item).to_official_payload(&data);
    assert_eq!(
        payload["query"]["stats"][0]["filters"],
        json!([{"id":"explicit.stat_120737942"},{"id":"explicit.stat_1276056105","value":{"min":31.0}}])
    );
    let one = parse(&data, &text.replace("3(1-3)", "1")).unwrap();
    assert_eq!(one.modifiers[0].values, [] as [f64; 0]);
    assert!(one.modifiers[0].is_matched());
    let rolled = parse(&data, &text.replace("3(1-3)", "1(1-3)")).unwrap();
    assert_eq!(rolled.modifiers[0].values, [1.0]);
    assert_eq!(rolled.modifiers[0].roll_ranges, [Some((1.0, 3.0))]);
    let other = parse(
        &data,
        &text.replace("アイテムクラス: 石板", "アイテムクラス: 指輪"),
    )
    .unwrap();
    assert!(other.modifiers.iter().all(|m| !m.is_matched()));
}

#[test]
fn breach_tablet_matches_plural_uses_and_waves() {
    let data = catalog(&[
        (
            "implicit.stat_2219129443",
            StatKind::Implicit,
            "",
            "Adds an Otherworldy Breach to a Map \n# use remaining",
        ),
        (
            "explicit.stat_2734787892",
            StatKind::Explicit,
            "",
            "Breach Hives in Map have an additional wave of Hiveborn Monsters",
        ),
    ]);
    let item = parse(
        &data,
        "Item Class: Tablet\nRarity: Rare\nTest\nBreach Tablet\n--------\n{ Implicit Modifier }\nAdds an Otherworldy Breach to a Map\n5 uses remaining\n--------\nBreach Hives in Map have 5(2-5) additional waves of Hiveborn Monsters",
    ).unwrap();
    assert_eq!(item.modifiers.len(), 2);
    assert_eq!(item.modifiers[0].trade_value(), Some(5.0));
    assert_eq!(
        item.modifiers[1].stat_id.as_deref(),
        Some("explicit.stat_2734787892")
    );
    assert_eq!(item.modifiers[1].roll_ranges, [Some((2.0, 5.0))]);
    assert_eq!(item.modifiers[1].trade_value(), None);
}

#[test]
fn inverse_english_modifiers_preserve_the_preferred_direction() {
    let data = catalog(&[
        (
            "explicit.stat_2267564181",
            StatKind::Explicit,
            "",
            "Require # additional enemies to be Surrounded",
        ),
        (
            "explicit.stat_3695891184",
            StatKind::Explicit,
            "",
            "Gain # Life per enemy killed",
        ),
    ]);
    let text = "Item Class: Helmets\nRarity: Rare\nExample\nViper Cap\n--------\nRequire 2(4-2) fewer enemies to be Surrounded\nLose 10 Life per enemy killed";
    let item = parse(&data, text).unwrap();
    assert!(item.modifiers.iter().all(|m| m.negated));
    assert_eq!(item.modifiers[0].roll_ranges, [Some((2.0, 4.0))]);
    let payload = build_trade_query(&item, &QueryOptions::default()).to_official_payload(&data);
    assert_eq!(
        payload["query"]["stats"][0]["filters"],
        json!([{"id":"explicit.stat_2267564181","value":{"max":-1.8}},{"id":"explicit.stat_3695891184","value":{"min":-11.0}}])
    );
    let positive = parse(
        &data,
        &text.replace("fewer", "additional").replace("Lose", "Gain"),
    )
    .unwrap();
    assert!(
        positive
            .modifiers
            .iter()
            .all(|m| m.is_matched() && !m.negated)
    );
    assert!(
        parse(&Catalog::default(), text)
            .unwrap()
            .modifiers
            .iter()
            .all(|m| !m.is_matched())
    );
}
