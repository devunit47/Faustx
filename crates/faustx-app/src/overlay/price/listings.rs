use std::collections::HashMap;

use faustx_core::{
    Locale, TradeStatus,
    trade_client::{
        ListingItemDetails, ListingPriceRates, PriceListing, SellerStatus, unique_seller_listings,
    },
};
use faustx_win32::is_single_chat_command;

use crate::{
    listing_sort::{ListingSort, ListingSortColumn, SortDirection},
    overlay::tr,
    settings::ChatMode,
};

type ListingTimestamp = (i64, i64);

#[derive(Debug, PartialEq)]
pub(super) struct ListingRow<'a> {
    pub first_listing: &'a PriceListing,
    detailed_item: Option<&'a PriceListing>,
    pub amount: f64,
    pub currency: &'a str,
    pub count: usize,
    pub has_afk: bool,
    pub has_offline: bool,
    pub tab_wide_price: bool,
    oldest: Option<ListingTimestamp>,
    newest: Option<ListingTimestamp>,
    levels: Option<(u32, u32)>,
    experiences: Option<(u64, u64)>,
}

impl ListingRow<'_> {
    pub fn sendable_purchase_whisper(&self, mode: ChatMode) -> Option<&str> {
        if mode != ChatMode::Direct || self.first_listing.instant_buyout {
            return None;
        }
        let whisper = self.first_listing.purchase_whisper()?;
        let (recipient, message) = whisper.strip_prefix('@')?.split_once(' ')?;
        (!recipient.is_empty() && !message.trim().is_empty() && is_single_chat_command(whisper))
            .then_some(whisper)
    }

    pub fn purchase_whisper_tooltip(&self, locale: Locale) -> &'static str {
        if self.first_listing.purchase_whisper().is_some() {
            tr(
                locale,
                "クリックで購入ウィスパーをコピー",
                "Click to copy the purchase whisper",
            )
        } else if self.first_listing.instant_buyout {
            tr(
                locale,
                "即買い出品には購入ウィスパーがありません",
                "Instant buyout has no purchase whisper",
            )
        } else {
            tr(
                locale,
                "購入ウィスパーが取得できませんでした",
                "No purchase whisper was received",
            )
        }
    }

    pub fn first_detailed_item(&self) -> Option<(&PriceListing, &ListingItemDetails)> {
        let listing = self.detailed_item?;
        Some((listing, listing.item_details.as_ref()?))
    }

    pub fn level_label(&self) -> String {
        match self.levels {
            None => "—".into(),
            Some((min, max)) if min == max => min.to_string(),
            Some((min, max)) => format!("{min}–{max}"),
        }
    }

    pub fn experience_label(&self) -> Option<String> {
        let (min, max) = self.experiences?;
        let (min, max) = (min / 1_000_000, max / 1_000_000);
        Some(if min == max {
            min.to_string()
        } else {
            format!("{min}–{max}")
        })
    }

    pub fn has_experience(&self) -> bool {
        self.experiences.is_some()
    }

    pub fn indexed_label(&self, now: i64, locale: Locale) -> String {
        let Some((oldest, _)) = self.oldest else {
            return "—".into();
        };
        let older = relative_time(oldest, now, locale);
        match self
            .newest
            .map(|(time, _)| relative_time(time, now, locale))
        {
            Some(newer) if newer != older => format!("{older} – {newer}"),
            _ => older,
        }
    }
}

pub(super) fn visible_listings<'a>(
    listings: &'a [PriceListing],
    unique: bool,
    rates: &ListingPriceRates,
) -> Vec<&'a PriceListing> {
    let mut listings: Vec<_> = listings.iter().collect();
    if unique {
        listings.sort_by(|left, right| {
            SortDirection::Ascending.compare(
                left.market_price(rates),
                right.market_price(rates),
                f64::total_cmp,
            )
        });
        return unique_seller_listings(listings).collect();
    }
    listings
}

pub(super) fn sort_listing_rows(
    rows: &mut [ListingRow<'_>],
    sort: ListingSort,
    rates: &ListingPriceRates,
    show_experience: bool,
) {
    use ListingSortColumn::{Level, Listed, Price};

    let direction = sort.direction;
    rows.sort_by(|left, right| match sort.column {
        Price => direction.compare(
            left.first_listing.market_price(rates),
            right.first_listing.market_price(rates),
            f64::total_cmp,
        ),
        Level => {
            let level = |row: &ListingRow<'_>| {
                if show_experience {
                    row.experiences.map(|range| direction.range_end(range))
                } else {
                    row.levels
                        .map(|range| u64::from(direction.range_end(range)))
                }
            };
            direction.compare(level(left), level(right), Ord::cmp)
        }
        Listed => {
            let time = |row: &ListingRow<'_>| match direction {
                SortDirection::Ascending => row.oldest,
                SortDirection::Descending => row.newest,
            };
            direction.compare(time(left), time(right), Ord::cmp)
        }
    });
}

pub(super) fn listing_rows<'a>(
    listings: impl IntoIterator<Item = &'a PriceListing>,
    grouped: bool,
    status: TradeStatus,
) -> Vec<ListingRow<'a>> {
    let mut rows: Vec<ListingRow<'_>> = Vec::new();
    let mut index = HashMap::new();
    for listing in listings {
        let show_seller_status = status != TradeStatus::Instant && !listing.instant_buyout;
        let has_afk = show_seller_status && listing.seller_status == SellerStatus::Afk;
        let has_offline = show_seller_status && listing.seller_status == SellerStatus::Offline;
        let indexed_at = listing.indexed_at.as_deref().and_then(parse_timestamp);
        let level = listing.item_level.filter(|level| *level != 0);
        let experience = listing
            .item_details
            .as_ref()
            .and_then(ListingItemDetails::stored_experience);
        // Key by the exact amount to avoid merging distinct fractional prices.
        let key = (listing.currency.as_str(), listing.amount.to_bits());
        if grouped && let Some(position) = index.get(&key).copied() {
            let row: &mut ListingRow<'_> = &mut rows[position];
            row.count += 1;
            row.has_afk |= has_afk;
            row.has_offline |= has_offline;
            row.tab_wide_price |= listing.tab_wide_price;
            if let Some(level) = level {
                row.levels = Some(row.levels.map_or((level, level), |(min, max)| {
                    (min.min(level), max.max(level))
                }));
            }
            if let Some(xp) = experience {
                row.experiences = Some(
                    row.experiences
                        .map_or((xp, xp), |(min, max)| (min.min(xp), max.max(xp))),
                );
            }
            if let Some(time) = indexed_at {
                row.oldest = Some(row.oldest.map_or(time, |oldest| oldest.min(time)));
                row.newest = Some(row.newest.map_or(time, |newest| newest.max(time)));
            }
        } else {
            if grouped {
                index.insert(key, rows.len());
            }
            rows.push(ListingRow {
                first_listing: listing,
                detailed_item: (!grouped).then_some(listing),
                amount: listing.amount,
                currency: &listing.currency,
                count: 1,
                has_afk,
                has_offline,
                tab_wide_price: listing.tab_wide_price,
                oldest: indexed_at,
                newest: indexed_at,
                levels: level.map(|level| (level, level)),
                experiences: experience.map(|xp| (xp, xp)),
            });
        }
    }
    rows
}

pub(super) fn relative_time(timestamp: i64, now: i64, locale: Locale) -> String {
    let elapsed = now.saturating_sub(timestamp);
    match elapsed {
        ..=59 => tr(locale, "たった今", "just now").into(),
        60..=3599 => format!("{}{}", elapsed / 60, tr(locale, "分前", "m")),
        3600..=86399 => format!("{}{}", elapsed / 3600, tr(locale, "時間前", "h")),
        _ => format!("{}{}", elapsed / 86400, tr(locale, "日前", "d")),
    }
}

fn decimal(bytes: &[u8]) -> Option<i64> {
    bytes.iter().try_fold(0, |value, byte| {
        byte.is_ascii_digit()
            .then(|| value * 10 + i64::from(byte - b'0'))
    })
}

fn days_before_year(year: i64) -> i64 {
    let previous = year - 1;
    previous * 365 + previous / 4 - previous / 100 + previous / 400
}

fn parse_timestamp(value: &str) -> Option<ListingTimestamp> {
    let bytes = value.as_bytes();
    let [
        y1,
        y2,
        y3,
        y4,
        b'-',
        m1,
        m2,
        b'-',
        d1,
        d2,
        b'T' | b't',
        h1,
        h2,
        b':',
        n1,
        n2,
        b':',
        s1,
        s2,
        zone @ ..,
    ] = bytes
    else {
        return None;
    };
    let year = decimal(&[*y1, *y2, *y3, *y4])?;
    let month = usize::try_from(decimal(&[*m1, *m2])?).ok()?;
    let day = decimal(&[*d1, *d2])?;
    let hour = decimal(&[*h1, *h2])?;
    let minute = decimal(&[*n1, *n2])?;
    let second = decimal(&[*s1, *s2])?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let month_index = month.checked_sub(1)?;
    if year == 0
        || !(1..=*months.get(month_index)?).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let (zone, nanos) = if let [b'.' | b',', fraction @ ..] = zone {
        let len = fraction
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if len == 0 {
            return None;
        }
        let digits = len.min(9);
        let nanos = decimal(&fraction[..digits])? * 10_i64.pow(u32::try_from(9 - digits).ok()?);
        (&fraction[len..], nanos)
    } else {
        (zone, 0)
    };
    let offset = match zone {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] | [sign @ (b'+' | b'-'), h1, h2, m1, m2] => {
            let hours = decimal(&[*h1, *h2])?;
            let minutes = decimal(&[*m1, *m2])?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let seconds = hours * 3600 + minutes * 60;
            if *sign == b'+' { seconds } else { -seconds }
        }
        _ => return None,
    };
    let days = days_before_year(year) - days_before_year(1970)
        + months[..month_index].iter().sum::<i64>()
        + day
        - 1;
    Some((
        days * 86400 + hour * 3600 + minute * 60 + second - offset,
        nanos,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    mod sorting;

    #[test]
    fn sends_only_an_eligible_first_listing_and_preserves_the_recipient() {
        let text = "@Seller Hi, I'd like to buy your Ring in Standard.";
        let mut listing = PriceListing {
            id: "first".into(),
            amount: 1.,
            currency: "chaos".into(),
            account_name: Some("RealAccount#1234".into()),
            indexed_at: None,
            item_name: "Ring".into(),
            item_level: None,
            seller_status: SellerStatus::Unknown,
            tab_wide_price: false,
            instant_buyout: false,
            whisper: Some(text.into()),
            item_details: None,
        };
        let other = PriceListing {
            id: "second".into(),
            whisper: Some("@Other Hi, I'd like to buy your Amulet in Standard.".into()),
            ..listing.clone()
        };
        let rows = listing_rows([&listing, &other], true, TradeStatus::Any);
        assert_eq!(rows[0].first_listing.purchase_whisper(), Some(text));
        assert_eq!(
            rows[0].sendable_purchase_whisper(ChatMode::Direct),
            Some(text)
        );
        assert_eq!(rows[0].sendable_purchase_whisper(ChatMode::CopyOnly), None);

        for (instant_buyout, whisper) in [
            (false, None),
            (false, Some("   ")),
            (false, Some("/hideout")),
            (false, Some("@Seller   ")),
            (false, Some("@Seller hi\n/exit")),
            (true, Some(text)),
        ] {
            listing.instant_buyout = instant_buyout;
            listing.whisper = whisper.map(str::to_owned);
            let rows = listing_rows([&listing, &other], true, TradeStatus::Any);
            assert_eq!(rows[0].sendable_purchase_whisper(ChatMode::Direct), None);
        }
    }

    #[test]
    fn only_individual_rows_with_details_are_tooltip_targets() {
        let listings = ["a", "b", "c"].map(|id| PriceListing {
            id: id.to_owned(),
            amount: if id == "c" { 1.5 } else { 1.0 },
            currency: "chaos".into(),
            account_name: None,
            indexed_at: None,
            item_name: String::new(),
            item_level: None,
            seller_status: SellerStatus::Unknown,
            tab_wide_price: false,
            instant_buyout: false,
            whisper: None,
            item_details: (id == "b").then(|| ListingItemDetails {
                frame_type: Some(2),
                ..ListingItemDetails::default()
            }),
        });
        let individual = listing_rows(&listings, false, TradeStatus::Any);
        assert!(individual[0].first_detailed_item().is_none());
        assert_eq!(
            individual[1]
                .first_detailed_item()
                .map(|(listing, _)| listing),
            Some(&listings[1])
        );

        let grouped = listing_rows(&listings, true, TradeStatus::Any);
        assert!(
            grouped
                .iter()
                .all(|row| row.first_detailed_item().is_none())
        );
        let singleton = listing_rows(&listings[1..2], true, TradeStatus::Any);
        assert!(singleton[0].first_detailed_item().is_none());
    }

    #[test]
    fn parses_utc_offsets_fractions_and_leap_days() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some((0, 0)));
        assert_eq!(
            parse_timestamp("1970-01-01T09:00:00.123+09:00"),
            Some((0, 123_000_000))
        );
        assert_eq!(parse_timestamp("1969-12-31T20:30:00-0330"), Some((0, 0)));
        assert_eq!(
            parse_timestamp("2024-02-29T00:00:00Z"),
            Some((1_709_164_800, 0))
        );
        for invalid in [
            "1900-02-29T00:00:00Z",
            "2024-02-30T00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00.Z",
            "2024-01-01T00:00:00+00:60",
            "2024-00-01T00:00:00Z",
            "不明",
        ] {
            assert_eq!(parse_timestamp(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn formats_relative_times_in_both_languages() {
        let now = 432_000;
        for (elapsed, ja, en) in [
            (-1, "たった今", "just now"),
            (59, "たった今", "just now"),
            (180, "3分前", "3m"),
            (7200, "2時間前", "2h"),
            (now, "5日前", "5d"),
        ] {
            assert_eq!(relative_time(now - elapsed, now, Locale::Ja), ja);
            assert_eq!(relative_time(now - elapsed, now, Locale::En), en);
        }
    }

    #[test]
    fn groups_by_exact_amount_and_currency_in_first_seen_order() {
        let listing =
            |amount, currency: &str, account: Option<&str>, time: &str, item_level| PriceListing {
                id: String::new(),
                amount,
                currency: currency.into(),
                account_name: account.map(str::to_owned),
                seller_status: SellerStatus::Unknown,
                tab_wide_price: false,
                instant_buyout: false,
                whisper: None,
                item_details: None,
                indexed_at: Some(time.into()),
                item_name: String::new(),
                item_level,
            };
        let mut listings = [
            listing(50.0, "chaos", None, "unknown", None),
            listing(50.0, "divine", Some("Divine"), "1970-01-01T00:00:02Z", None),
            listing(
                50.0,
                "chaos",
                Some("Seller"),
                "1970-01-01T00:00:05Z",
                Some(85),
            ),
            listing(50.5, "chaos", None, "1970-01-01T00:00:00Z", Some(77)),
            listing(
                50.0,
                "chaos",
                Some("Earlier"),
                "1970-01-01T09:00:01+09:00",
                Some(83),
            ),
        ];
        listings[2].seller_status = SellerStatus::Afk;
        listings[2].whisper = Some("@Seller second listing".into());
        listings[4].seller_status = SellerStatus::Offline;
        listings[4].tab_wide_price = true;
        let rows = listing_rows(&listings, true, TradeStatus::Any);
        assert_eq!(
            rows[0],
            ListingRow {
                first_listing: &listings[0],
                detailed_item: None,
                amount: 50.0,
                currency: "chaos",
                count: 3,
                has_afk: true,
                has_offline: true,
                tab_wide_price: true,
                oldest: Some((1, 0)),
                newest: Some((5, 0)),
                levels: Some((83, 85)),
                experiences: None,
            }
        );
        assert_eq!(rows.len(), 3);
        assert!(rows[0].first_listing.purchase_whisper().is_none());
        assert_eq!(rows[1].currency, "divine");
        assert_eq!(rows[2].amount.to_bits(), 50.5_f64.to_bits());
        assert_eq!(rows[0].level_label(), "83–85");
        assert_eq!(rows[0].indexed_label(3601, Locale::Ja), "1時間前 – 59分前");
        let rows = listing_rows(&listings, false, TradeStatus::Any);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].level_label(), "—");
        assert_eq!(rows[0].indexed_label(3601, Locale::Ja), "—");
        assert_eq!(rows[2].level_label(), "85");
        assert!(rows[2].has_afk && !rows[2].has_offline && !rows[2].tab_wide_price);
        assert!(!rows[4].has_afk && rows[4].has_offline && rows[4].tab_wide_price);
    }

    #[test]
    fn lens_rows_show_million_units_individually_and_as_grouped_range() {
        let listing = |experience: &str| {
            serde_json::from_value::<PriceListing>(serde_json::json!({
                "id": experience,
                "amount": 50,
                "currency": "chaos",
                "item_name": "Facetor's Lens",
                "item_details": {"properties": [{"type": 31, "values": [[experience, 0]]}]}
            }))
            .unwrap()
        };
        let listings = [listing("123,456,789"), listing("750,999,999")];
        let grouped = listing_rows(&listings, true, TradeStatus::Any);
        assert_eq!(grouped[0].experience_label().as_deref(), Some("123–750"));
        let individual = listing_rows(&listings, false, TradeStatus::Any);
        assert_eq!(individual[0].experience_label().as_deref(), Some("123"));
        assert_eq!(individual[1].experience_label().as_deref(), Some("750"));
    }

    #[test]
    fn seller_warnings_only_apply_to_in_person_listings() {
        let listings = [
            (SellerStatus::Offline, true),
            (SellerStatus::Afk, true),
            (SellerStatus::Offline, false),
            (SellerStatus::Afk, false),
        ]
        .map(|(seller_status, instant_buyout)| PriceListing {
            id: String::new(),
            amount: 1.0,
            currency: "chaos".into(),
            account_name: None,
            indexed_at: None,
            item_name: String::new(),
            item_level: None,
            seller_status,
            tab_wide_price: false,
            instant_buyout,
            whisper: None,
            item_details: None,
        });
        let warnings = |rows: Vec<ListingRow<'_>>| {
            rows.into_iter()
                .map(|row| (row.has_offline, row.has_afk))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            warnings(listing_rows(&listings, false, TradeStatus::Any)),
            [(false, false), (false, false), (true, false), (false, true)]
        );
        assert_eq!(
            warnings(listing_rows(&listings[..2], true, TradeStatus::Any)),
            [(false, false)]
        );
        assert_eq!(
            warnings(listing_rows(&listings, true, TradeStatus::Any)),
            [(true, true)]
        );
        for grouped in [false, true] {
            let rows = listing_rows(&listings, grouped, TradeStatus::Instant);
            assert!(rows.iter().all(|row| !row.has_offline && !row.has_afk));
        }
    }
}
