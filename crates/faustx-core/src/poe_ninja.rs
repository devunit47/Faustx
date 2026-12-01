use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::http::{HttpError, HttpTransport};
use crate::{LocalizedText, MarketScope, ParsedItem};

mod cache;
mod catalog;
mod overview;
#[cfg(test)]
mod tests;

pub(crate) use catalog::{
    all_types, currency_types, poe2_unique_types, preferred_types, related_items,
    static_group_types, unique_types,
};
pub(crate) use overview::base_currency;

use cache::{CachedOverview, PoeNinjaDiskCache};

const LOG_TARGET: &str = module_path!();

#[derive(Clone, Copy, Debug)]
pub enum ReferenceTarget<'a> {
    Name(&'a str),
    Item(&'a ParsedItem),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    OfficialExchange,
    PoeNinja,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ReferencePrice {
    pub name: String,
    pub source: ReferenceSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at_unix_secs: Option<u64>,
    pub base_amount: f64,
    pub base_currency: String,
    pub divine_amount: Option<f64>,
    pub change_7d_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend_currency: Option<String>,
    pub listing_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sparkline_7d: Vec<Option<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedReferencePrice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ReferencePriceResult {
    Quote(Box<ReferencePrice>),
    Unidentified {
        unidentified_candidates: Vec<UnidentifiedCandidate>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct UnidentifiedCandidate {
    pub name: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<ReferencePrice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RelatedReferencePrice {
    pub name: String,
    pub localized_name: Option<LocalizedText>,
    pub base_amount: f64,
    pub base_currency: String,
    pub divine_amount: Option<f64>,
    pub change_7d_percent: Option<f64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceError {
    Unavailable,
    Http(HttpError),
    Status(u16),
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => {
                out.write_str("Reference price unavailable for this item or market")
            }
            Self::Http(error) => write!(out, "poe.ninja: {error}"),
            Self::Status(status) => write!(out, "poe.ninja HTTP {status}"),
        }
    }
}

impl std::error::Error for ReferenceError {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LookupMode {
    Offline,
    Online,
    Refresh(u64),
}

pub struct PoeNinjaClient {
    transport: Arc<dyn HttpTransport>,
    cache: HashMap<String, CachedOverview>,
    disk: Option<PoeNinjaDiskCache>,
    retry_at: Option<Instant>,
    refresh_id: u64,
}

impl fmt::Debug for PoeNinjaClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("PoeNinjaClient").finish_non_exhaustive()
    }
}

impl PoeNinjaClient {
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>) -> Self {
        Self::with_cache_directory(transport, None)
    }

    pub(crate) fn begin_refresh(&mut self) -> LookupMode {
        self.refresh_id = self.refresh_id.wrapping_add(1);
        LookupMode::Refresh(self.refresh_id)
    }

    pub(crate) fn lookup_best_effort(
        &mut self,
        market: &MarketScope,
        name: &str,
        categories: &[&str],
        base_type: Option<&str>,
        offline: &mut bool,
    ) -> Option<ReferencePrice> {
        let cached = self.lookup(
            market,
            name,
            categories,
            base_type,
            None,
            LookupMode::Offline,
        );
        cached.ok().or_else(|| {
            if *offline {
                return None;
            }
            match self.lookup(
                market,
                name,
                categories,
                base_type,
                None,
                LookupMode::Online,
            ) {
                Ok(quote) => Some(quote),
                Err(ReferenceError::Unavailable) => None,
                Err(_) => {
                    *offline = true;
                    None
                }
            }
        })
    }

    pub(crate) fn divine_in_base(&mut self, market: &MarketScope, offline: bool) -> Option<f64> {
        self.cached_currency_rate(market, "Divine Orb").or_else(|| {
            self.lookup(
                market,
                "Divine Orb",
                &["Currency"],
                None,
                None,
                if offline {
                    LookupMode::Offline
                } else {
                    LookupMode::Online
                },
            )
            .ok()
            .map(|quote| quote.base_amount)
        })
    }
}

pub(crate) fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}
