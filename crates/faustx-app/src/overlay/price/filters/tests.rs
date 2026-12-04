use super::super::{
    conditions::{MOD_MARGINS, margin_label},
    tr,
};
use super::{corruption_choices, price_currency_choices, trade_status_label};
use faustx_core::{CorruptedFilter, GameVersion, Locale, TradeStatus};

#[test]
fn price_filter_choices_use_the_localized_labels() {
    for (value, ja, en) in [
        (
            TradeStatus::Instant,
            "インスタントバイアウトのみ",
            "Instant Buyout",
        ),
        (
            TradeStatus::Available,
            "インスタントバイアウトおよび対面トレード",
            "Instant Buyout and In Person",
        ),
        (
            TradeStatus::Online,
            "対面トレード (オンライン)",
            "In Person (Online)",
        ),
        (TradeStatus::Any, "指定なし", "Any"),
    ] {
        assert_eq!(trade_status_label(value, Locale::Ja), ja);
        assert_eq!(trade_status_label(value, Locale::En), en);
    }
    assert_eq!(
        MOD_MARGINS.map(|value| margin_label(value, Locale::Ja)),
        [
            "下限 ±0%",
            "下限 −5%",
            "下限 −10%",
            "下限 −15%",
            "下限 −20%",
        ]
    );
    assert_eq!(margin_label(10, Locale::En), "Min −10%");
}

#[test]
fn corruption_choices_distinguish_single_and_double_corruption_in_poe1() {
    use CorruptedFilter::{Any, No, Yes};

    for (game, locale, labels) in [
        (
            GameVersion::Poe1,
            Locale::Ja,
            &[
                "コラプト: 指定なし",
                "非コラプト",
                "コラプト全般",
                "コラプトのみ",
                "二重コラプト",
            ][..],
        ),
        (
            GameVersion::Poe1,
            Locale::En,
            &[
                "Corruption: Any",
                "Not corrupted",
                "Any corrupted",
                "Corrupted only",
                "Twice corrupted",
            ][..],
        ),
        (
            GameVersion::Poe2,
            Locale::En,
            &["Corruption: Any", "Not corrupted", "Corrupted only"][..],
        ),
        (
            GameVersion::Poe2,
            Locale::Ja,
            &["コラプト: 指定なし", "非コラプト", "コラプトのみ"][..],
        ),
    ] {
        let values = [
            (Any, None),
            (No, None),
            (Yes, None),
            (Yes, Some(false)),
            (Yes, Some(true)),
        ];
        assert!(
            corruption_choices(game, locale).eq(values.into_iter().zip(labels.iter().copied()))
        );
    }
}

#[test]
fn currency_choices_follow_the_game_order_and_official_labels() {
    let any = (None, "すべての通貨", "Any currency");
    let chaos = (Some("chaos"), "カオスオーブ", "Chaos Orb");
    let divine = (Some("divine"), "神のオーブ", "Divine Orb");
    let exalted = (Some("exalted"), "高貴なオーブ", "Exalted Orb");
    for (game, expected) in [
        (
            GameVersion::Poe1,
            [
                any,
                (
                    Some("chaos_divine"),
                    "カオスまたは神のオーブ",
                    "Chaos or Divine Orbs",
                ),
                chaos,
                divine,
                exalted,
            ],
        ),
        (
            GameVersion::Poe2,
            [
                any,
                (
                    Some("exalted_divine"),
                    "高貴なまたは神のオーブ",
                    "Exalted or Divine Orbs",
                ),
                exalted,
                divine,
                chaos,
            ],
        ),
    ] {
        for locale in [Locale::Ja, Locale::En] {
            assert_eq!(
                price_currency_choices(game, locale),
                expected.map(|(id, ja, en)| (id.map(str::to_owned), tr(locale, ja, en)))
            );
        }
    }
}
