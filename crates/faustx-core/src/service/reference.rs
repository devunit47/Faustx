use std::collections::HashMap;

use faustx_data::{
    CatalogView, CompiledCatalog, CurrencyRef, ItemKind, ItemRef, LookupKind,
    builtin_currency_icon, normalize,
};

use crate::exchange::{ConversionRates, CurrencyConversion, DIVINE_METADATA, ExchangeError};
use crate::model::{GameVersion, ItemRarity, Locale, ParsedItem};
use crate::poe_ninja::{
    LookupMode, ReferenceError, ReferencePrice, ReferencePriceResult, ReferenceSource,
    ReferenceTarget, RelatedReferencePrice, UnidentifiedCandidate, all_types, base_currency,
    currency_types, poe2_unique_types, positive, preferred_types, related_items,
    static_group_types, unique_types,
};

use super::{ConvertCurrencyRequest, CoreService, LookupRequest, MarketScope};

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

/// Finds unique names that can be revealed by identifying this base.
#[must_use]
pub fn unidentified_unique_candidates<'a>(
    catalog: &'a dyn CatalogView,
    item: &ParsedItem,
) -> Vec<ItemRef<'a>> {
    if !item.is_unidentified_unique() {
        return Vec::new();
    }
    let copied_base = normalize(&item.base_type);
    let localized = item
        .localized_base_type
        .as_ref()
        .map(|base| (normalize(&base.en), normalize(&base.ja)))
        .unwrap_or_default();
    let english_base = if item.source_locale == Locale::Ja && localized.0.is_empty() {
        catalog
            .items()
            .filter(|entry| entry.game == item.game)
            .find_map(|entry| {
                let base = match entry.kind {
                    ItemKind::BaseType => entry.name,
                    ItemKind::Unique => entry.base_type?,
                    _ => return None,
                };
                (!copied_base.is_empty() && normalize(base.ja) == copied_base)
                    .then(|| normalize(base.en))
            })
            .unwrap_or_default()
    } else {
        localized.0
    };
    let same_base =
        |actual: &str, expected: &str| !expected.is_empty() && normalize(actual) == expected;
    let mut candidates: Vec<_> = catalog
        .items()
        .filter(|entry| {
            entry.game == item.game
                && entry.kind == ItemKind::Unique
                && entry.base_type.as_ref().is_some_and(|base| {
                    same_base(base.en, &english_base)
                        || same_base(base.ja, &localized.1)
                        || same_base(base.get(item.source_locale), &copied_base)
                })
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.name
            .en
            .cmp(b.name.en)
            .then_with(|| a.name.ja.is_empty().cmp(&b.name.ja.is_empty()))
            .then_with(|| a.discriminator.is_some().cmp(&b.discriminator.is_some()))
            .then_with(|| a.id.cmp(b.id))
    });
    candidates.dedup_by(|a, b| a.name.en == b.name.en);
    candidates
}

impl CoreService {
    /// Resolves a one-unit reference quote using synchronized exchange and poe.ninja data.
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
                let quote = self.local_reference_price(market, name).or_else(|| {
                    self.poe_ninja
                        .lookup_best_effort(market, name, categories, None, &mut offline)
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
        let mut price = if let Some(price) = self.local_reference_price(market, currency_id) {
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
                .local_reference_price(market, DIVINE_METADATA)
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
        if currency_candidate && let Some(price) = self.local_reference_price(market, name) {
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

    fn local_reference_price(&self, market: &MarketScope, name: &str) -> Option<ReferencePrice> {
        let rates = ConversionRates {
            game: market.game,
            snapshot: self
                .exchange_snapshot(market)
                .filter(|snapshot| snapshot.hours_available > 0),
        };
        let snapshot = rates.snapshot?;
        let (_, entry, base_amount) = rates
            .valuation_quote(self.catalog.as_ref(), self.catalog.as_ref(), name)
            .ok()?;
        let divine_amount = rates
            .valuation_quote(
                self.catalog.as_ref(),
                self.catalog.as_ref(),
                DIVINE_METADATA,
            )
            .ok()
            .map(|(_, _, divine)| base_amount / divine)
            .filter(|value| positive(*value));
        Some(ReferencePrice {
            name: entry.map_or(name, |entry| entry.name.en).to_owned(),
            source: ReferenceSource::OfficialExchange,
            fetched_at_unix_secs: Some(snapshot.latest_hour),
            base_amount,
            base_currency: base_currency(market.game).into(),
            divine_amount,
            change_7d_percent: None,
            listing_count: None,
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

    /// Converts using official exchange quotes first, with poe.ninja quotes for missing legs.
    ///
    /// # Errors
    /// Returns an error if either currency cannot be resolved or valued, or the amount is invalid.
    pub fn convert_currency_with_reference(
        &mut self,
        request: &ConvertCurrencyRequest,
        offline: bool,
    ) -> Result<CurrencyConversion, ExchangeError> {
        if !request.amount.is_finite() || request.amount < 0.0 {
            return Err(ExchangeError::InvalidAmount);
        }
        let official_error = match self.convert_currency(request) {
            Ok(conversion) => return Ok(conversion),
            Err(error @ ExchangeError::InvalidAmount) => return Err(error),
            Err(error) => error,
        };
        let market = &request.market;
        let rates = ConversionRates {
            game: market.game,
            snapshot: self.snapshots.get(market),
        };
        let mode = if offline {
            LookupMode::Offline
        } else {
            LookupMode::Online
        };
        let mut quote = |text: &str| {
            let (id, entry) = rates
                .resolve(self.catalog.as_ref(), self.catalog.as_ref(), text)
                .ok()?;
            let rate = rates
                .rate(id)
                .ok()
                .filter(|rate| positive(*rate))
                .or_else(|| {
                    let entry = entry?;
                    self.poe_ninja
                        .lookup(
                            market,
                            entry.name.en,
                            reference_currency_types(entry),
                            None,
                            None,
                            mode,
                        )
                        .ok()
                        .map(|price| price.base_amount)
                })?;
            Some((id.to_owned(), rate))
        };
        let (Some((from, from_rate)), Some((to, to_rate))) =
            (quote(&request.from), quote(&request.to))
        else {
            return Err(official_error);
        };
        CurrencyConversion::from_rate(&from, &to, from_rate / to_rate, request.amount)
    }
}
