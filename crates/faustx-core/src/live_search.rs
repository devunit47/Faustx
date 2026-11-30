use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::trade_client::{PriceCheckResult, PriceListing};
pub type BookmarkKey = (GameVersion, String);

use crate::{GameVersion, TargetPrice, TradeQuery};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LiveSearchEntry {
    pub bookmark_id: String,
    pub title: String,
    pub game: GameVersion,
    pub league: String,
    pub query: TradeQuery,
    pub enabled: bool,
    #[serde(default)]
    pub target_price: Option<TargetPrice>,
    #[serde(default)]
    pub alert_only_under_target: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LiveSearchNotification {
    pub game: GameVersion,
    pub bookmark_id: String,
    pub title: String,
    pub league: String,
    pub official_trade_url: String,
    pub new_listings: Vec<PriceListing>,
    #[serde(default)]
    pub matched_target_count: usize,
    #[serde(default)]
    pub matched_target_listings: Vec<PriceListing>,
    pub checked_at_unix_secs: u64,
}

const SEEN_LIMIT: usize = 500;

#[derive(Debug)]
struct Seen {
    league: String,
    query: TradeQuery,
    ids: VecDeque<String>,
}

/// Tracks listings independently for each monitored bookmark.
#[derive(Debug, Default)]
pub struct LiveSearchTracker {
    seen: HashMap<BookmarkKey, Seen>,
}

impl LiveSearchTracker {
    /// Forgets the baseline when a monitor is removed or disabled.
    pub fn reset(&mut self, key: &BookmarkKey) {
        self.seen.remove(key);
    }

    /// The first successful result establishes a baseline. Changing game, league or
    /// query starts a new baseline. Only the most recent 500 listing IDs are retained.
    pub fn apply_result(
        &mut self,
        entry: &LiveSearchEntry,
        result: &PriceCheckResult,
        now_unix_secs: u64,
    ) -> Option<LiveSearchNotification> {
        self.apply_result_with_rates(entry, result, now_unix_secs, |_, _, _| None)
    }

    /// Applies a result using a caller-provided conversion for different currencies.
    pub fn apply_result_with_rates(
        &mut self,
        entry: &LiveSearchEntry,
        result: &PriceCheckResult,
        now_unix_secs: u64,
        convert: impl Fn(f64, &str, &str) -> Option<f64>,
    ) -> Option<LiveSearchNotification> {
        let key = (entry.game, entry.bookmark_id.clone());
        if !entry.enabled || entry.game != entry.query.game {
            self.reset(&key);
            return None;
        }
        let previous = self
            .seen
            .remove(&key)
            .filter(|seen| seen.league == entry.league && seen.query == entry.query);
        let mut current = HashSet::new();
        let mut new_listings = Vec::new();
        let mut observed = Vec::new();
        let previous_ids: HashSet<_> = previous.iter().flat_map(|seen| &seen.ids).collect();
        for listing in &result.listings {
            if !listing.id.is_empty() && current.insert(&listing.id) {
                observed.push(listing.id.clone());
                if previous.is_some() && !previous_ids.contains(&listing.id) {
                    new_listings.push(listing.clone());
                }
            }
        }
        let mut ids = previous.map_or_else(VecDeque::new, |seen| seen.ids);
        ids.retain(|id| !current.contains(id));
        ids.extend(observed.into_iter().rev());
        ids.drain(..ids.len().saturating_sub(SEEN_LIMIT));
        self.seen.insert(
            key,
            Seen {
                league: entry.league.clone(),
                query: entry.query.clone(),
                ids,
            },
        );
        let mut matched_target_listings = Vec::new();
        if let Some(target) = &entry.target_price {
            let to = currency_key(&target.currency);
            matched_target_listings.extend(
                new_listings
                    .iter()
                    .filter(|listing| {
                        let from = currency_key(&listing.currency);
                        let amount = if from.is_empty() || to.is_empty() {
                            None
                        } else if from == to {
                            Some(listing.amount)
                        } else {
                            convert(listing.amount, &from, &to)
                        };
                        amount.is_some_and(|price| {
                            price.is_finite() && price >= 0.0 && price <= target.max_amount
                        })
                    })
                    .cloned(),
            );
        }
        if new_listings.is_empty()
            || (entry.alert_only_under_target
                && entry.target_price.is_some()
                && matched_target_listings.is_empty())
        {
            return None;
        }
        Some(LiveSearchNotification {
            game: entry.game,
            bookmark_id: entry.bookmark_id.clone(),
            title: entry.title.clone(),
            league: entry.league.clone(),
            official_trade_url: result.official_trade_url.clone(),
            new_listings,
            matched_target_count: matched_target_listings.len(),
            matched_target_listings,
            checked_at_unix_secs: now_unix_secs,
        })
    }
}

fn currency_key(currency: &str) -> String {
    let currency = faustx_data::normalize(currency);
    match currency.as_str() {
        "c" => "chaos".into(),
        "div" => "divine".into(),
        "ex" => "exalted".into(),
        _ => currency,
    }
}
