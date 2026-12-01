use std::fs::{self, File, OpenOptions};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::GameVersion;
use crate::saved_trade::{
    BookmarkPatch, GameSavedTrades, ImportSummary, LEGACY_SAVED_TRADES_FILE, SavedTradeBookmark,
    SavedTradeError, SavedTradeFolder, SavedTradeStore, saved_trades_file_name,
};

use super::CoreService;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct BookmarkFilter {
    pub game: Option<GameVersion>,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BookmarkMatch<'a> {
    pub folder_id: &'a str,
    pub folder_title: &'a str,
    pub bookmark: &'a SavedTradeBookmark,
}

impl CoreService {
    #[must_use]
    pub fn saved_trades(&self) -> &SavedTradeStore {
        &self.saved_trades
    }

    /// # Errors
    /// Returns an error for an unreadable file or invalid store.
    pub fn load_saved_trades(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<&SavedTradeStore, SavedTradeError> {
        self.saved_trades = SavedTradeStore::load_from_path(path)?;
        Ok(&self.saved_trades)
    }

    /// Reloads the shared store and treats a missing file as a new store.
    ///
    /// # Errors
    /// Returns an error for an unreadable or invalid file.
    pub fn reload_saved_trades(&mut self, path: impl AsRef<Path>) -> Result<(), SavedTradeError> {
        self.saved_trades = SavedTradeStore::load_or_default(path.as_ref())?;
        Ok(())
    }

    #[must_use]
    pub const fn game_saved_trades(&self) -> &GameSavedTrades {
        &self.game_saved_trades
    }

    #[must_use]
    pub const fn saved_trades_for(&self, game: GameVersion) -> &SavedTradeStore {
        self.game_saved_trades.get(game)
    }

    /// Migrates a validated legacy file once, preserving it as a backup.
    ///
    /// # Errors
    /// Returns an error if the lock, legacy file or new files cannot be accessed.
    pub fn migrate_legacy_saved_trades(directory: &Path) -> Result<bool, SavedTradeError> {
        if !directory.try_exists().map_err(SavedTradeError::from)? {
            return Ok(false);
        }
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        migrate_locked(directory)
    }

    /// # Errors
    /// Returns an error if migration, loading or validation fails.
    pub fn load_game_saved_trades(
        &mut self,
        directory: &Path,
    ) -> Result<&GameSavedTrades, SavedTradeError> {
        self.reload_game_saved_trades(directory)?;
        Ok(&self.game_saved_trades)
    }

    /// # Errors
    /// Returns an error if migration, loading or validation fails.
    pub fn reload_game_saved_trades(&mut self, directory: &Path) -> Result<(), SavedTradeError> {
        let stores = if directory.try_exists().map_err(SavedTradeError::from)? {
            let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
            migrate_locked(directory)?;
            read_game_saved_trades(directory)?
        } else {
            GameSavedTrades::default()
        };
        self.game_saved_trades = stores;
        Ok(())
    }

    /// # Errors
    /// Returns an error if migration, loading, editing, validation or saving fails.
    pub fn edit_game_saved_trades<T>(
        &mut self,
        directory: &Path,
        game: GameVersion,
        edit: impl FnOnce(&mut SavedTradeStore) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        fs::create_dir_all(directory).map_err(SavedTradeError::from)?;
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        let migrated = migrate_locked(directory)?;
        let mut store = read_game_store(directory, game)?;
        let result = edit(&mut store)?;
        store.validate_for_game(game)?;
        let migrated_stores = migrated
            .then(|| read_game_saved_trades(directory))
            .transpose()?;
        store.save_to_path(directory.join(saved_trades_file_name(game)))?;
        if let Some(stores) = migrated_stores {
            self.game_saved_trades = stores;
        }
        *self.game_saved_trades.get_mut(game) = store;
        Ok(result)
    }

    /// # Errors
    /// Returns an error if migration, loading, editing, validation or saving fails.
    pub fn edit_all_game_saved_trades<T>(
        &mut self,
        directory: &Path,
        edit: impl FnOnce(&mut GameSavedTrades) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        fs::create_dir_all(directory).map_err(SavedTradeError::from)?;
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        migrate_locked(directory)?;
        let original = read_game_saved_trades(directory)?;
        let mut edited = original.clone();
        let result = edit(&mut edited)?;
        edited.poe1.validate_for_game(GameVersion::Poe1)?;
        edited.poe2.validate_for_game(GameVersion::Poe2)?;
        write_game_stores(
            directory,
            (edited.poe1 != original.poe1).then_some(&edited.poe1),
            (edited.poe2 != original.poe2).then_some(&edited.poe2),
        )?;
        self.game_saved_trades = edited;
        Ok(result)
    }

    /// Acquires the shared write lock, edits the latest store and persists it atomically.
    ///
    /// # Errors
    /// Returns an error if locking, loading, editing or persistence fails.
    pub fn edit_saved_trades<T>(
        &mut self,
        path: &Path,
        edit: impl FnOnce(&mut SavedTradeStore) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        let _lock = lock_saved_trades(path)?;
        let mut store = SavedTradeStore::load_or_default(path)?;
        let result = edit(&mut store)?;
        self.save_saved_trades(path, store)?;
        Ok(result)
    }

    /// # Errors
    /// Returns an error if replacement fails and retains the current in-memory store.
    pub fn save_saved_trades(
        &mut self,
        path: impl AsRef<Path>,
        store: SavedTradeStore,
    ) -> Result<(), SavedTradeError> {
        store.save_to_path(path)?;
        self.saved_trades = store;
        Ok(())
    }

    /// # Errors
    /// Returns an error if the current store cannot be written.
    pub fn persist_saved_trades(&self, path: impl AsRef<Path>) -> Result<(), SavedTradeError> {
        self.saved_trades.save_to_path(path)
    }

    /// # Errors
    /// Returns an error for a blank title.
    pub fn create_folder(&mut self, title: String) -> Result<String, SavedTradeError> {
        self.saved_trades.create_folder(title)
    }

    /// # Errors
    /// Returns an error for a missing folder or blank title.
    pub fn rename_folder(&mut self, folder_id: &str, title: String) -> Result<(), SavedTradeError> {
        self.saved_trades.rename_folder(folder_id, title)
    }

    /// Deletes the folder and its bookmarks.
    ///
    /// # Errors
    /// Returns an error for a missing folder.
    pub fn delete_folder(&mut self, folder_id: &str) -> Result<SavedTradeFolder, SavedTradeError> {
        self.saved_trades.delete_folder(folder_id)
    }

    /// # Errors
    /// Returns an error for a missing folder or invalid bookmark.
    pub fn add_bookmark(
        &mut self,
        folder_id: &str,
        bookmark: SavedTradeBookmark,
    ) -> Result<String, SavedTradeError> {
        self.saved_trades.add_bookmark(folder_id, bookmark)
    }

    /// # Errors
    /// Returns an error for an invalid patch, missing bookmark or missing destination folder.
    pub fn update_bookmark(
        &mut self,
        bookmark_id: &str,
        patch: BookmarkPatch,
    ) -> Result<(), SavedTradeError> {
        self.saved_trades.update_bookmark(bookmark_id, patch)
    }

    /// # Errors
    /// Returns an error for a missing bookmark.
    pub fn delete_bookmark(
        &mut self,
        bookmark_id: &str,
    ) -> Result<SavedTradeBookmark, SavedTradeError> {
        self.saved_trades.delete_bookmark(bookmark_id)
    }

    #[must_use]
    pub fn filter_bookmarks(&self, filter: &BookmarkFilter) -> Vec<BookmarkMatch<'_>> {
        self.saved_trades
            .filter_bookmarks(filter.game, &filter.query)
            .into_iter()
            .map(|(folder, bookmark)| BookmarkMatch {
                folder_id: &folder.id,
                folder_title: &folder.title,
                bookmark,
            })
            .collect()
    }

    /// # Errors
    /// Returns an error for a missing folder or invalid record.
    pub fn export_folder_json(&self, folder_id: &str) -> Result<String, SavedTradeError> {
        self.saved_trades.export_folder_json(folder_id)
    }

    /// # Errors
    /// Returns an error if the store cannot be serialized.
    pub fn export_all_json(&self) -> Result<String, SavedTradeError> {
        self.saved_trades.export_all_json()
    }

    /// # Errors
    /// Returns an error if either store is invalid.
    pub fn import_json_merge(&mut self, json: &str) -> Result<ImportSummary, SavedTradeError> {
        self.saved_trades.import_json_merge(json)
    }
}

fn lock_saved_trades(path: &Path) -> Result<File, SavedTradeError> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .map_err(SavedTradeError::from)?;
    lock.lock().map_err(SavedTradeError::from)?;
    Ok(lock)
}

fn migrate_locked(directory: &Path) -> Result<bool, SavedTradeError> {
    let legacy = directory.join(LEGACY_SAVED_TRADES_FILE);
    let marker = directory.join("saved-trades.json.migration-complete");
    if marker.try_exists().map_err(SavedTradeError::from)?
        || !legacy.try_exists().map_err(SavedTradeError::from)?
    {
        return Ok(false);
    }
    let exists = |game| {
        directory
            .join(saved_trades_file_name(game))
            .try_exists()
            .map_err(SavedTradeError::from)
    };
    let missing_poe1 = !exists(GameVersion::Poe1)?;
    let missing_poe2 = !exists(GameVersion::Poe2)?;
    let needs_migration = missing_poe1 || missing_poe2;
    if needs_migration {
        let (poe1, poe2) = SavedTradeStore::load_from_path(legacy)?.split_by_game();
        write_game_stores(
            directory,
            missing_poe1.then_some(&poe1),
            missing_poe2.then_some(&poe2),
        )?;
    }
    // Keep the legacy backup, but never restore it over later edits or deletions.
    crate::atomic_file::write(&marker, b"").map_err(SavedTradeError::from)?;
    Ok(needs_migration)
}

fn read_game_saved_trades(directory: &Path) -> Result<GameSavedTrades, SavedTradeError> {
    Ok(GameSavedTrades {
        poe1: read_game_store(directory, GameVersion::Poe1)?,
        poe2: read_game_store(directory, GameVersion::Poe2)?,
    })
}

fn read_game_store(
    directory: &Path,
    game: GameVersion,
) -> Result<SavedTradeStore, SavedTradeError> {
    let store = SavedTradeStore::load_or_default(&directory.join(saved_trades_file_name(game)))?;
    store.validate_for_game(game)?;
    Ok(store)
}

fn write_game_stores(
    directory: &Path,
    poe1: Option<&SavedTradeStore>,
    poe2: Option<&SavedTradeStore>,
) -> Result<(), SavedTradeError> {
    let first = directory.join(saved_trades_file_name(GameVersion::Poe1));
    let second = directory.join(saved_trades_file_name(GameVersion::Poe2));
    match (poe1, poe2) {
        (Some(poe1), Some(poe2)) => {
            let original = match fs::read(&first) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(SavedTradeError::from(error)),
            };
            poe1.save_to_path(&first)?;
            if let Err(error) = poe2.save_to_path(second) {
                let restored = match original {
                    Some(bytes) => crate::atomic_file::write(&first, &bytes),
                    None => fs::remove_file(&first),
                };
                restored.map_err(|restore| {
                    SavedTradeError::Io(format!("{error}; rollback failed: {restore}"))
                })?;
                return Err(error);
            }
            Ok(())
        }
        (Some(store), None) => store.save_to_path(first),
        (None, Some(store)) => store.save_to_path(second),
        (None, None) => Ok(()),
    }
}
