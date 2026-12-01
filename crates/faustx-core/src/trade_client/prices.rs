use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::statistics::median;

use super::PriceListing;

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

/// Keeps the first result per named seller, preserving the Trade search's price order.
pub fn unique_seller_listings(listings: &[PriceListing]) -> impl Iterator<Item = &PriceListing> {
    let mut seen = HashSet::new();
    listings.iter().filter(move |listing| {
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
