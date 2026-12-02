use std::collections::HashSet;
use std::{fmt, fs, path::Path};

use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::model::{GameVersion, TradeQuery};
use crate::{SavedAppraisal, record_id};

pub const LEGACY_SAVED_TRADES_FILE: &str = "saved-trades.json";

#[must_use]
pub const fn saved_trades_file_name(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "saved-trades-poe1.json",
        GameVersion::Poe2 => "saved-trades-poe2.json",
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameSavedTrades {
    pub poe1: SavedTradeStore,
    pub poe2: SavedTradeStore,
}

impl GameSavedTrades {
    #[must_use]
    pub const fn get(&self, game: GameVersion) -> &SavedTradeStore {
        match game {
            GameVersion::Poe1 => &self.poe1,
            GameVersion::Poe2 => &self.poe2,
        }
    }

    pub const fn get_mut(&mut self, game: GameVersion) -> &mut SavedTradeStore {
        match game {
            GameVersion::Poe1 => &mut self.poe1,
            GameVersion::Poe2 => &mut self.poe2,
        }
    }

    #[must_use]
    pub fn find_bookmark(&self, game: GameVersion, id: &str) -> Option<&SavedTradeBookmark> {
        let store = self.get(game);
        let (folder, bookmark) = store.bookmark_position(id)?;
        Some(&store.folders[folder].bookmarks[bookmark])
    }

    pub fn all_bookmarks(&self) -> impl Iterator<Item = &SavedTradeBookmark> {
        [&self.poe1, &self.poe2]
            .into_iter()
            .flat_map(|store| &store.folders)
            .flat_map(|folder| &folder.bookmarks)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedTradeStore {
    pub schema_version: u32,
    pub folders: Vec<SavedTradeFolder>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedTradeFolder {
    pub id: String,
    pub title: String,
    pub bookmarks: Vec<SavedTradeBookmark>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TargetPrice {
    pub max_amount: f64,
    pub currency: String,
}

impl TargetPrice {
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.max_amount.is_finite() && self.max_amount > 0.0 && !self.currency.trim().is_empty()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedTradeBookmark {
    pub id: String,
    pub title: String,
    pub game: GameVersion,
    /// League recorded at save time for export compatibility.
    pub league: String,
    pub query: TradeQuery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appraisal: Option<SavedAppraisal>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub target_price_note: String,
    /// Legacy flag preserved when importing and exporting saved trades.
    #[serde(default)]
    pub follow_active_league: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_price: Option<TargetPrice>,
    #[serde(default)]
    pub alert_only_under_target: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct BookmarkPatch {
    pub title: Option<String>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub target_price_note: Option<String>,
    // An omitted field leaves the target unchanged; explicit null clears it.
    #[serde(default, skip_serializing_if = "TargetPricePatch::is_unchanged")]
    pub target_price: TargetPricePatch,
    pub alert_only_under_target: Option<bool>,
    pub folder_id: Option<String>,
    pub league: Option<String>,
    pub query: Option<TradeQuery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appraisal: Option<SavedAppraisal>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum TargetPricePatch {
    Set(TargetPrice),
    Clear,
    #[default]
    #[serde(skip)]
    Unchanged,
}

impl TargetPricePatch {
    fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ImportSummary {
    pub added_folders: usize,
    pub added_bookmarks: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum SavedTradeError {
    Io(String),
    Json(String),
    UnsupportedVersion(u32),
    InvalidFolder(String),
    InvalidBookmark(String),
    FolderNotFound(String),
    BookmarkNotFound(String),
    DuplicateFolderId(String),
    DuplicateBookmarkId(String),
    GameMismatch(String),
    InvalidStatFilter(String),
    InvalidTargetPrice(String),
}

impl fmt::Display for SavedTradeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "saved trade file: {message}"),
            Self::Json(message) => write!(formatter, "invalid saved trade JSON: {message}"),
            Self::UnsupportedVersion(version) => write!(
                formatter,
                "unsupported saved trade schema version {version}"
            ),
            Self::InvalidFolder(id) => {
                write!(formatter, "missing folder ID or title for folder {id:?}")
            }
            Self::InvalidBookmark(id) => write!(
                formatter,
                "missing bookmark ID, title or league for bookmark {id:?}"
            ),
            Self::FolderNotFound(id) => write!(formatter, "folder {id:?} was not found"),
            Self::BookmarkNotFound(id) => write!(formatter, "bookmark {id:?} was not found"),
            Self::DuplicateFolderId(id) => write!(formatter, "duplicate folder ID {id:?}"),
            Self::DuplicateBookmarkId(id) => write!(formatter, "duplicate bookmark ID {id:?}"),
            Self::GameMismatch(id) => write!(formatter, "game mismatch for bookmark {id:?}"),
            Self::InvalidTargetPrice(id) => {
                write!(
                    formatter,
                    "invalid target amount or currency in bookmark {id:?}"
                )
            }
            Self::InvalidStatFilter(id) => {
                write!(formatter, "invalid stat ID or bounds in bookmark {id:?}")
            }
        }
    }
}

impl std::error::Error for SavedTradeError {}

impl From<std::io::Error> for SavedTradeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl Default for SavedTradeStore {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            folders: Vec::new(),
        }
    }
}

impl SavedTradeStore {
    pub const SCHEMA_VERSION: u32 = 1;

    /// # Errors
    /// Returns an error if the title is blank.
    pub fn create_folder(&mut self, title: impl Into<String>) -> Result<String, SavedTradeError> {
        let id = record_id::next("folder", |id| self.folders.iter().any(|f| f.id == id));
        let folder = SavedTradeFolder {
            id: id.clone(),
            title: title.into(),
            bookmarks: Vec::new(),
        };
        folder.validate()?;
        self.folders.push(folder);
        Ok(id)
    }

    /// # Errors
    /// Returns an error if the folder does not exist or the title is blank.
    pub fn rename_folder(
        &mut self,
        folder_id: &str,
        title: impl Into<String>,
    ) -> Result<(), SavedTradeError> {
        let index = self.folder_index(folder_id)?;
        let title = title.into();
        if title.trim().is_empty() {
            return Err(SavedTradeError::InvalidFolder(folder_id.to_owned()));
        }
        self.folders[index].title = title;
        Ok(())
    }

    /// Deletes the folder and all of its bookmarks.
    ///
    /// # Errors
    /// Returns an error if the folder does not exist.
    pub fn delete_folder(&mut self, folder_id: &str) -> Result<SavedTradeFolder, SavedTradeError> {
        let index = self.folder_index(folder_id)?;
        Ok(self.folders.remove(index))
    }

    /// Creates a bookmark with a fresh ID, replacing the input ID.
    ///
    /// # Errors
    /// Returns an error if the folder does not exist or the bookmark is invalid.
    pub fn add_bookmark(
        &mut self,
        folder_id: &str,
        bookmark: SavedTradeBookmark,
    ) -> Result<String, SavedTradeError> {
        let folder = self.folder_index(folder_id)?;
        let bookmark = self.prepare_bookmark(bookmark)?;
        let id = bookmark.id.clone();
        self.folders[folder].bookmarks.push(bookmark);
        Ok(id)
    }

    /// Adds a bookmark to the specified folder, or finds or creates the default folder.
    ///
    /// # Errors
    /// Returns an error for an invalid bookmark or folder.
    pub fn add_to_folder(
        &mut self,
        folder_id: Option<&str>,
        folder_title: &str,
        bookmark: SavedTradeBookmark,
    ) -> Result<(String, String), SavedTradeError> {
        let bookmark = self.prepare_bookmark(bookmark)?;
        let folder = match folder_id {
            Some(id) => self.folder_index(id)?,
            None => {
                if let Some(index) = self
                    .folders
                    .iter()
                    .position(|folder| folder.title == folder_title)
                {
                    index
                } else {
                    let index = self.folders.len();
                    drop(self.create_folder(folder_title)?);
                    index
                }
            }
        };
        let destination = &mut self.folders[folder];
        let ids = (destination.id.clone(), bookmark.id.clone());
        destination.bookmarks.push(bookmark);
        Ok(ids)
    }

    fn prepare_bookmark(
        &self,
        mut bookmark: SavedTradeBookmark,
    ) -> Result<SavedTradeBookmark, SavedTradeError> {
        bookmark.id = record_id::next("bookmark", |id| self.bookmark_position(id).is_some());
        bookmark.validate()?;
        bookmark.validate_query_for_save()?;
        Ok(bookmark)
    }

    /// Applies the entire patch after validation. A moved bookmark keeps its ID.
    ///
    /// # Errors
    /// Returns an error if either ID does not exist or the updated bookmark is invalid.
    pub fn update_bookmark(
        &mut self,
        bookmark_id: &str,
        patch: BookmarkPatch,
    ) -> Result<(), SavedTradeError> {
        let (folder, position) = self.require_bookmark(bookmark_id)?;
        let destination = patch
            .folder_id
            .as_deref()
            .map(|id| self.folder_index(id))
            .transpose()?
            .unwrap_or(folder);
        let original = &self.folders[folder].bookmarks[position];
        let query_edited = patch.query.is_some();
        let updated = SavedTradeBookmark {
            id: original.id.clone(),
            game: original.game,
            title: patch.title.unwrap_or_else(|| original.title.clone()),
            tags: patch.tags.unwrap_or_else(|| original.tags.clone()),
            note: patch.note.unwrap_or_else(|| original.note.clone()),
            target_price_note: patch
                .target_price_note
                .unwrap_or_else(|| original.target_price_note.clone()),
            follow_active_league: original.follow_active_league,
            target_price: match patch.target_price {
                TargetPricePatch::Set(price) => Some(price),
                TargetPricePatch::Clear => None,
                TargetPricePatch::Unchanged => original.target_price.clone(),
            },
            alert_only_under_target: patch
                .alert_only_under_target
                .unwrap_or(original.alert_only_under_target),
            league: patch.league.unwrap_or_else(|| original.league.clone()),
            appraisal: patch
                .appraisal
                .or_else(|| original.appraisal_after_query_edit(patch.query.as_ref())),
            query: patch.query.unwrap_or_else(|| original.query.clone()),
        };
        updated.validate()?;
        if query_edited {
            updated.validate_query_for_save()?;
        }
        if destination == folder {
            self.folders[folder].bookmarks[position] = updated;
        } else {
            self.folders[folder].bookmarks.remove(position);
            self.folders[destination].bookmarks.push(updated);
        }
        Ok(())
    }

    /// # Errors
    /// Returns an error if the bookmark does not exist.
    pub fn delete_bookmark(
        &mut self,
        bookmark_id: &str,
    ) -> Result<SavedTradeBookmark, SavedTradeError> {
        let (folder, position) = self.require_bookmark(bookmark_id)?;
        Ok(self.folders[folder].bookmarks.remove(position))
    }

    #[must_use]
    pub fn filter_bookmarks(
        &self,
        game: Option<GameVersion>,
        query: &str,
    ) -> Vec<(&SavedTradeFolder, &SavedTradeBookmark)> {
        let query = normalize(query);
        let mut matches = Vec::new();
        for folder in &self.folders {
            let folder_matches = normalize(&folder.title).contains(&query);
            for bookmark in &folder.bookmarks {
                if game.is_none_or(|game| bookmark.game == game)
                    && (folder_matches
                        || [&bookmark.title, &bookmark.note]
                            .into_iter()
                            .chain(&bookmark.tags)
                            .any(|field| normalize(field).contains(&query)))
                {
                    matches.push((folder, bookmark));
                }
            }
        }
        matches
    }

    /// # Errors
    /// Returns an error if the folder cannot be found, validated, or serialized.
    pub fn export_folder_json(&self, folder_id: &str) -> Result<String, SavedTradeError> {
        let index = self.folder_index(folder_id)?;
        Self {
            schema_version: self.schema_version,
            folders: vec![self.folders[index].clone()],
        }
        .export_json()
    }

    /// # Errors
    /// Returns an error if the store is invalid or cannot be serialized.
    pub fn export_all_json(&self) -> Result<String, SavedTradeError> {
        self.export_json()
    }

    /// Appends imported folders and their bookmarks, regenerating IDs that
    /// collide with the current store.
    ///
    /// # Errors
    /// Returns an error if either store is invalid, leaving the current store intact.
    pub fn import_json_merge(&mut self, json: &str) -> Result<ImportSummary, SavedTradeError> {
        self.validate()?;
        Ok(self.merge_validated(Self::import_json(json)?))
    }

    /// Appends a decoded store and regenerates conflicting IDs.
    ///
    /// # Errors
    /// Returns an error if either store fails validation.
    pub fn merge_store(&mut self, incoming: Self) -> Result<ImportSummary, SavedTradeError> {
        if incoming.folders.is_empty() {
            return Ok(ImportSummary::default());
        }
        self.validate()?;
        incoming.validate()?;
        Ok(self.merge_validated(incoming))
    }

    fn merge_validated(&mut self, mut incoming: Self) -> ImportSummary {
        let current_folders: HashSet<_> = self.folders.iter().map(|f| f.id.as_str()).collect();
        let current_bookmarks: HashSet<_> = self
            .folders
            .iter()
            .flat_map(|f| f.bookmarks.iter().map(|b| b.id.as_str()))
            .collect();
        let mut reserved_folders: HashSet<_> =
            incoming.folders.iter().map(|f| f.id.clone()).collect();
        let mut reserved_bookmarks: HashSet<_> = incoming
            .folders
            .iter()
            .flat_map(|f| f.bookmarks.iter().map(|b| b.id.clone()))
            .collect();
        let mut summary = ImportSummary {
            added_folders: incoming.folders.len(),
            added_bookmarks: 0,
        };
        for folder in &mut incoming.folders {
            if current_folders.contains(folder.id.as_str()) {
                folder.id = record_id::next("folder", |id| {
                    current_folders.contains(id) || reserved_folders.contains(id)
                });
                reserved_folders.insert(folder.id.clone());
            }
            summary.added_bookmarks += folder.bookmarks.len();
            for bookmark in &mut folder.bookmarks {
                if current_bookmarks.contains(bookmark.id.as_str()) {
                    bookmark.id = record_id::next("bookmark", |id| {
                        current_bookmarks.contains(id) || reserved_bookmarks.contains(id)
                    });
                    reserved_bookmarks.insert(bookmark.id.clone());
                }
            }
        }
        self.folders.append(&mut incoming.folders);
        summary
    }

    /// Splits a legacy store, carrying empty folders into both games.
    #[must_use]
    pub fn split_by_game(&self) -> (Self, Self) {
        self.split_games(None)
    }

    /// Splits a portable import, assigning empty folders to the selected game.
    #[must_use]
    pub fn split_for_import(&self, empty_folder_game: GameVersion) -> (Self, Self) {
        self.split_games(Some(empty_folder_game))
    }

    fn split_games(&self, empty_folder_game: Option<GameVersion>) -> (Self, Self) {
        let split = |game| Self {
            schema_version: self.schema_version,
            folders: self
                .folders
                .iter()
                .filter_map(|folder| {
                    let bookmarks: Vec<_> = folder
                        .bookmarks
                        .iter()
                        .filter(|bookmark| bookmark.game == game)
                        .cloned()
                        .collect();
                    (!bookmarks.is_empty()
                        || (folder.bookmarks.is_empty()
                            && empty_folder_game.is_none_or(|empty| empty == game)))
                    .then(|| SavedTradeFolder {
                        id: folder.id.clone(),
                        title: folder.title.clone(),
                        bookmarks,
                    })
                })
                .collect(),
        };
        (split(GameVersion::Poe1), split(GameVersion::Poe2))
    }

    /// # Errors
    /// Returns a validation error or a bookmark belonging to a different game.
    pub fn validate_for_game(&self, game: GameVersion) -> Result<(), SavedTradeError> {
        self.validate()?;
        if let Some(bookmark) = self
            .folders
            .iter()
            .flat_map(|folder| &folder.bookmarks)
            .find(|bookmark| bookmark.game != game)
        {
            return Err(SavedTradeError::GameMismatch(bookmark.id.clone()));
        }
        Ok(())
    }

    fn folder_index(&self, id: &str) -> Result<usize, SavedTradeError> {
        self.folders
            .iter()
            .position(|folder| folder.id == id)
            .ok_or_else(|| SavedTradeError::FolderNotFound(id.to_owned()))
    }

    fn bookmark_position(&self, id: &str) -> Option<(usize, usize)> {
        self.folders.iter().enumerate().find_map(|(folder, entry)| {
            entry
                .bookmarks
                .iter()
                .position(|bookmark| bookmark.id == id)
                .map(|position| (folder, position))
        })
    }

    fn require_bookmark(&self, id: &str) -> Result<(usize, usize), SavedTradeError> {
        self.bookmark_position(id)
            .ok_or_else(|| SavedTradeError::BookmarkNotFound(id.to_owned()))
    }

    /// # Errors
    /// Returns an error for unreadable files or invalid saved trade data.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, SavedTradeError> {
        let json =
            fs::read_to_string(path).map_err(|error| SavedTradeError::Io(error.to_string()))?;
        Self::import_json(&json)
    }

    pub(crate) fn load_or_default(path: &Path) -> Result<Self, SavedTradeError> {
        match fs::read_to_string(path) {
            Ok(json) => Self::import_json(&json),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(SavedTradeError::Io(error.to_string())),
        }
    }

    /// # Errors
    /// Returns an error if validation, serialization, or the atomic replacement fails.
    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), SavedTradeError> {
        let json = self.export_json()?;
        crate::atomic_file::write(path.as_ref(), json.as_bytes())
            .map_err(|error| SavedTradeError::Io(error.to_string()))
    }

    /// # Errors
    /// Returns an error for malformed JSON, an unsupported schema or invalid records.
    pub fn import_json(json: &str) -> Result<Self, SavedTradeError> {
        let store: Self =
            serde_json::from_str(json).map_err(|error| SavedTradeError::Json(error.to_string()))?;
        store.validate()?;
        Ok(store)
    }

    /// # Errors
    /// Returns an error if this store is invalid or cannot be serialized.
    pub fn export_json(&self) -> Result<String, SavedTradeError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|error| SavedTradeError::Json(error.to_string()))
    }

    /// # Errors
    /// Returns the first unsupported version, invalid record, or duplicate ID.
    pub fn validate(&self) -> Result<(), SavedTradeError> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err(SavedTradeError::UnsupportedVersion(self.schema_version));
        }
        let mut folders = HashSet::new();
        let mut bookmarks = HashSet::new();
        for folder in &self.folders {
            folder.validate()?;
            if !folders.insert(folder.id.as_str()) {
                return Err(SavedTradeError::DuplicateFolderId(folder.id.clone()));
            }
            for bookmark in &folder.bookmarks {
                bookmark.validate()?;
                if !bookmarks.insert(bookmark.id.as_str()) {
                    return Err(SavedTradeError::DuplicateBookmarkId(bookmark.id.clone()));
                }
            }
        }
        Ok(())
    }
}

impl SavedTradeFolder {
    fn validate(&self) -> Result<(), SavedTradeError> {
        if self.id.trim().is_empty() || self.title.trim().is_empty() {
            return Err(SavedTradeError::InvalidFolder(self.id.clone()));
        }
        Ok(())
    }
}

impl SavedTradeBookmark {
    fn validate_query_for_save(&self) -> Result<(), SavedTradeError> {
        if !self.query.has_valid_raw_official_payload() {
            return Err(SavedTradeError::InvalidStatFilter(self.id.clone()));
        }
        Ok(())
    }

    fn appraisal_after_query_edit(&self, query: Option<&TradeQuery>) -> Option<SavedAppraisal> {
        let appraisal = self.appraisal.as_ref()?;
        let Some(query) = query else {
            return Some(appraisal.clone());
        };
        if query.raw_official_payload.is_some() || *query == self.query {
            return None;
        }
        let price_only = TradeQuery {
            price_currency: query.price_currency.clone(),
            price_range: query.price_range,
            ..self.query.clone()
        };
        if *query != price_only {
            return None;
        }
        let mut appraisal = appraisal.clone();
        appraisal.price_currency.clone_from(&query.price_currency);
        appraisal
            .options
            .price_currency
            .clone_from(&query.price_currency);
        appraisal.options.price_range = query.price_range;
        appraisal.price_range_texts = [query.price_range.min, query.price_range.max]
            .map(|bound| bound.map_or_else(String::new, |value| value.to_string()));
        Some(appraisal)
    }

    fn validate(&self) -> Result<(), SavedTradeError> {
        if [&self.id, &self.title, &self.league]
            .iter()
            .any(|text| text.trim().is_empty())
        {
            return Err(SavedTradeError::InvalidBookmark(self.id.clone()));
        }
        if self.game != self.query.game {
            return Err(SavedTradeError::GameMismatch(self.id.clone()));
        }
        if !self.query.has_valid_stat_filters() {
            return Err(SavedTradeError::InvalidStatFilter(self.id.clone()));
        }
        if self
            .target_price
            .as_ref()
            .is_some_and(|price| !price.is_valid())
        {
            return Err(SavedTradeError::InvalidTargetPrice(self.id.clone()));
        }
        Ok(())
    }
}
