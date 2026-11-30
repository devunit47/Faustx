use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_data::{
    Catalog, CatalogView, CompiledCatalog, CurrencyRef, ImportReport, ItemKind, ItemRef,
    LookupKind, builtin_currency_icon, normalize,
};
pub use faustx_data::{LookupHit, LookupRequest};
use serde::{Deserialize, Serialize};

use crate::bulk::{self, BulkAssessRequest, BulkValuationReport};
use crate::compare::{ItemComparison, compare_items};
use crate::custom_rates::{CustomRateEntry, CustomRateError, CustomRateStore};
use crate::exchange::{
    ConversionRates, CurrencyConversion, DIVINE_METADATA, ExchangeEngine, ExchangeError,
    ExchangeSnapshot, PriceTrend, base_metadata, latest_completed_hour,
};
use crate::history::{SearchHistoryEntry, SearchHistoryError, SearchHistoryStore};
use crate::http::{HttpTransport, UreqTransport};
use crate::model::{GameVersion, ItemRarity, Locale, ParsedItem, TradeQuery};
use crate::parser::{ParseError, parse_item_text};
use crate::poe_ninja::{
    LookupMode, PoeNinjaClient, ReferenceError, ReferencePrice, ReferencePriceResult,
    ReferenceSource, ReferenceTarget, RelatedReferencePrice, UnidentifiedCandidate, all_types,
    base_currency, currency_types, poe2_unique_types, positive, preferred_types, related_items,
    static_group_types, unique_types,
};
use crate::query::{QueryOptions, build_trade_query, query_from_lookup_hit};
use crate::saved_trade::{
    BookmarkPatch, GameSavedTrades, ImportSummary, LEGACY_SAVED_TRADES_FILE, SavedTradeBookmark,
    SavedTradeError, SavedTradeFolder, SavedTradeStore, saved_trades_file_name,
};
use crate::trade_client::{
    GggRateLimits, OfficialTradeData, PriceCheckResult, PriceListing, TradeClient,
    TradeClientError, TradeLeague, compile_catalog,
};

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

#[derive(Debug, Default)]
struct ExchangeSnapshots {
    entries: HashMap<MarketScope, (ExchangeSnapshot, AtomicU64)>,
    selected: HashMap<GameVersion, String>,
    access_count: AtomicU64,
}

impl ExchangeSnapshots {
    fn get(&self, market: &MarketScope) -> Option<&ExchangeSnapshot> {
        let (snapshot, last_used) = self.entries.get(market)?;
        last_used.fetch_max(
            self.access_count.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        Some(snapshot)
    }

    fn insert(&mut self, market: &MarketScope, snapshot: ExchangeSnapshot) -> &ExchangeSnapshot {
        const LEAGUES_PER_GAME: usize = 4;
        if !self.entries.contains_key(market)
            && self
                .entries
                .keys()
                .filter(|key| key.game == market.game)
                .count()
                >= LEAGUES_PER_GAME
        {
            let selected = self.selected.get(&market.game);
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| key.game == market.game && selected != Some(&key.league))
                .min_by_key(|(_, (_, last_used))| last_used.load(Ordering::Relaxed))
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        let last_used = *self.access_count.get_mut();
        *self.access_count.get_mut() += 1;
        &self
            .entries
            .entry(market.clone())
            .insert_entry((snapshot, AtomicU64::new(last_used)))
            .into_mut()
            .0
    }
}

#[cfg(test)]
#[test]
fn exchange_snapshots_evict_least_recently_used_unselected_league_per_game() {
    use std::collections::{BTreeMap, BTreeSet};

    fn market(game: GameVersion, league: &str) -> MarketScope {
        MarketScope {
            game,
            league: league.into(),
        }
    }

    fn insert(service: &mut CoreService, market: &MarketScope) {
        service.snapshots.insert(
            market,
            ExchangeSnapshot {
                game: market.game,
                league: market.league.clone(),
                latest_hour: 0,
                hours_requested: 1,
                hours_available: 1,
                observed_leagues: BTreeSet::new(),
                quotes: BTreeMap::new(),
                hourly_prices: BTreeMap::new(),
            },
        );
    }

    let mut service = CoreService::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        service.set_selected_exchange_league(game, "Selected");
        for league in ["Selected", "Read again", "Old", "Recent"] {
            insert(&mut service, &market(game, league));
        }
    }
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert!(
            service
                .exchange_snapshot(&market(game, "Read again"))
                .is_some()
        );
        insert(&mut service, &market(game, "Newest"));
    }
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert!(service.exchange_snapshot(&market(game, "Old")).is_none());
        for league in ["Selected", "Read again", "Recent", "Newest"] {
            assert!(service.exchange_snapshot(&market(game, league)).is_some());
        }
    }
    assert_eq!(service.snapshots.entries.len(), 8);
    service.set_selected_exchange_league(GameVersion::Poe1, "Recent");
    insert(&mut service, &market(GameVersion::Poe1, "Another"));
    assert!(
        service
            .exchange_snapshot(&market(GameVersion::Poe1, "Selected"))
            .is_none()
    );
}

/// Returns whether the item is eligible for a reference price lookup.
#[must_use]
pub fn supports_reference_price(item: &ParsedItem) -> bool {
    item.is_unidentified_unique() || !reference_item_categories(item).is_empty()
}

fn reference_item_categories(item: &ParsedItem) -> &'static [&'static str] {
    match (item.game, item.rarity) {
        (_, ItemRarity::Currency) => currency_types(item.game),
        (GameVersion::Poe1, ItemRarity::Unique) => {
            unique_types(item.category.as_deref().unwrap_or_default())
        }
        (GameVersion::Poe1, ItemRarity::Gem) => &["SkillGem"],
        (GameVersion::Poe1, ItemRarity::DivinationCard) => &["DivinationCard"],
        (GameVersion::Poe2, ItemRarity::Gem) => &["LineageSupportGems"],
        (_, ItemRarity::Normal | ItemRarity::Unknown) => {
            let english = item
                .localized_name
                .as_ref()
                .map(|name| name.en.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(&item.name);
            preferred_types(item.game, &normalize(english))
        }
        _ => &[],
    }
}

fn reference_currency_types(entry: CurrencyRef<'_>) -> &'static [&'static str] {
    entry
        .category
        .and_then(|group| static_group_types(entry.game, group, &normalize(entry.name.en)))
        .unwrap_or_else(|| currency_types(entry.game))
}

#[cfg(test)]
mod reference_price_support_tests {
    use super::*;
    use faustx_data::LocalizedText;

    #[test]
    fn supports_only_items_with_reference_price_categories_or_candidates() {
        use GameVersion::{Poe1, Poe2};

        let catalog = Catalog::default();
        for (game, header, expected) in [
            (Poe1, "Unique\nHeadhunter\nLeather Belt", true),
            (Poe1, "Rare\nDoom Cord\nLeather Belt", false),
            (Poe1, "Magic\nStout Leather Belt", false),
            (Poe1, "Divination Card\nThe Doctor", true),
            (Poe1, "Gem\nFireball", true),
            (Poe1, "Normal\nFragment of the Phoenix", true),
            (Poe1, "Normal\nLeather Belt", false),
            (Poe1, "Currency\nChaos Orb", true),
            (Poe2, "Unique\nIngenuity\nUtility Belt", false),
            (Poe2, "Unique\nUtility Belt\n--------\nUnidentified", true),
            (Poe2, "Rare\nDoom Cord\nUtility Belt", false),
            (Poe2, "Gem\nFireball", true),
            (Poe2, "Normal\nIron Rune", true),
            (Poe2, "Currency\nExalted Orb", true),
        ] {
            let item = parse_item_text(&format!("Rarity: {header}"), &catalog, Some(game)).unwrap();
            assert_eq!(
                supports_reference_price(&item),
                expected,
                "{game:?} {header}"
            );
        }
    }

    #[test]
    fn preferred_categories_use_the_english_name_with_a_fallback() {
        let mut item = parse_item_text(
            "Rarity: Normal\n不死鳥のフラグメント",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        item.rarity = ItemRarity::Unknown;
        assert!(!supports_reference_price(&item));
        item.localized_name = Some(LocalizedText::new(&item.name, "Fragment of the Phoenix"));
        assert!(supports_reference_price(&item));
        item.localized_name.as_mut().unwrap().en.clear();
        item.name = "Fragment of the Phoenix".into();
        assert!(supports_reference_price(&item));
    }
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
    #[serde(default)]
    pub bypass_cache: bool,
}

/// Finds unique names that can be revealed by identifying this base.
#[must_use]
pub fn unidentified_unique_candidates<'a>(
    catalog: &'a dyn CatalogView,
    item: &ParsedItem,
) -> Vec<ItemRef<'a>> {
    let copied_base = normalize(&item.base_type);
    if !item.is_unidentified_unique() || copied_base.is_empty() {
        return Vec::new();
    }
    let english_base = if item.source_locale == Locale::En {
        Some(copied_base.clone())
    } else {
        catalog
            .items()
            .filter(|entry| entry.game == item.game)
            .find_map(|entry| {
                let base = match entry.kind {
                    ItemKind::BaseType => entry.name,
                    ItemKind::Unique => entry.base_type?,
                    _ => return None,
                };
                (normalize(base.ja) == copied_base && !base.en.is_empty())
                    .then(|| normalize(base.en))
            })
    };
    let mut candidates: Vec<_> = catalog
        .items()
        .filter(|entry| {
            entry.game == item.game
                && entry.kind == ItemKind::Unique
                && entry.base_type.as_ref().is_some_and(|base| {
                    english_base
                        .as_ref()
                        .is_some_and(|english| normalize(base.en) == *english)
                        || normalize(base.get(item.source_locale)) == copied_base
                })
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.name
            .en
            .cmp(b.name.en)
            .then_with(|| a.name.ja.is_empty().cmp(&b.name.ja.is_empty()))
    });
    candidates.dedup_by(|a, b| a.name.en == b.name.en);
    candidates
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
    custom_rates: CustomRateStore,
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
            custom_rates: CustomRateStore::default(),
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
        Ok(self.snapshots.insert(&request.market, snapshot))
    }

    /// Protects the selected league for this game from snapshot eviction.
    pub fn set_selected_exchange_league(&mut self, game: GameVersion, league: &str) {
        self.snapshots.selected.insert(game, league.into());
    }

    #[must_use]
    pub fn exchange_snapshot(&self, market: &MarketScope) -> Option<&ExchangeSnapshot> {
        self.snapshots.get(market)
    }

    #[must_use]
    pub fn compare_items(&self, baseline: &ParsedItem, candidate: &ParsedItem) -> ItemComparison {
        compare_items(baseline, candidate)
    }

    /// Resolves a one-unit reference quote using custom, synchronized exchange and stash data.
    /// Offline lookups can reuse a fresh in-memory overview and never issue HTTP requests.
    ///
    /// # Errors
    /// Returns an error when no quote is available or the external overview fails to load.
    pub fn resolve_reference_price(
        &mut self,
        market: &MarketScope,
        target: ReferenceTarget<'_>,
        offline: bool,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let mode = if offline {
            LookupMode::Offline
        } else {
            LookupMode::Online
        };
        self.resolve_reference_price_with_mode(market, target, mode)
    }

    /// Revalidates the reference overview even within its cache lifetime.
    ///
    /// # Errors
    /// Returns an error when the reference is unavailable or revalidation fails.
    pub fn refresh_reference_price(
        &mut self,
        market: &MarketScope,
        target: ReferenceTarget<'_>,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let mode = self.poe_ninja.begin_refresh();
        self.resolve_reference_price_with_mode(market, target, mode)
    }

    fn resolve_reference_price_with_mode(
        &mut self,
        market: &MarketScope,
        target: ReferenceTarget<'_>,
        mode: LookupMode,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let offline = mode == LookupMode::Offline;
        if let ReferenceTarget::Item(item) = target
            && item.is_unidentified_unique()
        {
            if item.game != market.game || market.league.trim().is_empty() {
                return Err(ReferenceError::Unavailable);
            }
            return self.reference_candidates(market, item, mode);
        }
        let mut price = self.reference_quote(market, target, mode)?;
        if price.name == price.base_currency && price.divine_amount.is_none() {
            self.complete_divine_rate(market, &mut price, offline);
        }
        let mut offline = offline;
        price.related = related_items(market.game, &price.name)
            .filter_map(|(name, categories)| {
                let quote = self
                    .local_reference_price(market, name, false)
                    .or_else(|| {
                        self.poe_ninja.lookup_best_effort(
                            market,
                            name,
                            categories,
                            None,
                            &mut offline,
                        )
                    })?;
                Some(RelatedReferencePrice {
                    localized_name: Self::reference_labels(
                        self.catalog.as_ref(),
                        market.game,
                        &quote.name,
                    ),
                    name: quote.name,
                    base_amount: quote.base_amount,
                    base_currency: quote.base_currency,
                    divine_amount: quote.divine_amount,
                    change_7d_percent: quote.change_7d_percent,
                })
            })
            .collect();
        Ok(ReferencePriceResult::Quote(Box::new(price)))
    }

    /// Resolves just the currency quote for the dedicated appraisal view.
    ///
    /// # Errors
    /// Returns an error if the primary quote cannot be resolved.
    pub fn resolve_currency_appraisal(
        &mut self,
        market: &MarketScope,
        item: &ParsedItem,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        self.currency_appraisal(market, item, LookupMode::Online)
    }

    /// Revalidates the fallback overview for a currency appraisal.
    ///
    /// # Errors
    /// Returns an error when the quote is unavailable or revalidation fails.
    pub fn refresh_currency_appraisal(
        &mut self,
        market: &MarketScope,
        item: &ParsedItem,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let mode = self.poe_ninja.begin_refresh();
        self.currency_appraisal(market, item, mode)
    }

    fn currency_appraisal(
        &mut self,
        market: &MarketScope,
        item: &ParsedItem,
        mode: LookupMode,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let mut price = self.reference_quote(market, ReferenceTarget::Item(item), mode)?;
        if price.divine_amount.is_none() && price.name != "Divine Orb" {
            self.complete_divine_rate(market, &mut price, false);
        }
        Ok(ReferencePriceResult::Quote(Box::new(price)))
    }

    /// Resolves a catalog currency by its trade ID without fetching related items.
    ///
    /// # Errors
    /// Returns an error if the ID is unknown in this game or no quote is available.
    pub fn resolve_currency_reference(
        &mut self,
        market: &MarketScope,
        currency_id: &str,
    ) -> Result<ReferencePrice, ReferenceError> {
        self.currency_reference(market, currency_id, LookupMode::Online)
    }

    /// Resolves watched rates, revalidating each shared fallback overview once per refresh.
    #[must_use]
    pub fn resolve_watched_currency_references(
        &mut self,
        market: &MarketScope,
        currency_ids: impl IntoIterator<Item = String>,
        force_refresh: bool,
    ) -> HashMap<String, ReferencePrice> {
        let mode = if force_refresh {
            self.poe_ninja.begin_refresh()
        } else {
            LookupMode::Online
        };
        currency_ids
            .into_iter()
            .filter_map(|id| {
                let price = self.currency_reference(market, &id, mode).ok()?;
                Some((id, price))
            })
            .collect()
    }

    fn currency_reference(
        &mut self,
        market: &MarketScope,
        currency_id: &str,
        mode: LookupMode,
    ) -> Result<ReferencePrice, ReferenceError> {
        let entry = self
            .catalog
            .currencies()
            .find(|entry| entry.game == market.game && entry.id == currency_id)
            .ok_or(ReferenceError::Unavailable)?;
        let mut price = if let Some(price) = self.local_reference_price(market, currency_id, true) {
            price
        } else {
            self.poe_ninja.lookup(
                market,
                entry.name.en,
                reference_currency_types(entry),
                None,
                None,
                mode,
            )?
        };
        if price.name != "Divine Orb" {
            let local_divine_amount = self
                .local_reference_price(market, DIVINE_METADATA, false)
                .map(|divine| price.base_amount / divine.base_amount)
                .filter(|amount| positive(*amount));
            price.divine_amount = local_divine_amount.or(price.divine_amount);
            if price.divine_amount.is_none() {
                self.complete_divine_rate(market, &mut price, false);
            }
        }
        Ok(price)
    }

    fn complete_divine_rate(
        &mut self,
        market: &MarketScope,
        price: &mut ReferencePrice,
        offline: bool,
    ) {
        price.divine_amount = self
            .poe_ninja
            .divine_in_base(market, offline)
            .map(|divine| price.base_amount / divine)
            .filter(|amount| positive(*amount));
    }

    fn reference_candidates(
        &mut self,
        market: &MarketScope,
        item: &ParsedItem,
        mode: LookupMode,
    ) -> Result<ReferencePriceResult, ReferenceError> {
        let mut offline = mode == LookupMode::Offline;
        let unidentified_candidates = unidentified_unique_candidates(self.catalog.as_ref(), item)
            .into_iter()
            .take(4)
            .map(|entry| {
                let categories = match market.game {
                    GameVersion::Poe1 => unique_types(entry.category),
                    GameVersion::Poe2 => poe2_unique_types(entry.category),
                };
                let base = entry.base_type.as_ref().map(|base| base.en);
                let price = if matches!(mode, LookupMode::Refresh(_)) {
                    match self
                        .poe_ninja
                        .lookup(market, entry.name.en, categories, base, None, mode)
                    {
                        Ok(price) => Some(price),
                        Err(ReferenceError::Unavailable) => None,
                        Err(error) => return Err(error),
                    }
                } else {
                    self.poe_ninja.lookup_best_effort(
                        market,
                        entry.name.en,
                        categories,
                        base,
                        &mut offline,
                    )
                };
                Ok(UnidentifiedCandidate {
                    name: entry.name.to_owned(),
                    price,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if unidentified_candidates.is_empty() {
            Err(ReferenceError::Unavailable)
        } else {
            Ok(ReferencePriceResult::Unidentified {
                unidentified_candidates,
            })
        }
    }

    fn reference_quote(
        &mut self,
        market: &MarketScope,
        target: ReferenceTarget<'_>,
        mode: LookupMode,
    ) -> Result<ReferencePrice, ReferenceError> {
        let item = match target {
            ReferenceTarget::Item(item) if item.game == market.game => Some(item),
            ReferenceTarget::Item(_) => return Err(ReferenceError::Unavailable),
            ReferenceTarget::Name(_) => None,
        };
        let name = match target {
            ReferenceTarget::Item(item) => &item.name,
            ReferenceTarget::Name(name) => name.trim(),
        };
        if name.is_empty() || market.league.trim().is_empty() {
            return Err(ReferenceError::Unavailable);
        }
        let currency_candidate = item.is_none_or(|item| item.rarity == ItemRarity::Currency);
        if currency_candidate && let Some(price) = self.local_reference_price(market, name, false) {
            return Ok(price);
        }
        let (name, categories, base_type) = if let Some(item) = item {
            let categories = reference_item_categories(item);
            if categories.is_empty() {
                return Err(ReferenceError::Unavailable);
            }
            let english = item
                .localized_name
                .as_ref()
                .map(|name| name.en.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| {
                    Self::reference_name(self.catalog.as_ref(), market.game, name).0
                });
            if market.game == GameVersion::Poe2
                && english.starts_with("Uncut ")
                && let Some(level) = item
                    .properties
                    .get("level")
                    .and_then(|level| level.split_whitespace().next())
            {
                let name = format!("{english} (Level {level})");
                return self
                    .poe_ninja
                    .lookup(market, &name, &["UncutGems"], None, None, mode);
            }
            let base_type = (item.rarity == ItemRarity::Unique)
                .then(|| {
                    self.catalog
                        .items()
                        .find(|entry| {
                            entry.game == market.game
                                && Some(entry.id) == item.item_identity.as_deref()
                        })
                        .and_then(|entry| entry.base_type.as_ref().map(|base| base.en))
                        .or_else(|| {
                            (item.source_locale == Locale::En && item.name != item.base_type)
                                .then_some(item.base_type.as_str())
                        })
                })
                .flatten();
            (english, categories, base_type)
        } else {
            let (english, categories) =
                Self::reference_name(self.catalog.as_ref(), market.game, name);
            (english, categories, None)
        };
        self.poe_ninja
            .lookup(market, name, categories, base_type, item, mode)
    }

    fn local_reference_price(
        &self,
        market: &MarketScope,
        name: &str,
        allow_base_with_custom_divine: bool,
    ) -> Option<ReferencePrice> {
        let rates = ConversionRates {
            game: market.game,
            league: &market.league,
            snapshot: self
                .exchange_snapshot(market)
                .filter(|snapshot| snapshot.hours_available > 0),
            custom: Some(&self.custom_rates),
        };
        let (id, entry, base_amount, custom) = rates
            .valuation_quote(self.catalog.as_ref(), self.catalog.as_ref(), name)
            .ok()?;
        let note = custom
            .then(|| {
                self.custom_rates
                    .get_rate(market.game, &market.league, id)
                    .or_else(|| {
                        self.custom_rates
                            .get_rate(market.game, &market.league, entry?.id)
                    })
                    .map(|rate| rate.note.clone())
                    .filter(|note| !note.is_empty())
            })
            .flatten();
        let divine_amount = rates
            .valuation_quote(
                self.catalog.as_ref(),
                self.catalog.as_ref(),
                DIVINE_METADATA,
            )
            .ok()
            .map(|(_, _, divine, _)| base_amount / divine)
            .filter(|value| positive(*value));
        let base_with_custom_divine = allow_base_with_custom_divine
            && rates.snapshot.is_none()
            && id == base_metadata(market.game)
            && divine_amount.is_some();
        if !custom && rates.snapshot.is_none() && !base_with_custom_divine {
            return None;
        }
        Some(ReferencePrice {
            name: entry.map_or(name, |entry| entry.name.en).to_owned(),
            source: if custom || base_with_custom_divine {
                ReferenceSource::CustomRate
            } else {
                ReferenceSource::OfficialExchange
            },
            fetched_at_unix_secs: rates
                .snapshot
                .filter(|_| !custom)
                .map(|snapshot| snapshot.latest_hour),
            base_amount,
            base_currency: base_currency(market.game).into(),
            divine_amount,
            change_7d_percent: None,
            listing_count: None,
            note,
            icon_url: entry.and_then(|entry| {
                entry
                    .icon_path
                    .and_then(crate::icon_cache::official_icon_url)
                    .or_else(|| {
                        builtin_currency_icon(market.game, entry.id)
                            .and_then(crate::icon_cache::official_icon_url)
                    })
            }),
            trend_currency: None,
            sparkline_7d: Vec::new(),
            related: Vec::new(),
        })
    }

    fn reference_name<'a>(
        catalog: &'a CompiledCatalog,
        game: GameVersion,
        name: &'a str,
    ) -> (&'a str, &'static [&'static str]) {
        let hits = catalog.lookup(&LookupRequest {
            query: name.to_owned(),
            game: Some(game),
            kind: Some(LookupKind::Currency),
            limit: Some(2),
        });
        let mut exact = hits.iter().filter(|hit| hit.score == 100);
        if let Some(hit) = exact.next()
            && exact.next().is_none()
            && let Some(entry) = catalog
                .currencies()
                .find(|entry| entry.game == game && entry.id == hit.id)
        {
            return (entry.name.en, reference_currency_types(entry));
        }
        let normalized = normalize(name);
        if let Some(entry) = catalog.items().find(|entry| {
            entry.game == game
                && entry.kind != ItemKind::BaseType
                && !entry.name.en.is_empty()
                && [entry.name.en, entry.name.ja]
                    .into_iter()
                    .chain(entry.aliases.iter())
                    .any(|label| normalize(label) == normalized)
        }) {
            let categories = match (game, entry.kind) {
                (GameVersion::Poe1, ItemKind::Unique) => unique_types(entry.category),
                (GameVersion::Poe1, ItemKind::Gem) => &["SkillGem"],
                (GameVersion::Poe1, ItemKind::DivinationCard) => &["DivinationCard"],
                (_, ItemKind::Currency) => currency_types(game),
                _ => all_types(game),
            };
            return (entry.name.en, categories);
        }
        (name, all_types(game))
    }

    fn reference_labels(
        lookup: &CompiledCatalog,
        game: GameVersion,
        name: &str,
    ) -> Option<crate::LocalizedText> {
        [LookupKind::Currency, LookupKind::Item]
            .into_iter()
            .find_map(|kind| {
                lookup
                    .lookup(&LookupRequest {
                        query: name.to_owned(),
                        game: Some(game),
                        kind: Some(kind),
                        limit: Some(1),
                    })
                    .into_iter()
                    .find(|hit| hit.score == 100 && normalize(&hit.text.en) == normalize(name))
                    .map(|hit| hit.text)
            })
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
            self.snapshots.insert(&request.market, snapshot);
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
        bulk::assess(
            request,
            &rates,
            self.catalog.as_ref(),
            self.catalog.as_ref(),
            |_, _| None,
        )
    }

    /// Values a list using custom and official rates, then poe.ninja for missing rows.
    /// Offline appraisal only reads the synchronized exchange and fresh overview caches.
    ///
    /// # Errors
    /// Returns an error if the total or a divine equivalent cannot be represented.
    pub fn assess_bulk_with_reference(
        &mut self,
        request: &BulkAssessRequest,
        offline: bool,
    ) -> Result<BulkValuationReport, ExchangeError> {
        let market = &request.market;
        let rates = ConversionRates {
            game: market.game,
            league: &market.league,
            snapshot: self.snapshots.get(market),
            custom: Some(&self.custom_rates),
        };
        let mut offline = offline;
        let client = &mut self.poe_ninja;
        bulk::assess(
            request,
            &rates,
            self.catalog.as_ref(),
            self.catalog.as_ref(),
            |query, cache_only| {
                let (name, categories) =
                    Self::reference_name(self.catalog.as_ref(), market.game, query);
                let quote = client
                    .lookup(market, name, categories, None, None, LookupMode::Offline)
                    .ok()
                    .or_else(|| {
                        if offline || cache_only {
                            return None;
                        }
                        match client.lookup(
                            market,
                            name,
                            categories,
                            None,
                            None,
                            LookupMode::Online,
                        ) {
                            Ok(quote) => Some(quote),
                            Err(ReferenceError::Unavailable) => None,
                            Err(_) => {
                                offline = true;
                                None
                            }
                        }
                    })?;
                let labels =
                    Self::reference_labels(self.catalog.as_ref(), market.game, &quote.name);
                Some((quote, labels))
            },
        )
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
            .resolve(
                self.catalog.as_ref(),
                self.catalog.as_ref(),
                &request.currency_id,
            )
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
            self.catalog.as_ref(),
            self.catalog.as_ref(),
            &request.from,
            &request.to,
            request.amount,
        )
    }

    /// Converts a live listing using only local data. Custom and exchange quotes
    /// take precedence over existing poe.ninja currency quotes.
    #[must_use]
    pub fn convert_live_price(
        &self,
        market: &MarketScope,
        amount: f64,
        from: &str,
        to: &str,
    ) -> Option<f64> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        self.convert_live_price_at(market, amount, from, to, now.as_secs())
    }

    #[must_use]
    pub fn convert_live_price_at(
        &self,
        market: &MarketScope,
        amount: f64,
        from: &str,
        to: &str,
        now_unix_secs: u64,
    ) -> Option<f64> {
        let rates = ConversionRates {
            game: market.game,
            league: &market.league,
            snapshot: self.exchange_snapshot(market),
            custom: Some(&self.custom_rates),
        };
        let resolve = |text: &str| {
            let key = normalize(text);
            let matches = |value: &str| normalize(value) == key;
            let entries = || {
                self.catalog
                    .currencies()
                    .filter(|entry| entry.game == market.game)
            };
            entries()
                .find(|entry| matches(entry.id) || matches(entry.metadata_id))
                .or_else(|| {
                    let mut matches = entries().filter(|entry| {
                        matches(entry.name.en)
                            || matches(entry.name.ja)
                            || entry.aliases.iter().any(&matches)
                    });
                    let entry = matches.next()?;
                    matches.next().is_none().then_some(entry)
                })
        };
        let from_entry = resolve(from);
        let to_entry = resolve(to);
        if from_entry
            .zip(to_entry)
            .is_some_and(|(from, to)| from.id == to.id)
        {
            return Some(amount);
        }
        let quote = |text, entry: Option<CurrencyRef<'_>>| {
            let id = entry.map_or(text, |entry| entry.id);
            if let Ok((metadata, _, rate, custom)) =
                rates.valuation_quote(self.catalog.as_ref(), self.catalog.as_ref(), id)
                && (custom
                    || metadata == base_metadata(market.game)
                    || rates
                        .snapshot
                        .and_then(|snapshot| snapshot.hourly_prices.get(metadata))
                        .is_some_and(|points| {
                            points.iter().any(|point| {
                                point.hour_unix_secs == latest_completed_hour(now_unix_secs)
                            })
                        }))
            {
                return Some(rate);
            }
            let name = entry.map_or(text, |entry| entry.name.en);
            self.poe_ninja.cached_currency_rate(market, name)
        };
        Some(amount * (quote(from, from_entry)? / quote(to, to_entry)?))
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
        self.trade.search_prices_with_cache_policy(
            &request.query,
            &request.league,
            request.result_locale,
            request.max_fetch,
            request.bypass_cache,
        )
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

    #[must_use]
    pub const fn game_saved_trades(&self) -> &GameSavedTrades {
        &self.game_saved_trades
    }

    #[must_use]
    pub const fn saved_trades_for(&self, game: GameVersion) -> &SavedTradeStore {
        self.game_saved_trades.get(game)
    }

    /// Migrates a validated legacy file once, preserving it as a backup.
    ///
    /// # Errors
    /// Returns an error if the lock, legacy file or new files cannot be accessed.
    pub fn migrate_legacy_saved_trades(directory: &Path) -> Result<bool, SavedTradeError> {
        if !directory.try_exists().map_err(SavedTradeError::from)? {
            return Ok(false);
        }
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        migrate_locked(directory)
    }

    /// # Errors
    /// Returns an error if migration, loading or validation fails.
    pub fn load_game_saved_trades(
        &mut self,
        directory: &Path,
    ) -> Result<&GameSavedTrades, SavedTradeError> {
        self.reload_game_saved_trades(directory)?;
        Ok(&self.game_saved_trades)
    }

    /// # Errors
    /// Returns an error if migration, loading or validation fails.
    pub fn reload_game_saved_trades(&mut self, directory: &Path) -> Result<(), SavedTradeError> {
        let stores = if directory.try_exists().map_err(SavedTradeError::from)? {
            let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
            migrate_locked(directory)?;
            read_game_saved_trades(directory)?
        } else {
            GameSavedTrades::default()
        };
        self.game_saved_trades = stores;
        Ok(())
    }

    /// # Errors
    /// Returns an error if migration, loading, editing, validation or saving fails.
    pub fn edit_game_saved_trades<T>(
        &mut self,
        directory: &Path,
        game: GameVersion,
        edit: impl FnOnce(&mut SavedTradeStore) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        fs::create_dir_all(directory).map_err(SavedTradeError::from)?;
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        let migrated = migrate_locked(directory)?;
        let mut store = read_game_store(directory, game)?;
        let result = edit(&mut store)?;
        store.validate_for_game(game)?;
        let migrated_stores = migrated
            .then(|| read_game_saved_trades(directory))
            .transpose()?;
        store.save_to_path(directory.join(saved_trades_file_name(game)))?;
        if let Some(stores) = migrated_stores {
            self.game_saved_trades = stores;
        }
        *self.game_saved_trades.get_mut(game) = store;
        Ok(result)
    }

    /// # Errors
    /// Returns an error if migration, loading, editing, validation or saving fails.
    pub fn edit_all_game_saved_trades<T>(
        &mut self,
        directory: &Path,
        edit: impl FnOnce(&mut GameSavedTrades) -> Result<T, SavedTradeError>,
    ) -> Result<T, SavedTradeError> {
        fs::create_dir_all(directory).map_err(SavedTradeError::from)?;
        let _lock = lock_saved_trades(&directory.join(LEGACY_SAVED_TRADES_FILE))?;
        migrate_locked(directory)?;
        let original = read_game_saved_trades(directory)?;
        let mut edited = original.clone();
        let result = edit(&mut edited)?;
        edited.poe1.validate_for_game(GameVersion::Poe1)?;
        edited.poe2.validate_for_game(GameVersion::Poe2)?;
        write_game_stores(
            directory,
            (edited.poe1 != original.poe1).then_some(&edited.poe1),
            (edited.poe2 != original.poe2).then_some(&edited.poe2),
        )?;
        self.game_saved_trades = edited;
        Ok(result)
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
        let _lock = lock_saved_trades(path)?;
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
            .filter_bookmarks(filter.game, &filter.query)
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

fn lock_saved_trades(path: &Path) -> Result<File, SavedTradeError> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .map_err(SavedTradeError::from)?;
    lock.lock().map_err(SavedTradeError::from)?;
    Ok(lock)
}

fn migrate_locked(directory: &Path) -> Result<bool, SavedTradeError> {
    let legacy = directory.join(LEGACY_SAVED_TRADES_FILE);
    let marker = directory.join("saved-trades.json.migration-complete");
    if marker.try_exists().map_err(SavedTradeError::from)?
        || !legacy.try_exists().map_err(SavedTradeError::from)?
    {
        return Ok(false);
    }
    let exists = |game| {
        directory
            .join(saved_trades_file_name(game))
            .try_exists()
            .map_err(SavedTradeError::from)
    };
    let missing_poe1 = !exists(GameVersion::Poe1)?;
    let missing_poe2 = !exists(GameVersion::Poe2)?;
    let needs_migration = missing_poe1 || missing_poe2;
    if needs_migration {
        let (poe1, poe2) = SavedTradeStore::load_from_path(legacy)?.split_by_game();
        write_game_stores(
            directory,
            missing_poe1.then_some(&poe1),
            missing_poe2.then_some(&poe2),
        )?;
    }
    // Keep the legacy backup, but never restore it over later edits or deletions.
    crate::atomic_file::write(&marker, b"").map_err(SavedTradeError::from)?;
    Ok(needs_migration)
}

fn read_game_saved_trades(directory: &Path) -> Result<GameSavedTrades, SavedTradeError> {
    Ok(GameSavedTrades {
        poe1: read_game_store(directory, GameVersion::Poe1)?,
        poe2: read_game_store(directory, GameVersion::Poe2)?,
    })
}

fn read_game_store(
    directory: &Path,
    game: GameVersion,
) -> Result<SavedTradeStore, SavedTradeError> {
    let store = SavedTradeStore::load_or_default(&directory.join(saved_trades_file_name(game)))?;
    store.validate_for_game(game)?;
    Ok(store)
}

fn write_game_stores(
    directory: &Path,
    poe1: Option<&SavedTradeStore>,
    poe2: Option<&SavedTradeStore>,
) -> Result<(), SavedTradeError> {
    let first = directory.join(saved_trades_file_name(GameVersion::Poe1));
    let second = directory.join(saved_trades_file_name(GameVersion::Poe2));
    match (poe1, poe2) {
        (Some(poe1), Some(poe2)) => {
            let original = match fs::read(&first) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(SavedTradeError::from(error)),
            };
            poe1.save_to_path(&first)?;
            if let Err(error) = poe2.save_to_path(second) {
                let restored = match original {
                    Some(bytes) => crate::atomic_file::write(&first, &bytes),
                    None => fs::remove_file(&first),
                };
                restored.map_err(|restore| {
                    SavedTradeError::Io(format!("{error}; rollback failed: {restore}"))
                })?;
                return Err(error);
            }
            Ok(())
        }
        (Some(store), None) => store.save_to_path(first),
        (None, Some(store)) => store.save_to_path(second),
        (None, None) => Ok(()),
    }
}
