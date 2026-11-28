use std::{collections::BTreeMap, fs, io, path::Path};

use faustx_core::trade_client::is_trade_league_name;
use faustx_data::{GameVersion, Locale};
use faustx_win32::CopyMode;
use gpui_kit::{Bounds, Pixels, Size, point, px, size};
use serde::{Deserialize, Serialize};

use crate::theme::DEFAULT_ID;

const FILE: &str = "settings.json";
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // Independent persisted on/off preferences.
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<WindowSizePreset>,
    pub poe_only_hotkey: bool,
    pub copy_mode: CopyMode,
    pub auto_search_on_hotkey: bool,
    pub auto_hide_on_blur: bool,
    pub position_mode: OverlayPositionMode,
    pub toast_notifications: bool,
    pub toast_corner: ToastCorner,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastCorner {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayPositionMode {
    #[default]
    Remembered,
    NearCursor,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSizePreset {
    Compact,
    #[default]
    Standard,
    Wide,
}

impl WindowSizePreset {
    pub fn dimensions(self) -> (u16, u16) {
        match self {
            Self::Compact => (680, 520),
            Self::Standard => (760, 560),
            Self::Wide => (920, 660),
        }
    }

    pub fn size(self) -> Size<Pixels> {
        let (width, height) = self.dimensions();
        size(px(f32::from(width)), px(f32::from(height)))
    }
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
            window_size: None,
            poe_only_hotkey: true,
            copy_mode: CopyMode::default(),
            auto_search_on_hotkey: true,
            auto_hide_on_blur: true,
            position_mode: OverlayPositionMode::default(),
            toast_notifications: true,
            toast_corner: ToastCorner::default(),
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

    #[test]
    fn window_size_presets_round_trip_without_changing_the_schema() -> serde_json::Result<()> {
        let legacy: Settings = serde_json::from_str(
            r#"{"schema_version":1,"window_bounds":{"x":50,"y":60,"width":800,"height":600}}"#,
        )?;
        assert!(legacy.window_size.is_none());
        assert_eq!(
            legacy.window_size.unwrap_or_default().size(),
            size(px(760.), px(560.))
        );
        for (preset, width, height) in [
            (WindowSizePreset::Compact, 680, 520),
            (WindowSizePreset::Standard, 760, 560),
            (WindowSizePreset::Wide, 920, 660),
        ] {
            let settings = Settings {
                window_size: Some(preset),
                ..legacy.clone()
            };
            let json = serde_json::to_value(&settings)?;
            assert_eq!(json["schema_version"], 1);
            let restored: Settings = serde_json::from_value(json)?;
            assert_eq!(restored, settings);
            assert_eq!(preset.dimensions(), (width, height));
            assert_eq!(
                preset.size(),
                size(px(f32::from(width)), px(f32::from(height)))
            );
        }
        Ok(())
    }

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
            poe_only_hotkey: false,
            copy_mode: CopyMode::ManualOnly,
            auto_search_on_hotkey: false,
            auto_hide_on_blur: false,
            position_mode: OverlayPositionMode::NearCursor,
            toast_notifications: false,
            toast_corner: ToastCorner::TopLeft,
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
        assert!(settings.poe_only_hotkey);
        assert!(settings.auto_search_on_hotkey);
        assert!(settings.auto_hide_on_blur);
        assert_eq!(settings.copy_mode, CopyMode::AdvancedWithFallback);
        assert_eq!(settings.position_mode, OverlayPositionMode::Remembered);
        assert!(settings.toast_notifications);
        assert_eq!(settings.toast_corner, ToastCorner::BottomRight);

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
