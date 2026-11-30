use std::io::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{collections::BTreeMap, fs, io, path::Path};

use faustx_core::exchange::{DIVINE_METADATA, base_metadata};
use faustx_core::{CorruptedFilter, ListedWithin, TradeStatus, trade_client::is_trade_league_name};
use faustx_data::{GameVersion, Locale};
use faustx_win32::{AlertSound, CopyMode};
use gpui_kit::{Bounds, Pixels, Size, point, px, size};
use serde::{Deserialize, Serialize};

use crate::theme::{DEFAULT_ID, MAX_FONT_SIZE, MIN_FONT_SIZE};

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
    pub minimize_behavior: MinimizeBehavior,
    pub tray_guidance_shown: bool,
    pub position_mode: OverlayPositionMode,
    pub toast_notifications: bool,
    #[serde(default)]
    pub offer_copied_trade_urls: bool,
    pub live_alert_sound: bool,
    pub whisper_alert_sound: bool,
    #[serde(skip_serializing_if = "is_default_alert_volume")]
    pub alert_sound_volume: u8,
    #[serde(skip_serializing_if = "AlertSoundPaths::is_empty")]
    pub alert_sounds: AlertSoundPaths,
    pub toast_corner: ToastCorner,
    pub remember_trade_filters: bool,
    pub grouped_listings: bool,
    pub unique_seller_listings: bool,
    pub hide_seller_names: bool,
    pub saved_trade_status: TradeStatus,
    pub saved_price_currency: Option<String>,
    pub saved_listed_within: ListedWithin,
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

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct DiagnosticsSettings {
    pub verbose_log: bool,
}

const DEFAULT_ALERT_VOLUME: u8 = 100;

#[allow(clippy::trivially_copy_pass_by_ref)] // Serde passes the field by reference.
fn is_default_alert_volume(volume: &u8) -> bool {
    *volume == DEFAULT_ALERT_VOLUME
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct AlertSoundPaths {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_listing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_target_hit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whisper: Option<String>,
}

impl AlertSoundPaths {
    fn is_empty(&self) -> bool {
        AlertSound::ALL
            .into_iter()
            .all(|sound| self.get(sound).is_none())
    }

    pub fn get(&self, sound: AlertSound) -> Option<&str> {
        match sound {
            AlertSound::LiveListing => &self.live_listing,
            AlertSound::LiveTargetHit => &self.live_target_hit,
            AlertSound::Whisper => &self.whisper,
        }
        .as_deref()
    }

    pub fn set(&mut self, sound: AlertSound, path: Option<&str>) {
        let field = match sound {
            AlertSound::LiveListing => &mut self.live_listing,
            AlertSound::LiveTargetHit => &mut self.live_target_hit,
            AlertSound::Whisper => &mut self.whisper,
        };
        *field = path.map(str::trim).and_then(|path| {
            let path = ['"', '\'']
                .into_iter()
                .find_map(|quote| path.strip_prefix(quote)?.strip_suffix(quote))
                .unwrap_or(path)
                .trim();
            (!path.is_empty()).then(|| path.to_owned())
        });
    }

    fn normalize(&mut self) {
        for sound in AlertSound::ALL {
            let path = self.get(sound).map(str::to_owned);
            self.set(sound, path.as_deref());
        }
    }
}

const UPDATE_REPOSITORY: Option<&str> = option_env!("FAUSTX_UPDATE_REPOSITORY");
const UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct UpdateSettings {
    // Missing fields inherit the build default, while JSON null clears it.
    pub repository: Option<String>,
    pub check_on_startup: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<CheckedRelease>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            repository: valid_update_repository(UPDATE_REPOSITORY).map(str::to_owned),
            check_on_startup: true,
            previous: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CheckedRelease {
    pub repository: String,
    pub checked_at: u64,
    pub cache: faustx_core::releases::ReleaseCache,
}

impl UpdateSettings {
    pub fn release_repository(&self) -> Option<&str> {
        valid_update_repository(self.repository.as_deref())
    }

    pub fn previous_check(&self) -> Option<&CheckedRelease> {
        self.previous.as_ref().filter(|previous| {
            self.release_repository()
                .is_some_and(|name| name.eq_ignore_ascii_case(&previous.repository))
        })
    }

    pub fn startup_check_due(&self, now: u64) -> bool {
        self.release_repository().is_some()
            && self.check_on_startup
            && self.previous_check().is_none_or(|previous| {
                now < previous.checked_at || now - previous.checked_at >= UPDATE_INTERVAL_SECS
            })
    }
}

fn valid_update_repository(repository: Option<&str>) -> Option<&str> {
    repository
        .map(str::trim)
        .filter(|name| faustx_core::releases::valid_repository(name))
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct DangerMods {
    poe1: Vec<faustx_core::danger_mod::DangerMod>,
    poe2: Vec<faustx_core::danger_mod::DangerMod>,
}

impl DangerMods {
    pub fn for_game(&self, game: GameVersion) -> &[faustx_core::danger_mod::DangerMod] {
        match game {
            GameVersion::Poe1 => &self.poe1,
            GameVersion::Poe2 => &self.poe2,
        }
    }

    pub fn for_game_mut(
        &mut self,
        game: GameVersion,
    ) -> &mut Vec<faustx_core::danger_mod::DangerMod> {
        match game {
            GameVersion::Poe1 => &mut self.poe1,
            GameVersion::Poe2 => &mut self.poe2,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMode {
    Direct,
    #[default]
    CopyOnly,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChatShortcut {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub hotkey: Option<String>,
}

fn default_chat_shortcuts() -> Vec<ChatShortcut> {
    [
        ("/exit", "/exit", None),
        ("@ thanks", "@{last_whisper} thanks", None),
    ]
    .map(|(name, command, hotkey)| ChatShortcut {
        name: name.into(),
        command: command.into(),
        hotkey: hotkey.map(str::to_owned),
    })
    .into()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WatchedCurrencyRate {
    pub from_id: String,
    pub to: MajorCurrency,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MajorCurrency {
    #[default]
    Base,
    Divine,
}

impl MajorCurrency {
    pub fn id(self, game: GameVersion) -> &'static str {
        match (self, game) {
            (Self::Base, GameVersion::Poe1) => "chaos",
            (Self::Base, GameVersion::Poe2) => "exalted",
            (Self::Divine, _) => "divine",
        }
    }

    pub fn metadata_id(self, game: GameVersion) -> &'static str {
        match self {
            Self::Base => base_metadata(game),
            Self::Divine => DIVINE_METADATA,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MinimizeBehavior {
    #[default]
    Taskbar,
    Tray,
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceWindowSizePreset {
    Compact,
    #[default]
    Standard,
    Wide,
}

impl PriceWindowSizePreset {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Wide];

    pub fn dimensions(self, height: PriceWindowHeight) -> (u16, u16) {
        let (width, base_height) = match self {
            Self::Compact => (520, 780),
            Self::Standard => (580, 900),
            Self::Wide => (660, 960),
        };
        (width, base_height + height.extra())
    }

    pub fn size(self, height: PriceWindowHeight) -> Size<Pixels> {
        let (width, height) = self.dimensions(height);
        size(px(f32::from(width)), px(f32::from(height)))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceWindowHeight {
    #[default]
    Standard,
    Tall,
    Taller,
}

impl PriceWindowHeight {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Tall, Self::Taller];

    fn extra(self) -> u16 {
        match self {
            Self::Standard => 0,
            Self::Tall => 120,
            Self::Taller => 240,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingCardSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl ListingCardSize {
    pub fn width_and_scale(self) -> (f32, f32) {
        match self {
            Self::Small => (330., 0.9),
            Self::Medium => (370., 1.),
            Self::Large => (430., 1.15),
        }
    }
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
            minimize_behavior: MinimizeBehavior::default(),
            tray_guidance_shown: false,
            position_mode: OverlayPositionMode::default(),
            toast_notifications: true,
            offer_copied_trade_urls: false,
            live_alert_sound: true,
            whisper_alert_sound: true,
            alert_sound_volume: DEFAULT_ALERT_VOLUME,
            alert_sounds: AlertSoundPaths::default(),
            toast_corner: ToastCorner::default(),
            remember_trade_filters: true,
            grouped_listings: true,
            unique_seller_listings: true,
            hide_seller_names: false,
            saved_trade_status: TradeStatus::default(),
            saved_price_currency: None,
            saved_listed_within: ListedWithin::default(),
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
    pub fn initial_price_pin(&self, hotkey_pinned: Option<bool>) -> bool {
        hotkey_pinned.unwrap_or(!self.auto_hide_on_blur)
    }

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
            settings.normalize();
            Ok(settings)
        });
        match result {
            Ok(settings) => (settings, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (Self::default(), Some(format!("{FILE} · {error}"))),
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
        let mut settings = self.clone();
        settings.normalize();
        let bytes = serde_json::to_vec_pretty(&settings)?;
        faustx_core::atomic_file::write(&directory.join(FILE), &bytes)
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
    #[test]
    fn tray_guidance_defaults_to_unseen_and_round_trips() -> serde_json::Result<()> {
        let mut settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
        assert!(!settings.tray_guidance_shown);
        settings.tray_guidance_shown = true;
        let reloaded: Settings = serde_json::from_str(&serde_json::to_string(&settings)?)?;
        assert!(reloaded.tray_guidance_shown);
        assert_eq!(reloaded.schema_version, 1);
        Ok(())
    }

    #[test]
    fn notification_audio_preserves_schema_one_and_normalizes_paths_and_volume() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let file = directory.0.join(FILE);
        fs::write(&file, r#"{"schema_version":1,"live_alert_sound":false}"#)?;
        let (legacy, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert!(!legacy.live_alert_sound);
        assert_eq!(legacy.alert_sound_volume, 100);
        assert!(legacy.alert_sounds.is_empty());
        legacy.save(&directory.0)?;
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
        assert_eq!(saved["schema_version"], 1);
        assert!(saved.get("alert_sound_volume").is_none());
        assert!(saved.get("alert_sounds").is_none());

        fs::write(
            &file,
            r#"{"schema_version":1,"alert_sound_volume":255,"alert_sounds":{"live_listing":" \"  新着.wav  \" ","live_target_hit":" '' ","whisper":" 'whisper.mp3' "}}"#,
        )?;
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert_eq!(settings.alert_sound_volume, 100);
        assert_eq!(
            settings.alert_sounds.get(AlertSound::LiveListing),
            Some("新着.wav")
        );
        assert_eq!(settings.alert_sounds.get(AlertSound::LiveTargetHit), None);
        assert_eq!(
            settings.alert_sounds.get(AlertSound::Whisper),
            Some("whisper.mp3")
        );

        settings.alert_sound_volume = 0;
        settings
            .alert_sounds
            .set(AlertSound::LiveTargetHit, Some("target.flac"));
        settings.save(&directory.0)?;
        assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
        assert_eq!(saved["schema_version"], 1);
        assert_eq!(saved["alert_sound_volume"], 0);
        Ok(())
    }

    #[test]
    fn startup_league_cache_expires_at_twenty_four_hours() {
        let mut settings = Settings::default();
        let game = GameVersion::Poe1;
        let key = game_key(game);
        let synced_at = 1_000;
        settings.leagues_synced_at.insert(key.into(), synced_at);
        assert!(settings.leagues_need_startup_sync(game, synced_at));
        settings.league_lists.insert(key.into(), Vec::new());
        assert!(settings.leagues_need_startup_sync(game, synced_at));
        settings
            .league_lists
            .insert(key.into(), vec!["Standard".into()]);
        assert!(!settings.leagues_need_startup_sync(game, synced_at + SECONDS_PER_DAY - 1));
        assert!(settings.leagues_need_startup_sync(game, synced_at + SECONDS_PER_DAY));
        settings.leagues_synced_at.clear();
        assert!(settings.leagues_need_startup_sync(game, synced_at));
    }

    #[test]
    fn sync_timestamps_are_optional_in_schema_one() -> serde_json::Result<()> {
        let mut settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
        assert!(settings.catalog_synced_at.is_empty());
        assert!(settings.leagues_synced_at.is_empty());
        let json = serde_json::to_value(&settings)?;
        assert!(json.get("catalog_synced_at").is_none());
        assert!(json.get("leagues_synced_at").is_none());

        settings.catalog_synced_at = [("poe1".into(), 10), ("other".into(), 11)].into();
        settings.leagues_synced_at = [("poe2".into(), 20), ("other".into(), 21)].into();
        settings.normalize();
        let json = serde_json::to_value(&settings)?;
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["catalog_synced_at"], serde_json::json!({"poe1": 10}));
        assert_eq!(json["leagues_synced_at"], serde_json::json!({"poe2": 20}));
        assert_eq!(serde_json::from_value::<Settings>(json)?, settings);
        Ok(())
    }
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    #[test]
    fn settings_default_to_copy_only_and_respect_explicit_chat_mode() -> serde_json::Result<()> {
        let settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
        assert_eq!(settings.chat_mode, ChatMode::CopyOnly);
        assert_eq!(
            settings
                .chat_shortcuts
                .iter()
                .map(|entry| (entry.command.as_str(), entry.hotkey.as_deref()))
                .collect::<Vec<_>>(),
            vec![("/exit", None), ("@{last_whisper} thanks", None)]
        );
        let settings: Settings = serde_json::from_str(
            r#"{"schema_version":1,"chat_mode":"copy_only","chat_shortcuts":[]}"#,
        )?;
        assert_eq!(settings.chat_mode, ChatMode::CopyOnly);
        assert!(settings.chat_shortcuts.is_empty());
        let settings: Settings =
            serde_json::from_str(r#"{"schema_version":1,"chat_mode":"direct"}"#)?;
        assert_eq!(settings.chat_mode, ChatMode::Direct);
        Ok(())
    }

    #[test]
    fn watched_currency_rates_round_trip_with_schema_one() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join(FILE);
        fs::write(&path, r#"{"schema_version":1,"game":"poe2"}"#)?;
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert_eq!(settings.game, GameVersion::Poe2);
        assert!(settings.watched_currency_rates.is_empty());
        settings.save(&directory.0)?;
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert!(json.get("watched_currency_rates").is_none());

        settings.watched_currency_rates = BTreeMap::from([
            (
                "poe1".into(),
                vec![WatchedCurrencyRate {
                    from_id: "divine".into(),
                    to: MajorCurrency::Base,
                }],
            ),
            (
                "poe2".into(),
                vec![WatchedCurrencyRate {
                    from_id: "exalted".into(),
                    to: MajorCurrency::Divine,
                }],
            ),
        ]);
        settings.save(&directory.0)?;
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(json["schema_version"], 1);
        assert_eq!(
            json["watched_currency_rates"],
            serde_json::json!({
                "poe1": [{"from_id":"divine", "to":"base"}],
                "poe2": [{"from_id":"exalted", "to":"divine"}],
            })
        );
        assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
        Ok(())
    }

    #[test]
    fn typography_is_optional_and_normalized_on_load_and_save() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join(FILE);
        fs::write(&path, r#"{"schema_version":1,"theme_id":"tokyo-night"}"#)?;
        let (legacy, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert_eq!(legacy.font_family, None);
        assert_eq!(legacy.font_size, None);
        legacy.save(&directory.0)?;
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(saved["schema_version"], 1);
        assert!(saved.get("font_family").is_none());
        assert!(saved.get("font_size").is_none());

        fs::write(
            &path,
            r#"{"schema_version":1,"font_family":" Meiryo UI ","font_size":99}"#,
        )?;
        let (loaded, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert_eq!(loaded.font_family.as_deref(), Some("Meiryo UI"));
        assert_eq!(loaded.font_size, Some(MAX_FONT_SIZE));

        let edited = Settings {
            font_family: Some("  ".into()),
            font_size: Some(1),
            ..loaded
        };
        edited.save(&directory.0)?;
        let saved: Settings = serde_json::from_slice(&fs::read(&path)?)?;
        assert_eq!(saved.font_family, None);
        assert_eq!(saved.font_size, Some(MIN_FONT_SIZE));
        Ok(())
    }

    #[test]
    fn price_pin_defaults_to_settings_and_hotkeys_override_it() {
        for auto_hide_on_blur in [false, true] {
            let settings = Settings {
                auto_hide_on_blur,
                ..Settings::default()
            };
            assert_eq!(settings.initial_price_pin(None), !auto_hide_on_blur);
            assert!(settings.initial_price_pin(Some(true)));
            assert!(!settings.initial_price_pin(Some(false)));
        }
    }

    #[test]
    fn copied_trade_url_offers_are_opt_in_for_schema_one() -> serde_json::Result<()> {
        let mut settings: Settings = serde_json::from_str(r#"{"schema_version":1}"#)?;
        assert!(!settings.offer_copied_trade_urls);
        settings.offer_copied_trade_urls = true;
        let json = serde_json::to_value(&settings)?;
        assert_eq!(json["schema_version"], 1);
        assert!(serde_json::from_value::<Settings>(json)?.offer_copied_trade_urls);
        Ok(())
    }

    #[test]
    fn window_size_presets_round_trip_without_changing_the_schema() -> serde_json::Result<()> {
        let legacy: Settings = serde_json::from_str(
            r#"{"schema_version":1,"window_bounds":{"x":50,"y":60,"width":800,"height":600}}"#,
        )?;
        assert!(legacy.window_size.is_none());
        assert!(legacy.price_window_bounds.is_none());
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
                price_window_bounds: Some(SavedWindowBounds {
                    x: 10.,
                    y: 20.,
                    width: 500.,
                    height: 740.,
                }),
                ..legacy.clone()
            };
            let json = serde_json::to_value(&settings)?;
            assert_eq!(json["schema_version"], 1);
            let restored: Settings = serde_json::from_value(json)?;
            assert_eq!(restored, settings);
            assert_eq!(restored.window_bounds, legacy.window_bounds);
            assert_eq!(preset.dimensions(), (width, height));
            assert_eq!(
                preset.size(),
                size(px(f32::from(width)), px(f32::from(height)))
            );
        }
        Ok(())
    }

    #[test]
    fn price_window_presets_preserve_schema_one_and_legacy_bounds() -> serde_json::Result<()> {
        let legacy: Settings = serde_json::from_str(
            r#"{"schema_version":1,"price_window_bounds":{"x":10,"y":20,"width":500,"height":740}}"#,
        )?;
        assert!(legacy.price_window_size.is_none());
        assert!(legacy.price_window_bounds.is_some());
        assert_eq!(legacy.price_window_height, PriceWindowHeight::Standard);
        assert_eq!(legacy.listing_card_size, ListingCardSize::Medium);
        assert_eq!(
            legacy
                .price_window_size
                .unwrap_or_default()
                .size(legacy.price_window_height),
            size(px(580.), px(900.))
        );
        let old_wide: Settings =
            serde_json::from_str(r#"{"schema_version":1,"price_window_size":"wide"}"#)?;
        assert_eq!(
            old_wide
                .price_window_size
                .unwrap_or_default()
                .dimensions(old_wide.price_window_height),
            (660, 960)
        );
        for (preset, width, base_height) in [
            (PriceWindowSizePreset::Compact, 520, 780),
            (PriceWindowSizePreset::Standard, 580, 900),
            (PriceWindowSizePreset::Wide, 660, 960),
        ] {
            for (height, extra, card_size) in [
                (PriceWindowHeight::Standard, 0, ListingCardSize::Small),
                (PriceWindowHeight::Tall, 120, ListingCardSize::Medium),
                (PriceWindowHeight::Taller, 240, ListingCardSize::Large),
            ] {
                let settings = Settings {
                    price_window_size: Some(preset),
                    price_window_height: height,
                    listing_card_size: card_size,
                    ..legacy.clone()
                };
                let json = serde_json::to_value(&settings)?;
                assert_eq!(json["schema_version"], 1);
                let restored: Settings = serde_json::from_value(json)?;
                assert_eq!(restored, settings);
                assert_eq!(restored.price_window_bounds, legacy.price_window_bounds);
                assert_eq!(preset.dimensions(height), (width, base_height + extra));
            }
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
            unpinned_hotkey: Some("Alt+D".into()),
            main_window_hotkey: Some("Ctrl+Alt+F8".into()),
            hide_seller_names: true,
            poe_only_hotkey: false,
            copy_mode: CopyMode::ManualOnly,
            auto_search_on_hotkey: false,
            auto_select_key_mods: false,
            auto_search_rare_on_hotkey: false,
            auto_hide_on_blur: false,
            minimize_behavior: MinimizeBehavior::Tray,
            position_mode: OverlayPositionMode::NearCursor,
            toast_notifications: false,
            live_alert_sound: false,
            whisper_alert_sound: false,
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
        settings.hide_seller_names = false;
        settings.client_log_path = None;
        settings.hotkey = None;
        settings.main_window_hotkey = None;
        settings.save(&directory.0)?;
        assert_eq!(Settings::load(Some(&directory.0)), (settings, None));
        assert_eq!(fs::read_dir(&directory.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn reads_legacy_settings_and_normalizes_league_lists_on_load_and_save() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join(FILE);
        fs::write(
            &path,
            r#"{"schema_version":1,"leagues":{"poe2":"Dawn"},"hotkey":"Ctrl+Alt+D"}"#,
        )?;
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        assert!(warning.is_none());
        assert_eq!(settings.league(GameVersion::Poe2), "Dawn");
        assert!(settings.league_lists.is_empty());
        assert_eq!(settings.hotkey.as_deref(), Some("Ctrl+Alt+D"));
        assert!(settings.unpinned_hotkey.is_none());
        assert!(settings.main_window_hotkey.is_none());
        assert!(settings.poe_only_hotkey);
        assert!(settings.auto_search_on_hotkey);
        assert!(settings.auto_select_key_mods);
        assert!(settings.auto_search_rare_on_hotkey);
        assert!(settings.auto_hide_on_blur);
        assert!(settings.grouped_listings);
        assert!(settings.unique_seller_listings);
        assert!(!settings.hide_seller_names);
        assert_eq!(settings.minimize_behavior, MinimizeBehavior::Taskbar);
        assert_eq!(settings.copy_mode, CopyMode::AdvancedWithFallback);
        assert_eq!(settings.position_mode, OverlayPositionMode::Remembered);
        assert!(settings.toast_notifications);
        assert!(settings.live_alert_sound);
        assert!(settings.whisper_alert_sound);
        assert_eq!(settings.toast_corner, ToastCorner::BottomRight);
        assert!(settings.remember_trade_filters);
        assert_eq!(settings.saved_trade_status, TradeStatus::Available);
        assert_eq!(settings.saved_price_currency, None);
        assert_eq!(settings.saved_listed_within, ListedWithin::Any);
        assert_eq!(settings.saved_corrupted, CorruptedFilter::Any);
        assert_eq!(settings.saved_mod_margin, 10);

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
    fn update_repository_uses_valid_build_default_and_honors_explicit_settings()
    -> serde_json::Result<()> {
        assert_eq!(valid_update_repository(None), None);
        assert_eq!(
            valid_update_repository(Some("  owner/repo  ")),
            Some("owner/repo")
        );
        assert_eq!(
            valid_update_repository(Some("https://github.com/owner/repo")),
            None
        );

        let missing: Settings = serde_json::from_str("{}")?;
        let omitted: Settings = serde_json::from_str(r#"{"updates":{}}"#)?;
        let expected = valid_update_repository(UPDATE_REPOSITORY);
        assert_eq!(missing.updates.release_repository(), expected);
        assert_eq!(omitted.updates.release_repository(), expected);

        for (json, expected) in [
            (r#"{"repository":"other/project"}"#, Some("other/project")),
            (r#"{"repository":"invalid"}"#, None),
            (r#"{"repository":null}"#, None),
        ] {
            let settings: UpdateSettings = serde_json::from_str(json)?;
            assert_eq!(settings.release_repository(), expected);
        }
        Ok(())
    }

    #[test]
    fn release_checks_use_the_current_repository_and_a_24_hour_interval() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let mut settings = Settings::default();
        assert!(settings.updates.check_on_startup);
        assert_eq!(
            settings.updates.startup_check_due(100),
            UPDATE_REPOSITORY.is_some()
        );
        settings.updates.repository = Some("owner/repo".into());
        assert!(settings.updates.startup_check_due(100));
        settings.updates.previous = Some(CheckedRelease {
            repository: "Owner/Repo".into(),
            checked_at: 100,
            cache: faustx_core::releases::ReleaseCache::default(),
        });
        settings.save(&directory.0)?;
        let (mut settings, warning) = Settings::load(Some(&directory.0));
        assert!(warning.is_none());
        assert!(
            !settings
                .updates
                .startup_check_due(100 + UPDATE_INTERVAL_SECS - 1)
        );
        assert!(
            settings
                .updates
                .startup_check_due(100 + UPDATE_INTERVAL_SECS)
        );
        settings.updates.repository = Some("owner/other-repo".into());
        assert!(settings.updates.startup_check_due(100));
        settings.updates.check_on_startup = false;
        assert!(!settings.updates.startup_check_due(100));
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
