mod appraisal;
mod currency_rates;
mod diagnostics;
mod display;
mod equipment;
mod events;
#[cfg(test)]
mod hidden_mod_tests;
mod item;
mod key_mods;
mod market;
mod preferences;
mod price;
#[cfg(test)]
mod query_characterization;
mod saved;
mod selection;
#[cfg(test)]
mod tests;
mod update_check;
mod workflow;

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Instant,
};

use faustx_core::{
    GameVersion, Locale, MarketScope, ReferenceError, ReferencePriceResult, TradeStatus,
    live_search::BookmarkKey, trade_client::PriceCheckResult,
};

use crate::{
    listing_sort::ListingSort,
    settings::Settings,
    theme::Themes,
    worker::{Dictionary, Jobs, ListingMarket, LocalData, Search, TradeWaitReason},
};

use currency_rates::CurrencyRates;
pub use currency_rates::WatchPairError;
pub(crate) use display::bilingual_name;
pub(crate) use display::viscera_grade_label;
pub use display::{Message, display_base_type, display_item_name, unknown_base_type};
pub use faustx_core::{AppraisalMinimum as MinimumFilter, RangeFilter as ModBounds};
pub use item::ClipboardLoad;
use price::conditions_changed;
use selection::ModSelectionSource;
pub use selection::{HiddenModReason, ItemSelection, ModRow};
use workflow::WorkflowModel;
pub use workflow::{LiveNotice, PurchaseReply, PurchaseRow, WhisperRow};
pub(crate) use workflow::{chat_error_message, valid_chat_template};

#[cfg(test)]
use faustx_core::{
    FracturedFilter, ItemRarity, SavedAppraisal, SavedTradeStore, StatKind, TradeQuery,
    parse_item_text,
};
#[cfg(test)]
use faustx_data::Catalog;

#[derive(Clone, Copy, Debug)]
pub struct RollRange {
    pub min: f64,
    pub max: f64,
    pub current: f64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingResult {
    ReferencePrice { automatic: bool },
    WatchedRates,
}

#[derive(Default)]
struct AppraisalRequests {
    trade: bool,
    reference: bool,
}

struct InFlightTradeRequest {
    id: u64,
    results_revision: u64,
    loading_message: Message,
}

type SavedItemNames =
    HashMap<GameVersion, HashMap<String, (faustx_data::LocalizedText, [String; 2])>>;

pub struct Model {
    pub market: MarketScope,
    pub locale: Locale,
    pub dictionary: Option<Dictionary>,
    saved_item_names: OnceCell<SavedItemNames>,
    catalog_file_modified_at: Option<u64>,
    pub item: Option<ItemSelection>,
    pub item_revision: u64,
    pub prices: Option<PriceCheckResult>,
    pub listing_market: ListingMarket,
    pub listing_sort: ListingSort,
    price_filters_dirty: bool,
    pub price_results_revision: u64,
    pub reference_price: Option<Result<ReferencePriceResult, ReferenceError>>,
    pub workflow: WorkflowModel,
    pub local: LocalData,
    saved_folders: [Option<String>; 2],
    pub editing_bookmark: Option<BookmarkKey>,
    pub external_search: Option<Search>,
    price_bookmark: Option<BookmarkKey>,
    pub price_search_status: TradeStatus,
    pub pinned_only: bool,
    pub warnings: Vec<String>,
    pub status: Message,
    pub diagnostic_status: Option<Message>,
    pub crash_notice: Option<Message>,
    pub tray_guidance: Option<Message>,
    pub active_hotkey: Option<String>,
    pub unpinned_hotkey: Option<String>,
    pub main_window_hotkey: Option<String>,
    pub hotkey_status: Option<Message>,
    pub data_dir: Option<PathBuf>,
    pub settings: Settings,
    pub themes: Themes,
    available_fonts: Option<Vec<String>>,
    pub settings_warning: Option<String>,
    pub settings_save_warning: Option<String>,
    pub update_check: update_check::UpdateCheck,
    saved_settings: Settings,
    pub busy: bool,
    leagues: HashMap<GameVersion, Vec<String>>,
    manual_league_updates: HashSet<GameVersion>,
    currency_rates: CurrencyRates,
    jobs: Option<Jobs>,
    catalog_syncing: HashSet<GameVersion>,
    catalog_miss_refreshed: HashSet<GameVersion>,
    clipboard_pending: Option<(String, Option<GameVersion>, bool)>,
    appraisal_requests: AppraisalRequests,
    last_trade_request_id: u64,
    in_flight_trade: Option<InFlightTradeRequest>,
    trade_retry: Option<(Instant, TradeWaitReason)>,
    pending_result: Option<PendingResult>,
}

impl Model {
    #[cfg(test)]
    pub fn new(jobs: Option<Jobs>, data_dir: Option<PathBuf>) -> Self {
        let loaded_settings = Settings::load(data_dir.as_deref());
        Self::with_settings(jobs, data_dir, loaded_settings)
    }

    pub fn with_settings(
        jobs: Option<Jobs>,
        data_dir: Option<PathBuf>,
        (settings, settings_warning): (Settings, Option<String>),
    ) -> Self {
        let themes = Themes::load(data_dir.as_deref());
        if settings_warning.is_some() {
            log::warn!("settings.json could not be loaded; saving paused");
        }
        if !themes.warnings.is_empty() {
            log::warn!("custom theme load warnings={}", themes.warnings.len());
        }
        let mut workflow = WorkflowModel::default();
        workflow.log_path = settings
            .client_log_path(settings.game)
            .unwrap_or_default()
            .into();
        workflow.active_leagues = settings.active_leagues();
        let status = if jobs.is_some() {
            Message::new("ローカルデータを読み込み中…", "Loading local data…")
        } else {
            Message::new(
                "ワーカーを起動できませんでした",
                "Could not start the worker",
            )
        };
        Self {
            market: MarketScope {
                game: settings.game,
                league: settings.resolved_league(settings.game).into(),
            },
            locale: settings.locale,
            dictionary: None,
            saved_item_names: OnceCell::new(),
            catalog_file_modified_at: None,
            item: None,
            item_revision: 0,
            prices: None,
            listing_market: ListingMarket::default(),
            listing_sort: ListingSort::default(),
            price_filters_dirty: false,
            price_results_revision: 0,
            reference_price: None,
            workflow,
            local: LocalData::default(),
            saved_folders: [None, None],
            editing_bookmark: None,
            external_search: None,
            price_bookmark: None,
            price_search_status: TradeStatus::default(),
            pinned_only: false,
            warnings: Vec::new(),
            status,
            diagnostic_status: None,
            crash_notice: None,
            tray_guidance: None,
            active_hotkey: None,
            unpinned_hotkey: None,
            main_window_hotkey: None,
            hotkey_status: None,
            data_dir,
            saved_settings: settings.clone(),
            settings,
            settings_warning,
            settings_save_warning: None,
            update_check: update_check::UpdateCheck::default(),
            themes,
            available_fonts: None,
            busy: false,
            leagues: HashMap::new(),
            manual_league_updates: HashSet::new(),
            currency_rates: CurrencyRates::default(),
            jobs,
            catalog_syncing: HashSet::new(),
            catalog_miss_refreshed: HashSet::new(),
            clipboard_pending: None,
            appraisal_requests: AppraisalRequests::default(),
            last_trade_request_id: 0,
            in_flight_trade: None,
            trade_retry: None,
            pending_result: None,
        }
    }
}
