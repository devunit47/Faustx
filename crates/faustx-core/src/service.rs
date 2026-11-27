use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use faustx_data::{Catalog, CrossLocaleIndex, ImportReport};
pub use faustx_data::{LookupHit, LookupRequest};
use serde::{Deserialize, Serialize};

use crate::exchange::{CurrencyConversion, ExchangeEngine, ExchangeError, ExchangeSnapshot};
use crate::http::{HttpTransport, UreqTransport};
use crate::model::{GameVersion, Locale, ParsedItem, TradeQuery};
use crate::parser::{ParseError, parse_item_text};
use crate::query::{QueryOptions, build_trade_query};
use crate::saved_trade::{SavedTradeError, SavedTradeStore};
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

    /// # Errors
    /// Returns an error for unsynchronized markets, unknown currencies or unavailable rates.
    pub fn convert_currency(
        &self,
        request: &ConvertCurrencyRequest,
    ) -> Result<CurrencyConversion, ExchangeError> {
        let snapshot = self
            .exchange_snapshot(&request.market)
            .ok_or(ExchangeError::NotSynchronized)?;
        snapshot.convert_amount(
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
}
