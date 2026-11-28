use std::collections::BTreeMap;

pub use faustx_data::{GameVersion, Locale, LocalizedText, StatKind};
use serde::{Deserialize, Serialize};

use crate::EquipmentMetrics;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemRarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Currency,
    Gem,
    DivinationCard,
    Quest,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Influence {
    Shaper,
    Elder,
    Crusader,
    Redeemer,
    Hunter,
    Warlord,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clipboard flags are independent and can coexist."
)]
pub struct ItemFlags {
    pub corrupted: bool,
    pub mirrored: bool,
    pub unidentified: bool,
    pub fractured: bool,
    pub synthesised: bool,
    pub split: bool,
    pub influences: Vec<Influence>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ItemStat {
    pub stat_id: String,
    pub values: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AffixKind {
    Prefix,
    Suffix,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ParsedModifier {
    pub raw_text: String,
    pub kind: StatKind,
    pub values: Vec<f64>,
    pub tier: Option<u32>,
    pub affix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affix_kind: Option<AffixKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_effect_percent: Option<f64>,
    /// Each entry corresponds to the value at the same index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roll_ranges: Vec<Option<(f64, f64)>>,
    pub roll_min: Option<f64>,
    pub roll_max: Option<f64>,
    pub stat_id: Option<String>,
    pub matched_template: Option<LocalizedText>,
    pub is_local: bool,
}

impl ParsedModifier {
    /// Scalar roll used by the trade API, including for multi-value modifiers.
    #[must_use]
    pub fn trade_value(&self) -> Option<f64> {
        crate::modifier::stat_value(&self.values)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PseudoStat {
    pub stat_id: String,
    pub label: LocalizedText,
    pub value: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ParsedItem {
    pub game: GameVersion,
    pub source_locale: Locale,
    pub item_class: String,
    pub category: Option<String>,
    pub rarity: ItemRarity,
    pub name: String,
    pub base_type: String,
    pub item_identity: Option<String>,
    pub localized_name: Option<LocalizedText>,
    pub item_level: Option<u32>,
    pub quality: Option<u32>,
    pub sockets: Option<String>,
    pub properties: BTreeMap<String, String>,
    #[serde(default)]
    pub metrics: Option<EquipmentMetrics>,
    /// Number of clipboard sections containing socketed augment effects.
    #[serde(default)]
    pub augment_sections: usize,
    pub modifiers: Vec<ParsedModifier>,
    pub pseudos: Vec<PseudoStat>,
    pub flags: ItemFlags,
    pub raw_text: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeStatus {
    Instant,
    #[default]
    Available,
    Online,
    Any,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListedWithin {
    #[default]
    Any,
    OneDay,
    ThreeDays,
    OneWeek,
    TwoWeeks,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CorruptedFilter {
    #[default]
    Any,
    No,
    Yes,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StatFilter {
    pub stat_id: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TradeQuery {
    pub game: GameVersion,
    pub item_identity: Option<String>,
    pub category: Option<String>,
    pub rarity: Option<ItemRarity>,
    pub status: TradeStatus,
    #[serde(default)]
    pub listed_within: ListedWithin,
    #[serde(default)]
    pub corrupted: CorruptedFilter,
    #[serde(default)]
    pub min_item_level: Option<u32>,
    pub stats: Vec<StatFilter>,
    /// English base name for equipment outside the catalog.
    #[serde(default)]
    pub base_type: Option<String>,
    /// English unique name for items outside the catalog.
    #[serde(default)]
    pub name: Option<String>,
}
