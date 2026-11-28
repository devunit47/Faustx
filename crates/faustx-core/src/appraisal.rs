use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{EquipmentFilters, ItemRarity, ParsedItem, QueryOptions, RangeFilter};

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

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedAppraisalPreset {
    Finished,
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
    pub rarity: Option<ItemRarity>,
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
