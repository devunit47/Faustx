use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::statistics::median;
use crate::{GameVersion, TradeQuery};

use super::PriceListing;

pub type ListingPriceRates = BTreeMap<String, f64>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExtraMajorSearchStatus {
    #[default]
    None,
    Merged(usize),
    SkippedForRateLimit,
    Unavailable,
}

pub(crate) const fn base_trade_currency(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "chaos",
        GameVersion::Poe2 => "exalted",
    }
}

impl PriceListing {
    #[must_use]
    pub fn market_price(&self, rates: &ListingPriceRates) -> Option<f64> {
        let price = self.amount * rates.get(&self.currency)?;
        price.is_finite().then_some(price)
    }
}

pub(super) fn needs_major_search(
    query: &TradeQuery,
    listings: &[PriceListing],
    rates: &ListingPriceRates,
) -> bool {
    if query.raw_official_payload.is_some() || query.price_currency.is_some() {
        return false;
    }
    let mut highest_major: Option<f64> = None;
    let mut highest_other: Option<f64> = None;
    let mut has_other = false;
    let base = base_trade_currency(query.game);
    for listing in listings {
        let price = listing.market_price(rates);
        if listing.currency == base || listing.currency == "divine" {
            // A major listing with an unknown rate may be the most expensive one.
            let Some(price) = price else { return false };
            highest_major = Some(highest_major.map_or(price, |highest| highest.max(price)));
        } else {
            has_other = true;
            if let Some(price) = price {
                highest_other = Some(highest_other.map_or(price, |highest| highest.max(price)));
            }
        }
    }
    match highest_major {
        None => has_other,
        Some(highest) => highest_other.is_some_and(|price| price > highest),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CurrencyPrices {
    pub count: usize,
    pub median: f64,
    pub minimum: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceSummary {
    pub count: usize,
    pub by_currency: BTreeMap<String, CurrencyPrices>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceCheckResult {
    pub search_id: String,
    pub total: Option<u64>,
    pub listings: Vec<PriceListing>,
    pub summary: PriceSummary,
    pub official_trade_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remaining_ids: Vec<String>,
}

impl PriceCheckResult {
    pub fn append_listings(&mut self, listings: Vec<PriceListing>, consumed: usize) {
        let mut seen: HashSet<_> = self
            .listings
            .iter()
            .map(|listing| listing.id.clone())
            .collect();
        self.listings.extend(
            listings
                .into_iter()
                .filter(|listing| seen.insert(listing.id.clone())),
        );
        self.remaining_ids
            .drain(..consumed.min(self.remaining_ids.len()));
        self.summary = summarize_listings(self.listings.iter());
    }
}

/// Keeps the first result per named seller in the supplied order.
pub fn unique_seller_listings<'a>(
    listings: impl IntoIterator<Item = &'a PriceListing>,
) -> impl Iterator<Item = &'a PriceListing> {
    let mut seen = HashSet::new();
    listings.into_iter().filter(move |listing| {
        listing
            .account_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .is_none_or(|name| seen.insert(name.to_lowercase()))
    })
}

pub fn summarize_listings<'a>(
    listings: impl IntoIterator<Item = &'a PriceListing>,
) -> PriceSummary {
    let mut amounts = BTreeMap::<&str, Vec<f64>>::new();
    let mut count = 0;
    for listing in listings {
        count += 1;
        amounts
            .entry(&listing.currency)
            .or_default()
            .push(listing.amount);
    }
    let by_currency = amounts
        .into_iter()
        .filter_map(|(currency, mut amounts)| {
            amounts.sort_by(f64::total_cmp);
            Some((
                currency.to_owned(),
                CurrencyPrices {
                    count: amounts.len(),
                    median: median(&amounts)?,
                    minimum: *amounts.first()?,
                },
            ))
        })
        .collect();
    PriceSummary { count, by_currency }
}
