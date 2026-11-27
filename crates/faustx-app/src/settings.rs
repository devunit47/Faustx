use std::{collections::BTreeMap, fs, io, path::Path};

use faustx_core::trade_client::is_trade_league_name;
use faustx_data::{GameVersion, Locale};
use gpui_kit::{Bounds, Pixels, point, px, size};
use serde::{Deserialize, Serialize};

use crate::theme::DEFAULT_ID;

const FILE: &str = "settings.json";
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    schema_version: u32,
    pub theme_id: String,
    pub game: GameVersion,
    pub locale: Locale,
    pub leagues: BTreeMap<String, String>,
    #[serde(default)]
    pub league_lists: BTreeMap<String, Vec<String>>,
    pub client_log_path: Option<String>,
    #[serde(default)]
    pub hotkey: Option<String>,
    pub window_bounds: Option<SavedWindowBounds>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme_id: DEFAULT_ID.into(),
            game: GameVersion::Poe1,
            locale: Locale::Ja,
            leagues: BTreeMap::new(),
            league_lists: BTreeMap::new(),
            client_log_path: None,
            hotkey: None,
            window_bounds: None,
        }
    }
}

impl Settings {
    pub fn load(directory: Option<&Path>) -> (Self, Option<String>) {
        let Some(directory) = directory else {
            return (Self::default(), None);
        };
        let result = fs::read(directory.join(FILE)).and_then(|bytes| {
            let mut settings: Self = serde_json::from_slice(&bytes)?;
            if settings.schema_version != SCHEMA_VERSION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported schema_version",
                ));
            }
            settings.normalize_league_lists();
            Ok(settings)
        });
        match result {
            Ok(settings) => (settings, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (Self::default(), Some(format!("{FILE} · {error}"))),
        }
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let mut settings = self.clone();
        settings.normalize_league_lists();
        let bytes = serde_json::to_vec_pretty(&settings)?;
        faustx_core::atomic_file::write(&directory.join(FILE), &bytes)
    }

    fn normalize_league_lists(&mut self) {
        self.league_lists.retain(|game, leagues| {
            *leagues = trade_leagues(std::mem::take(leagues));
            matches!(game.as_str(), "poe1" | "poe2") && !leagues.is_empty()
        });
    }

    pub fn league(&self, game: GameVersion) -> &str {
        self.leagues
            .get(game_key(game))
            .filter(|league| is_trade_league_name(league))
            .map_or("Standard", String::as_str)
    }

    pub fn resolved_league(&self, game: GameVersion) -> &str {
        let key = game_key(game);
        let Some(leagues) = self.league_lists.get(key) else {
            return self.league(game);
        };
        if let Some(selected) = self.leagues.get(key)
            && leagues.contains(selected)
        {
            return selected;
        }
        // Prefer the current softcore league when the API lists permanent leagues first.
        leagues
            .iter()
            .find(|league| {
                !matches!(league.as_str(), "Standard" | "Ruthless")
                    && !league.starts_with("Hardcore")
                    && !league.ends_with(" Ruthless")
            })
            .or_else(|| leagues.iter().find(|league| league.as_str() == "Standard"))
            .or_else(|| leagues.first())
            .map_or("Standard", String::as_str)
    }
}

pub fn trade_leagues(leagues: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut ids = Vec::new();
    for league in leagues {
        let league = league.trim().to_owned();
        if is_trade_league_name(&league) && !ids.contains(&league) {
            ids.push(league);
        }
    }
    ids
}

pub fn game_key(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "poe1",
        GameVersion::Poe2 => "poe2",
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedWindowBounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl From<Bounds<Pixels>> for SavedWindowBounds {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }
}

impl SavedWindowBounds {
    pub fn bounds(self) -> Option<Bounds<Pixels>> {
        ([self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f32::is_finite)
            && self.width >= 320.
            && self.height >= 240.)
            .then(|| Bounds {
                origin: point(px(self.x), px(self.y)),
                size: size(px(self.width), px(self.height)),
            })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    pub struct TestDirectory(pub PathBuf);

    impl TestDirectory {
        pub fn new() -> io::Result<Self> {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("faustx-test-{}-{nonce}", std::process::id()));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    #[test]
    fn round_trips_and_atomically_replaces_settings() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let mut settings = Settings {
            theme_id: "tokyo-night".into(),
            game: GameVersion::Poe2,
            locale: Locale::En,
            leagues: [
                ("poe1".into(), "Standard".into()),
                ("poe2".into(), "Dawn".into()),
            ]
            .into(),
            league_lists: [
                ("poe1".into(), vec!["Standard".into()]),
                ("poe2".into(), vec!["Dawn".into(), "Standard".into()]),
            ]
            .into(),
            client_log_path: Some("logs/Client.txt".into()),
            hotkey: Some("Ctrl+Alt+D".into()),
            window_bounds: Some(SavedWindowBounds {
                x: -120.,
                y: 45.,
                width: 760.,
                height: 560.,
            }),
            ..Settings::default()
        };
        settings.save(&directory.0)?;
        assert_eq!(Settings::load(Some(&directory.0)), (settings.clone(), None));
        settings.client_log_path = None;
        settings.hotkey = None;
        settings.save(&directory.0)?;
        assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
        assert_eq!(fs::read_dir(&directory.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn reads_legacy_settings_and_normalizes_league_lists_on_load_and_save() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join(FILE);
        fs::write(&path, r#"{"schema_version":1,"leagues":{"poe2":"Dawn"}}"#)?;
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        assert!(warning.is_none());
        assert_eq!(settings.league(GameVersion::Poe2), "Dawn");
        assert!(settings.league_lists.is_empty());
        assert!(settings.hotkey.is_none());

        let dirty = [" Dawn ", "SSF Dawn", "Dawn", "Standard"].map(str::to_owned);
        settings.league_lists.insert("poe2".into(), dirty.to_vec());
        settings.save(&directory.0)?;
        let saved: Settings = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(saved.league_lists["poe2"], ["Dawn", "Standard"]);

        fs::write(&path, serde_json::to_vec(&settings)?)?;
        assert_eq!(Settings::load(Some(&directory.0)), (saved, None));
        Ok(())
    }

    #[test]
    fn falls_back_on_corruption_and_skips_io_when_disabled() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join(FILE);
        for json in ["{", r#"{"schema_version":2,"theme_id":"tokyo-night"}"#] {
            fs::write(&path, json)?;
            let (settings, warning) = Settings::load(Some(&directory.0));
            assert_eq!(settings, Settings::default());
            assert!(warning.is_some());
        }
        assert_eq!(Settings::load(None), (Settings::default(), None));
        Ok(())
    }
}
