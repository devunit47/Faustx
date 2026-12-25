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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub twice_corrupted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmodifiable: bool,
    pub mirrored: bool,
    pub unidentified: bool,
    pub fractured: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sanctified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutated: Option<bool>,
    pub synthesised: bool,
    pub split: bool,
    #[serde(default)]
    pub searing_exarch: bool,
    #[serde(default)]
    pub eater_of_worlds: bool,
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
    /// The trade stat uses the opposite direction from the displayed modifier.
    #[serde(default)]
    pub negated: bool,
    pub tier: Option<u32>,
    pub affix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affix_kind: Option<AffixKind>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rare_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_effect_percent: Option<f64>,
    /// Effective rolls when the modifier header scales the displayed base rolls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effective_values: Vec<f64>,
    /// Each entry corresponds to the value at the same index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roll_ranges: Vec<Option<(f64, f64)>>,
    pub roll_min: Option<f64>,
    pub roll_max: Option<f64>,
    pub stat_id: Option<String>,
    /// Equally ranked trade stat IDs when the clipboard text has no unique match.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_stat_ids: Vec<String>,
    pub matched_template: Option<LocalizedText>,
    pub is_local: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoBoundMode {
    MinWithMargin,
    ExactMin,
    MaxWithMargin,
    ExactMax,
}

impl AutoBoundMode {
    #[must_use]
    pub fn automatic_min(self, value: f64, margin_fraction: f64) -> Option<f64> {
        match self {
            Self::MinWithMargin => Some(value - value.abs() * margin_fraction),
            Self::ExactMin => Some(value),
            Self::MaxWithMargin | Self::ExactMax => None,
        }
    }

    #[must_use]
    pub fn automatic_max(self, value: f64, margin_fraction: f64) -> Option<f64> {
        match self {
            Self::MinWithMargin | Self::ExactMin => None,
            Self::MaxWithMargin => Some(value + value.abs() * margin_fraction),
            Self::ExactMax => Some(value),
        }
    }

    #[must_use]
    pub fn uses_max(self) -> bool {
        matches!(self, Self::MaxWithMargin | Self::ExactMax)
    }

    fn for_stat_id(id: &str) -> Self {
        let hash = id
            .split_once(".stat_")
            .map(|(_, rest)| rest.split('|').next().unwrap_or(rest));
        match hash {
            Some("3086156145" | "1085446536") => Self::ExactMax,
            Some(
                // Mana cost and cooldown
                "677564538" | "3736589033" | "2421446548" | "2264586521"
                | "396200591" | "1504905117" | "3013430129" | "470459031"
                // Damage taken by the player
                | "3853018505" | "3691641145" | "2734809852" | "3743301799"
                | "928477193" | "969865219" | "146268648" | "1625103793"
                | "3557561376" | "3616645755" | "388639924" | "2477636501"
                | "3522931817" | "1443108510" | "261654754" | "465051235" | "496011033"
                // Requirements, cost and reservation
                | "3639275092" | "752930724" | "2904711338" | "683273571"
                | "2264523604" | "3415234440" | "3452986510" | "3964669425"
                | "2650053239" | "1375431760" | "3229976559"
                // Self-damage, resource loss and energy shield recharge delay
                | "2924302129" | "1902409192" | "2590715472" | "4076381228" | "1912660783",
            ) => Self::MaxWithMargin,
            _ => Self::MinWithMargin,
        }
    }
}

impl ParsedModifier {
    pub const MAGE_LEGACY_PREFIX: &str = "explicit.stat_264262054|";

    #[must_use]
    pub fn mage_legacy_id(&self) -> Option<&str> {
        self.stat_id
            .as_deref()
            .filter(|id| id.starts_with(Self::MAGE_LEGACY_PREFIX))
    }

    #[must_use]
    pub fn auto_bound_mode(&self) -> AutoBoundMode {
        if self.mage_legacy_id().is_some() {
            return AutoBoundMode::ExactMin;
        }
        // Losing less life is preferable. API bounds are reversed after applying the margin.
        if self.negated
            && self
                .stat_id
                .as_deref()
                .is_some_and(|id| id.ends_with(".stat_3695891184"))
        {
            return AutoBoundMode::MaxWithMargin;
        }
        if !self.negated
            && let Some((first, rest)) = self.matched_stat_ids().split_first()
        {
            let mode = AutoBoundMode::for_stat_id(first);
            if mode.uses_max() && rest.iter().all(|id| AutoBoundMode::for_stat_id(id) == mode) {
                return mode;
            }
        }
        AutoBoundMode::MinWithMargin
    }

    #[must_use]
    pub fn is_matched(&self) -> bool {
        self.stat_id.is_some() || !self.ambiguous_stat_ids.is_empty()
    }

    #[must_use]
    pub fn matched_stat_ids(&self) -> Vec<&str> {
        let mut ids: Vec<_> = self
            .stat_id
            .as_deref()
            .into_iter()
            .chain(self.ambiguous_stat_ids.iter().map(String::as_str))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    // Some detailed clipboard rolls have no numeric field in either Trade template.
    pub(crate) fn presence_only(&self) -> bool {
        self.stat_id
            .as_deref()
            .and_then(|id| id.split_once(".stat_"))
            .is_some_and(|(_, hash)| {
                matches!(
                    hash,
                    "435806025"
                        | "2530234429"
                        | "120737942"
                        | "2734787892"
                        | "4104094246"
                        | "3762913035"
                )
            })
            && self
                .matched_template
                .as_ref()
                .is_some_and(|t| !t.ja.contains('#') && !t.en.contains('#'))
    }

    /// Scalar effective roll for trade filters, including multi-value modifiers.
    #[must_use]
    pub fn trade_value(&self) -> Option<f64> {
        if self.presence_only() {
            return None;
        }
        if self.mage_legacy_id().is_some() {
            return Some(1.);
        }
        crate::modifier::stat_value(if self.effective_values.is_empty() {
            &self.values
        } else {
            &self.effective_values
        })
    }

    /// Ambiguous IDs contribute only when every candidate has the same weight.
    #[must_use]
    pub fn pseudo_contribution(&self, rule: &faustx_data::PseudoRule) -> Option<f64> {
        self.pseudo_contribution_with(|id| {
            rule.components
                .iter()
                .find(|component| component.stat_id == id)
                .map(|component| component.weight)
        })
    }

    pub fn pseudo_contribution_with(
        &self,
        weight_for: impl Fn(&str) -> Option<f64>,
    ) -> Option<f64> {
        if self.is_local {
            return None;
        }
        if let Some(id) = self.stat_id.as_deref() {
            return Some(weight_for(id)? * self.trade_value()?);
        }
        if self.values.len() != 1 {
            return None;
        }
        let value = self.trade_value()?;
        let (first, rest) = self.ambiguous_stat_ids.split_first()?;
        let weight = weight_for(first)?;
        rest.iter()
            .all(|id| weight_for(id).map(f64::to_bits) == Some(weight.to_bits()))
            .then_some(value * weight)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PseudoStat {
    pub stat_id: String,
    pub label: LocalizedText,
    pub value: f64,
}

impl PseudoStat {
    pub const MAP_AFFIX_COUNT: &str = "pseudo.pseudo_number_of_affix_mods";
    pub const MAP_MORE_SCARABS: &str = "pseudo.pseudo_map_more_scarab_drops";
    pub(crate) const MAP_MORE_DIVINATION_CARDS: &str =
        "pseudo.pseudo_map_more_divination_card_drops";
    pub(crate) const OFFICIAL_MAP_MORE_CARDS: &str = "pseudo.pseudo_map_more_card_drops";

    #[must_use]
    pub fn auto_bound_mode(&self) -> AutoBoundMode {
        if self.stat_id == Self::MAP_AFFIX_COUNT {
            AutoBoundMode::ExactMin
        } else {
            AutoBoundMode::MinWithMargin
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MapBlight {
    Blighted,
    Uberblighted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisceraGrade {
    Greater,
    Lesser,
}

impl VisceraGrade {
    pub(crate) fn split_from(text: &str) -> (&str, Option<Self>) {
        let text = text.trim();
        if let Some((prefix, base)) = text.split_once(char::is_whitespace) {
            let grade = if prefix.eq_ignore_ascii_case("greater") {
                Some(Self::Greater)
            } else if prefix.eq_ignore_ascii_case("lesser") {
                Some(Self::Lesser)
            } else {
                None
            };
            if grade.is_some() && !base.trim().is_empty() {
                return (base.trim_start(), grade);
            }
        }
        for (suffix, grade) in [
            ("(上級)", Self::Greater),
            ("（上級）", Self::Greater),
            ("(低級)", Self::Lesser),
            ("（低級）", Self::Lesser),
            ("(下級)", Self::Lesser),
            ("（下級）", Self::Lesser),
        ] {
            if let Some(base) = text.strip_suffix(suffix)
                && !base.trim_end().is_empty()
            {
                return (base.trim_end(), Some(grade));
            }
        }
        (text, None)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisceraSlot {
    Head,
    Arm,
    Body,
    Leg,
}

impl VisceraSlot {
    pub(crate) fn from_line(line: &str) -> Option<Self> {
        match line {
            "頭部" | "頭" => Some(Self::Head),
            "腕" => Some(Self::Arm),
            "胴体" => Some(Self::Body),
            "脚" | "足" => Some(Self::Leg),
            en if en.eq_ignore_ascii_case("Head") => Some(Self::Head),
            en if en.eq_ignore_ascii_case("Upper Limb") || en.eq_ignore_ascii_case("Arm") => {
                Some(Self::Arm)
            }
            en if en.eq_ignore_ascii_case("Torso") || en.eq_ignore_ascii_case("Body") => {
                Some(Self::Body)
            }
            en if en.eq_ignore_ascii_case("Lower Limb") || en.eq_ignore_ascii_case("Leg") => {
                Some(Self::Leg)
            }
            _ => None,
        }
    }

    pub(crate) const fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Head => ("viscera.head", "head"),
            Self::Arm => ("viscera.arm", "arm"),
            Self::Body => ("viscera.body", "body"),
            Self::Leg => ("viscera.leg", "leg"),
        }
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localized_base_type: Option<LocalizedText>,
    pub item_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_strands: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_experience: Option<u64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unidentified_tier: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_blight: Option<MapBlight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viscera_grade: Option<VisceraGrade>,
    pub raw_text: String,
}

pub(crate) const EXPERIENCE_PER_MILLION: u64 = 1_000_000;

pub(crate) fn parse_stored_experience(text: &str) -> Option<u64> {
    if let Some((first, rest)) = text.trim().split_once('.')
        && (first.is_empty()
            || first.len() > 3
            || rest
                .split('.')
                .any(|group| group.len() != 3 || !group.bytes().all(|b| b.is_ascii_digit())))
    {
        return None;
    }
    text.chars()
        .filter(|&ch| !matches!(ch, ',' | '，' | '.') && !ch.is_whitespace())
        .try_fold((0u64, false), |(value, _), digit| {
            Some((
                value
                    .checked_mul(10)?
                    .checked_add(u64::from(digit.to_digit(10)?))?,
                true,
            ))
        })
        .and_then(|(value, has_digits)| has_digits.then_some(value))
}

pub(crate) fn poe2_trial_class(class: &str) -> Option<&'static str> {
    match class {
        "inscribed ultimatums" | "銘刻されたアルティメイタム" => Some("map.ultimatum"),
        "trial coins" | "試練のコイン" => Some("map.barya"),
        _ => None,
    }
}

pub(crate) fn poe2_trial_name_category(name: &str) -> Option<&'static str> {
    match faustx_data::normalize(name).as_str() {
        "inscribed ultimatum" | "銘刻されたアルティメイタム" => Some("map.ultimatum"),
        "djinn barya" | "ジンのバリャ" => Some("map.barya"),
        _ => None,
    }
}

pub(crate) fn is_logbook_class(class: &str) -> bool {
    matches!(
        class,
        "expedition logbooks" | "エクスペディションログブック" | "探検日誌"
    )
}

impl ParsedItem {
    #[must_use]
    pub fn is_viscera(&self) -> bool {
        self.game == GameVersion::Poe1
            && self
                .category
                .as_deref()
                .and_then(|category| category.split('.').next())
                == Some("viscera")
    }

    #[must_use]
    pub fn viscera_slot(&self) -> Option<VisceraSlot> {
        if !self.is_viscera() {
            return None;
        }
        match self.category.as_deref()? {
            "viscera.head" => Some(VisceraSlot::Head),
            "viscera.arm" => Some(VisceraSlot::Arm),
            "viscera.body" => Some(VisceraSlot::Body),
            "viscera.leg" => Some(VisceraSlot::Leg),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_poe1_map(&self) -> bool {
        self.game == GameVersion::Poe1
            && self.category.as_deref() == Some("map")
            && !self.is_atzoatl_chronicle()
    }

    #[must_use]
    pub fn is_poe2_waystone(&self) -> bool {
        self.game == GameVersion::Poe2 && self.category.as_deref() == Some("map.waystone")
    }

    #[must_use]
    pub fn is_poe2_trial_item(&self) -> bool {
        self.game == GameVersion::Poe2
            && (matches!(
                self.category.as_deref(),
                Some("map.barya" | "map.ultimatum")
            ) || poe2_trial_class(&faustx_data::normalize(&self.item_class)).is_some()
                || [&self.name, &self.base_type]
                    .into_iter()
                    .any(|name| poe2_trial_name_category(name).is_some())
                || (self.properties.contains_key("number_of_trials")
                    && self.properties.contains_key("area_level")))
    }

    #[must_use]
    pub fn is_poe2_logbook(&self) -> bool {
        self.game == GameVersion::Poe2
            && (self.category.as_deref() == Some("map.logbook")
                || is_logbook_class(&faustx_data::normalize(&self.item_class)))
    }

    #[must_use]
    pub fn poe2_area_level_minimum(&self) -> Option<u32> {
        let level = self.properties.get("area_level")?;
        if !self.is_poe2_trial_item() && !self.is_poe2_logbook() {
            return None;
        }
        let level = faustx_data::normalize(level).parse::<u32>().ok()?;
        (level > 0).then_some(level)
    }

    #[must_use]
    pub fn can_filter_not_catalysed(&self) -> bool {
        self.game == GameVersion::Poe1
            && self.quality.is_none()
            && matches!(
                self.category.as_deref(),
                Some("accessory.ring" | "accessory.amulet" | "accessory.belt")
            )
    }

    #[must_use]
    pub fn stack_size(&self) -> Option<u32> {
        let value = self.properties.get("stack_size")?;
        let count = value.split('/').next()?;
        let mut size = 0_u32;
        for digit in count.chars().filter(|ch| *ch != ',' && !ch.is_whitespace()) {
            size = size.checked_mul(10)?.checked_add(digit.to_digit(10)?)?;
        }
        (size > 0).then_some(size)
    }

    #[must_use]
    pub fn is_unidentified_unique(&self) -> bool {
        self.rarity == ItemRarity::Unique && self.flags.unidentified
    }

    #[must_use]
    pub fn gem_level(&self) -> Option<u32> {
        if self.rarity != ItemRarity::Gem {
            return None;
        }
        self.properties
            .get("level")?
            .split(|ch: char| !ch.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    }

    fn socket_groups(&self) -> impl Iterator<Item = u32> + '_ {
        self.sockets
            .iter()
            .flat_map(|sockets| sockets.split_whitespace())
            .map(|group| crate::parser::count_socket_tokens(group, &["R", "G", "B", "W", "A", "D"]))
            .filter(|&count| count > 0)
    }

    #[must_use]
    pub fn socket_count(&self) -> Option<u32> {
        let count: u32 = self.socket_groups().sum();
        (count > 0).then_some(count)
    }

    #[must_use]
    pub fn max_links(&self) -> Option<u32> {
        self.socket_groups().max()
    }

    #[must_use]
    pub fn rune_socket_count(&self) -> Option<u32> {
        let value = self.properties.get("rune_sockets")?.trim();
        value.parse().ok().or_else(|| {
            let count = crate::parser::count_socket_tokens(value, &["S"]);
            (count > 0).then_some(count)
        })
    }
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

impl TradeStatus {
    pub const ALL: [Self; 4] = [Self::Instant, Self::Available, Self::Online, Self::Any];

    #[must_use]
    pub const fn official_option(self) -> &'static str {
        match self {
            Self::Instant => "securable",
            Self::Available => "available",
            Self::Online => "online",
            Self::Any => "any",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CorruptedFilter {
    #[default]
    Any,
    No,
    Yes,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FracturedFilter {
    #[default]
    Any,
    No,
    Yes,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SanctifiedFilter {
    #[default]
    Any,
    No,
    Yes,
}

impl SanctifiedFilter {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Serde passes the field to skip_serializing_if by reference."
    )]
    pub(crate) fn is_any(&self) -> bool {
        *self == Self::Any
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StatFilter {
    pub stat_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternate_stat_ids: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct RangeFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

impl RangeFilter {
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.min.is_none_or(f64::is_finite)
            && self.max.is_none_or(f64::is_finite)
            && self.min.zip(self.max).is_none_or(|(min, max)| min <= max)
    }

    #[must_use]
    pub fn is_valid_price(self) -> bool {
        self.is_valid()
            && self.min.is_none_or(|value| value >= 0.0)
            && self.max.is_none_or(|value| value >= 0.0)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct EquipmentFilters {
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub dps: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub pdps: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub edps: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub aps: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub crit: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub armour: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub evasion: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub energy_shield: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub ward: RangeFilter,
    #[serde(skip_serializing_if = "RangeFilter::is_empty")]
    pub block: RangeFilter,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_sockets: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_links: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_rune_sockets: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TradeRarity {
    Normal,
    Magic,
    Rare,
    Unique,
    #[serde(alias = "non_unique")]
    NonUnique,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct MapFilters {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_area_level: Option<u32>,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub tier: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub bonus: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub quantity: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub rarity: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub pack_size: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub magic_monsters: RangeFilter,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub rare_monsters: RangeFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blight: Option<MapBlight>,
}

impl MapFilters {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blight.is_none()
            && self.min_area_level.is_none()
            && self.ranges().into_iter().all(|(_, range)| range.is_empty())
    }

    pub(crate) fn ranges(self) -> [(&'static str, RangeFilter); 7] {
        [
            ("map_tier", self.tier),
            ("map_bonus", self.bonus),
            ("map_iiq", self.quantity),
            ("map_iir", self.rarity),
            ("map_packsize", self.pack_size),
            ("map_magic_monsters", self.magic_monsters),
            ("map_rare_monsters", self.rare_monsters),
        ]
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TradeQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_official_payload: Option<serde_json::Value>,
    pub game: GameVersion,
    pub item_identity: Option<String>,
    pub category: Option<String>,
    pub rarity: Option<TradeRarity>,
    pub status: TradeStatus,
    #[serde(default)]
    pub corrupted: CorruptedFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twice_corrupted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unidentified_tier: Option<u32>,
    #[serde(default)]
    pub fractured: FracturedFilter,
    #[serde(default, skip_serializing_if = "SanctifiedFilter::is_any")]
    pub sanctified: SanctifiedFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutated: Option<bool>,
    #[serde(default)]
    pub min_item_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_gem_level: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_quality: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_catalysed: bool,
    #[serde(default)]
    pub min_memory_strands: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_stored_experience: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_prefixes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_empty_suffixes: Option<u32>,
    #[serde(default)]
    pub equipment: EquipmentFilters,
    #[serde(default, skip_serializing_if = "MapFilters::is_empty")]
    pub map_filters: MapFilters,
    /// Client-side listing filter. The official search payload has no grade field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viscera_grade: Option<VisceraGrade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_currency: Option<String>,
    #[serde(default, skip_serializing_if = "RangeFilter::is_empty")]
    pub price_range: RangeFilter,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub influences: Vec<Influence>,
    pub stats: Vec<StatFilter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_stats: Vec<String>,
    /// Base name for items outside the catalog.
    #[serde(default)]
    pub base_type: Option<String>,
    /// Unique name for items outside the catalog.
    #[serde(default)]
    pub name: Option<String>,
}

impl TradeQuery {
    /// Creates a query with default listing status and no item filters in the selected game.
    #[must_use]
    pub fn empty(game: GameVersion) -> Self {
        Self {
            game,
            raw_official_payload: None,
            item_identity: None,
            category: None,
            rarity: None,
            status: TradeStatus::default(),
            corrupted: CorruptedFilter::default(),
            twice_corrupted: None,
            identified: None,
            unidentified_tier: None,
            fractured: FracturedFilter::default(),
            sanctified: SanctifiedFilter::default(),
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
            map_filters: MapFilters::default(),
            viscera_grade: None,
            price_currency: None,
            price_range: RangeFilter::default(),
            influences: Vec::new(),
            stats: Vec::new(),
            excluded_stats: Vec::new(),
            base_type: None,
            name: None,
        }
    }
}
