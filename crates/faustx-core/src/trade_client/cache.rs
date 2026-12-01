use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use crate::model::GameVersion;

#[cfg(test)]
mod tests;

const CACHE_TTL: Duration = Duration::from_secs(300);
pub(super) const CACHE_CAPACITY: usize = 64;
const CACHE_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Default)]
pub(super) struct ClientState {
    pub(super) cache: ResponseCache,
    pub(super) search_hosts: VecDeque<(GameVersion, String, &'static str)>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct CacheKey {
    pub(super) url: String,
    // Compare the entire serialized payload so different queries stay separate.
    pub(super) payload: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct ResponseCache {
    entries: VecDeque<(CacheKey, Duration, Arc<str>)>,
}

impl ResponseCache {
    pub(super) fn get(&mut self, key: &CacheKey, now: Duration) -> Option<&Arc<str>> {
        self.remove_expired(now);
        self.entries
            .iter()
            .find(|(stored_key, _, _)| stored_key == key)
            .map(|(_, _, body)| body)
    }

    pub(super) fn insert(&mut self, key: CacheKey, body: Arc<str>, now: Duration) {
        self.remove_expired(now);
        self.entries.retain(|(stored_key, _, _)| *stored_key != key);
        if body.len() > CACHE_MAX_BODY_BYTES {
            return;
        }
        let mut bytes = self
            .entries
            .iter()
            .map(|(_, _, body)| body.len())
            .sum::<usize>();
        while self.entries.len() >= CACHE_CAPACITY || bytes + body.len() > CACHE_MAX_BODY_BYTES {
            let Some((_, _, oldest)) = self.entries.pop_front() else {
                break;
            };
            bytes -= oldest.len();
        }
        self.entries.push_back((key, now, body));
    }

    fn remove_expired(&mut self, now: Duration) {
        self.entries
            .retain(|(_, stored_at, _)| now.saturating_sub(*stored_at) < CACHE_TTL);
    }
}
