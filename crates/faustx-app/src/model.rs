use std::{collections::HashMap, sync::mpsc};

use faustx_core::{
    GameVersion, ItemRarity, Locale, MarketScope, ParsedItem, PriceCheckRequest, QueryOptions,
    TradeQuery, build_trade_query,
    exchange::{CurrencyConversion, ExchangeSnapshot},
    official_trade_url, parse_item_text,
    trade_client::PriceCheckResult,
};
use faustx_win32::{open_url_in_browser, read_clipboard_text};

use crate::worker::{Dictionary, Event, Job, JobError, Output};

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

pub struct Model {
    pub market: MarketScope,
    pub locale: Locale,
    pub dictionary: Option<Dictionary>,
    pub item: Option<ItemSelection>,
    pub prices: Option<PriceCheckResult>,
    pub conversion: Option<CurrencyConversion>,
    pub saved_count: usize,
    pub warnings: Vec<String>,
    pub status: Message,
    pub busy: bool,
    leagues: HashMap<GameVersion, Vec<String>>,
    snapshots: HashMap<MarketScope, ExchangeSnapshot>,
    jobs: Option<mpsc::Sender<Job>>,
    clipboard_pending: Option<(String, bool)>,
    price_current: bool,
    conversion_current: bool,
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
            saved_count: 0,
            warnings: Vec::new(),
            status,
            busy: false,
            leagues: HashMap::new(),
            snapshots: HashMap::new(),
            jobs,
            clipboard_pending: None,
            price_current: false,
            conversion_current: false,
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
        self.price_current = false;
    }

    pub fn clear_conversion(&mut self) {
        self.conversion = None;
        self.conversion_current = false;
    }

    fn clear_market_results(&mut self) {
        self.clear_prices();
        self.clear_conversion();
    }

    pub fn can_cycle_league(&self) -> bool {
        self.leagues
            .get(&self.market.game)
            .is_some_and(|leagues| leagues.len() > 1)
    }

    pub fn cycle_league(&mut self) {
        if let Some(leagues) = self.leagues.get(&self.market.game) {
            let next = leagues
                .iter()
                .position(|league| league == &self.market.league)
                .map_or(0, |index| (index + 1) % leagues.len());
            self.market.league.clone_from(&leagues[next]);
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
        let prices = matches!(job, Job::Prices(_));
        let converts = matches!(job, Job::Convert(_));
        if self
            .jobs
            .as_ref()
            .is_some_and(|sender| sender.send(job).is_ok())
        {
            self.busy = true;
            self.status = message;
            if prices {
                self.prices = None;
                self.price_current = true;
            }
            if converts {
                self.conversion = None;
                self.conversion_current = true;
            }
        } else {
            self.worker_stopped();
        }
    }

    pub fn search_prices(&mut self) {
        if let Some(item) = &self.item {
            self.submit(
                Job::Prices(PriceCheckRequest {
                    query: item.query(),
                    league: self.market.league.clone(),
                    result_locale: self.locale,
                    max_fetch: 10,
                }),
                Message::new("公式 Trade を検索中…", "Searching official Trade…"),
            );
        }
    }

    pub fn open_prices(&mut self) {
        let page = official_trade_url(self.market.game, self.locale, &self.market.league, "");
        let url = self.prices.as_ref().map_or_else(
            || page.trim_end_matches('/'),
            |prices| prices.official_trade_url.as_str(),
        );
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
        if let Some(item) = &self.item {
            self.submit(
                Job::Save {
                    query: item.query(),
                    league: self.market.league.clone(),
                    title: item.item.name.clone(),
                },
                Message::new("条件を保存中…", "Saving search conditions…"),
            );
        }
    }

    pub fn worker_stopped(&mut self) {
        self.jobs = None;
        self.busy = false;
        self.status = Message::new("ワーカーの接続が終了しました", "Worker disconnected");
    }

    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Ready {
                dictionary,
                saved_count,
                warnings,
            } => {
                self.dictionary = Some(dictionary);
                self.saved_count = saved_count;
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
            Output::Prices(prices) if self.price_current => {
                let count = prices.summary.count;
                self.prices = Some(prices);
                Message::new(
                    format!("価格付き出品を {count} 件取得しました"),
                    format!("Fetched {count} priced listings"),
                )
            }
            Output::Convert(conversion) if self.conversion_current => {
                self.conversion = Some(conversion);
                Message::new("換算しました", "Amount converted")
            }
            Output::Prices(_) | Output::Convert(_) => Message::new(
                "条件が変更されました。新しい条件で実行できます",
                "Conditions changed. Run again with the current values.",
            ),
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
                    self.update_leagues(market.game, snapshot.observed_leagues.iter().cloned());
                }
                let league = market.league.clone();
                if self.market == market {
                    self.clear_conversion();
                }
                let hours = snapshot.hours_available;
                self.snapshots.insert(market, snapshot);
                Message::new(
                    format!("{league} の相場を更新しました · {hours} 時間分"),
                    format!("{league} rates updated · {hours} hours available"),
                )
            }
            Output::Saved(count) => {
                self.saved_count = count;
                self.warnings
                    .retain(|warning| !warning.starts_with("saved-trades.json ·"));
                Message::new("検索条件を保存しました", "Search conditions saved")
            }
        }
    }

    fn update_leagues(&mut self, game: GameVersion, leagues: impl IntoIterator<Item = String>) {
        let mut ids = Vec::new();
        for league in leagues {
            if !league.trim().is_empty() && !ids.contains(&league) {
                ids.push(league);
            }
        }
        if !ids.iter().any(|id| id == "Standard") {
            ids.push("Standard".to_owned());
        }
        self.leagues.insert(game, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::{CoreService, trade_client::PriceSummary};
    use std::collections::BTreeMap;

    const ITEM: &str = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n+20 to maximum Life";

    fn ready_model() -> (Model, mpsc::Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut model = Model::new(Some(sender));
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            saved_count: 0,
            warnings: Vec::new(),
        });
        (model, jobs)
    }

    #[test]
    fn leagues_preserve_order_and_selection() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        model.market.league = "Standard".into();
        model.update_leagues(game, ["Current".into(), "Current".into(), String::new()]);
        assert_eq!(model.leagues[&game], ["Current", "Standard"]);
        assert_eq!(model.market.league, "Standard");
        model.cycle_league();
        assert_eq!(model.market.league, "Current");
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
        let Job::Prices(request) = jobs.try_recv().unwrap() else {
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
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(_))));
        model.switch_game(GameVersion::Poe2);
        model.receive(Event::Complete(Ok(Output::Prices(PriceCheckResult {
            search_id: "mock".into(),
            total: Some(0),
            listings: Vec::new(),
            summary: PriceSummary {
                count: 0,
                by_currency: BTreeMap::new(),
            },
            official_trade_url: "https://www.pathofexile.com/trade/search/Standard/mock".into(),
        }))));
        assert!(model.prices.is_none());
        assert!(!model.busy);
    }
}
