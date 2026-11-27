use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::trade_client::{PriceCheckResult, PriceListing};
use crate::{GameVersion, TradeQuery};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LiveSearchEntry {
    pub bookmark_id: String,
    pub title: String,
    pub game: GameVersion,
    pub league: String,
    pub query: TradeQuery,
    pub enabled: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct LiveSearchNotification {
    pub bookmark_id: String,
    pub title: String,
    pub league: String,
    pub official_trade_url: String,
    pub new_listings: Vec<PriceListing>,
    pub checked_at_unix_secs: u64,
}

const SEEN_LIMIT: usize = 500;

#[derive(Debug)]
struct Seen {
    game: GameVersion,
    league: String,
    query: TradeQuery,
    ids: VecDeque<String>,
}

/// Tracks listings independently for each monitored bookmark.
#[derive(Debug, Default)]
pub struct LiveSearchTracker {
    seen: HashMap<String, Seen>,
}

impl LiveSearchTracker {
    /// Forgets the baseline when a monitor is removed or disabled.
    pub fn reset(&mut self, bookmark_id: &str) {
        self.seen.remove(bookmark_id);
    }

    /// The first successful result establishes a baseline. Changing game, league or
    /// query starts a new baseline. Only the most recent 500 listing IDs are retained.
    pub fn apply_result(
        &mut self,
        entry: &LiveSearchEntry,
        result: &PriceCheckResult,
        now_unix_secs: u64,
    ) -> Option<LiveSearchNotification> {
        if !entry.enabled || entry.game != entry.query.game {
            self.reset(&entry.bookmark_id);
            return None;
        }
        let previous = self.seen.remove(&entry.bookmark_id).filter(|seen| {
            seen.game == entry.game && seen.league == entry.league && seen.query == entry.query
        });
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
            entry.bookmark_id.clone(),
            Seen {
                game: entry.game,
                league: entry.league.clone(),
                query: entry.query.clone(),
                ids,
            },
        );
        (!new_listings.is_empty()).then(|| LiveSearchNotification {
            bookmark_id: entry.bookmark_id.clone(),
            title: entry.title.clone(),
            league: entry.league.clone(),
            official_trade_url: result.official_trade_url.clone(),
            new_listings,
            checked_at_unix_secs: now_unix_secs,
        })
    }
}
