use std::{collections::HashSet, fmt, fs, path::Path};

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::model::{GameVersion, TradeQuery};
use crate::{SavedAppraisal, record_id};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SearchHistoryEntry {
    pub id: String,
    pub title: String,
    pub game: GameVersion,
    pub league: String,
    pub query: TradeQuery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appraisal: Option<SavedAppraisal>,
    #[serde(default)]
    pub pinned: bool,
    pub searched_at_unix_secs: u64,
    pub total_matches: Option<u64>,
    pub summary_label: Option<String>,
    pub official_trade_url: Option<String>,
}

impl SearchHistoryEntry {
    fn validate(&self) -> Result<(), SearchHistoryError> {
        if self.id.trim().is_empty()
            || self.title.trim().is_empty()
            || self.league.trim().is_empty()
            || self.game != self.query.game
            || !self.query.has_valid_stat_filters()
        {
            return Err(SearchHistoryError::InvalidEntry(self.id.clone()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SearchHistoryStore {
    schema_version: u32,
    entries: Vec<SearchHistoryEntry>,
    #[serde(default = "default_max_entries")]
    max_entries: usize,
}

const fn default_max_entries() -> usize {
    SearchHistoryStore::DEFAULT_MAX_ENTRIES
}

impl Default for SearchHistoryStore {
    fn default() -> Self {
        Self::with_max_entries(Self::DEFAULT_MAX_ENTRIES)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum SearchHistoryError {
    Io(String),
    Json(String),
    UnsupportedVersion(u32),
    InvalidEntry(String),
    DuplicateId(String),
    EntryNotFound(String),
}

impl fmt::Display for SearchHistoryError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(out, "search history file: {error}"),
            Self::Json(error) => write!(out, "invalid search history JSON: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(out, "unsupported history version {version}")
            }
            Self::InvalidEntry(id) => write!(out, "invalid history entry {id:?}"),
            Self::DuplicateId(id) => write!(out, "duplicate history ID {id:?}"),
            Self::EntryNotFound(id) => write!(out, "history entry {id:?} was not found"),
        }
    }
}

impl std::error::Error for SearchHistoryError {}

impl SearchHistoryStore {
    pub const SCHEMA_VERSION: u32 = 1;
    pub const DEFAULT_MAX_ENTRIES: usize = 100;

    #[must_use]
    pub const fn with_max_entries(max_entries: usize) -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            entries: Vec::new(),
            max_entries,
        }
    }

    /// Records at the front and reuses the ID of a matching unpinned search.
    /// Returns the ID if the entry can be retained under the history limit.
    ///
    /// # Errors
    /// Returns an error if the entry has invalid fields.
    pub fn record(
        &mut self,
        mut entry: SearchHistoryEntry,
    ) -> Result<Option<String>, SearchHistoryError> {
        let duplicate = self.entries.iter().position(|previous| {
            !previous.pinned
                && previous.game == entry.game
                && previous.league == entry.league
                && previous.query == entry.query
        });
        let id = duplicate.map_or_else(
            || {
                record_id::next("search", |id| {
                    self.entries.iter().any(|entry| entry.id == id)
                })
            },
            |index| self.entries[index].id.clone(),
        );
        entry.id.clone_from(&id);
        entry.validate()?;
        if let Some(index) = duplicate {
            self.entries.remove(index);
        }
        self.entries.insert(0, entry);
        self.trim();
        Ok(self
            .entries
            .first()
            .is_some_and(|entry| entry.id == id)
            .then_some(id))
    }

    /// Toggles pinning and returns the new state. Unpinning may evict the entry
    /// if the history is over capacity.
    ///
    /// # Errors
    /// Returns an error if the ID does not exist.
    pub fn toggle_pin(&mut self, id: &str) -> Result<bool, SearchHistoryError> {
        let index = self.entry_index(id)?;
        let pinned = !self.entries[index].pinned;
        self.entries[index].pinned = pinned;
        self.trim();
        Ok(pinned)
    }

    /// # Errors
    /// Returns an error if the ID does not exist.
    pub fn remove(&mut self, id: &str) -> Result<SearchHistoryEntry, SearchHistoryError> {
        let index = self.entry_index(id)?;
        Ok(self.entries.remove(index))
    }

    pub fn clear_unpinned(&mut self) -> usize {
        let previous = self.entries.len();
        self.entries.retain(|entry| entry.pinned);
        previous - self.entries.len()
    }

    #[must_use]
    pub fn list(
        &self,
        game: Option<GameVersion>,
        pinned_only: bool,
        filter: &str,
    ) -> Vec<&SearchHistoryEntry> {
        let filter = normalize(filter);
        self.entries
            .iter()
            .filter(|entry| game.is_none_or(|game| entry.game == game))
            .filter(|entry| !pinned_only || entry.pinned)
            .filter(|entry| {
                [
                    Some(entry.title.as_str()),
                    Some(entry.league.as_str()),
                    entry.summary_label.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|field| normalize(field).contains(&filter))
            })
            .collect()
    }

    /// # Errors
    /// Returns an error if the file is unreadable, malformed or invalid.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, SearchHistoryError> {
        let bytes = fs::read(path).map_err(|error| SearchHistoryError::Io(error.to_string()))?;
        Self::from_bytes(&bytes)
    }

    pub(crate) fn load_or_default(path: &Path) -> Result<Self, SearchHistoryError> {
        match fs::read(path) {
            Ok(bytes) => Self::from_bytes(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(SearchHistoryError::Io(error.to_string())),
        }
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, SearchHistoryError> {
        let mut store: Self = serde_json::from_slice(bytes)
            .map_err(|error| SearchHistoryError::Json(error.to_string()))?;
        store.validate()?;
        store.trim();
        Ok(store)
    }

    /// # Errors
    /// Returns an error if validation, serialization or file replacement fails.
    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), SearchHistoryError> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| SearchHistoryError::Json(error.to_string()))?;
        crate::atomic_file::write(path.as_ref(), &bytes)
            .map_err(|error| SearchHistoryError::Io(error.to_string()))
    }

    fn entry_index(&self, id: &str) -> Result<usize, SearchHistoryError> {
        self.entries
            .iter()
            .position(|entry| entry.id == id)
            .ok_or_else(|| SearchHistoryError::EntryNotFound(id.to_owned()))
    }

    fn trim(&mut self) {
        let mut remaining = self
            .max_entries
            .saturating_sub(self.entries.iter().filter(|entry| entry.pinned).count());
        self.entries.retain(|entry| {
            if entry.pinned {
                return true;
            }
            let keep = remaining > 0;
            remaining = remaining.saturating_sub(1);
            keep
        });
    }

    fn validate(&self) -> Result<(), SearchHistoryError> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err(SearchHistoryError::UnsupportedVersion(self.schema_version));
        }
        let mut ids = HashSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !ids.insert(&entry.id) {
                return Err(SearchHistoryError::DuplicateId(entry.id.clone()));
            }
        }
        Ok(())
    }
}
