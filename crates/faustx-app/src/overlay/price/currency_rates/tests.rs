use faustx_data::Catalog;

use super::{
    CHAOS, CurrencyRate, DIVINE, EXALTED, GameVersion, Locale, ReferencePrice, ReferenceSource,
    currency_amount, currency_change_label, currency_number, currency_quantity, currency_rate_rows,
    currency_source_label, currency_trend_label, display_listing_currency,
};

#[test]
fn listing_currencies_follow_the_search_game_and_ui_locale() {
    use faustx_data::{CurrencyEntry, LocalizedText};

    let catalog = Catalog {
        currencies: [
            (
                GameVersion::Poe1,
                "ALCHEMY",
                "錬金術のオーブ",
                "Orb of Alchemy",
            ),
            (GameVersion::Poe2, "alchemy", "錬金のオーブ", "Alchemy Orb"),
            (GameVersion::Poe2, "divine", "", "Divine Orb (Dictionary)"),
        ]
        .map(|(game, id, ja, en)| CurrencyEntry {
            game,
            id: id.into(),
            category: None,
            metadata_id: String::new(),
            exchange_icon_stem: None,
            icon_path: None,
            name: LocalizedText::new(ja, en),
            aliases: Vec::new(),
        })
        .into(),
        ..Catalog::default()
    };
    for (game, id, ja, en) in [
        (
            GameVersion::Poe1,
            "alchemy",
            "錬金術のオーブ",
            "Orb of Alchemy",
        ),
        (GameVersion::Poe2, "ALCHEMY", "錬金のオーブ", "Alchemy Orb"),
        (
            GameVersion::Poe2,
            "divine",
            "神のオーブ",
            "Divine Orb (Dictionary)",
        ),
        (GameVersion::Poe1, "divine", "神のオーブ", "Divine Orb"),
        (GameVersion::Poe1, "chaos", "カオスオーブ", "Chaos Orb"),
        (GameVersion::Poe2, "EXALTED", "高貴なオーブ", "Exalted Orb"),
        (GameVersion::Poe2, "Unknown-ID", "Unknown-ID", "Unknown-ID"),
    ] {
        assert_eq!(
            display_listing_currency(Some(&catalog), game, id, Locale::Ja),
            ja
        );
        assert_eq!(
            display_listing_currency(Some(&catalog), game, id, Locale::En),
            en
        );
    }
    assert_eq!(
        display_listing_currency(None, GameVersion::Poe1, "divine", Locale::Ja),
        "神のオーブ"
    );
}

#[test]
fn currency_numbers_round_to_two_places_without_trailing_zeroes() {
    for (amount, label) in [
        (0.0, "0"),
        (150.0, "150"),
        (12.50, "12.5"),
        (12.34, "12.34"),
        (12.125, "12.13"),
        (1.005, "1.01"),
        (0.126, "0.13"),
        (0.01, "0.01"),
        (0.004_123_45, "<0.01"),
    ] {
        assert_eq!(currency_number(amount), label);
    }
}

#[test]
fn currency_rates_exclude_self_and_include_stack_totals_in_each_market() {
    let mut price = ReferencePrice {
        fetched_at_unix_secs: None,
        name: String::new(),
        source: ReferenceSource::PoeNinja,
        base_amount: 0.0,
        base_currency: String::new(),
        divine_amount: None,
        change_7d_percent: None,
        trend_currency: None,
        listing_count: None,
        icon_url: None,
        sparkline_7d: vec![],
        related: vec![],
    };
    for (game, base, divine_in_base) in [
        (GameVersion::Poe1, CHAOS, 150.0_f64),
        (GameVersion::Poe2, EXALTED, 240.0),
    ] {
        for (target, amount, divines, expected) in [
            (
                "Orb of Alchemy",
                0.25,
                0.0001,
                vec![
                    (base.en, "0.25".into(), "5".to_owned()),
                    (DIVINE.en, "<0.01".into(), "<0.01".into()),
                ],
            ),
            (
                base.en,
                1.0,
                divine_in_base.recip(),
                vec![(
                    DIVINE.en,
                    "<0.01".into(),
                    currency_number(20.0 / divine_in_base),
                )],
            ),
            (
                DIVINE.en,
                divine_in_base,
                1.0,
                vec![(
                    base.en,
                    currency_number(divine_in_base),
                    currency_number(20.0 * divine_in_base),
                )],
            ),
        ] {
            price.name = target.into();
            price.base_currency = base.en.into();
            price.base_amount = amount;
            price.divine_amount = Some(divines);
            let rows = currency_rate_rows(game, &price, Some(20))
                .map(|rate| {
                    let (count, total) = rate.stack.unwrap();
                    assert_eq!(count, 20);
                    (
                        rate.unit.en,
                        currency_amount(rate.amount),
                        currency_amount(total),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(rows, expected);
            for count in [None, Some(1)] {
                assert!(currency_rate_rows(game, &price, count).all(|rate| rate.stack.is_none()));
            }
        }
    }
    price.divine_amount = None;
    price.name = "Orb of Alchemy".into();
    let divine_rate = currency_rate_rows(GameVersion::Poe1, &price, Some(20))
        .last()
        .unwrap();
    assert_eq!(currency_amount(divine_rate.amount), "—");
    assert_eq!(divine_rate.stack, Some((20, None)));
}

#[test]
fn currency_inverse_is_an_optional_reference_below_one() {
    assert_eq!(currency_quantity(1, Locale::Ja), "1個");
    assert_eq!(currency_quantity(20, Locale::En), "20");
    let mut rate = CurrencyRate {
        unit: DIVINE,
        amount: Some(0.27),
        stack: None,
    };
    assert_eq!(currency_amount(rate.amount), "0.27");
    assert_eq!(
        rate.inverse_label(Locale::Ja).as_deref(),
        Some("参考: 1 神のオーブ ≒ 3.7 個")
    );
    assert_eq!(
        rate.inverse_label(Locale::En).as_deref(),
        Some("Ref: 1 Divine Orb ≈ 3.7")
    );
    for amount in [
        None,
        Some(0.0),
        Some(f64::from_bits(1)),
        Some(1.0),
        Some(2.0),
    ] {
        rate.amount = amount;
        assert!(rate.inverse_label(Locale::En).is_none());
    }
}

#[test]
fn currency_footer_labels_source_and_trend_separately() {
    for (source, ja, en) in [
        (
            ReferenceSource::PoeNinja,
            "出典: poe.ninja",
            "Source: poe.ninja",
        ),
        (
            ReferenceSource::OfficialExchange,
            "出典: 公式 Exchange",
            "Source: Official Exchange",
        ),
    ] {
        assert_eq!(currency_source_label(source, Locale::Ja), ja);
        assert_eq!(currency_source_label(source, Locale::En), en);
    }
    for (unit, ja, en) in [
        (Some(CHAOS.en), "過去7日(カオス建て)", "7d (Chaos)"),
        (Some(EXALTED.en), "過去7日(高貴建て)", "7d (Exalted)"),
        (Some(DIVINE.en), "過去7日(神建て)", "7d (Divine)"),
        (None, "過去7日推移", "7d trend"),
    ] {
        assert_eq!(currency_trend_label(unit, Locale::Ja), ja);
        assert_eq!(currency_trend_label(unit, Locale::En), en);
    }
    for (value, label) in [(4.2, "+4.2%"), (-3.505, "−3.51%"), (-0.0, "±0%")] {
        assert_eq!(currency_change_label(value), label);
    }
}
