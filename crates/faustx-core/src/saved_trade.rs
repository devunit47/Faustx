use std::collections::HashSet;
use std::{fmt, fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::model::{GameVersion, TradeQuery};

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
pub struct SavedTradeBookmark {
    pub id: String,
    pub title: String,
    pub game: GameVersion,
    pub league: String,
    pub query: TradeQuery,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub target_price_note: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum SavedTradeError {
    Io(String),
    Json(String),
    UnsupportedVersion(u32),
    InvalidFolder(String),
    InvalidBookmark(String),
    DuplicateFolderId(String),
    DuplicateBookmarkId(String),
    GameMismatch(String),
    InvalidStatFilter(String),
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
            Self::DuplicateFolderId(id) => write!(formatter, "duplicate folder ID {id:?}"),
            Self::DuplicateBookmarkId(id) => write!(formatter, "duplicate bookmark ID {id:?}"),
            Self::GameMismatch(id) => write!(
                formatter,
                "query game differs from bookmark game for bookmark {id:?}"
            ),
            Self::InvalidStatFilter(id) => {
                write!(formatter, "invalid stat ID or bounds in bookmark {id:?}")
            }
        }
    }
}

impl std::error::Error for SavedTradeError {}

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
    /// Returns an error for unreadable files or invalid saved trade data.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, SavedTradeError> {
        let json =
            fs::read_to_string(path).map_err(|error| SavedTradeError::Io(error.to_string()))?;
        Self::import_json(&json)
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
            if folder.id.trim().is_empty() || folder.title.trim().is_empty() {
                return Err(SavedTradeError::InvalidFolder(folder.id.clone()));
            }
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

impl SavedTradeBookmark {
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
        if self.query.stats.iter().any(|filter| {
            filter.stat_id.trim().is_empty()
                || filter.min.is_some_and(|min| !min.is_finite())
                || filter.max.is_some_and(|max| !max.is_finite())
                || filter
                    .min
                    .zip(filter.max)
                    .is_some_and(|(min, max)| min > max)
        }) {
            return Err(SavedTradeError::InvalidStatFilter(self.id.clone()));
        }
        Ok(())
    }
}
