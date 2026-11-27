use std::collections::HashMap;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use faustx_data::{Catalog, CrossLocaleIndex, ImportReport};
pub use faustx_data::{LookupHit, LookupRequest};
use serde::{Deserialize, Serialize};

use crate::bulk::{self, BulkAssessRequest, BulkValuationReport};
use crate::custom_rates::{CustomRateEntry, CustomRateError, CustomRateStore};
use crate::exchange::{
    ConversionRates, CurrencyConversion, ExchangeEngine, ExchangeError, ExchangeSnapshot,
    PriceTrend,
};
use crate::history::{SearchHistoryEntry, SearchHistoryError, SearchHistoryStore};
use crate::http::{HttpTransport, UreqTransport};
use crate::model::{GameVersion, Locale, ParsedItem, TradeQuery};
use crate::parser::{ParseError, parse_item_text};
use crate::query::{
    QueryOptions, build_trade_query, official_trade_query_url, query_from_lookup_hit,
};
use crate::saved_trade::{
    BookmarkPatch, ImportSummary, SavedTradeBookmark, SavedTradeError, SavedTradeFolder,
    SavedTradeStore,
};
use crate::trade_client::{PriceCheckResult, TradeClient, TradeClientError, TradeLeague};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ParseItemRequest {
    pub text: String,
    pub game_hint: Option<GameVersion>,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct MarketScope {
    pub game: GameVersion,
    pub league: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MarketCurrency {
    pub market: MarketScope,
    pub currency_id: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct BookmarkFilter {
    pub game: Option<GameVersion>,
    pub league: Option<String>,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BookmarkMatch<'a> {
    pub folder_id: &'a str,
    pub folder_title: &'a str,
    pub bookmark: &'a SavedTradeBookmark,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct HistoryFilter {
    pub game: Option<GameVersion>,
    pub pinned_only: bool,
    pub query: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SyncExchangeRequest {
    pub market: MarketScope,
    pub now_unix_secs: u64,
    pub hours: u8,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ConvertCurrencyRequest {
    pub market: MarketScope,
    pub from: String,
    pub to: String,
    pub amount: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceCheckRequest {
    pub query: TradeQuery,
    pub league: String,
    pub result_locale: Locale,
    pub max_fetch: usize,
}

#[derive(Debug)]
pub struct CoreService {
    catalog: Arc<Catalog>,
    lookup: Arc<CrossLocaleIndex>,
    exchange: ExchangeEngine,
    snapshots: HashMap<MarketScope, ExchangeSnapshot>,
    trade: TradeClient,
    saved_trades: SavedTradeStore,
    search_history: SearchHistoryStore,
    custom_rates: CustomRateStore,
}

impl Default for CoreService {
    fn default() -> Self {
        Self::new(Catalog::builtin_seed())
    }
}

impl CoreService {
    #[must_use]
    pub fn new(catalog: Catalog) -> Self {
        Self::with_transport(catalog, Arc::new(UreqTransport::default()), None)
    }

    #[must_use]
    pub fn with_transport(
        catalog: Catalog,
        transport: Arc<dyn HttpTransport>,
        exchange_cache_directory: Option<PathBuf>,
    ) -> Self {
        let lookup = Arc::new(CrossLocaleIndex::new(&catalog));
        let catalog = Arc::new(catalog);
        Self {
            trade: TradeClient::new(Arc::clone(&transport), Arc::clone(&catalog)),
            exchange: ExchangeEngine::new(transport, exchange_cache_directory),
            catalog,
            lookup,
            snapshots: HashMap::new(),
            saved_trades: SavedTradeStore::default(),
            search_history: SearchHistoryStore::default(),
            custom_rates: CustomRateStore::default(),
        }
    }

    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Shares an immutable, matching catalog and index for local UI operations.
    #[must_use]
    pub fn dictionary(&self) -> (Arc<Catalog>, Arc<CrossLocaleIndex>) {
        (Arc::clone(&self.catalog), Arc::clone(&self.lookup))
    }

    /// Saves the compact catalog with atomic replacement.
    ///
    /// # Errors
    /// Returns an error if serialization or file replacement fails.
    pub fn save_catalog(&self, path: &Path) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        self.catalog.write_json(&mut bytes)?;
        crate::atomic_file::write(path, &bytes)
    }

    #[must_use]
    pub fn lookup_cross_locale(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.lookup.lookup(request)
    }

    /// # Errors
    /// Returns an error if required clipboard headers are missing or the game is ambiguous.
    pub fn parse_clipboard_item(
        &self,
        request: &ParseItemRequest,
    ) -> Result<ParsedItem, ParseError> {
        parse_item_text(&request.text, &self.catalog, request.game_hint)
    }

    #[must_use]
    pub fn build_query(&self, item: &ParsedItem, options: &QueryOptions) -> TradeQuery {
        build_trade_query(item, options)
    }

    #[must_use]
    pub fn query_from_lookup_hit(&self, hit: &LookupHit) -> Option<TradeQuery> {
        query_from_lookup_hit(hit, &self.catalog)
    }

    /// Builds the official payload and its browser link locally.
    #[must_use]
    pub fn trade_query_link(
        &self,
        query: &TradeQuery,
        league: &str,
        locale: Locale,
    ) -> (serde_json::Value, String) {
        let payload = query.to_official_payload(&self.catalog);
        let url = official_trade_query_url(query.game, locale, league, &payload);
        (payload, url)
    }

    /// # Errors
    /// Returns an error if the exchange window fails to load.
    pub fn sync_exchange(
        &mut self,
        request: &SyncExchangeRequest,
    ) -> Result<&ExchangeSnapshot, ExchangeError> {
        let snapshot = self.exchange.sync(
            request.market.game,
            &request.market.league,
            request.now_unix_secs,
            request.hours,
        )?;
        Ok(self
            .snapshots
            .entry(request.market.clone())
            .insert_entry(snapshot)
            .into_mut())
    }

    #[must_use]
    pub fn exchange_snapshot(&self, market: &MarketScope) -> Option<&ExchangeSnapshot> {
        self.snapshots.get(market)
    }

    /// Loads available hourly data from disk without issuing requests.
    ///
    /// # Errors
    /// Returns an error if the disk cache cannot be read.
    pub fn load_cached_exchange(
        &mut self,
        request: &SyncExchangeRequest,
    ) -> Result<(), ExchangeError> {
        let snapshot = self.exchange.sync_cached(
            request.market.game,
            &request.market.league,
            request.now_unix_secs,
            request.hours,
        )?;
        if snapshot.hours_available > 0 {
            self.snapshots.insert(request.market.clone(), snapshot);
        }
        Ok(())
    }

    /// Values recognized currencies in the market's base unit. Missing rates remain unvalued.
    ///
    /// # Errors
    /// Returns an error if the total or a divine equivalent cannot be represented.
    pub fn assess_bulk(
        &self,
        request: &BulkAssessRequest,
    ) -> Result<BulkValuationReport, ExchangeError> {
        let rates = ConversionRates {
            game: request.market.game,
            league: &request.market.league,
            snapshot: self.exchange_snapshot(&request.market),
            custom: Some(&self.custom_rates),
        };
        bulk::assess(request, &rates, &self.catalog, &self.lookup)
    }

    #[must_use]
    pub fn price_trend(&self, request: &MarketCurrency) -> Option<PriceTrend> {
        let snapshot = self.exchange_snapshot(&request.market)?;
        let rates = ConversionRates {
            game: snapshot.game,
            league: &snapshot.league,
            snapshot: Some(snapshot),
            custom: None,
        };
        let (id, _) = rates
            .resolve(&self.catalog, &self.lookup, &request.currency_id)
            .ok()?;
        snapshot.price_trend(id)
    }

    /// # Errors
    /// Returns an error for unsynchronized markets, unknown currencies or unavailable rates.
    pub fn convert_currency(
        &self,
        request: &ConvertCurrencyRequest,
    ) -> Result<CurrencyConversion, ExchangeError> {
        ConversionRates {
            game: request.market.game,
            league: &request.market.league,
            snapshot: self.exchange_snapshot(&request.market),
            custom: Some(&self.custom_rates),
        }
        .convert(
            &self.catalog,
            &self.lookup,
            &request.from,
            &request.to,
            request.amount,
        )
    }

    /// # Errors
    /// Returns an error if the league list cannot be retrieved.
    pub fn fetch_leagues(&self, game: GameVersion) -> Result<Vec<TradeLeague>, TradeClientError> {
        self.trade.fetch_leagues(game)
    }

    /// # Errors
    /// Returns an error if search or listing retrieval fails.
    pub fn search_prices(
        &self,
        request: &PriceCheckRequest,
    ) -> Result<PriceCheckResult, TradeClientError> {
        self.trade.search_prices(
            &request.query,
            &request.league,
            request.result_locale,
            request.max_fetch,
        )
    }

    /// # Errors
    /// Returns an error if official data cannot be retrieved or imported.
    pub fn sync_official_catalog(
        &mut self,
        game: GameVersion,
    ) -> Result<ImportReport, TradeClientError> {
        let (catalog, report) = self.trade.import_official_catalog(game, &self.catalog)?;
        self.lookup = Arc::new(CrossLocaleIndex::new(&catalog));
        self.catalog = Arc::new(catalog);
        self.trade.set_catalog(Arc::clone(&self.catalog));
        Ok(report)
    }

    #[must_use]
    pub fn saved_trades(&self) -> &SavedTradeStore {
        &self.saved_trades
    }

    /// # Errors
    /// Returns an error for an unreadable file or invalid store.
    pub fn load_saved_trades(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<&SavedTradeStore, SavedTradeError> {
        self.saved_trades = SavedTradeStore::load_from_path(path)?;
        Ok(&self.saved_trades)
    }

    /// Reloads the shared store and treats a missing file as a new store.
    ///
    /// # Errors
    /// Returns an error for an unreadable or invalid file.
    pub fn reload_saved_trades(&mut self, path: impl AsRef<Path>) -> Result<(), SavedTradeError> {
        self.saved_trades = SavedTradeStore::load_or_default(path.as_ref())?;
        Ok(())
    }

    /// Acquires the shared write lock, edits the latest store and persists it atomically.
    ///
    /// # Errors
    /// Returns an error if locking, loading, editing or persistence fails.
    pub fn edit_saved_trades<T>(
        &mut self,
        path: &Path,
        edit: impl FnOnce(&mut SavedTradeStore) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(|error| SavedTradeError::Io(error.to_string()))?;
        lock.lock()
            .map_err(|error| SavedTradeError::Io(error.to_string()))?;
        let mut store = SavedTradeStore::load_or_default(path)?;
        let result = edit(&mut store)?;
        self.save_saved_trades(path, store)?;
        Ok(result)
    }

    /// # Errors
    /// Returns an error if replacement fails and retains the current in-memory store.
    pub fn save_saved_trades(
        &mut self,
        path: impl AsRef<Path>,
        store: SavedTradeStore,
    ) -> Result<(), SavedTradeError> {
        store.save_to_path(path)?;
        self.saved_trades = store;
        Ok(())
    }

    /// # Errors
    /// Returns an error if the current store cannot be written.
    pub fn persist_saved_trades(&self, path: impl AsRef<Path>) -> Result<(), SavedTradeError> {
        self.saved_trades.save_to_path(path)
    }

    /// # Errors
    /// Returns an error for a blank title.
    pub fn create_folder(&mut self, title: String) -> Result<String, SavedTradeError> {
        self.saved_trades.create_folder(title)
    }

    /// # Errors
    /// Returns an error for a missing folder or blank title.
    pub fn rename_folder(&mut self, folder_id: &str, title: String) -> Result<(), SavedTradeError> {
        self.saved_trades.rename_folder(folder_id, title)
    }

    /// Deletes the folder and its bookmarks.
    ///
    /// # Errors
    /// Returns an error for a missing folder.
    pub fn delete_folder(&mut self, folder_id: &str) -> Result<SavedTradeFolder, SavedTradeError> {
        self.saved_trades.delete_folder(folder_id)
    }

    /// # Errors
    /// Returns an error for a missing folder or invalid bookmark.
    pub fn add_bookmark(
        &mut self,
        folder_id: &str,
        bookmark: SavedTradeBookmark,
    ) -> Result<String, SavedTradeError> {
        self.saved_trades.add_bookmark(folder_id, bookmark)
    }

    /// # Errors
    /// Returns an error for an invalid patch, missing bookmark or missing destination folder.
    pub fn update_bookmark(
        &mut self,
        bookmark_id: &str,
        patch: BookmarkPatch,
    ) -> Result<(), SavedTradeError> {
        self.saved_trades.update_bookmark(bookmark_id, patch)
    }

    /// # Errors
    /// Returns an error for a missing bookmark.
    pub fn delete_bookmark(
        &mut self,
        bookmark_id: &str,
    ) -> Result<SavedTradeBookmark, SavedTradeError> {
        self.saved_trades.delete_bookmark(bookmark_id)
    }

    #[must_use]
    pub fn filter_bookmarks(&self, filter: &BookmarkFilter) -> Vec<BookmarkMatch<'_>> {
        self.saved_trades
            .filter_bookmarks(filter.game, filter.league.as_deref(), &filter.query)
            .into_iter()
            .map(|(folder, bookmark)| BookmarkMatch {
                folder_id: &folder.id,
                folder_title: &folder.title,
                bookmark,
            })
            .collect()
    }

    /// # Errors
    /// Returns an error for a missing folder or invalid record.
    pub fn export_folder_json(&self, folder_id: &str) -> Result<String, SavedTradeError> {
        self.saved_trades.export_folder_json(folder_id)
    }

    /// # Errors
    /// Returns an error if the store cannot be serialized.
    pub fn export_all_json(&self) -> Result<String, SavedTradeError> {
        self.saved_trades.export_all_json()
    }

    /// # Errors
    /// Returns an error if either store is invalid.
    pub fn import_json_merge(&mut self, json: &str) -> Result<ImportSummary, SavedTradeError> {
        self.saved_trades.import_json_merge(json)
    }

    #[must_use]
    pub fn list_history(&self, filter: &HistoryFilter) -> Vec<&SearchHistoryEntry> {
        self.search_history
            .list(filter.game, filter.pinned_only, &filter.query)
    }

    /// Edits history and publishes it after successful persistence.
    ///
    /// # Errors
    /// Returns an error from the edit or the subsequent file write.
    pub fn edit_search_history<T>(
        &mut self,
        path: impl AsRef<Path>,
        edit: impl FnOnce(&mut Self) -> Result<T, SearchHistoryError>,
    ) -> Result<T, SearchHistoryError> {
        let previous = self.search_history.clone();
        let result = edit(self).and_then(|value| {
            self.save_search_history(path)?;
            Ok(value)
        });
        if result.is_err() {
            self.search_history = previous;
        }
        result
    }

    /// # Errors
    /// Returns an error for an invalid entry.
    pub fn record_search(
        &mut self,
        entry: SearchHistoryEntry,
    ) -> Result<Option<String>, SearchHistoryError> {
        self.search_history.record(entry)
    }

    /// # Errors
    /// Returns an error for a missing entry.
    pub fn toggle_history_pin(&mut self, id: &str) -> Result<bool, SearchHistoryError> {
        self.search_history.toggle_pin(id)
    }

    /// # Errors
    /// Returns an error for a missing entry.
    pub fn remove_history_entry(
        &mut self,
        id: &str,
    ) -> Result<SearchHistoryEntry, SearchHistoryError> {
        self.search_history.remove(id)
    }

    pub fn clear_unpinned_history(&mut self) -> usize {
        self.search_history.clear_unpinned()
    }

    /// # Errors
    /// Returns an error if the file cannot be loaded, retaining the current history.
    pub fn load_search_history(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<(), SearchHistoryError> {
        self.search_history = SearchHistoryStore::load_from_path(path)?;
        Ok(())
    }

    /// # Errors
    /// Returns an error if the current history cannot be written.
    pub fn save_search_history(&self, path: impl AsRef<Path>) -> Result<(), SearchHistoryError> {
        self.search_history.save_to_path(path)
    }

    /// # Errors
    /// Returns an error for an invalid rate or key.
    pub fn set_custom_rate(&mut self, entry: CustomRateEntry) -> Result<(), CustomRateError> {
        self.custom_rates.set_rate(entry)
    }

    #[must_use]
    pub fn custom_rates(&self) -> &CustomRateStore {
        &self.custom_rates
    }

    /// Edits custom rates and publishes them after successful persistence.
    ///
    /// # Errors
    /// Returns an error from the edit or the subsequent file write.
    pub fn edit_custom_rates(
        &mut self,
        path: impl AsRef<Path>,
        edit: impl FnOnce(&mut Self) -> Result<(), CustomRateError>,
    ) -> Result<(), CustomRateError> {
        let previous = self.custom_rates.clone();
        let result = edit(self).and_then(|()| self.save_custom_rates(path));
        if result.is_err() {
            self.custom_rates = previous;
        }
        result
    }

    #[must_use]
    pub fn get_custom_rate(&self, request: &MarketCurrency) -> Option<&CustomRateEntry> {
        self.custom_rates.get_rate(
            request.market.game,
            &request.market.league,
            &request.currency_id,
        )
    }

    #[must_use]
    pub fn list_custom_rates(&self, market: &MarketScope) -> Vec<&CustomRateEntry> {
        self.custom_rates
            .list_for_market(market.game, &market.league)
    }

    pub fn remove_custom_rate(&mut self, request: &MarketCurrency) -> Option<CustomRateEntry> {
        self.custom_rates.remove_rate(
            request.market.game,
            &request.market.league,
            &request.currency_id,
        )
    }

    /// # Errors
    /// Returns an error if the file cannot be loaded, retaining the current rates.
    pub fn load_custom_rates(&mut self, path: impl AsRef<Path>) -> Result<(), CustomRateError> {
        self.custom_rates = CustomRateStore::load_from_path(path)?;
        Ok(())
    }

    /// # Errors
    /// Returns an error if the current rates cannot be written.
    pub fn save_custom_rates(&self, path: impl AsRef<Path>) -> Result<(), CustomRateError> {
        self.custom_rates.save_to_path(path)
    }
}
