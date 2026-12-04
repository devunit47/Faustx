#[cfg(test)]
pub(crate) mod tests;
mod types;

use std::io::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{collections::BTreeMap, fs, io, path::Path};

use faustx_core::{CorruptedFilter, TradeStatus, trade_client::is_trade_league_name};
use faustx_data::{GameVersion, Locale};
use faustx_win32::CopyMode;
use serde::{Deserialize, Serialize};

use crate::theme::{DEFAULT_ID, MAX_FONT_SIZE, MIN_FONT_SIZE};
pub use types::{
    AlertSoundPaths, ChatMode, ChatShortcut, CheckedRelease, CloseBehavior, DangerMods,
    DiagnosticsSettings, ListingCardSize, MajorCurrency, MinimizeBehavior, OverlayPositionMode,
    PriceWindowHeight, PriceWindowSizePreset, SavedWindowBounds, StartupBehavior, ToastCorner,
    UpdateSettings, WatchedCurrencyRate, WindowSizePreset,
};
use types::{DEFAULT_ALERT_VOLUME, default_chat_shortcuts, is_default_alert_volume};

const FILE: &str = "settings.json";
const SCHEMA_VERSION: u32 = 1;
pub(crate) const SECONDS_PER_DAY: u64 = 86_400;
pub(crate) const CATALOG_STALE_SECS: u64 = 7 * SECONDS_PER_DAY;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // Independent persisted on/off preferences.
pub struct Settings {
    schema_version: u32,
    pub theme_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<u8>,
    pub game: GameVersion,
    pub locale: Locale,
    pub leagues: BTreeMap<String, String>,
    #[serde(default)]
    pub league_lists: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub leagues_synced_at: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub catalog_synced_at: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub watched_currency_rates: BTreeMap<String, Vec<WatchedCurrencyRate>>,
    pub client_log_path: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub client_log_paths: BTreeMap<String, String>,
    #[serde(default)]
    pub hotkey: Option<String>,
    #[serde(default)]
    pub unpinned_hotkey: Option<String>,
    #[serde(default)]
    pub main_window_hotkey: Option<String>,
    pub window_bounds: Option<SavedWindowBounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_window_bounds: Option<SavedWindowBounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<WindowSizePreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_window_size: Option<PriceWindowSizePreset>,
    pub price_window_height: PriceWindowHeight,
    pub listing_card_size: ListingCardSize,
    pub poe_only_hotkey: bool,
    pub copy_mode: CopyMode,
    pub auto_search_on_hotkey: bool,
    pub auto_select_key_mods: bool,
    pub auto_search_rare_on_hotkey: bool,
    pub auto_hide_on_blur: bool,
    #[serde(default)]
    pub startup_behavior: StartupBehavior,
    #[serde(default)]
    pub minimize_behavior: MinimizeBehavior,
    #[serde(default)]
    pub close_behavior: CloseBehavior,
    pub tray_guidance_shown: bool,
    pub position_mode: OverlayPositionMode,
    pub toast_notifications: bool,
    pub live_alert_sound: bool,
    pub whisper_alert_sound: bool,
    #[serde(skip_serializing_if = "is_default_alert_volume")]
    pub alert_sound_volume: u8,
    #[serde(skip_serializing_if = "AlertSoundPaths::is_empty")]
    pub alert_sounds: AlertSoundPaths,
    pub toast_corner: ToastCorner,
    pub grouped_listings: bool,
    pub unique_seller_listings: bool,
    // Preserved for settings.json schema v1 round trips.
    pub hide_seller_names: bool,
    pub saved_trade_status: TradeStatus,
    pub saved_price_currency: Option<String>,
    // Retained for schema v1 compatibility. Corruption is now set per item.
    pub saved_corrupted: CorruptedFilter,
    pub saved_mod_margin: u8,
    #[serde(default)]
    pub danger_mods: DangerMods,
    #[serde(default)]
    pub updates: UpdateSettings,
    #[serde(default)]
    pub diagnostics: DiagnosticsSettings,
    #[serde(default)]
    pub chat_mode: ChatMode,
    #[serde(default = "default_chat_shortcuts")]
    pub chat_shortcuts: Vec<ChatShortcut>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme_id: DEFAULT_ID.into(),
            font_family: None,
            font_size: None,
            game: GameVersion::Poe1,
            locale: Locale::Ja,
            leagues: BTreeMap::new(),
            league_lists: BTreeMap::new(),
            leagues_synced_at: BTreeMap::new(),
            catalog_synced_at: BTreeMap::new(),
            watched_currency_rates: BTreeMap::new(),
            client_log_path: None,
            client_log_paths: BTreeMap::new(),
            hotkey: None,
            unpinned_hotkey: None,
            main_window_hotkey: None,
            window_bounds: None,
            price_window_bounds: None,
            window_size: None,
            price_window_size: None,
            price_window_height: PriceWindowHeight::default(),
            listing_card_size: ListingCardSize::default(),
            poe_only_hotkey: true,
            copy_mode: CopyMode::default(),
            auto_search_on_hotkey: true,
            auto_select_key_mods: true,
            auto_search_rare_on_hotkey: true,
            auto_hide_on_blur: true,
            startup_behavior: StartupBehavior::default(),
            minimize_behavior: MinimizeBehavior::default(),
            close_behavior: CloseBehavior::default(),
            tray_guidance_shown: false,
            position_mode: OverlayPositionMode::default(),
            toast_notifications: true,
            live_alert_sound: true,
            whisper_alert_sound: true,
            alert_sound_volume: DEFAULT_ALERT_VOLUME,
            alert_sounds: AlertSoundPaths::default(),
            toast_corner: ToastCorner::default(),
            grouped_listings: true,
            unique_seller_listings: true,
            hide_seller_names: false,
            saved_trade_status: TradeStatus::default(),
            saved_price_currency: None,
            saved_corrupted: CorruptedFilter::default(),
            saved_mod_margin: 10,
            danger_mods: DangerMods::default(),
            updates: UpdateSettings::default(),
            diagnostics: DiagnosticsSettings::default(),
            chat_mode: ChatMode::default(),
            chat_shortcuts: default_chat_shortcuts(),
        }
    }
}

impl Settings {
    pub fn client_log_path(&self, game: GameVersion) -> Option<&str> {
        self.client_log_paths
            .get(game_key(game))
            .map(String::as_str)
            .or_else(|| {
                let path = self.client_log_path.as_deref()?;
                game_for_log(Path::new(path))
                    .is_none_or(|detected| detected == game)
                    .then_some(path)
            })
    }

    pub fn set_client_log_path(&mut self, game: GameVersion, path: &str) {
        self.remember_legacy_client_log_path();
        let target = game_for_log(Path::new(path)).unwrap_or(game);
        let key = game_key(target);
        if path.is_empty() {
            self.client_log_paths.remove(key);
            self.client_log_path = None;
        } else {
            self.client_log_paths.insert(key.into(), path.into());
            self.client_log_path = Some(path.into());
        }
    }

    pub(crate) fn remember_legacy_client_log_path(&mut self) {
        if self.client_log_paths.is_empty()
            && let Some(path) = self
                .client_log_path
                .as_ref()
                .filter(|path| !path.is_empty())
        {
            let game = game_for_log(Path::new(path)).unwrap_or(self.game);
            self.client_log_paths
                .insert(game_key(game).into(), path.clone());
        }
    }

    pub fn initial_price_pin(&self, hotkey_pinned: Option<bool>) -> bool {
        hotkey_pinned.unwrap_or(!self.auto_hide_on_blur)
    }

    pub fn load(directory: Option<&Path>) -> (Self, Option<String>) {
        Self::load_with_first_run(directory).0
    }

    pub fn load_with_first_run(directory: Option<&Path>) -> ((Self, Option<String>), bool) {
        let Some(directory) = directory else {
            return ((Self::default(), None), false);
        };
        let result = fs::read(directory.join(FILE)).and_then(|bytes| {
            let mut settings: Self = serde_json::from_slice(&bytes)?;
            if settings.schema_version != SCHEMA_VERSION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported schema_version",
                ));
            }
            settings.normalize();
            Ok(settings)
        });
        match result {
            Ok(settings) => ((settings, None), false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                ((Self::default(), None), true)
            }
            Err(error) => ((Self::default(), Some(format!("{FILE} · {error}"))), false),
        }
    }

    pub fn resume_saving(&self, directory: &Path) -> io::Result<()> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs();
        let original = fs::read(directory.join(FILE))?;
        let stem = format!("{FILE}.broken-{timestamp}");
        for index in 0_u64.. {
            let name = if index == 0 {
                stem.clone()
            } else {
                format!("{stem}-{index}")
            };
            let path = directory.join(name);
            let mut backup = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(backup) => backup,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let result = backup.write_all(&original).and_then(|()| backup.sync_all());
            drop(backup);
            if let Err(error) = result {
                drop(fs::remove_file(path));
                return Err(error);
            }
            break;
        }
        self.save(directory)
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        faustx_core::atomic_file::write(&directory.join(FILE), &self.to_json()?)
    }

    pub fn save_first_run(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir_all(directory)?;
        let bytes = self.to_json()?;
        let path = directory.join(FILE);
        // A file may have appeared since loading. Never replace it on first launch.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        if result.is_err() {
            drop(fs::remove_file(path));
        }
        result
    }

    fn to_json(&self) -> io::Result<Vec<u8>> {
        let mut settings = self.clone();
        settings.normalize();
        Ok(serde_json::to_vec_pretty(&settings)?)
    }

    fn normalize(&mut self) {
        self.normalize_typography();
        self.normalize_league_lists();
        self.alert_sound_volume = self.alert_sound_volume.min(100);
        self.alert_sounds.normalize();
        self.leagues_synced_at
            .retain(|game, _| matches!(game.as_str(), "poe1" | "poe2"));
        self.catalog_synced_at
            .retain(|game, _| matches!(game.as_str(), "poe1" | "poe2"));
    }

    pub fn leagues_need_startup_sync(&self, game: GameVersion, now_unix_secs: u64) -> bool {
        let key = game_key(game);
        self.league_lists.get(key).is_none_or(Vec::is_empty)
            || self
                .leagues_synced_at
                .get(key)
                .is_none_or(|&synced_at| now_unix_secs.saturating_sub(synced_at) >= SECONDS_PER_DAY)
    }

    pub fn normalize_typography(&mut self) {
        self.font_family = self
            .font_family
            .as_deref()
            .map(str::trim)
            .filter(|family| !family.is_empty())
            .map(str::to_owned);
        self.font_size = self
            .font_size
            .map(|size| size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE));
    }

    fn normalize_league_lists(&mut self) {
        self.league_lists.retain(|game, leagues| {
            *leagues = trade_leagues(std::mem::take(leagues));
            matches!(game.as_str(), "poe1" | "poe2") && !leagues.is_empty()
        });
    }

    pub fn active_leagues(&self) -> ActiveLeagues {
        ActiveLeagues {
            poe1: self.resolved_league(GameVersion::Poe1).into(),
            poe2: self.resolved_league(GameVersion::Poe2).into(),
        }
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
                !is_private_league(league)
                    && !matches!(league.as_str(), "Standard" | "Ruthless")
                    && !league.starts_with("Hardcore")
                    && !league.ends_with(" Ruthless")
            })
            .or_else(|| leagues.iter().find(|league| league.as_str() == "Standard"))
            .or_else(|| leagues.iter().find(|league| !is_private_league(league)))
            .or_else(|| leagues.first())
            .map_or("Standard", String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveLeagues {
    poe1: String,
    poe2: String,
}

impl Default for ActiveLeagues {
    fn default() -> Self {
        Settings::default().active_leagues()
    }
}

impl ActiveLeagues {
    pub fn set(&mut self, game: GameVersion, league: &str) {
        let selected = match game {
            GameVersion::Poe1 => &mut self.poe1,
            GameVersion::Poe2 => &mut self.poe2,
        };
        league.clone_into(selected);
    }

    pub fn get(&self, game: GameVersion) -> &str {
        match game {
            GameVersion::Poe1 => &self.poe1,
            GameVersion::Poe2 => &self.poe2,
        }
    }
}

pub fn is_private_league(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric()).any(|token| {
        token.eq_ignore_ascii_case("private")
            || token.split_at_checked(2).is_some_and(|(prefix, id)| {
                prefix.eq_ignore_ascii_case("PL")
                    && !id.is_empty()
                    && id.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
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

pub(crate) fn game_for_log(path: &Path) -> Option<GameVersion> {
    path.ancestors().skip(1).find_map(|parent| {
        let directory = parent.file_name()?.to_str()?;
        if directory.eq_ignore_ascii_case("Path of Exile 2") {
            Some(GameVersion::Poe2)
        } else if directory.eq_ignore_ascii_case("Path of Exile") {
            Some(GameVersion::Poe1)
        } else {
            None
        }
    })
}
