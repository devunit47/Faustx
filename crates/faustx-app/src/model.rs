mod workflow;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use faustx_core::{
    GameVersion, ImportSummary, ItemComparison, ItemRarity, Locale, MarketScope, ParsedItem,
    QueryOptions, ReferenceError, ReferencePrice, SavedTradeBookmark, SavedTradeFolder,
    SavedTradeStore, TradeQuery, build_trade_query, compare_items,
    exchange::{CurrencyConversion, ExchangeSnapshot},
    official_trade_url, parse_item_text,
    service::LookupHit,
    trade_client::{PriceCheckResult, is_trade_league_name},
};
use faustx_win32::{open_url_in_browser, read_clipboard_text, write_clipboard_text};

use crate::worker::{
    Dictionary, Event, HISTORY_FILE, Job, JobError, LocalData, Output, PricesOutput, RATES_FILE,
    SAVED_FILE, SavedAction, Search,
};
use crate::{
    settings::{Settings, game_key, trade_leagues},
    theme::{self, Themes},
};
use workflow::WorkflowModel;
pub use workflow::{LiveNotice, WhisperRow};

#[derive(Clone)]
pub struct Message {
    ja: String,
    en: String,
}

impl Message {
    pub fn new(ja: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ja: ja.into(),
            en: en.into(),
        }
    }

    pub fn text(&self, locale: Locale) -> &str {
        match locale {
            Locale::Ja => &self.ja,
            Locale::En => &self.en,
        }
    }
}

pub struct ItemSelection {
    pub item: ParsedItem,
    pub mods: Vec<bool>,
    pub pseudos: Vec<bool>,
    pub margin: u8,
    pub options: QueryOptions,
    mod_bounds: Vec<ModBounds>,
    pseudo_bounds: Vec<ModBounds>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModRow {
    Modifier(usize),
    Pseudo(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl ModBounds {
    pub fn effective_min(self, roll: Option<f64>, margin: u8) -> Option<f64> {
        self.min.or_else(|| {
            roll.map(|value| {
                let auto = value - value.abs() * (f64::from(margin) / 100.0);
                self.max.map_or(auto, |max| auto.min(max))
            })
        })
    }
}

impl ItemSelection {
    fn new(item: ParsedItem) -> Self {
        Self {
            mods: vec![false; item.modifiers.len()],
            pseudos: vec![false; item.pseudos.len()],
            margin: 10,
            options: QueryOptions::default(),
            mod_bounds: vec![ModBounds::default(); item.modifiers.len()],
            pseudo_bounds: vec![ModBounds::default(); item.pseudos.len()],
            item,
        }
    }

    pub fn bounds(&self, row: ModRow) -> ModBounds {
        match row {
            ModRow::Modifier(index) => self.mod_bounds[index],
            ModRow::Pseudo(index) => self.pseudo_bounds[index],
        }
    }

    pub fn set_bounds(&mut self, row: ModRow, bounds: ModBounds) -> bool {
        if bounds.min.is_some_and(|value| !value.is_finite())
            || bounds.max.is_some_and(|value| !value.is_finite())
            || bounds
                .min
                .zip(bounds.max)
                .is_some_and(|(min, max)| min > max)
        {
            return false;
        }
        let (stored, selected) = match row {
            ModRow::Modifier(index) => {
                if self.item.modifiers[index].stat_id.is_none() {
                    return false;
                }
                (&mut self.mod_bounds[index], &mut self.mods[index])
            }
            ModRow::Pseudo(index) => (&mut self.pseudo_bounds[index], &mut self.pseudos[index]),
        };
        *stored = bounds;
        if bounds != ModBounds::default() {
            *selected = true;
        }
        true
    }

    pub fn set_all_filters(&mut self, enabled: bool) {
        for (selected, modifier) in self.mods.iter_mut().zip(&self.item.modifiers) {
            *selected = enabled && modifier.stat_id.is_some();
        }
        self.pseudos.fill(enabled);
    }

    pub fn query(&self) -> TradeQuery {
        let mut item = self.item.clone();
        item.modifiers = item
            .modifiers
            .into_iter()
            .zip(&self.mods)
            .filter_map(|(modifier, enabled)| enabled.then_some(modifier))
            .collect();
        let selected_stat_ids = item
            .modifiers
            .iter()
            .filter_map(|modifier| modifier.stat_id.clone())
            .chain(
                item.pseudos
                    .iter()
                    .zip(&self.pseudos)
                    .filter(|(_, enabled)| **enabled)
                    .map(|(pseudo, _)| pseudo.stat_id.clone()),
            )
            .collect();
        let mut query = build_trade_query(
            &item,
            &QueryOptions {
                min_margin: f64::from(self.margin) / 100.0,
                selected_stat_ids: Some(selected_stat_ids),
                ..self.options.clone()
            },
        );
        self.apply_bounds(&mut query);
        query
    }

    fn apply_bounds(&self, query: &mut TradeQuery) {
        if self
            .mod_bounds
            .iter()
            .chain(&self.pseudo_bounds)
            .all(|bounds| *bounds == ModBounds::default())
        {
            return;
        }
        let rows = self
            .item
            .modifiers
            .iter()
            .zip(&self.mods)
            .zip(&self.mod_bounds)
            .filter_map(|((modifier, selected), bounds)| {
                let id = modifier.stat_id.as_deref().filter(|_| *selected)?;
                Some((id, modifier.trade_value(), *bounds))
            })
            .chain(
                self.item
                    .pseudos
                    .iter()
                    .zip(&self.pseudos)
                    .zip(&self.pseudo_bounds)
                    .filter(|((_, selected), _)| **selected)
                    .map(|((pseudo, _), bounds)| {
                        (pseudo.stat_id.as_str(), Some(pseudo.value), *bounds)
                    }),
            );
        for filter in &mut query.stats {
            let matching = rows.clone().filter(|(id, _, _)| *id == filter.stat_id);
            if !matching
                .clone()
                .any(|(_, _, bounds)| bounds != ModBounds::default())
            {
                continue;
            }
            let mut min = None;
            let mut max = None;
            let mut has_max = false;
            // The API accepts one bound pair per stat ID. Other selected rows with
            // that ID contribute their copied rolls to a custom aggregate maximum.
            for (_, roll, bounds) in matching {
                let row_min = bounds.effective_min(roll, self.margin);
                has_max |= bounds.max.is_some();
                if let Some(value) = row_min {
                    min = Some(min.unwrap_or(0.0) + value);
                }
                if let Some(value) = bounds.max.or_else(|| match (roll, row_min) {
                    (Some(roll), Some(min)) => Some(roll.max(min)),
                    (roll, min) => roll.or(min),
                }) {
                    max = Some(max.unwrap_or(0.0) + value);
                }
            }
            filter.min = min.filter(|value| value.is_finite());
            filter.max = max.filter(|value| has_max && value.is_finite());
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardLoad {
    New,
    Same,
    Ignored,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingResult {
    Price,
    ReferencePrice,
    Conversion,
    Bulk,
}

pub struct Model {
    pub market: MarketScope,
    pub locale: Locale,
    pub dictionary: Option<Dictionary>,
    pub item: Option<ItemSelection>,
    pub item_revision: u64,
    pub prices: Option<PriceCheckResult>,
    pub reference_price: Option<Result<ReferencePrice, ReferenceError>>,
    pub comparison_baseline: Option<ParsedItem>,
    pub comparison: Option<ItemComparison>,
    pub conversion: Option<CurrencyConversion>,
    pub workflow: WorkflowModel,
    pub local: LocalData,
    pub saved_folder: Option<String>,
    pub editing_bookmark: Option<String>,
    pub external_search: Option<Search>,
    pub pinned_only: bool,
    pub warnings: Vec<String>,
    pub status: Message,
    pub active_hotkey: Option<String>,
    pub hotkey_status: Option<Message>,
    pub data_dir: Option<PathBuf>,
    pub settings: Settings,
    pub themes: Themes,
    pub settings_warning: Option<String>,
    pub settings_save_warning: Option<String>,
    saved_settings: Settings,
    pub busy: bool,
    leagues: HashMap<GameVersion, Vec<String>>,
    manual_league_updates: HashSet<GameVersion>,
    snapshots: HashMap<MarketScope, ExchangeSnapshot>,
    jobs: Option<mpsc::Sender<Job>>,
    clipboard_pending: Option<(String, Option<GameVersion>, bool)>,
    hotkey_search_pending: bool,
    trade_retry_at: Option<Instant>,
    pending_result: Option<PendingResult>,
}

impl Model {
    pub fn new(jobs: Option<mpsc::Sender<Job>>, data_dir: Option<PathBuf>) -> Self {
        let (settings, settings_warning) = Settings::load(data_dir.as_deref());
        let themes = Themes::load(data_dir.as_deref());
        for warning in settings_warning.iter().chain(&themes.warnings) {
            eprintln!("{warning}");
        }
        let mut workflow = WorkflowModel::default();
        workflow.log_path = settings.client_log_path.clone().unwrap_or_default();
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
            item: None,
            item_revision: 0,
            prices: None,
            reference_price: None,
            comparison_baseline: None,
            comparison: None,
            conversion: None,
            workflow,
            local: LocalData::default(),
            saved_folder: None,
            editing_bookmark: None,
            external_search: None,
            pinned_only: false,
            warnings: Vec::new(),
            status,
            active_hotkey: None,
            hotkey_status: None,
            data_dir,
            saved_settings: settings.clone(),
            settings,
            settings_warning,
            settings_save_warning: None,
            themes,
            busy: false,
            leagues: HashMap::new(),
            manual_league_updates: HashSet::new(),
            snapshots: HashMap::new(),
            jobs,
            clipboard_pending: None,
            hotkey_search_pending: false,
            trade_retry_at: None,
            pending_result: None,
        }
    }

    pub fn switch_game(&mut self, game: GameVersion) {
        if self.market.game != game {
            self.market = MarketScope {
                game,
                league: self.settings.resolved_league(game).into(),
            };
            self.set_item(None);
            self.clear_comparison();
            self.clipboard_pending = None;
            self.clear_market_results();
        }
    }

    pub fn persist_settings(&mut self) {
        self.settings.game = self.market.game;
        self.settings.locale = self.locale;
        if self.settings.league(self.market.game) != self.market.league {
            self.settings.leagues.insert(
                game_key(self.market.game).into(),
                self.market.league.clone(),
            );
        }
        self.settings.client_log_path =
            (!self.workflow.log_path.is_empty()).then(|| self.workflow.log_path.clone());
        if let Some(directory) = &self.data_dir
            && self.settings != self.saved_settings
        {
            match self.settings.save(directory) {
                Ok(()) => {
                    self.saved_settings = self.settings.clone();
                    self.settings_warning = None;
                    self.settings_save_warning = None;
                }
                Err(error) => {
                    let warning = format!("settings.json · {error}");
                    if self.settings_save_warning.as_deref() != Some(&warning) {
                        eprintln!("{warning}");
                    }
                    self.settings_save_warning = Some(warning);
                }
            }
        }
    }

    pub fn reload_themes(&mut self) {
        self.themes = Themes::load(self.data_dir.as_deref());
        for warning in &self.themes.warnings {
            eprintln!("{warning}");
        }
    }

    pub fn selected_theme_id(&self) -> &str {
        if self.themes.find(&self.settings.theme_id).is_some() {
            &self.settings.theme_id
        } else {
            theme::DEFAULT_ID
        }
    }

    pub fn select_theme(&mut self, id: &str) {
        if self.themes.find(id).is_some() {
            id.clone_into(&mut self.settings.theme_id);
        }
    }

    pub fn clear_prices(&mut self) {
        self.prices = None;
        self.hotkey_search_pending = false;
        if self.pending_result == Some(PendingResult::Price) {
            self.pending_result = None;
        }
    }

    pub fn clear_conversion(&mut self) {
        self.conversion = None;
        if self.pending_result == Some(PendingResult::Conversion) {
            self.pending_result = None;
        }
    }

    fn clear_market_results(&mut self) {
        self.external_search = None;
        self.clear_prices();
        self.clear_market_valuations();
    }

    fn clear_market_valuations(&mut self) {
        self.clear_reference_price();
        self.clear_conversion();
        self.clear_bulk();
    }

    fn clear_reference_price(&mut self) {
        self.reference_price = None;
        if self.pending_result == Some(PendingResult::ReferencePrice) {
            self.pending_result = None;
        }
    }

    fn set_item(&mut self, item: Option<ParsedItem>) {
        self.item = item.map(ItemSelection::new);
        self.item_revision = self.item_revision.wrapping_add(1);
        self.clear_reference_price();
        self.update_comparison();
    }

    pub fn toggle_comparison_baseline(&mut self) {
        if self.comparison_baseline.is_some() {
            self.clear_comparison();
        } else if let Some(selection) = &self.item {
            self.comparison_baseline = Some(selection.item.clone());
        }
    }

    fn clear_comparison(&mut self) {
        self.comparison_baseline = None;
        self.comparison = None;
    }

    fn update_comparison(&mut self) {
        self.comparison = self
            .comparison_baseline
            .as_ref()
            .zip(self.item.as_ref())
            .filter(|(baseline, selection)| {
                baseline.game == selection.item.game && baseline.raw_text != selection.item.raw_text
            })
            .map(|(baseline, selection)| compare_items(baseline, &selection.item));
    }

    pub fn available_leagues(&self) -> Vec<String> {
        let official = self
            .settings
            .league_lists
            .get(game_key(self.market.game))
            .into_iter()
            .flatten();
        let observed = self.leagues.get(&self.market.game).into_iter().flatten();
        let mut leagues = trade_leagues(official.chain(observed).cloned());
        if is_trade_league_name(&self.market.league) && !leagues.contains(&self.market.league) {
            leagues.insert(0, self.market.league.clone());
        }
        if leagues.is_empty() {
            leagues.push("Standard".into());
        }
        leagues
    }

    pub fn select_league(&mut self, league: String) {
        if self.available_leagues().contains(&league) {
            self.settings
                .leagues
                .insert(game_key(self.market.game).into(), league.clone());
            if league != self.market.league {
                self.market.league = league;
                self.clear_market_results();
            }
        }
    }

    pub fn snapshot(&self) -> Option<&ExchangeSnapshot> {
        self.snapshots.get(&self.market)
    }

    pub fn read_clipboard(&mut self) {
        self.apply_clipboard(
            read_clipboard_text().map_err(|error| error.to_string()),
            None,
            false,
        );
    }

    pub fn apply_hotkey_copy(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
    ) -> ClipboardLoad {
        self.apply_clipboard(result, game, true)
    }

    fn apply_clipboard(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                self.parse_clipboard(text, game, automatic)
            }
            Ok(_) if automatic && game.is_none() => ClipboardLoad::Ignored,
            Ok(_) if automatic => {
                self.status = Message::new(
                    "アイテムをコピーできませんでした",
                    "Could not copy the item",
                );
                ClipboardLoad::Ignored
            }
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードにテキストがありません",
                    "The clipboard contains no text",
                );
                ClipboardLoad::Ignored
            }
            Err(error) => {
                self.status = Message::new(
                    format!("クリップボード読込に失敗しました · {error}"),
                    format!("Could not read the clipboard · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }

    fn parse_clipboard(
        &mut self,
        text: String,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        let game = game.unwrap_or(self.market.game);
        if automatic {
            if game == self.market.game
                && self
                    .item
                    .as_ref()
                    .is_some_and(|item| item.item.raw_text.trim().lines().eq(text.trim().lines()))
            {
                return ClipboardLoad::Same;
            }
            if faustx_core::detect_locale(text.trim_start().trim_start_matches('\u{feff}'))
                .is_none()
            {
                return ClipboardLoad::Ignored;
            }
        }
        let Some((catalog, _)) = &self.dictionary else {
            if self.jobs.is_some() {
                self.clipboard_pending = Some((text, Some(game), automatic));
                return ClipboardLoad::New;
            }
            return ClipboardLoad::Ignored;
        };
        match parse_item_text(&text, catalog, Some(game)) {
            Ok(item) => {
                self.switch_game(game);
                let auto_search =
                    automatic && self.settings.auto_search_on_hotkey && is_confirmed_item(&item);
                self.set_item(Some(item));
                self.external_search = None;
                self.clear_prices();
                self.status = Message::new("アイテムを読み込みました", "Item loaded");
                self.hotkey_search_pending = auto_search && !self.trade_rate_limited();
                self.run_pending_hotkey_search();
                ClipboardLoad::New
            }
            Err(_) if automatic => ClipboardLoad::Ignored,
            Err(error) => {
                self.status = Message::new(
                    format!("PoE アイテムを読み込めませんでした · {error}"),
                    format!("Could not parse a PoE item · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }

    fn trade_rate_limited(&self) -> bool {
        self.trade_retry_at
            .is_some_and(|until| Instant::now() < until)
    }

    fn defer_trade_searches(&mut self, seconds: u64) {
        self.trade_retry_at = Instant::now().checked_add(Duration::from_secs(seconds));
        self.hotkey_search_pending = false;
    }

    fn run_pending_hotkey_search(&mut self) {
        if self.hotkey_search_pending && self.can_submit() {
            self.hotkey_search_pending = false;
            if self.settings.auto_search_on_hotkey && !self.trade_rate_limited() {
                self.search_prices();
            }
        }
    }

    pub fn can_submit(&self) -> bool {
        !self.busy && self.jobs.is_some() && self.dictionary.is_some()
    }

    pub fn submit(&mut self, job: Job, message: Message) {
        if !self.can_submit() {
            return;
        }
        let prices = matches!(job, Job::Prices(..) | Job::LookupSearch(..));
        let reference_price = matches!(job, Job::ReferencePrice(..));
        let converts = matches!(job, Job::Convert(_));
        let assesses = matches!(
            job,
            Job::Workflow(crate::worker::workflow::WorkflowJob::AssessBulk(..))
        );
        if self
            .jobs
            .as_ref()
            .is_some_and(|sender| sender.send(job).is_ok())
        {
            self.busy = true;
            self.status = message;
            if prices {
                self.prices = None;
                self.pending_result = Some(PendingResult::Price);
            }
            if reference_price {
                self.reference_price = None;
                self.pending_result = Some(PendingResult::ReferencePrice);
            }
            if converts {
                self.conversion = None;
                self.pending_result = Some(PendingResult::Conversion);
            }
            if assesses {
                self.clear_bulk();
                self.pending_result = Some(PendingResult::Bulk);
            }
        } else {
            self.worker_stopped();
        }
    }

    pub fn search_prices(&mut self) {
        if let Some(search) = self.current_search() {
            self.submit(Job::Prices(search, self.locale), searching());
        }
    }

    pub fn search_reference_price(&mut self) {
        if let Some(selection) = &self.item {
            self.submit(
                Job::ReferencePrice(self.market.clone(), Box::new(selection.item.clone())),
                Message::new("参考価格を取得中…", "Loading reference price…"),
            );
        }
    }

    fn current_search(&self) -> Option<Search> {
        self.item.as_ref().map_or_else(
            || self.external_search.clone(),
            |item| {
                Some(Search {
                    query: item.query(),
                    league: self.market.league.clone(),
                    title: item.item.name.clone(),
                })
            },
        )
    }

    pub fn replay_search(&mut self, search: Search) {
        if !self.can_submit() {
            return;
        }
        if self.market.game != search.query.game {
            self.clear_comparison();
        }
        self.market = MarketScope {
            game: search.query.game,
            league: search.league.clone(),
        };
        self.set_item(None);
        self.clipboard_pending = None;
        self.clear_market_results();
        self.external_search = Some(search);
        self.search_prices();
    }

    pub fn search_lookup(&mut self, hit: LookupHit) {
        if self.can_submit() {
            self.set_item(None);
            self.external_search = None;
            self.submit(
                Job::LookupSearch(hit, self.market.league.clone(), self.locale),
                searching(),
            );
        }
    }

    pub fn save_lookup(&mut self, hit: LookupHit) {
        self.submit(
            Job::LookupSave(
                hit,
                self.market.league.clone(),
                self.locale,
                self.saved_folder.clone(),
            ),
            Message::new("条件を保存中…", "Saving search conditions…"),
        );
    }

    pub fn open_prices(&mut self) {
        let page = official_trade_url(self.market.game, self.locale, &self.market.league, "");
        let url = self.prices.as_ref().map_or_else(
            || page.trim_end_matches('/').to_owned(),
            |prices| prices.official_trade_url.clone(),
        );
        self.open_trade_url(&url);
    }

    pub fn open_trade_url(&mut self, url: &str) {
        self.status = match open_url_in_browser(url) {
            Ok(()) => Message::new(
                "公式 Trade をブラウザで開きました",
                "Opened official Trade in the browser",
            ),
            Err(error) => Message::new(
                format!("ブラウザ起動に失敗しました · {error}"),
                format!("Could not open the browser · {error}"),
            ),
        };
    }

    pub fn save_prices(&mut self) {
        if let Some(search) = self.current_search() {
            self.save_action(SavedAction::Add(search, self.saved_folder.clone()));
        }
    }

    pub fn saved_bookmarks(
        &self,
        query: &str,
    ) -> impl Iterator<Item = (&SavedTradeFolder, &SavedTradeBookmark)> {
        self.local
            .saved
            .filter_bookmarks(None, None, query)
            .into_iter()
            .filter(|(folder, _)| self.saved_folder.as_ref().is_none_or(|id| &folder.id == id))
    }

    pub fn save_action(&mut self, action: SavedAction) {
        self.submit(
            Job::Saved(action),
            Message::new("保存トレードを処理中…", "Working with saved trades…"),
        );
    }

    pub fn import_clipboard(&mut self) {
        if self.can_submit() {
            match read_clipboard_text() {
                Ok(Some(text)) if !text.trim().is_empty() => {
                    self.save_action(SavedAction::Import(text));
                }
                Ok(_) => {
                    self.status = Message::new(
                        "クリップボードに JSON がありません",
                        "The clipboard contains no JSON",
                    );
                }
                Err(error) => {
                    self.status = Message::new(
                        format!("クリップボード読込に失敗しました · {error}"),
                        format!("Could not read the clipboard · {error}"),
                    );
                }
            }
        }
    }

    pub fn worker_stopped(&mut self) {
        self.jobs = None;
        self.busy = false;
        self.hotkey_search_pending = false;
        self.workflow.stop_monitors();
        self.status = Message::new("ワーカーの接続が終了しました", "Worker disconnected");
    }

    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Ready {
                dictionary,
                local,
                warnings,
            } => {
                self.dictionary = Some(dictionary);
                self.local = local;
                self.warnings = warnings;
                self.status = Message::new("準備完了", "Ready");
                if let Some((text, game, automatic)) = self.clipboard_pending.take() {
                    self.parse_clipboard(text, game, automatic);
                }
            }
            Event::Complete(result) => {
                self.busy = false;
                self.status = match result {
                    Ok(output) => self.apply(output),
                    Err(JobError::RateLimit(seconds)) => {
                        self.defer_trade_searches(seconds);
                        Message::new(
                            format!(
                                "公式 Trade のレート制限（429） · {seconds} 秒待って再試行してください"
                            ),
                            format!("Official Trade rate limit (429) · retry in {seconds} s"),
                        )
                    }
                    Err(JobError::Detail(detail)) => Message::new(
                        format!("処理に失敗しました · {detail}"),
                        format!("Operation failed · {detail}"),
                    ),
                };
                self.run_pending_hotkey_search();
            }
            Event::LeaguesSynced(game, leagues) => {
                if !self.manual_league_updates.contains(&game) {
                    self.apply_league_list(game, leagues, false);
                }
            }
            Event::Workflow(update) => {
                self.apply_workflow(update);
            }
        }
    }

    fn apply(&mut self, output: Output) -> Message {
        match output {
            Output::Leagues(game, leagues) => {
                if self.apply_league_list(game, leagues, true) {
                    self.manual_league_updates.insert(game);
                    Message::new("リーグ一覧を更新しました", "Leagues updated")
                } else {
                    Message::new("リーグが見つかりませんでした", "No leagues found")
                }
            }
            Output::Prices(output) => self.apply_prices(*output),
            Output::ReferencePrice(result) => self.apply_reference_price(result),
            Output::Convert(conversion)
                if self.pending_result == Some(PendingResult::Conversion) =>
            {
                self.conversion = Some(conversion);
                Message::new("換算しました", "Amount converted")
            }
            Output::Convert(_) => conditions_changed(),
            Output::Catalog(dictionary, report, warning) => {
                if let Some(item) = &self.item {
                    let text = item.item.raw_text.clone();
                    let (catalog, _) = &dictionary;
                    if let Ok(parsed) = parse_item_text(&text, catalog, Some(self.market.game)) {
                        self.set_item(Some(parsed));
                        self.clear_prices();
                    }
                }
                self.dictionary = Some(dictionary);
                self.warnings
                    .retain(|warning| !warning.starts_with("catalog.json ·"));
                if let Some(error) = warning {
                    self.warnings.push(format!("catalog.json · {error}"));
                    Message::new(
                        "辞書を更新しました。キャッシュの保存に失敗しました",
                        "Dictionary updated. Could not save the cache.",
                    )
                } else {
                    Message::new(
                        format!(
                            "辞書を同期しました · 対訳未対応のアイテム {} 件",
                            report.unpaired_items
                        ),
                        format!(
                            "Dictionary synced · {} unpaired items",
                            report.unpaired_items
                        ),
                    )
                }
            }
            Output::Exchange(market, snapshot) => {
                if !snapshot.observed_leagues.is_empty() {
                    let known = self.leagues.remove(&market.game).unwrap_or_default();
                    self.update_leagues(
                        market.game,
                        known
                            .into_iter()
                            .chain(snapshot.observed_leagues.iter().cloned()),
                    );
                }
                let league = market.league.clone();
                if self.market == market {
                    self.clear_market_valuations();
                }
                let hours = snapshot.hours_available;
                self.snapshots.insert(market, snapshot);
                Message::new(
                    format!("{league} の相場を更新しました · {hours} 時間分"),
                    format!("{league} rates updated · {hours} hours available"),
                )
            }
            Output::Saved {
                store,
                imported,
                edited_id,
            } => self.apply_saved(store, imported, edited_id.as_deref()),
            Output::Export(json) => match write_clipboard_text(&json) {
                Ok(()) => Message::new("JSON をコピーしました", "Copied JSON"),
                Err(error) => Message::new(
                    format!("JSON をコピーできませんでした · {error}"),
                    format!("Could not copy JSON · {error}"),
                ),
            },
            Output::History(history) => {
                self.local.history = history;
                self.clear_warning(HISTORY_FILE);
                Message::new("検索履歴を更新しました", "Search history updated")
            }
            Output::Rates(market, rates) => {
                self.local.rates = rates;
                self.clear_warning(RATES_FILE);
                if market == self.market {
                    self.clear_market_valuations();
                }
                Message::new("カスタムレートを更新しました", "Custom rates updated")
            }
            Output::Workflow(update) => self.apply_workflow(update),
        }
    }

    fn apply_reference_price(&mut self, result: Result<ReferencePrice, ReferenceError>) -> Message {
        if self.pending_result != Some(PendingResult::ReferencePrice) {
            return conditions_changed();
        }
        self.pending_result = None;
        let message = if result.is_ok() {
            Message::new("参考価格を取得しました", "Reference price loaded")
        } else {
            Message::new(
                "参考価格を取得できませんでした",
                "Reference price unavailable",
            )
        };
        self.reference_price = Some(result);
        message
    }

    fn apply_prices(&mut self, output: PricesOutput) -> Message {
        self.local.history = output.history;
        self.clear_warning(HISTORY_FILE);
        if let Some(error) = output.history_warning {
            self.warnings.push(format!("{HISTORY_FILE} · {error}"));
        }
        if self.pending_result != Some(PendingResult::Price) {
            return conditions_changed();
        }
        let count = output.prices.summary.count;
        if self.item.is_none() {
            self.external_search = Some(output.search);
        }
        self.prices = Some(output.prices);
        Message::new(
            format!("価格付き出品を {count} 件取得しました"),
            format!("Fetched {count} priced listings"),
        )
    }

    fn apply_saved(
        &mut self,
        store: SavedTradeStore,
        imported: Option<ImportSummary>,
        edited_id: Option<&str>,
    ) -> Message {
        if self
            .saved_folder
            .as_ref()
            .is_some_and(|id| !store.folders.iter().any(|folder| &folder.id == id))
        {
            self.saved_folder = None;
        }
        if self.editing_bookmark.as_ref().is_some_and(|id| {
            edited_id == Some(id.as_str())
                || !store
                    .folders
                    .iter()
                    .flat_map(|folder| &folder.bookmarks)
                    .any(|bookmark| &bookmark.id == id)
        }) {
            self.editing_bookmark = None;
        }
        self.workflow.reconcile(&store, edited_id);
        self.local.saved = store;
        self.clear_warning(SAVED_FILE);
        imported.map_or_else(
            || Message::new("保存トレードを更新しました", "Saved trades updated"),
            |summary| {
                Message::new(
                    format!(
                        "{} フォルダ・{} 件を追加しました",
                        summary.added_folders, summary.added_bookmarks
                    ),
                    format!(
                        "Added {} folders and {} bookmarks",
                        summary.added_folders, summary.added_bookmarks
                    ),
                )
            },
        )
    }

    fn clear_warning(&mut self, file: &str) {
        self.warnings.retain(|warning| {
            !warning
                .strip_prefix(file)
                .is_some_and(|tail| tail.starts_with(" ·"))
        });
    }

    fn update_leagues(&mut self, game: GameVersion, leagues: impl IntoIterator<Item = String>) {
        let mut ids = trade_leagues(leagues);
        if !ids.iter().any(|id| id == "Standard") {
            ids.push("Standard".to_owned());
        }
        self.leagues.insert(game, ids);
    }

    fn apply_league_list(&mut self, game: GameVersion, leagues: Vec<String>, manual: bool) -> bool {
        let leagues = trade_leagues(leagues);
        if leagues.is_empty() {
            return false;
        }
        self.settings
            .league_lists
            .insert(game_key(game).into(), leagues);
        self.leagues.remove(&game);
        // Keep the market used by a foreground operation or a displayed result.
        if game == self.market.game
            && (manual
                || !(self.busy
                    || self.prices.is_some()
                    || self.snapshot().is_some()
                    || self.conversion.is_some()
                    || self.workflow.bulk.is_some()))
        {
            let league = self.settings.resolved_league(game);
            if self.market.league != league {
                self.market.league = league.to_owned();
                self.clear_market_results();
            }
        }
        self.persist_settings();
        true
    }
}

fn is_confirmed_item(item: &ParsedItem) -> bool {
    matches!(
        item.rarity,
        ItemRarity::Unique | ItemRarity::Currency | ItemRarity::DivinationCard | ItemRarity::Gem
    ) || item
        .category
        .as_deref()
        .and_then(|category| category.split('.').next())
        == Some("map")
}

fn searching() -> Message {
    Message::new("公式 Trade を検索中…", "Searching official Trade…")
}

fn conditions_changed() -> Message {
    Message::new(
        "条件が変更されました。新しい条件で実行できます",
        "Conditions changed. Run again with the current values.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{
        HistoryAction,
        workflow::{WorkflowJob, WorkflowUpdate},
    };
    use faustx_core::{
        BulkAssessRequest, CoreService, SearchHistoryEntry, live_search::LiveSearchNotification,
        parse_bulk_text, trade_client::PriceSummary, whisper::parse_client_log_line,
    };
    use std::collections::BTreeMap;

    const ITEM: &str = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n+20 to maximum Life";

    fn ready_model() -> (Model, mpsc::Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut model = Model::new(Some(sender), None);
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        (model, jobs)
    }

    #[test]
    fn magic_and_rare_filters_start_off_and_bulk_selection_skips_unmatched() {
        for text in [ITEM.to_owned(), ITEM.replace("Rare", "Magic")] {
            let (mut model, _) = ready_model();
            assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
            let item = model.item.as_mut().unwrap();
            assert_eq!(item.mods, [false, false]);
            assert!(!item.pseudos.is_empty());
            assert!(item.pseudos.iter().all(|selected| !selected));
            item.item.modifiers[1].stat_id = None;
            item.set_all_filters(true);
            assert_eq!(item.mods, [true, false]);
            assert!(item.pseudos.iter().all(|selected| *selected));
            item.set_all_filters(false);
            assert!(item.query().stats.is_empty());
        }
    }

    #[test]
    fn individual_mod_and_pseudo_bounds_reach_the_trade_query() {
        let (mut model, _) = ready_model();
        assert_eq!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        let id = selection.item.modifiers[0].stat_id.clone().unwrap();
        let pseudo_id = selection.item.pseudos[0].stat_id.clone();
        selection.options.listed_within = faustx_core::ListedWithin::OneWeek;
        assert!(selection.set_bounds(
            ModRow::Modifier(0),
            ModBounds {
                min: Some(70.0),
                max: Some(90.0)
            }
        ));
        assert!(selection.set_bounds(
            ModRow::Pseudo(0),
            ModBounds {
                min: Some(95.0),
                max: Some(120.0)
            }
        ));
        selection.mods[1] = true;
        let query = selection.query();
        assert_eq!(query.listed_within, faustx_core::ListedWithin::OneWeek);
        assert!(query.stats.contains(&faustx_core::StatFilter {
            stat_id: id.clone(),
            min: Some(88.0),
            max: Some(110.0),
        }));
        assert!(query.stats.contains(&faustx_core::StatFilter {
            stat_id: pseudo_id,
            min: Some(95.0),
            max: Some(120.0),
        }));
        assert!(!selection.set_bounds(
            ModRow::Modifier(0),
            ModBounds {
                min: Some(100.0),
                max: Some(90.0)
            }
        ));
        assert!(selection.set_bounds(ModRow::Modifier(0), ModBounds::default()));
        assert!(selection.query().stats.contains(&faustx_core::StatFilter {
            stat_id: id,
            min: Some(90.0),
            max: None,
        }));
    }

    #[test]
    fn hotkey_searches_confirmed_items_and_maps_once() {
        for (copy, game) in [
            (
                "Rarity: Unique\nHeadhunter\nLeather Belt",
                GameVersion::Poe1,
            ),
            ("Rarity: Currency\nDivine Orb", GameVersion::Poe1),
            (
                "Item Class: Divination Cards\nRarity: Divination Card\nThe Doctor",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Skill Gems\nRarity: Gem\nFireball",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Maps\nRarity: Rare\nGrim Coast\nBeach Map",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Waystones\nRarity: Rare\nGrim Trail\nWaystone (Tier 12)",
                GameVersion::Poe2,
            ),
        ] {
            let (mut model, jobs) = ready_model();
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(copy.into())), Some(game)),
                ClipboardLoad::New
            );
            assert!(
                matches!(jobs.try_recv(), Ok(Job::Prices(search, _)) if search.query.game == game)
            );
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(copy.replace('\n', "\r\n"))), Some(game)),
                ClipboardLoad::Same
            );
            assert!(jobs.try_recv().is_err());
        }
    }

    #[test]
    fn equipment_manual_read_and_disabled_setting_skip_auto_search() {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), Some(GameVersion::Poe1)),
            ClipboardLoad::New
        );
        assert_eq!(
            model.parse_clipboard("Rarity: Currency\nChaos Orb".into(), None, false),
            ClipboardLoad::New
        );
        model.settings.auto_search_on_hotkey = false;
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some("Rarity: Currency\nDivine Orb".into())), None),
            ClipboardLoad::New
        );
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn continuous_appraisal_keeps_only_the_latest_search_and_stops_on_rate_limit() {
        let (mut model, jobs) = ready_model();
        for name in ["Chaos Orb", "Divine Orb", "Exalted Orb"] {
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(format!("Rarity: Currency\n{name}"))), None),
                ClipboardLoad::New
            );
        }
        assert_eq!(model.item.as_ref().unwrap().item.name, "Exalted Orb");
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Prices(search, _)) if search.title == "Chaos Orb")
        );
        assert!(jobs.try_recv().is_err());
        model.receive(Event::Complete(Err(JobError::Detail("test".into()))));
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Prices(search, _)) if search.title == "Exalted Orb")
        );
        model.apply_hotkey_copy(Ok(Some("Rarity: Currency\nDivine Orb".into())), None);
        model.receive(Event::Complete(Err(JobError::RateLimit(60))));
        model.apply_hotkey_copy(Ok(Some("Rarity: Currency\nChaos Orb".into())), None);
        assert!(jobs.try_recv().is_err());
        assert!(!model.hotkey_search_pending);
    }

    #[test]
    fn pins_baseline_compares_a_different_copy_and_clears_comparison() {
        let (mut model, _) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        model.toggle_comparison_baseline();
        assert!(model.comparison_baseline.is_some());
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        assert!(model.comparison.is_none());
        assert_ne!(
            model.parse_clipboard(ITEM.replace("+80", "+90"), None, false),
            ClipboardLoad::Ignored
        );
        let comparison = model.comparison.as_ref().unwrap();
        assert!(
            comparison
                .stats
                .iter()
                .any(|row| (row.delta - 10.0).abs() < 1e-9)
        );
        model.toggle_comparison_baseline();
        assert!(model.comparison_baseline.is_none() && model.comparison.is_none());
        model.toggle_comparison_baseline();
        model.switch_game(if model.market.game == GameVersion::Poe1 {
            GameVersion::Poe2
        } else {
            GameVersion::Poe1
        });
        assert!(model.comparison_baseline.is_none() && model.comparison.is_none());
    }

    #[test]
    fn discards_reference_price_completion_for_a_previous_item() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        model.search_reference_price();
        let Job::ReferencePrice(market, item) = jobs.try_recv().unwrap() else {
            unreachable!("reference job");
        };
        assert_eq!(market, model.market);
        assert_eq!(item.raw_text, ITEM);
        assert_ne!(
            model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Ring"), None, false),
            ClipboardLoad::Ignored
        );
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert!(model.reference_price.is_none());
        model.search_reference_price();
        assert!(matches!(jobs.try_recv(), Ok(Job::ReferencePrice(..))));
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert_eq!(
            model.reference_price,
            Some(Err(ReferenceError::Unavailable))
        );
    }

    #[test]
    fn leagues_preserve_order_and_selection() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        assert_eq!(model.available_leagues(), ["Standard"]);
        model.update_leagues(
            game,
            ["Current", "Current", "", "HC SSF Current"].map(str::to_owned),
        );
        assert_eq!(model.available_leagues(), ["Current", "Standard"]);
        model.pending_result = Some(PendingResult::Price);
        model.select_league("Standard".into());
        model.select_league("HC SSF Current".into());
        assert_eq!(model.market.league, "Standard");
        assert!(model.pending_result == Some(PendingResult::Price));
        model.select_league("Current".into());
        assert_eq!(model.market.league, "Current");
        assert!(model.pending_result.is_none());
    }

    #[test]
    fn observed_exchange_leagues_extend_trade_candidates() {
        let (mut model, _) = ready_model();
        let market = model.market.clone();
        model.apply(Output::Leagues(
            market.game,
            ["Current", "Standard"].map(str::to_owned).to_vec(),
        ));
        let snapshot = ExchangeSnapshot {
            game: market.game,
            league: market.league.clone(),
            latest_hour: 0,
            hours_requested: 1,
            hours_available: 1,
            observed_leagues: ["Current", "Hardcore", "HC Solo Self-Found"]
                .map(str::to_owned)
                .into(),
            quotes: BTreeMap::new(),
            hourly_prices: BTreeMap::new(),
        };
        model.apply(Output::Exchange(market, snapshot));
        assert_eq!(
            model.available_leagues(),
            ["Current", "Standard", "Hardcore"]
        );
    }

    #[test]
    fn startup_league_sync_persists_lists_without_interrupting_foreground_work()
    -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let (mut model, jobs) = ready_model();
        model.data_dir = Some(directory.0.clone());
        model.select_league("Standard".into());
        let game = model.market.game;
        let message = Message::new("取得中", "Fetching");
        model.submit(Job::Exchange(model.market.clone()), message);
        assert!(matches!(jobs.try_recv(), Ok(Job::Exchange(_))));
        model.receive(Event::LeaguesSynced(
            game,
            ["Current", "Standard"].map(str::to_owned).to_vec(),
        ));
        assert!(model.busy);
        assert_eq!(model.status.text(Locale::En), "Fetching");
        assert_eq!(model.market.league, "Standard");
        model.receive(Event::Complete(Err(JobError::Detail("offline".into()))));
        model.receive(Event::LeaguesSynced(
            GameVersion::Poe2,
            ["Standard", "Hardcore", "Dawn"].map(str::to_owned).to_vec(),
        ));
        assert!(model.can_submit());
        assert_eq!(model.status.text(Locale::En), "Operation failed · offline");
        let restored = Model::new(None, Some(directory.0.clone()));
        assert_eq!(restored.market.league, "Standard");
        assert_eq!(restored.available_leagues(), ["Current", "Standard"]);
        assert_eq!(restored.settings.resolved_league(GameVersion::Poe2), "Dawn");
        Ok(())
    }

    #[test]
    fn league_sync_replaces_expired_selection_and_keeps_newer_manual_list() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        model
            .settings
            .leagues
            .insert(game_key(game).into(), "Expired".into());
        model.market.league = "Expired".into();
        model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
        assert_eq!(model.market.league, "Current");
        model.receive(Event::Complete(Ok(Output::Leagues(
            game,
            vec!["New".into()],
        ))));
        model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
        assert_eq!(model.available_leagues(), ["New"]);
        assert_eq!(model.status.text(Locale::En), "Leagues updated");
    }

    #[test]
    fn independent_modifier_toggles_and_margin_reach_the_price_request() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.mods, [false, false]);
        item.mods[0] = true;
        item.margin = 25;
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        model.search_prices();
        let Job::Prices(request, _) = jobs.try_recv().unwrap() else {
            unreachable!("search dispatched a different job");
        };
        assert_eq!(request.query.stats.len(), 1);
        assert!((request.query.stats[0].min.unwrap() - 60.0).abs() < f64::EPSILON);
    }

    #[test]
    fn switching_games_discards_an_in_flight_price_result() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        model.search_prices();
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("search dispatched a different job");
        };
        model.switch_game(GameVersion::Poe2);
        let entry = SearchHistoryEntry {
            id: "mock".into(),
            title: search.title.clone(),
            game: search.query.game,
            league: search.league.clone(),
            query: search.query.clone(),
            pinned: false,
            searched_at_unix_secs: 0,
            total_matches: Some(0),
            summary_label: None,
            official_trade_url: None,
        };
        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search,
                prices: empty_result(),
                history: vec![entry],
                history_warning: None,
            },
        )))));
        assert!(model.prices.is_none());
        assert_eq!(model.local.history[0].game, GameVersion::Poe1);
        assert!(!model.busy);
    }

    #[test]
    fn replay_restores_the_saved_market_and_keeps_the_query_available() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        let mut search = model.current_search().unwrap();
        search.league = "Saved League".into();
        model.switch_game(GameVersion::Poe2);
        model.replay_search(search.clone());
        let Job::Prices(request, _) = jobs.try_recv().unwrap() else {
            unreachable!("replay dispatched a different job");
        };
        assert_eq!(model.market.game, search.query.game);
        assert_eq!(request.league, "Saved League");
        assert_eq!(request.query, search.query);
        assert!(model.item.is_none());
        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search,
                prices: empty_result(),
                history: Vec::new(),
                history_warning: Some("disk full".into()),
            },
        )))));
        assert!(model.prices.is_some());
        assert_eq!(model.warnings, ["search-history.json · disk full"]);
        model.save_prices();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Saved(SavedAction::Add(..)))
        ));
    }

    #[test]
    fn deleting_a_folder_clears_filter_and_editor_after_persistence() {
        let (mut model, jobs) = ready_model();
        model.saved_folder = Some("folder".into());
        model.editing_bookmark = Some("bookmark".into());
        model.save_action(SavedAction::DeleteFolder("folder".into()));
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Saved(SavedAction::DeleteFolder(_)))
        ));
        model.receive(Event::Complete(Err(JobError::Detail(
            "write failed".into(),
        ))));
        assert_eq!(model.saved_folder.as_deref(), Some("folder"));
        assert_eq!(model.editing_bookmark.as_deref(), Some("bookmark"));
        model.receive(Event::Complete(Ok(Output::Saved {
            store: SavedTradeStore::default(),
            imported: None,
            edited_id: None,
        })));
        assert!(model.saved_folder.is_none());
        assert!(model.editing_bookmark.is_none());
    }

    #[test]
    fn history_update_replaces_local_entries_and_clears_its_warning() {
        let (mut model, jobs) = ready_model();
        model.warnings = vec![
            format!("{HISTORY_FILE} · invalid JSON"),
            format!("{RATES_FILE} · invalid JSON"),
        ];
        model.submit(Job::History(HistoryAction::ClearUnpinned), searching());
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::History(HistoryAction::ClearUnpinned))
        ));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        assert!(model.local.history.is_empty());
        assert_eq!(model.warnings, [format!("{RATES_FILE} · invalid JSON")]);
        assert!(!model.busy);
    }

    #[test]
    fn log_events_preserve_pending_jobs_and_track_area_by_player() {
        let (mut model, jobs) = ready_model();
        assert!(!model.workflow.monitoring_log);
        model.monitor_log(r#" "C:\fixture\Client.txt" "#);
        let Job::Workflow(WorkflowJob::MonitorLog(Some(path))) = jobs.try_recv().unwrap() else {
            unreachable!("expected a log path");
        };
        assert_eq!(path, std::path::Path::new(r"C:\fixture\Client.txt"));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::MonitoringLog(true),
        ))));
        model.submit(Job::Leagues(model.market.game), searching());
        let joined = parse_client_log_line("Buyer has joined the area.").unwrap();
        let whisper = parse_client_log_line(
            "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(
            std::iter::once(joined)
                .chain(std::iter::repeat_n(whisper, 31))
                .collect(),
        )));
        assert!(model.busy);
        assert!(model.workflow.player_in_area("buyer"));
        assert_eq!(model.workflow.whispers.len(), 30);
        assert_eq!(model.workflow.whispers.front().unwrap().id, 30);
        assert_eq!(model.workflow.whispers.back().unwrap().id, 1);
        model.workflow.dismiss_whisper(30);
        assert_eq!(model.workflow.whispers.front().unwrap().id, 29);
        let left = parse_client_log_line("Buyer has left the area.").unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![left])));
        assert!(!model.workflow.player_in_area("Buyer"));
        model.receive(Event::Workflow(WorkflowUpdate::LogStopped(
            "read failed".into(),
        )));
        assert!(!model.workflow.monitoring_log);
        assert!(model.workflow.log_error.is_some());
        assert!(model.busy);
    }

    #[test]
    fn only_incoming_whispers_received_with_monitoring_and_toasts_enabled_are_shown() {
        let mut model = Model::new(None, None);
        let incoming = parse_client_log_line(
            "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        let outgoing = parse_client_log_line(
            "@To Seller: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        let event = |entries| Event::Workflow(WorkflowUpdate::LogEvents(entries));

        model.receive(event(vec![incoming.clone()]));
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
        model.set_toast_notifications(false);
        model.receive(event(vec![incoming.clone()]));
        model.set_toast_notifications(true);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        model.receive(event(vec![outgoing, incoming.clone()]));

        let row = model.workflow.toast_whispers().next().unwrap();
        assert_eq!(row.trade.player, "Buyer");
        let id = row.id;
        assert!(!model.workflow.player_in_area("Buyer"));
        model.receive(event(vec![
            parse_client_log_line("Buyer has joined the area.").unwrap(),
        ]));
        assert!(model.workflow.player_in_area("Buyer"));
        model.workflow.dismiss_whisper(id);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        assert_eq!(model.workflow.whispers.len(), 3);

        model.receive(event(vec![incoming]));
        model.set_toast_notifications(false);
        model.set_toast_notifications(true);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        assert_eq!(model.workflow.whispers.len(), 4);
    }

    #[test]
    fn live_toasts_require_periodic_monitoring_and_can_be_dismissed_by_id() {
        let mut model = Model::new(None, None);
        let notice = LiveSearchNotification {
            bookmark_id: "watch".into(),
            title: "Watch".into(),
            league: "Standard".into(),
            official_trade_url: empty_result().official_trade_url,
            new_listings: vec![faustx_core::trade_client::PriceListing {
                id: "new".into(),
                amount: 2.,
                currency: "chaos".into(),
                account_name: None,
                indexed_at: None,
                item_name: "Ring".into(),
            }],
            checked_at_unix_secs: 0,
        };
        let check = |periodic| WorkflowUpdate::LiveChecked {
            notifications: vec![notice.clone()],
            periodic,
            error: None,
        };
        model.receive(Event::Complete(Ok(Output::Workflow(check(false)))));
        assert_eq!(model.workflow.toast_live_notices().count(), 0);

        model.receive(Event::Workflow(WorkflowUpdate::Periodic(true)));
        model.receive(Event::Workflow(check(true)));
        model.receive(Event::Workflow(check(true)));
        let id = model.workflow.toast_live_notices().next().unwrap().id;
        model.workflow.dismiss_live_notice(id);
        assert_eq!(model.workflow.toast_live_notices().count(), 1);
        model.workflow.dismiss_toasts();
        assert_eq!(model.workflow.toast_live_notices().count(), 0);
        assert_eq!(model.workflow.notifications.len(), 1);
    }

    #[test]
    fn rate_limit_stops_periodic_checks_and_keeps_delivered_notifications() {
        let (mut model, jobs) = ready_model();
        assert!(!model.workflow.periodic);
        model.watch_bookmark("watch".into());
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::WatchBookmark(_, true)))
        ));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::WatchingBookmark("watch".into(), true),
        ))));
        model.toggle_periodic_live();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::Periodic(Some(_))))
        ));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::Periodic(true),
        ))));
        model.receive(Event::Workflow(WorkflowUpdate::LiveChecked {
            notifications: vec![LiveSearchNotification {
                bookmark_id: "watch".into(),
                title: "Watch".into(),
                league: "Standard".into(),
                official_trade_url: empty_result().official_trade_url,
                new_listings: Vec::new(),
                checked_at_unix_secs: 0,
            }],
            periodic: false,
            error: Some(JobError::RateLimit(19)),
        }));
        assert!(!model.workflow.periodic);
        assert!(model.workflow.watched.contains("watch"));
        assert_eq!(model.workflow.notifications.len(), 1);
        assert!(
            model
                .workflow
                .live_status
                .as_ref()
                .unwrap()
                .text(Locale::En)
                .contains("19 s")
        );
        model.receive(Event::Complete(Ok(Output::Saved {
            store: SavedTradeStore::default(),
            imported: None,
            edited_id: None,
        })));
        assert!(model.workflow.watched.is_empty());
        assert!(model.workflow.notifications.is_empty());
    }

    #[test]
    fn bulk_dispatch_uses_selected_market_and_discards_stale_results() {
        let (mut model, jobs) = ready_model();
        model.assess_bulk("Chaos Orb 20");
        let Job::Workflow(WorkflowJob::AssessBulk(market, text)) = jobs.try_recv().unwrap() else {
            unreachable!("expected a bulk appraisal");
        };
        assert_eq!(market, model.market);
        let report = CoreService::default()
            .assess_bulk(&BulkAssessRequest {
                market,
                items: parse_bulk_text(&text),
            })
            .unwrap();
        model.switch_game(GameVersion::Poe2);
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::BulkAssessed(report, None),
        ))));
        assert!(model.workflow.bulk.is_none());
        assert!(!model.busy);
        model.assess_bulk("Exalted Orb 4");
        let Job::Workflow(WorkflowJob::AssessBulk(market, text)) = jobs.try_recv().unwrap() else {
            unreachable!("expected a bulk appraisal");
        };
        let report = CoreService::default()
            .assess_bulk(&BulkAssessRequest {
                market,
                items: parse_bulk_text(&text),
            })
            .unwrap();
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::BulkAssessed(report, None),
        ))));
        assert_eq!(
            model.workflow.bulk.as_ref().unwrap().game,
            GameVersion::Poe2
        );
    }

    #[test]
    fn restored_settings_keep_both_leagues_and_start_monitors_off() -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let mut model = Model::new(None, Some(directory.0.clone()));
        model.update_leagues(GameVersion::Poe1, ["League One".into()]);
        model.select_league("League One".into());
        model.persist_settings();
        model.switch_game(GameVersion::Poe2);
        model.update_leagues(GameVersion::Poe2, ["League Two".into()]);
        model.select_league("League Two".into());
        model.locale = Locale::En;
        model.workflow.log_path = "fixtures/Client.txt".into();
        model.workflow.monitoring_log = true;
        model.workflow.periodic = true;
        model.select_theme("tokyo-night");
        model.persist_settings();

        let mut restored = Model::new(None, Some(directory.0.clone()));
        assert_eq!(restored.locale, Locale::En);
        assert_eq!(restored.selected_theme_id(), "tokyo-night");
        assert_eq!(restored.market.game, GameVersion::Poe2);
        assert_eq!(restored.market.league, "League Two");
        assert_eq!(restored.workflow.log_path, "fixtures/Client.txt");
        assert!(!restored.workflow.monitoring_log);
        assert!(!restored.workflow.periodic);
        restored.switch_game(GameVersion::Poe1);
        assert_eq!(restored.market.league, "League One");
        restored.update_leagues(GameVersion::Poe1, ["New League".into()]);
        assert_eq!(
            restored.available_leagues(),
            ["League One", "New League", "Standard"]
        );
        Ok(())
    }

    #[test]
    fn saved_trade_filter_preserves_watch_after_moving_the_bookmark()
    -> Result<(), faustx_core::SavedTradeError> {
        let (mut model, jobs) = ready_model();
        model.parse_clipboard(ITEM.to_owned(), None, false);
        let search = model.current_search().unwrap();
        let mut store = SavedTradeStore::default();
        let source = store.create_folder("Source")?;
        let target = store.create_folder("Target")?;
        let id = store.add_bookmark(
            &source,
            SavedTradeBookmark {
                id: String::new(),
                title: search.title,
                game: search.query.game,
                league: search.league,
                query: search.query,
                tags: vec!["fixture".into()],
                note: String::new(),
                target_price_note: "3 chaos".into(),
            },
        )?;
        model.local.saved = store.clone();
        model.saved_folder = Some(source);
        let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
        model.watch_bookmark(bookmark.id.clone());
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Workflow(WorkflowJob::WatchBookmark(watched, true))) if watched == id)
        );
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::WatchingBookmark(id.clone(), true),
        ))));
        store.update_bookmark(
            &id,
            faustx_core::BookmarkPatch {
                folder_id: Some(target.clone()),
                ..Default::default()
            },
        )?;
        model.receive(Event::Complete(Ok(Output::Saved {
            store,
            imported: None,
            edited_id: Some(id.clone()),
        })));
        assert_eq!(model.saved_bookmarks("fixture").count(), 0);
        model.saved_folder = Some(target);
        let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
        assert_eq!(bookmark.id, id);
        assert_eq!(bookmark.target_price_note, "3 chaos");
        assert!(model.workflow.watched.contains(&bookmark.id));
        Ok(())
    }

    fn empty_result() -> PriceCheckResult {
        PriceCheckResult {
            search_id: "mock".into(),
            total: Some(0),
            listings: Vec::new(),
            summary: PriceSummary {
                count: 0,
                by_currency: BTreeMap::new(),
            },
            official_trade_url: "https://www.pathofexile.com/trade/search/Standard/mock".into(),
        }
    }
}
