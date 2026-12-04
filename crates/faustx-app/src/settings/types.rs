use faustx_core::exchange::{DIVINE_METADATA, base_metadata};
use faustx_data::GameVersion;
use faustx_win32::AlertSound;
use gpui_kit::{Bounds, Pixels, Size, point, px, size};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct DiagnosticsSettings {
    pub verbose_log: bool,
}

pub(super) const DEFAULT_ALERT_VOLUME: u8 = 100;

#[allow(clippy::trivially_copy_pass_by_ref)] // Serde passes the field by reference.
pub(super) fn is_default_alert_volume(volume: &u8) -> bool {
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
    pub(super) fn is_empty(&self) -> bool {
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

    pub(super) fn normalize(&mut self) {
        for sound in AlertSound::ALL {
            let path = self.get(sound).map(str::to_owned);
            self.set(sound, path.as_deref());
        }
    }
}

pub(super) const UPDATE_REPOSITORY: Option<&str> = option_env!("FAUSTX_UPDATE_REPOSITORY");
pub(super) const UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;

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

pub(super) fn valid_update_repository(repository: Option<&str>) -> Option<&str> {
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

pub(super) fn default_chat_shortcuts() -> Vec<ChatShortcut> {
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
pub enum StartupBehavior {
    ShowMain,
    #[default]
    Tray,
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
pub enum CloseBehavior {
    #[default]
    Tray,
    Quit,
}

impl CloseBehavior {
    pub fn closes_to_tray(self, tray_ready: bool) -> bool {
        self == Self::Tray && tray_ready
    }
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
            Self::Compact => (680, 620),
            Self::Standard => (760, 680),
            Self::Wide => (920, 800),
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedWindowBounds {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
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
