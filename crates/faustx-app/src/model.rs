mod workflow;

use std::{collections::HashMap, sync::mpsc};

use faustx_core::{
    GameVersion, ImportSummary, ItemRarity, Locale, MarketScope, ParsedItem, QueryOptions,
    SavedTradeStore, TradeQuery, build_trade_query,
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
pub use workflow::WhisperRow;
use workflow::WorkflowModel;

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
}

impl ItemSelection {
    fn new(item: ParsedItem) -> Self {
        let default_on = matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare);
        Self {
            mods: item
                .modifiers
                .iter()
                .map(|modifier| default_on && modifier.stat_id.is_some())
                .collect(),
            pseudos: vec![false; item.pseudos.len()],
            margin: 10,
            item,
        }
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
        build_trade_query(
            &item,
            &QueryOptions {
                min_margin: f64::from(self.margin) / 100.0,
                selected_stat_ids: Some(selected_stat_ids),
                ..QueryOptions::default()
            },
        )
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingResult {
    Price,
    Conversion,
    Bulk,
}

pub struct Model {
    pub market: MarketScope,
    pub locale: Locale,
    pub dictionary: Option<Dictionary>,
    pub item: Option<ItemSelection>,
    pub prices: Option<PriceCheckResult>,
    pub conversion: Option<CurrencyConversion>,
    pub workflow: WorkflowModel,
    pub local: LocalData,
    pub saved_folder: Option<String>,
    pub editing_bookmark: Option<String>,
    pub external_search: Option<Search>,
    pub pinned_only: bool,
    pub warnings: Vec<String>,
    pub status: Message,
    pub busy: bool,
    leagues: HashMap<GameVersion, Vec<String>>,
    snapshots: HashMap<MarketScope, ExchangeSnapshot>,
    jobs: Option<mpsc::Sender<Job>>,
    clipboard_pending: Option<(String, bool)>,
    pending_result: Option<PendingResult>,
}

impl Model {
    pub fn new(jobs: Option<mpsc::Sender<Job>>) -> Self {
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
                game: GameVersion::Poe1,
                league: "Standard".into(),
            },
            locale: Locale::Ja,
            dictionary: None,
            item: None,
            prices: None,
            conversion: None,
            workflow: WorkflowModel::default(),
            local: LocalData::default(),
            saved_folder: None,
            editing_bookmark: None,
            external_search: None,
            pinned_only: false,
            warnings: Vec::new(),
            status,
            busy: false,
            leagues: HashMap::new(),
            snapshots: HashMap::new(),
            jobs,
            clipboard_pending: None,
            pending_result: None,
        }
    }

    pub fn switch_game(&mut self, game: GameVersion) {
        if self.market.game != game {
            self.market = MarketScope {
                game,
                league: "Standard".into(),
            };
            self.item = None;
            self.clipboard_pending = None;
            self.clear_market_results();
        }
    }

    pub fn clear_prices(&mut self) {
        self.prices = None;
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
        self.clear_conversion();
        self.clear_bulk();
    }

    pub fn available_leagues(&self) -> Vec<String> {
        self.leagues
            .get(&self.market.game)
            .cloned()
            .unwrap_or_else(|| {
                if is_trade_league_name(&self.market.league) {
                    vec![self.market.league.clone()]
                } else {
                    vec!["Standard".into()]
                }
            })
    }

    pub fn select_league(&mut self, league: String) {
        if league != self.market.league && self.available_leagues().contains(&league) {
            self.market.league = league;
            self.clear_market_results();
        }
    }

    pub fn snapshot(&self) -> Option<&ExchangeSnapshot> {
        self.snapshots.get(&self.market)
    }

    /// Returns true when clipboard text was accepted for the price-check tab.
    pub fn read_clipboard(&mut self, automatic: bool) -> bool {
        match read_clipboard_text() {
            Ok(Some(text)) if !text.trim().is_empty() => self.parse_clipboard(text, automatic),
            Ok(_) if automatic => false,
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードにテキストがありません",
                    "The clipboard contains no text",
                );
                false
            }
            Err(error) => {
                self.status = Message::new(
                    format!("クリップボード読込に失敗しました · {error}"),
                    format!("Could not read the clipboard · {error}"),
                );
                false
            }
        }
    }

    fn parse_clipboard(&mut self, text: String, automatic: bool) -> bool {
        if automatic {
            if self
                .item
                .as_ref()
                .is_some_and(|item| item.item.raw_text == text)
            {
                return true;
            }
            if faustx_core::detect_locale(text.trim_start().trim_start_matches('\u{feff}'))
                .is_none()
            {
                return false;
            }
        }
        let Some((catalog, _)) = &self.dictionary else {
            if self.jobs.is_some() {
                self.clipboard_pending = Some((text, automatic));
                return true;
            }
            return false;
        };
        match parse_item_text(&text, catalog, Some(self.market.game)) {
            Ok(item) => {
                self.item = Some(ItemSelection::new(item));
                self.external_search = None;
                self.clear_prices();
                self.status = Message::new("アイテムを読み込みました", "Item loaded");
                true
            }
            Err(_) if automatic => false,
            Err(error) => {
                self.status = Message::new(
                    format!("PoE アイテムを読み込めませんでした · {error}"),
                    format!("Could not parse a PoE item · {error}"),
                );
                false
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
        self.market = MarketScope {
            game: search.query.game,
            league: search.league.clone(),
        };
        self.item = None;
        self.clipboard_pending = None;
        self.clear_market_results();
        self.external_search = Some(search);
        self.search_prices();
    }

    pub fn search_lookup(&mut self, hit: LookupHit) {
        if self.can_submit() {
            self.item = None;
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
                if let Some((text, automatic)) = self.clipboard_pending.take() {
                    self.parse_clipboard(text, automatic);
                }
            }
            Event::Complete(result) => {
                self.busy = false;
                self.status = match result {
                    Ok(output) => self.apply(output),
                    Err(JobError::RateLimit(seconds)) => Message::new(
                        format!(
                            "公式 Trade のレート制限（429） · {seconds} 秒待って再試行してください"
                        ),
                        format!("Official Trade rate limit (429) · retry in {seconds} s"),
                    ),
                    Err(JobError::Detail(detail)) => Message::new(
                        format!("処理に失敗しました · {detail}"),
                        format!("Operation failed · {detail}"),
                    ),
                };
            }
            Event::Workflow(update) => {
                self.apply_workflow(update);
            }
        }
    }

    fn apply(&mut self, output: Output) -> Message {
        match output {
            Output::Leagues(game, leagues) => {
                if leagues.is_empty() {
                    Message::new("リーグが見つかりませんでした", "No leagues found")
                } else {
                    self.update_leagues(game, leagues);
                    Message::new("リーグ一覧を更新しました", "Leagues updated")
                }
            }
            Output::Prices(output) => self.apply_prices(*output),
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
                        self.item = Some(ItemSelection::new(parsed));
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
                    self.clear_conversion();
                    self.clear_bulk();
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
                    self.clear_conversion();
                    self.clear_bulk();
                }
                Message::new("カスタムレートを更新しました", "Custom rates updated")
            }
            Output::Workflow(update) => self.apply_workflow(update),
        }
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
        let mut ids = Vec::new();
        for league in leagues {
            if is_trade_league_name(&league) && !ids.contains(&league) {
                ids.push(league);
            }
        }
        if !ids.iter().any(|id| id == "Standard") {
            ids.push("Standard".to_owned());
        }
        self.leagues.insert(game, ids);
    }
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
        let mut model = Model::new(Some(sender));
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        (model, jobs)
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
        model.apply(Output::Leagues(market.game, vec!["Current".into()]));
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
    fn independent_modifier_toggles_and_margin_reach_the_price_request() {
        let (mut model, jobs) = ready_model();
        assert!(model.parse_clipboard(ITEM.to_owned(), true));
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.mods, [true, true]);
        item.mods[1] = false;
        item.margin = 25;
        assert!(model.parse_clipboard(ITEM.to_owned(), true));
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
        assert!(model.parse_clipboard(ITEM.to_owned(), true));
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
        assert!(model.parse_clipboard(ITEM.to_owned(), true));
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
