use faustx_data::{CatalogView, ItemKind, LookupHit, LookupKind};
use serde::{Deserialize, Serialize};

use crate::appraisal::AppraisalConditions;
use crate::model::{
    CorruptedFilter, EquipmentFilters, FracturedFilter, Influence, ItemRarity, ListedWithin,
    Locale, ParsedItem, RangeFilter, StatFilter, TradeQuery, TradeStatus,
};

mod browser;
mod payload;
mod stats;
#[cfg(test)]
mod tests;

pub(crate) use browser::encode_segment;
pub use browser::{official_trade_query_url, official_trade_url};
pub(crate) use payload::valid_raw_official_payload;
pub use stats::StatBounds;
pub(crate) use stats::collect_stats;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct QueryOptions {
    pub status: TradeStatus,
    pub listed_within: ListedWithin,
    pub corrupted: CorruptedFilter,
    #[serde(default)]
    pub fractured: FracturedFilter,
    pub min_item_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_gem_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_quality: Option<u32>,
    pub min_memory_strands: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_prefixes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_suffixes: Option<u32>,
    pub equipment: EquipmentFilters,
    pub match_base_type: bool,
    pub price_currency: Option<String>,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub price_range: RangeFilter,
    pub influences: Vec<Influence>,
    /// Fraction subtracted from the magnitude of the displayed roll (0.10 is 10%).
    pub min_margin: f64,
    /// Absent selects matched mods for magic and rare items. An empty list selects none.
    /// Explicit selections can include pseudo stats or any candidate ID of a matched mod.
    pub selected_stat_ids: Option<Vec<String>>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            status: TradeStatus::Available,
            listed_within: ListedWithin::Any,
            corrupted: CorruptedFilter::Any,
            fractured: FracturedFilter::Any,
            min_item_level: None,
            min_gem_level: None,
            min_quality: None,
            min_memory_strands: None,
            min_empty_prefixes: None,
            min_empty_suffixes: None,
            equipment: EquipmentFilters::default(),
            match_base_type: true,
            price_currency: None,
            price_range: RangeFilter::default(),
            influences: Vec::new(),
            min_margin: 0.1,
            selected_stat_ids: None,
        }
    }
}

#[must_use]
pub fn build_trade_query(item: &ParsedItem, options: &QueryOptions) -> TradeQuery {
    AppraisalConditions::from(options.clone()).build_query(item)
}

pub(crate) fn build_item_query(
    item: &ParsedItem,
    options: &QueryOptions,
    stats: Vec<StatFilter>,
) -> TradeQuery {
    let exact = options.match_base_type || item.category.is_none();
    let english = exact && item.source_locale == Locale::En && item.item_identity.is_none();
    TradeQuery {
        raw_official_payload: None,
        game: item.game,
        item_identity: item.item_identity.clone().filter(|_| exact),
        category: item.category.clone(),
        rarity: match item.rarity {
            ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare | ItemRarity::Unique => {
                Some(item.rarity)
            }
            _ => None,
        },
        status: options.status,
        listed_within: options.listed_within,
        corrupted: options.corrupted,
        fractured: options.fractured,
        min_item_level: options.min_item_level,
        min_gem_level: options.min_gem_level,
        min_quality: options.min_quality,
        min_memory_strands: options.min_memory_strands,
        min_empty_prefixes: options.min_empty_prefixes,
        min_empty_suffixes: options.min_empty_suffixes,
        equipment: options.equipment.clone(),
        price_currency: options.price_currency.clone(),
        price_range: options.price_range,
        influences: options.influences.clone(),
        stats,
        base_type: (english && !item.base_type.is_empty() && item.rarity != ItemRarity::Magic)
            .then(|| item.base_type.clone()),
        name: (english && item.rarity == ItemRarity::Unique).then(|| item.name.clone()),
    }
}

/// Resolves a dictionary hit by game, kind and ID so its display language
/// does not affect the resulting official search.
#[must_use]
pub fn query_from_lookup_hit(hit: &LookupHit, catalog: &dyn CatalogView) -> Option<TradeQuery> {
    let mut query = TradeQuery {
        raw_official_payload: None,
        game: hit.game,
        item_identity: None,
        category: None,
        rarity: None,
        status: TradeStatus::default(),
        listed_within: ListedWithin::default(),
        corrupted: CorruptedFilter::default(),
        fractured: FracturedFilter::default(),
        min_item_level: None,
        min_gem_level: None,
        min_quality: None,
        min_memory_strands: None,
        min_empty_prefixes: None,
        min_empty_suffixes: None,
        equipment: EquipmentFilters::default(),
        price_currency: None,
        price_range: RangeFilter::default(),
        influences: Vec::new(),
        stats: Vec::new(),
        base_type: None,
        name: None,
    };
    match hit.kind {
        LookupKind::Item => {
            let item = catalog.items().find(|entry| {
                entry.game == hit.game && entry.id == hit.id && !entry.name.en.trim().is_empty()
            })?;
            query.item_identity = Some(item.id.to_owned());
            query.rarity = (item.kind == ItemKind::Unique).then_some(ItemRarity::Unique);
        }
        LookupKind::Currency => {
            let currency = catalog.currencies().find(|entry| {
                entry.game == hit.game && entry.id == hit.id && !entry.name.en.trim().is_empty()
            })?;
            query.item_identity = Some(currency.id.to_owned());
        }
        LookupKind::Stat => {
            let stat = catalog.stats().find(|entry| {
                entry.game == hit.game
                    && entry.stat_id == hit.id
                    && !entry.stat_id.trim().is_empty()
            })?;
            query.stats.push(StatFilter {
                stat_id: stat.stat_id.to_owned(),
                alternate_stat_ids: Vec::new(),
                min: None,
                max: None,
            });
        }
    }
    Some(query)
}
