use faustx_data::{CatalogView, ItemKind, LookupHit, LookupKind};
use serde::{Deserialize, Serialize};

use crate::appraisal::AppraisalConditions;
use crate::model::{
    CorruptedFilter, EquipmentFilters, FracturedFilter, GameVersion, Influence, ItemRarity, Locale,
    MapFilters, ParsedItem, RangeFilter, SanctifiedFilter, StatFilter, TradeQuery, TradeRarity,
    TradeStatus, VisceraGrade,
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
    pub corrupted: CorruptedFilter,
    /// Restricts corrupted `PoE1` items to single or double corruption when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twice_corrupted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_unique_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unidentified_tier: Option<u32>,
    #[serde(default)]
    pub fractured: FracturedFilter,
    #[serde(default, skip_serializing_if = "SanctifiedFilter::is_any")]
    pub sanctified: SanctifiedFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutated: Option<bool>,
    pub min_item_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_gem_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_quality: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_catalysed: bool,
    pub min_memory_strands: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_stored_experience: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_prefixes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_suffixes: Option<u32>,
    pub equipment: EquipmentFilters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_filters: Option<MapFilters>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viscera_grade: Option<VisceraGrade>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_stats: Vec<String>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            status: TradeStatus::Available,
            corrupted: CorruptedFilter::Any,
            twice_corrupted: None,
            identified: None,
            selected_unique_identity: None,
            unidentified_tier: None,
            fractured: FracturedFilter::Any,
            sanctified: SanctifiedFilter::Any,
            mutated: None,
            min_item_level: None,
            min_gem_level: None,
            min_quality: None,
            not_catalysed: false,
            min_memory_strands: None,
            min_stored_experience: None,
            min_empty_prefixes: None,
            min_empty_suffixes: None,
            equipment: EquipmentFilters::default(),
            map_filters: None,
            viscera_grade: None,
            match_base_type: true,
            price_currency: None,
            price_range: RangeFilter::default(),
            influences: Vec::new(),
            min_margin: 0.1,
            selected_stat_ids: None,
            excluded_stats: Vec::new(),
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
    // Unpaired Japanese uniques can be searched on the Japanese Trade host.
    // Keep both selectors in the same language rather than guessing a translation.
    let raw_selectors = exact
        && (item.source_locale == Locale::En || item.rarity == ItemRarity::Unique)
        && item.item_identity.is_none()
        && item.map_blight.is_none();
    let viscera = item.is_viscera();
    let chronicle = item.is_atzoatl_chronicle();
    let special_base = (exact && item.game == GameVersion::Poe1 && item.item_identity.is_none())
        .then(|| {
            crate::parser::poe1_special_name(&item.name)
                .or_else(|| crate::parser::poe1_special_name(&item.base_type))
                .map(|(english, _)| english)
        })
        .flatten();
    let unidentified_base = item.is_unidentified_unique();
    let base_type = (exact && unidentified_base)
        .then(|| {
            item.localized_base_type
                .as_ref()
                .map(|name| name.en.as_str())
                .filter(|base| !base.is_empty())
                .unwrap_or(&item.base_type)
        })
        .filter(|base| !base.is_empty())
        .or(special_base)
        .or_else(|| {
            // A disambiguated base may be known before the first dictionary sync.
            item.localized_name
                .as_ref()
                .filter(|name| {
                    exact
                        && item.item_identity.is_none()
                        && item.rarity != ItemRarity::Unique
                        && !name.en.is_empty()
                })
                .map(|name| name.en.as_str())
        })
        .or_else(|| {
            ((raw_selectors || (exact && viscera && item.item_identity.is_none()))
                && !item.base_type.is_empty()
                && item.rarity != ItemRarity::Magic)
                .then_some(item.base_type.as_str())
        })
        .map(str::to_owned);
    TradeQuery {
        raw_official_payload: None,
        game: item.game,
        item_identity: if unidentified_base {
            options.selected_unique_identity.clone().filter(|_| exact)
        } else {
            item.item_identity.clone().filter(|_| exact)
        },
        category: item.category.clone(),
        rarity: match item.rarity {
            _ if viscera || chronicle => None,
            ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare => {
                Some(TradeRarity::NonUnique)
            }
            ItemRarity::Unique => Some(TradeRarity::Unique),
            _ => None,
        },
        status: options.status,
        corrupted: options.corrupted,
        twice_corrupted: options.twice_corrupted,
        identified: options.identified,
        unidentified_tier: options.unidentified_tier,
        fractured: options.fractured,
        sanctified: options.sanctified,
        mutated: options.mutated,
        min_item_level: options
            .min_item_level
            .filter(|_| !item.is_poe2_trial_item() && !item.is_poe2_logbook()),
        min_gem_level: options.min_gem_level,
        min_quality: options.min_quality,
        not_catalysed: options.not_catalysed && item.can_filter_not_catalysed(),
        min_memory_strands: options.min_memory_strands,
        min_stored_experience: options.min_stored_experience,
        min_empty_prefixes: options.min_empty_prefixes,
        min_empty_suffixes: options.min_empty_suffixes,
        equipment: options.equipment.clone(),
        map_filters: options.map_filters.unwrap_or_default(),
        viscera_grade: options.viscera_grade.or(item.viscera_grade),
        price_currency: options.price_currency.clone(),
        price_range: options.price_range,
        influences: options.influences.clone(),
        stats,
        excluded_stats: options.excluded_stats.clone(),
        base_type,
        name: (raw_selectors && item.rarity == ItemRarity::Unique && !unidentified_base)
            .then(|| item.name.clone()),
    }
}

/// Resolves a dictionary hit by game, kind and ID so its display language
/// does not affect the resulting official search.
#[must_use]
pub fn query_from_lookup_hit(hit: &LookupHit, catalog: &dyn CatalogView) -> Option<TradeQuery> {
    let mut query = TradeQuery::empty(hit.game);
    match hit.kind {
        LookupKind::Item => {
            let item = catalog.items().find(|entry| {
                entry.game == hit.game && entry.id == hit.id && !entry.name.en.trim().is_empty()
            })?;
            query.item_identity = Some(item.id.to_owned());
            query.rarity = (item.kind == ItemKind::Unique).then_some(TradeRarity::Unique);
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
