use std::{collections::HashSet, fmt, fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::model::GameVersion;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CustomRateEntry {
    pub game: GameVersion,
    pub league: String,
    /// Exchange metadata ID or the game's catalog currency ID.
    pub currency_id: String,
    /// Base currency per unit, in Chaos (`PoE1`) or Exalted (`PoE2`).
    pub base_amount: f64,
    #[serde(default)]
    pub note: String,
}

impl CustomRateEntry {
    fn validate(&self) -> Result<(), CustomRateError> {
        if self.league.trim().is_empty() || self.currency_id.trim().is_empty() {
            return Err(CustomRateError::InvalidKey);
        }
        if !self.base_amount.is_finite() || self.base_amount <= 0.0 {
            return Err(CustomRateError::InvalidAmount);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CustomRateStore {
    schema_version: u32,
    entries: Vec<CustomRateEntry>,
}

impl Default for CustomRateStore {
    fn default() -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum CustomRateError {
    Io(String),
    Json(String),
    UnsupportedVersion(u32),
    InvalidKey,
    InvalidAmount,
    DuplicateRate(String),
}

impl fmt::Display for CustomRateError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(out, "custom rate file: {error}"),
            Self::Json(error) => write!(out, "invalid custom rate JSON: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(out, "unsupported custom rate version {version}")
            }
            Self::InvalidKey => {
                out.write_str("custom rate league and currency ID must be nonblank")
            }
            Self::InvalidAmount => {
                out.write_str("custom rate must be finite and greater than zero")
            }
            Self::DuplicateRate(id) => write!(out, "duplicate custom rate for {id:?}"),
        }
    }
}

impl std::error::Error for CustomRateError {}

impl CustomRateStore {
    pub const SCHEMA_VERSION: u32 = 1;

    /// Replaces any existing rate for the same game, league and currency ID.
    ///
    /// # Errors
    /// Returns an error if the key is blank or the rate is invalid.
    pub fn set_rate(&mut self, entry: CustomRateEntry) -> Result<(), CustomRateError> {
        entry.validate()?;
        if let Some(index) = self.position(entry.game, &entry.league, &entry.currency_id) {
            self.entries[index] = entry;
        } else {
            self.entries.push(entry);
        }
        Ok(())
    }

    pub fn remove_rate(
        &mut self,
        game: GameVersion,
        league: &str,
        currency_id: &str,
    ) -> Option<CustomRateEntry> {
        let index = self.position(game, league, currency_id)?;
        Some(self.entries.remove(index))
    }

    #[must_use]
    pub fn get_rate(
        &self,
        game: GameVersion,
        league: &str,
        currency_id: &str,
    ) -> Option<&CustomRateEntry> {
        self.position(game, league, currency_id)
            .map(|index| &self.entries[index])
    }

    #[must_use]
    pub fn list_for_market(&self, game: GameVersion, league: &str) -> Vec<&CustomRateEntry> {
        self.market_rates(game, league).collect()
    }

    pub(crate) fn market_rates<'a>(
        &'a self,
        game: GameVersion,
        league: &str,
    ) -> impl Iterator<Item = &'a CustomRateEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.game == game && entry.league == league)
    }

    /// # Errors
    /// Returns an error if the file is unreadable, malformed or invalid.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, CustomRateError> {
        let bytes = fs::read(path).map_err(|error| CustomRateError::Io(error.to_string()))?;
        let store: Self = serde_json::from_slice(&bytes)
            .map_err(|error| CustomRateError::Json(error.to_string()))?;
        store.validate()?;
        Ok(store)
    }

    /// # Errors
    /// Returns an error if validation, serialization or file replacement fails.
    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), CustomRateError> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| CustomRateError::Json(error.to_string()))?;
        crate::atomic_file::write(path.as_ref(), &bytes)
            .map_err(|error| CustomRateError::Io(error.to_string()))
    }

    fn position(&self, game: GameVersion, league: &str, currency_id: &str) -> Option<usize> {
        self.entries.iter().position(|entry| {
            entry.game == game && entry.league == league && entry.currency_id == currency_id
        })
    }

    fn validate(&self) -> Result<(), CustomRateError> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err(CustomRateError::UnsupportedVersion(self.schema_version));
        }
        let mut keys = HashSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !keys.insert((entry.game, &entry.league, &entry.currency_id)) {
                return Err(CustomRateError::DuplicateRate(entry.currency_id.clone()));
            }
        }
        Ok(())
    }
}
