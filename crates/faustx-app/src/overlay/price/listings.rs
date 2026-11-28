use std::collections::HashMap;

use faustx_core::{Locale, trade_client::PriceListing};

use crate::overlay::tr;

#[derive(Debug, PartialEq)]
pub(super) struct ListingRow<'a> {
    pub amount: f64,
    pub currency: &'a str,
    pub count: usize,
    pub account: Option<&'a str>,
    pub oldest: Option<i64>,
    pub newest: Option<i64>,
}

pub(super) fn listing_rows(listings: &[PriceListing], grouped: bool) -> Vec<ListingRow<'_>> {
    let mut rows: Vec<ListingRow<'_>> = Vec::new();
    let mut index = HashMap::new();
    for listing in listings {
        let indexed_at = listing.indexed_at.as_deref().and_then(parse_timestamp);
        let account = listing
            .account_name
            .as_deref()
            .filter(|name| !name.is_empty());
        // Key by the exact amount to avoid merging distinct fractional prices.
        let key = (listing.currency.as_str(), listing.amount.to_bits());
        if grouped && let Some(position) = index.get(&key).copied() {
            let row: &mut ListingRow<'_> = &mut rows[position];
            row.count += 1;
            row.account = row.account.or(account);
            if let Some(time) = indexed_at {
                row.oldest = Some(row.oldest.map_or(time, |oldest| oldest.min(time)));
                row.newest = Some(row.newest.map_or(time, |newest| newest.max(time)));
            }
        } else {
            if grouped {
                index.insert(key, rows.len());
            }
            rows.push(ListingRow {
                amount: listing.amount,
                currency: &listing.currency,
                count: 1,
                account,
                oldest: indexed_at,
                newest: indexed_at,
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

fn parse_timestamp(value: &str) -> Option<i64> {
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
    let zone = if let [b'.' | b',', fraction @ ..] = zone {
        let len = fraction
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if len == 0 {
            return None;
        }
        &fraction[len..]
    } else {
        zone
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
    Some(days * 86400 + hour * 3600 + minute * 60 + second - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_utc_offsets_fractions_and_leap_days() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_timestamp("1970-01-01T09:00:00.123+09:00"), Some(0));
        assert_eq!(parse_timestamp("1969-12-31T20:30:00-0330"), Some(0));
        assert_eq!(parse_timestamp("2024-02-29T00:00:00Z"), Some(1_709_164_800));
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
        let listing = |amount, currency: &str, account: Option<&str>, time: &str| PriceListing {
            id: String::new(),
            amount,
            currency: currency.into(),
            account_name: account.map(str::to_owned),
            indexed_at: Some(time.into()),
            item_name: String::new(),
        };
        let listings = [
            listing(50.0, "chaos", None, "unknown"),
            listing(50.0, "divine", Some("Divine"), "1970-01-01T00:00:02Z"),
            listing(50.0, "chaos", Some("Seller"), "1970-01-01T00:00:05Z"),
            listing(50.5, "chaos", None, "1970-01-01T00:00:00Z"),
            listing(50.0, "chaos", Some("Earlier"), "1970-01-01T09:00:01+09:00"),
        ];
        let rows = listing_rows(&listings, true);
        assert_eq!(
            rows[0],
            ListingRow {
                amount: 50.0,
                currency: "chaos",
                count: 3,
                account: Some("Seller"),
                oldest: Some(1),
                newest: Some(5)
            }
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].currency, "divine");
        assert_eq!(rows[2].amount.to_bits(), 50.5_f64.to_bits());
        assert_eq!(listing_rows(&listings, false).len(), 5);
    }
}
