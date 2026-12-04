mod restore;

use std::collections::BTreeMap;

use faustx_data::CatalogView;
use serde::{Deserialize, Serialize};

use crate::model::EXPERIENCE_PER_MILLION;
use crate::{
    AutoBoundMode, EquipmentFilters, EquipmentMetrics, GameVersion, ItemRarity, Locale, MapFilters,
    ParsedItem, QueryOptions, RangeFilter, StatFilter, TradeQuery, TradeRarity,
    parser::maps::property_value,
    query::{build_item_query, collect_stats},
};

/// Search conditions independent of the appraisal UI and its v1 saved representation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct AppraisalConditions {
    pub options: QueryOptions,
    pub preset: SavedAppraisalPreset,
    /// When present, selects individual clipboard rows instead of matching stat IDs.
    pub rows: Option<AppraisalRows>,
    /// Retains selectors, filter order and API bounds when editing a saved query.
    pub query_shape: Option<SavedAppraisalQueryShape>,
}

impl From<QueryOptions> for AppraisalConditions {
    fn from(options: QueryOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }
}

/// Rows correspond to the parsed item's modifiers and pseudos by index.
/// `None` disables a row. An empty range enables it with automatic bounds.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct AppraisalRows {
    pub modifiers: Vec<Option<RangeFilter>>,
    pub pseudos: Vec<Option<RangeFilter>>,
    pub equipment: BTreeMap<SavedEquipmentMetric, RangeFilter>,
}

impl AppraisalRows {
    fn selected_bounds(selected: &[bool], bounds: &[RangeFilter]) -> Vec<Option<RangeFilter>> {
        selected
            .iter()
            .enumerate()
            .map(|(index, &enabled)| {
                enabled.then(|| bounds.get(index).copied().unwrap_or_default())
            })
            .collect()
    }

    pub(crate) fn modifier(&self, index: usize) -> Option<RangeFilter> {
        self.modifiers.get(index).copied().flatten()
    }

    pub(crate) fn pseudo(&self, index: usize) -> Option<RangeFilter> {
        self.pseudos.get(index).copied().flatten()
    }
}

fn waystone_filters(item: &ParsedItem, base_only: bool) -> MapFilters {
    let tier = property_value(item, "map_tier").filter(|&value| value > 0.0);
    let minimum = |key, legacy_key: Option<&str>| RangeFilter {
        min: (!base_only)
            .then(|| {
                property_value(item, key)
                    .or_else(|| legacy_key.and_then(|key| property_value(item, key)))
                    .filter(|&value| value > 0.0)
            })
            .flatten(),
        max: None,
    };
    MapFilters {
        tier: RangeFilter {
            min: tier,
            max: tier,
        },
        bonus: minimum("map_waystone_drop_chance", None),
        rarity: minimum("map_rarity", None),
        pack_size: minimum("map_pack_size", None),
        magic_monsters: minimum("map_monster_effectiveness", Some("map_magic_monsters")),
        rare_monsters: minimum("map_monster_rarity", Some("map_rare_monsters")),
        ..MapFilters::default()
    }
}

impl AppraisalConditions {
    /// Builds the structured query used to generate the official payload and browser URL.
    #[must_use]
    pub fn build_query(&self, item: &ParsedItem) -> TradeQuery {
        let base_only = self.preset == SavedAppraisalPreset::BaseItem;
        let stats = if base_only || self.query_shape.is_some() {
            Vec::new()
        } else {
            collect_stats(item, &self.options, self.rows.as_ref())
        };
        let mut query = build_item_query(item, &self.options, stats);
        if !base_only && self.rows.is_none() && self.options.map_filters.is_none() {
            query.map_filters.min_area_level = item
                .chronicle_area_level_minimum()
                .or_else(|| item.poe2_area_level_minimum());
        }
        if item.is_poe1_map() && self.options.map_filters.is_none() {
            let minimum = |key| RangeFilter {
                min: (!base_only).then(|| property_value(item, key)).flatten(),
                max: None,
            };
            query.map_filters = MapFilters {
                bonus: minimum("map_atlas_drops"),
                quantity: minimum("map_quantity"),
                rarity: minimum("map_rarity"),
                pack_size: minimum("map_pack_size"),
                blight: item.map_blight,
                ..MapFilters::default()
            };
        } else if item.is_poe2_waystone() && self.options.map_filters.is_none() {
            query.map_filters = waystone_filters(item, base_only);
        }
        if base_only {
            query.rarity = None;
            query.excluded_stats.clear();
            if item.rarity == ItemRarity::Unique {
                query.item_identity = None;
                query.name = None;
                query.base_type = self
                    .options
                    .match_base_type
                    .then(|| english_base_type(item))
                    .flatten();
            }
        } else if let Some(rows) = &self.rows {
            self.apply_equipment(item, rows, &mut query.equipment);
        }
        if let Some(shape) = &self.query_shape {
            self.apply_query_shape(item, shape, &mut query);
        }
        query
    }

    fn apply_equipment(
        &self,
        item: &ParsedItem,
        rows: &AppraisalRows,
        equipment: &mut EquipmentFilters,
    ) {
        if rows.equipment.is_empty() {
            return;
        }
        let calculated = item
            .metrics
            .is_none()
            .then(|| EquipmentMetrics::from_item(item))
            .flatten();
        let metrics = item.metrics.as_ref().or(calculated.as_ref());
        for (&metric, &bounds) in &rows.equipment {
            let roll = metrics.and_then(|metrics| metric.roll(metrics));
            if roll.is_none() && self.query_shape.is_none() {
                continue;
            }
            *metric.bounds(equipment) = RangeFilter {
                min: bounds.effective_min(
                    roll,
                    self.options.min_margin,
                    false,
                    AutoBoundMode::MinWithMargin,
                ),
                max: bounds.max,
            };
        }
    }

    fn apply_query_shape(
        &self,
        item: &ParsedItem,
        shape: &SavedAppraisalQueryShape,
        query: &mut TradeQuery,
    ) {
        if self.preset == shape.preset {
            query.rarity = shape.rarity;
            if self.options.match_base_type == shape.scope_base {
                query.item_identity.clone_from(&shape.item_identity);
                query.category.clone_from(&shape.category);
                query.base_type.clone_from(&shape.base_type);
                query.name.clone_from(&shape.name);
            }
        }
        if self.preset == SavedAppraisalPreset::Finished
            && let Some(rows) = &self.rows
        {
            query.stats = shape
                .stat_rows
                .iter()
                .filter_map(|row| restored_stat(item, rows, row))
                .collect();
        }
    }
}

fn english_base_type(item: &ParsedItem) -> Option<String> {
    item.localized_base_type
        .as_ref()
        .map(|name| name.en.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            (item.source_locale == Locale::En && item.base_type != item.name)
                .then_some(item.base_type.as_str())
        })
        .map(str::to_owned)
}

/// Saved filters already carry API bounds. The original indices preserve their
/// order and separate entries for repeated stat IDs.
fn restored_stat(
    item: &ParsedItem,
    rows: &AppraisalRows,
    row: &SavedAppraisalStatRow,
) -> Option<StatFilter> {
    let (stat_id, alternate_stat_ids, bounds) = match row {
        &SavedAppraisalStatRow::Modifier(index) => {
            let modifier = item.modifiers.get(index)?;
            (
                modifier.stat_id.as_ref()?,
                &modifier.ambiguous_stat_ids,
                rows.modifier(index)?,
            )
        }
        SavedAppraisalStatRow::Pseudo {
            index,
            alternate_stat_ids,
        } => (
            &item.pseudos.get(*index)?.stat_id,
            alternate_stat_ids,
            rows.pseudo(*index)?,
        ),
    };
    Some(StatFilter {
        stat_id: stat_id.clone(),
        alternate_stat_ids: alternate_stat_ids.clone(),
        min: bounds.min,
        max: bounds.max,
    })
}

impl RangeFilter {
    #[must_use]
    pub fn effective_min(
        self,
        roll: Option<f64>,
        margin: f64,
        negated: bool,
        mode: AutoBoundMode,
    ) -> Option<f64> {
        if mode.uses_max() || (negated && self.max.is_some()) {
            return self.min;
        }
        self.min.or_else(|| {
            roll.and_then(|value| mode.automatic_min(value, margin))
                .map(|auto| self.max.map_or(auto, |max| auto.min(max)))
        })
    }

    #[must_use]
    pub fn effective_max(self, roll: Option<f64>, margin: f64, mode: AutoBoundMode) -> Option<f64> {
        self.max.or_else(|| {
            roll.and_then(|value| mode.automatic_max(value, margin))
                .map(|auto| self.min.map_or(auto, |min| auto.max(min)))
        })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedAppraisal {
    pub item: ParsedItem,
    pub mods: Vec<bool>,
    pub mod_bounds: Vec<RangeFilter>,
    pub pseudos: Vec<bool>,
    pub pseudo_bounds: Vec<RangeFilter>,
    pub equipment: BTreeMap<SavedEquipmentMetric, SavedEquipmentFilter>,
    pub margin: u8,
    pub options: QueryOptions,
    pub scope_base: bool,
    pub preset: SavedAppraisalPreset,
    pub influences: Vec<bool>,
    pub price_currency: Option<String>,
    pub price_range_texts: [String; 2],
    pub minimum_texts: BTreeMap<String, String>,
    #[serde(default)]
    pub show_hidden_mods: bool,
    #[serde(default)]
    pub conditions_collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_shape: Option<SavedAppraisalQueryShape>,
}

impl SavedAppraisal {
    /// Resolves the conditions behind a saved trade or history entry. Legacy
    /// structured entries need a catalog to reconstruct editable rows.
    #[must_use]
    pub fn restore(
        query: &TradeQuery,
        title: &str,
        saved: Option<Self>,
        catalog: Option<&dyn CatalogView>,
    ) -> Option<Self> {
        if query.raw_official_payload.is_some() {
            return None;
        }
        saved.or_else(|| Some(Self::from_query(query, title, catalog?)))
    }

    /// Converts the v1 representation into query conditions. Draft inputs and
    /// display settings in a saved appraisal do not participate in the query.
    #[must_use]
    pub fn conditions(&self) -> AppraisalConditions {
        AppraisalConditions {
            options: QueryOptions {
                match_base_type: self.scope_base,
                price_currency: self.price_currency.clone(),
                influences: self
                    .item
                    .flags
                    .influences
                    .iter()
                    .zip(&self.influences)
                    .filter_map(|(&influence, &enabled)| enabled.then_some(influence))
                    .collect(),
                min_margin: f64::from(self.margin) / 100.0,
                ..self.options.clone()
            },
            preset: self.preset,
            rows: Some(AppraisalRows {
                modifiers: AppraisalRows::selected_bounds(&self.mods, &self.mod_bounds),
                pseudos: AppraisalRows::selected_bounds(&self.pseudos, &self.pseudo_bounds),
                equipment: self
                    .equipment
                    .iter()
                    .filter_map(|(&metric, row)| row.enabled.then_some((metric, row.bounds)))
                    .collect(),
            }),
            query_shape: self.query_shape.clone(),
        }
    }

    #[must_use]
    pub fn build_query(&self) -> TradeQuery {
        self.conditions().build_query(&self.item)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedAppraisalPreset {
    #[default]
    Finished,
    /// Retained for v1 appraisals written before the preset toggle was removed.
    BaseItem,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedEquipmentMetric {
    Dps,
    Pdps,
    Edps,
    Aps,
    Crit,
    Armour,
    Evasion,
    EnergyShield,
    Ward,
    Block,
}

impl SavedEquipmentMetric {
    const ALL: [Self; 10] = [
        Self::Dps,
        Self::Pdps,
        Self::Edps,
        Self::Aps,
        Self::Crit,
        Self::Armour,
        Self::Evasion,
        Self::EnergyShield,
        Self::Ward,
        Self::Block,
    ];

    #[must_use]
    pub fn roll(self, metrics: &EquipmentMetrics) -> Option<f64> {
        match self {
            Self::Dps => metrics.total_dps,
            Self::Pdps => metrics.physical_dps,
            Self::Edps => metrics.elemental_dps,
            Self::Aps => metrics.attacks_per_second,
            Self::Crit => metrics.critical_chance,
            Self::Armour => metrics.armour,
            Self::Evasion => metrics.evasion,
            Self::EnergyShield => metrics.energy_shield,
            Self::Ward => metrics.ward,
            Self::Block => metrics.block_chance,
        }
        .filter(|value| value.is_finite() && *value > 0.0)
    }

    #[must_use]
    pub fn bounds(self, filters: &mut EquipmentFilters) -> &mut RangeFilter {
        match self {
            Self::Dps => &mut filters.dps,
            Self::Pdps => &mut filters.pdps,
            Self::Edps => &mut filters.edps,
            Self::Aps => &mut filters.aps,
            Self::Crit => &mut filters.crit,
            Self::Armour => &mut filters.armour,
            Self::Evasion => &mut filters.evasion,
            Self::EnergyShield => &mut filters.energy_shield,
            Self::Ward => &mut filters.ward,
            Self::Block => &mut filters.block,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedEquipmentFilter {
    pub enabled: bool,
    pub bounds: RangeFilter,
}

/// Original selectors and stat order for an appraisal reconstructed from a query.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedAppraisalQueryShape {
    pub scope_base: bool,
    pub preset: SavedAppraisalPreset,
    pub item_identity: Option<String>,
    pub category: Option<String>,
    pub rarity: Option<TradeRarity>,
    pub base_type: Option<String>,
    pub name: Option<String>,
    pub stat_rows: Vec<SavedAppraisalStatRow>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedAppraisalStatRow {
    Modifier(usize),
    Pseudo {
        index: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        alternate_stat_ids: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum AppraisalMinimum {
    ItemLevel,
    GemLevel,
    Quality,
    Sockets,
    Links,
    RuneSockets,
    MemoryStrands,
    EmptyPrefixes,
    EmptySuffixes,
    UnidentifiedTier,
    AreaLevel,
    StoredExperience,
}

impl AppraisalMinimum {
    pub const ALL: [Self; 12] = [
        Self::ItemLevel,
        Self::GemLevel,
        Self::Quality,
        Self::Sockets,
        Self::Links,
        Self::RuneSockets,
        Self::MemoryStrands,
        Self::EmptyPrefixes,
        Self::EmptySuffixes,
        Self::UnidentifiedTier,
        Self::AreaLevel,
        Self::StoredExperience,
    ];

    #[must_use]
    pub fn initial_text(self, item: &ParsedItem) -> Option<String> {
        let count = match (self, item.game) {
            (Self::ItemLevel, GameVersion::Poe2)
                if item.is_poe2_trial_item() || item.is_poe2_logbook() =>
            {
                None
            }
            (Self::ItemLevel, _) => {
                return Some(item.item_level.map_or_else(String::new, |n| n.to_string()));
            }
            (Self::GemLevel, _) if item.rarity == ItemRarity::Gem => {
                return Some(item.gem_level().map_or_else(String::new, |n| n.to_string()));
            }
            (Self::Quality, _)
                if item.rarity == ItemRarity::Gem || item.quality.is_some_and(|q| q > 0) =>
            {
                return Some(item.quality.map_or_else(String::new, |n| n.to_string()));
            }
            (Self::Sockets, GameVersion::Poe1) => item.socket_count().filter(|&n| n > 0),
            (Self::Links, GameVersion::Poe1) => item.max_links().filter(|&n| n >= 2),
            (Self::RuneSockets, GameVersion::Poe2) => item.rune_socket_count().filter(|&n| n > 0),
            (Self::MemoryStrands, GameVersion::Poe1) => item.memory_strands,
            (Self::AreaLevel, GameVersion::Poe1) => item.chronicle_area_level_minimum(),
            (Self::AreaLevel, GameVersion::Poe2) => item.poe2_area_level_minimum(),
            (Self::StoredExperience, GameVersion::Poe1) => {
                return item
                    .stored_experience
                    .map(|xp| (xp / EXPERIENCE_PER_MILLION).to_string());
            }
            (Self::UnidentifiedTier, GameVersion::Poe1) => {
                item.unidentified_tier.filter(|&tier| tier > 0)
            }
            (Self::EmptyPrefixes | Self::EmptySuffixes, _)
                if matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare) =>
            {
                Some(1)
            }
            _ => None,
        };
        count.map(|n| n.to_string())
    }

    #[must_use]
    pub fn minimum(self, options: &QueryOptions) -> Option<u64> {
        let value = match self {
            Self::ItemLevel => options.min_item_level,
            Self::GemLevel => options.min_gem_level,
            Self::Quality => options.min_quality,
            Self::Sockets => options.equipment.min_sockets,
            Self::Links => options.equipment.min_links,
            Self::RuneSockets => options.equipment.min_rune_sockets,
            Self::MemoryStrands => options.min_memory_strands,
            Self::EmptyPrefixes => options.min_empty_prefixes,
            Self::EmptySuffixes => options.min_empty_suffixes,
            Self::UnidentifiedTier => options.unidentified_tier,
            Self::AreaLevel => options.map_filters?.min_area_level,
            Self::StoredExperience => {
                return options
                    .min_stored_experience
                    .map(|xp| xp / EXPERIENCE_PER_MILLION);
            }
        };
        value.map(u64::from)
    }

    /// Returns a valid non-empty minimum in the unit shown in the appraisal UI.
    #[must_use]
    pub fn parse_minimum(self, text: &str) -> Option<u64> {
        let digits = text.trim();
        if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let value = digits.parse::<u64>().ok()?;
        match self {
            Self::StoredExperience => (value <= u64::MAX / EXPERIENCE_PER_MILLION).then_some(value),
            Self::UnidentifiedTier if value == 0 => None,
            _ => u32::try_from(value).ok().map(u64::from),
        }
    }

    pub fn set_minimum(self, options: &mut QueryOptions, value: Option<u64>) {
        if matches!(self, Self::StoredExperience) {
            options.min_stored_experience =
                value.and_then(|xp| xp.checked_mul(EXPERIENCE_PER_MILLION));
            return;
        }
        let value = value.and_then(|value| u32::try_from(value).ok());
        match self {
            Self::ItemLevel => options.min_item_level = value,
            Self::GemLevel => options.min_gem_level = value,
            Self::Quality => options.min_quality = value,
            Self::Sockets => options.equipment.min_sockets = value,
            Self::Links => options.equipment.min_links = value,
            Self::RuneSockets => options.equipment.min_rune_sockets = value,
            Self::MemoryStrands => options.min_memory_strands = value,
            Self::EmptyPrefixes => options.min_empty_prefixes = value,
            Self::EmptySuffixes => options.min_empty_suffixes = value,
            Self::UnidentifiedTier => options.unidentified_tier = value,
            Self::AreaLevel => {
                let mut map = options.map_filters.unwrap_or_default();
                map.min_area_level = value;
                // An explicit empty set keeps the clipboard's default minimum disabled.
                options.map_filters = Some(map);
            }
            Self::StoredExperience => {}
        }
    }

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::ItemLevel => "item_level",
            Self::GemLevel => "gem_level",
            Self::Quality => "quality",
            Self::Sockets => "sockets",
            Self::Links => "links",
            Self::RuneSockets => "rune_sockets",
            Self::MemoryStrands => "memory_strands",
            Self::EmptyPrefixes => "empty_prefixes",
            Self::EmptySuffixes => "empty_suffixes",
            Self::UnidentifiedTier => "unidentified_tier",
            Self::AreaLevel => "area_level",
            Self::StoredExperience => "stored_experience",
        }
    }
}
