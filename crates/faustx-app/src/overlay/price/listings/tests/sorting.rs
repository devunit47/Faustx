use faustx_core::trade_client::ListingProperty;

use super::super::*;
use ListingSortColumn::{Level, Listed, Price};
use SortDirection::{Ascending, Descending};

fn listing(id: &str, currency: &str, amount: f64) -> PriceListing {
    PriceListing {
        id: id.into(),
        amount,
        currency: currency.into(),
        account_name: None,
        indexed_at: None,
        item_name: "Ring".into(),
        item_level: None,
        seller_status: SellerStatus::Unknown,
        tab_wide_price: false,
        instant_buyout: false,
        whisper: Some(format!("@{id} price check")),
        item_details: Some(ListingItemDetails::default()),
    }
}

fn row_ids<'a>(rows: &[ListingRow<'a>]) -> Vec<&'a str> {
    rows.iter()
        .map(|row| row.first_listing.id.as_str())
        .collect()
}

#[test]
fn price_is_stable_and_unknown_currencies_stay_at_the_end_in_both_directions() {
    let listings = [
        listing("unknown1", "unknown1", 1.0),
        listing("vaal", "vaal", 2.0),
        listing("chaos", "chaos", 6.0),
        listing("cheap", "chaos", 1.0),
        listing("unknown2", "unknown2", 1.0),
        listing("divine", "divine", 1.0),
    ];
    let rates = ListingPriceRates::from([
        ("chaos".into(), 1.0),
        ("vaal".into(), 3.0),
        ("divine".into(), 100.0),
    ]);
    for (direction, expected) in [
        (
            Ascending,
            ["cheap", "vaal", "chaos", "divine", "unknown1", "unknown2"],
        ),
        (
            Descending,
            ["divine", "vaal", "chaos", "cheap", "unknown1", "unknown2"],
        ),
    ] {
        let mut rows = listing_rows(&listings, false, TradeStatus::Any);
        sort_listing_rows(
            &mut rows,
            ListingSort {
                column: Price,
                direction,
            },
            &rates,
            false,
        );
        assert_eq!(row_ids(&rows), expected);
    }
}

#[test]
fn seller_deduplication_keeps_cheapest_whisper_and_card_when_sorting_other_columns() {
    let mut listings = [
        listing("expensive", "vaal", 10.0),
        listing("cheap", "chaos", 5.0),
        listing("other", "chaos", 7.0),
    ];
    listings[0].account_name = Some("One".into());
    listings[0].item_level = Some(99);
    listings[1].account_name = Some("one".into());
    listings[1].item_level = Some(80);
    listings[2].item_level = Some(85);
    let rates = ListingPriceRates::from([("chaos".into(), 1.0), ("vaal".into(), 3.0)]);
    let mut rows = listing_rows(
        visible_listings(&listings, true, &rates),
        false,
        TradeStatus::Any,
    );
    sort_listing_rows(
        &mut rows,
        ListingSort {
            column: Level,
            direction: Descending,
        },
        &rates,
        false,
    );
    assert_eq!(row_ids(&rows), ["other", "cheap"]);
    assert_eq!(
        rows[1].first_listing.purchase_whisper(),
        Some("@cheap price check")
    );
    assert_eq!(
        rows[1]
            .first_detailed_item()
            .map(|(listing, _)| listing.id.as_str()),
        Some("cheap")
    );
}

#[test]
fn level_experience_and_utc_time_sort_individual_and_grouped_rows_by_range_end() {
    let item = |id, amount, level, xp: Option<&str>, time: Option<&str>| {
        let mut item = listing(id, "exalted", amount);
        item.item_level = level;
        item.indexed_at = time.map(str::to_owned);
        item.item_details = xp.map(|xp| ListingItemDetails {
            properties: vec![ListingProperty {
                values: vec![(xp.into(), 0)],
                type_id: Some(31),
                ..ListingProperty::default()
            }],
            ..ListingItemDetails::default()
        });
        item
    };
    let listings = [
        item(
            "middle",
            2.0,
            Some(80),
            Some("300,000,000"),
            Some("2026-01-01T03:00:00.50+03:00"),
        ),
        item(
            "group-low",
            1.0,
            Some(70),
            Some("100,000,000"),
            Some("2026-01-01T05:00:00+09:00"),
        ),
        item("missing1", 5.0, Some(0), None, Some("invalid")),
        item(
            "group-high",
            1.0,
            Some(90),
            Some("500,000,000"),
            Some("2026-01-01T00:00:00.750Z"),
        ),
        item("missing2", 10.0, None, None, None),
    ];
    let rates = ListingPriceRates::from([("exalted".into(), 1.0)]);
    for (column, experience) in [(Level, false), (Level, true), (Listed, false)] {
        for (direction, expected) in [
            (
                Ascending,
                ["group-low", "middle", "group-high", "missing1", "missing2"],
            ),
            (
                Descending,
                ["group-high", "middle", "group-low", "missing1", "missing2"],
            ),
        ] {
            let sort = ListingSort { column, direction };
            let mut individual = listing_rows(&listings, false, TradeStatus::Any);
            sort_listing_rows(&mut individual, sort, &rates, experience);
            assert_eq!(row_ids(&individual), expected);
            let mut grouped = listing_rows(&listings, true, TradeStatus::Any);
            sort_listing_rows(&mut grouped, sort, &rates, experience);
            assert_eq!(
                row_ids(&grouped),
                ["group-low", "middle", "missing1", "missing2"]
            );
        }
    }
}
