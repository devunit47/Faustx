use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::history::{SearchHistoryEntry, SearchHistoryError, SearchHistoryStore};
use crate::model::GameVersion;

use super::CoreService;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct HistoryFilter {
    pub game: Option<GameVersion>,
    pub pinned_only: bool,
    pub query: String,
}

impl CoreService {
    #[must_use]
    pub fn list_history(&self, filter: &HistoryFilter) -> Vec<&SearchHistoryEntry> {
        self.search_history
            .list(filter.game, filter.pinned_only, &filter.query)
    }

    /// Locks and reloads the latest history, then publishes a successfully persisted edit.
    ///
    /// # Errors
    /// Returns an error from locking, loading, editing or persistence, retaining the current history.
    pub fn edit_search_history<T>(
        &mut self,
        path: impl AsRef<Path>,
        edit: impl FnOnce(&mut Self) -> Result<T, SearchHistoryError>,
    ) -> Result<T, SearchHistoryError> {
        let path = path.as_ref();
        let _lock = crate::atomic_file::lock(path)
            .map_err(|error| SearchHistoryError::Io(error.to_string()))?;
        let latest = SearchHistoryStore::load_or_default(path)?;
        let previous = std::mem::replace(&mut self.search_history, latest);
        let result = edit(self).and_then(|value| {
            self.save_search_history(path)?;
            Ok(value)
        });
        if result.is_err() {
            self.search_history = previous;
        }
        result
    }

    /// # Errors
    /// Returns an error for an invalid entry.
    pub fn record_search(
        &mut self,
        entry: SearchHistoryEntry,
    ) -> Result<Option<String>, SearchHistoryError> {
        self.search_history.record(entry)
    }

    /// # Errors
    /// Returns an error for a missing entry.
    pub fn toggle_history_pin(&mut self, id: &str) -> Result<bool, SearchHistoryError> {
        self.search_history.toggle_pin(id)
    }

    /// # Errors
    /// Returns an error for a missing entry.
    pub fn remove_history_entry(
        &mut self,
        id: &str,
    ) -> Result<SearchHistoryEntry, SearchHistoryError> {
        self.search_history.remove(id)
    }

    pub fn clear_unpinned_history(&mut self) -> usize {
        self.search_history.clear_unpinned()
    }

    /// # Errors
    /// Returns an error if the file cannot be loaded, retaining the current history.
    pub fn load_search_history(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<(), SearchHistoryError> {
        self.search_history = SearchHistoryStore::load_from_path(path)?;
        Ok(())
    }

    /// Reloads history, treating a missing file as an empty store.
    ///
    /// # Errors
    /// Returns an error for unreadable or invalid data, retaining the current history.
    pub fn reload_search_history(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<(), SearchHistoryError> {
        self.search_history = SearchHistoryStore::load_or_default(path.as_ref())?;
        Ok(())
    }

    /// # Errors
    /// Returns an error if the current history cannot be written.
    pub fn save_search_history(&self, path: impl AsRef<Path>) -> Result<(), SearchHistoryError> {
        self.search_history.save_to_path(path)
    }
}
