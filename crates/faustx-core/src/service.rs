use std::path::{Path, PathBuf};
use std::sync::Arc;

use faustx_data::{Catalog, CompiledCatalog, ImportReport};
use serde::{Deserialize, Serialize};

use crate::exchange::ExchangeEngine;
use crate::history::SearchHistoryStore;
use crate::http::{HttpTransport, UreqTransport};
use crate::model::{GameVersion, Locale, ParsedItem, TradeQuery};
use crate::parser::{ParseError, parse_item_text};
use crate::poe_ninja::PoeNinjaClient;
use crate::query::{QueryOptions, build_trade_query, query_from_lookup_hit};
use crate::saved_trade::{GameSavedTrades, SavedTradeStore};
use crate::trade_client::{
    GggRateLimits, OfficialTradeData, PriceCheckResult, PriceListing, TradeClient,
    TradeClientError, TradeLeague, compile_catalog,
};

mod bookmarks;
mod history;
mod market;
mod reference;
#[cfg(test)]
mod reference_price_support_tests;

pub use bookmarks::{BookmarkFilter, BookmarkMatch};
pub use faustx_data::{LookupHit, LookupRequest};
pub use history::HistoryFilter;
pub use market::{ConvertCurrencyRequest, MarketCurrency, SyncExchangeRequest};
pub use reference::{supports_reference_price, unidentified_unique_candidates};

use market::ExchangeSnapshots;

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

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceCheckRequest {
    pub query: TradeQuery,
    pub league: String,
    pub result_locale: Locale,
    pub max_fetch: usize,
    #[serde(default)]
    pub bypass_cache: bool,
}

#[derive(Debug)]
pub struct CoreService {
    catalog: Arc<CompiledCatalog>,
    exchange: ExchangeEngine,
    snapshots: ExchangeSnapshots,
    trade: TradeClient,
    poe_ninja: PoeNinjaClient,
    saved_trades: SavedTradeStore,
    game_saved_trades: GameSavedTrades,
    search_history: SearchHistoryStore,
}

impl Default for CoreService {
    fn default() -> Self {
        Self::new(Catalog::builtin_seed())
    }
}

impl CoreService {
    /// # Panics
    /// Panics if the supplied catalog cannot be represented in the compiled format.
    #[must_use]
    pub fn new(catalog: Catalog) -> Self {
        Self::with_transport(catalog, Arc::new(UreqTransport::default()), None)
            .with_ggg_rate_limits(GggRateLimits::process())
    }

    #[must_use]
    pub fn with_ggg_rate_limits(mut self, rate_limits: GggRateLimits) -> Self {
        self.trade.set_rate_limits(rate_limits.clone());
        self.exchange.set_rate_limits(rate_limits);
        self
    }

    /// # Panics
    /// Panics if the supplied catalog cannot be represented in the compiled format.
    #[must_use]
    pub fn with_transport(
        catalog: Catalog,
        transport: Arc<dyn HttpTransport>,
        exchange_cache_directory: Option<PathBuf>,
    ) -> Self {
        let compiled = compile_catalog(&catalog);
        drop(catalog);
        Self::with_compiled_catalog(compiled, transport, exchange_cache_directory)
    }

    #[must_use]
    pub fn with_compiled_catalog(
        catalog: CompiledCatalog,
        transport: Arc<dyn HttpTransport>,
        exchange_cache_directory: Option<PathBuf>,
    ) -> Self {
        let catalog = Arc::new(catalog);
        Self {
            trade: TradeClient::with_compiled_catalog(Arc::clone(&transport), Arc::clone(&catalog)),
            poe_ninja: PoeNinjaClient::new(Arc::clone(&transport)),
            exchange: ExchangeEngine::new(transport, exchange_cache_directory),
            catalog,
            snapshots: ExchangeSnapshots::default(),
            saved_trades: SavedTradeStore::default(),
            game_saved_trades: GameSavedTrades::default(),
            search_history: SearchHistoryStore::default(),
        }
    }

    /// Configures disk storage for poe.ninja overviews.
    #[must_use]
    pub fn with_poe_ninja_cache_directory(mut self, directory: Option<PathBuf>) -> Self {
        self.poe_ninja.set_cache_directory(directory);
        self
    }

    #[must_use]
    pub fn catalog(&self) -> &CompiledCatalog {
        self.catalog.as_ref()
    }

    /// Shares an immutable, matching catalog and index for local UI operations.
    #[must_use]
    pub fn dictionary(&self) -> Arc<CompiledCatalog> {
        Arc::clone(&self.catalog)
    }

    /// Saves the compact catalog with atomic replacement.
    ///
    /// # Errors
    /// Returns an error if serialization or file replacement fails.
    pub fn save_catalog(&mut self, path: &Path) -> std::io::Result<()> {
        self.replace_catalog(self.catalog.save(path)?);
        Ok(())
    }

    fn replace_catalog(&mut self, catalog: CompiledCatalog) {
        self.catalog = Arc::new(catalog);
        self.trade.set_catalog(Arc::clone(&self.catalog));
    }

    #[must_use]
    pub fn lookup_cross_locale(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.catalog.lookup(request)
    }

    /// # Errors
    /// Returns an error if required clipboard headers are missing or the game is ambiguous.
    pub fn parse_clipboard_item(
        &self,
        request: &ParseItemRequest,
    ) -> Result<ParsedItem, ParseError> {
        parse_item_text(&request.text, self.catalog.as_ref(), request.game_hint)
    }

    #[must_use]
    pub fn build_query(&self, item: &ParsedItem, options: &QueryOptions) -> TradeQuery {
        build_trade_query(item, options)
    }

    #[must_use]
    pub fn query_from_lookup_hit(&self, hit: &LookupHit) -> Option<TradeQuery> {
        query_from_lookup_hit(hit, self.catalog.as_ref())
    }

    /// Builds the official payload and its browser link locally.
    #[must_use]
    pub fn trade_query_link(
        &self,
        query: &TradeQuery,
        league: &str,
        locale: Locale,
    ) -> (serde_json::Value, String) {
        let payload = query.to_official_payload(self.catalog.as_ref());
        let url = query.official_browser_url(self.catalog.as_ref(), locale, league, None);
        (payload, url)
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
        self.trade.search_request(request, None)
    }

    /// A handle for performing foreground Trade requests off the service thread.
    #[must_use]
    pub fn trade_client(&self) -> TradeClient {
        self.trade.clone()
    }

    /// Live checks bypass the response cache and share the host limiter with foreground Trade.
    #[must_use]
    pub fn live_trade_client(&self) -> TradeClient {
        self.trade.independent_cache()
    }

    /// # Errors
    /// Returns an error if additional listings cannot be retrieved.
    pub fn fetch_more_prices(
        &self,
        game: GameVersion,
        search_id: &str,
        ids: &[String],
        result_locale: Locale,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        self.trade
            .fetch_more_listings(game, search_id, ids, result_locale)
    }

    /// # Errors
    /// Returns an error if official data cannot be retrieved or imported.
    pub fn sync_official_catalog(
        &mut self,
        game: GameVersion,
    ) -> Result<ImportReport, TradeClientError> {
        self.merge_official_trade_data(self.trade.fetch_official_trade_data(game)?)
    }

    /// Merges a fetched snapshot into the current catalog and refreshes its lookup index.
    ///
    /// # Errors
    /// Returns an error if the official snapshot cannot be imported.
    pub fn merge_official_trade_data(
        &mut self,
        data: OfficialTradeData,
    ) -> Result<ImportReport, TradeClientError> {
        self.merge_and_save_official_trade_data(data, None)
            .map(|(report, _)| report)
    }

    /// Imports an official snapshot and optionally persists the two catalog formats.
    /// A persistence error is reported separately from an import error so the updated
    /// catalog remains available to the current session.
    ///
    /// # Errors
    /// Returns an error if the snapshot cannot be imported or compiled.
    pub fn merge_and_save_official_trade_data(
        &mut self,
        data: OfficialTradeData,
        path: Option<&Path>,
    ) -> Result<(ImportReport, Option<std::io::Error>), TradeClientError> {
        let mut catalog = self.catalog.to_catalog();
        let report = data.merge(&mut catalog)?;
        let (compiled, warning) =
            CompiledCatalog::compile_and_save(catalog, path).map_err(TradeClientError::Catalog)?;
        self.replace_catalog(compiled);
        Ok((report, warning))
    }
}
