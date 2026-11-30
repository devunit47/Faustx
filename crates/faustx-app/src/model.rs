#[cfg(test)]
use faustx_data::Catalog;
mod appraisal;
mod clipboard_trade;
mod currency_rates;
mod equipment;
#[cfg(test)]
mod hidden_mod_tests;
mod key_mods;
mod update_check;
mod workflow;

use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};

use equipment::{EquipmentRow, equipment_rows};
use faustx_core::{
    AutoBoundMode, BookmarkPatch, FracturedFilter, GameSavedTrades, GameVersion, ItemRarity,
    LEGACY_SAVED_TRADES_FILE, Locale, MarketScope, ParsedItem, QueryOptions, RangeFilter,
    ReferenceError, ReferencePriceResult, SavedAppraisalQueryShape, SavedTradeBookmark, StatKind,
    TradeQuery, TradeStatus, build_trade_query,
    live_search::BookmarkKey,
    official_trade_url, parse_item_text,
    query::StatBounds,
    service::LookupHit,
    trade_client::{LISTINGS_PER_FETCH, PriceCheckResult, is_trade_league_name},
    trade_conditions::{ConditionEdits, ConditionField, apply_edits},
};
#[cfg(test)]
use faustx_core::{SavedTradeFolder, SavedTradeStore};
use faustx_data::{CatalogView, normalize};
use faustx_win32::open_url_in_browser;
use gpui_kit::{AsyncApp, BackgroundExecutor, Task, WeakEntity};

use crate::worker::{
    Dictionary, Event, HISTORY_FILE, Job, JobError, Jobs, LocalData, OfficialImport, Output,
    PricesOutput, SavedAction, SavedImportSummary, Search, catalog_needs_sync, now,
};
use crate::{
    settings::{SECONDS_PER_DAY, Settings, game_key, trade_leagues},
    theme::{self, Themes},
};
use clipboard_trade::ClipboardTrade;
pub(crate) use clipboard_trade::ClipboardTradeNotice;
use currency_rates::CurrencyRates;
pub use currency_rates::WatchPairError;
pub use faustx_core::SavedAppraisalPreset as AppraisalPreset;
use workflow::WorkflowModel;
pub use workflow::{LiveNotice, PurchaseReply, PurchaseRow, WhisperRow};
pub(crate) use workflow::{chat_error_message, valid_chat_template};

pub fn display_item_name(item: &ParsedItem, locale: Locale) -> String {
    if matches!(
        item.rarity,
        ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare
    ) {
        display_base_type(item, locale)
    } else {
        bilingual_name(item.localized_name.as_ref(), &item.name, locale)
    }
}

pub fn display_base_type(item: &ParsedItem, locale: Locale) -> String {
    let localized = if item.rarity == ItemRarity::Unique {
        item.localized_base_type.as_ref()
    } else {
        item.localized_base_type
            .as_ref()
            .or(item.localized_name.as_ref())
    };
    let fallback = if item.base_type.is_empty() {
        &item.name
    } else if unknown_base_type(item) {
        match locale {
            Locale::Ja => "ベースタイプ不明",
            Locale::En => "Unknown base type",
        }
    } else {
        &item.base_type
    };
    bilingual_name(localized, fallback, locale)
}

pub fn unknown_base_type(item: &ParsedItem) -> bool {
    item.localized_base_type.is_none()
        && item.localized_name.is_none()
        && item.rarity == ItemRarity::Magic
        && item.base_type == item.name
}

pub(crate) fn bilingual_name(
    name: Option<&faustx_data::LocalizedText>,
    fallback: &str,
    locale: Locale,
) -> String {
    let Some(name) = name else {
        return fallback.to_owned();
    };
    match (name.ja.as_str(), name.en.as_str()) {
        ("", "") => fallback.to_owned(),
        ("", en) => en.to_owned(),
        (ja, "") => ja.to_owned(),
        (ja, en) if ja == en => ja.to_owned(),
        (ja, en) if locale == Locale::Ja => format!("{ja} / {en}"),
        (ja, en) => format!("{en} / {ja}"),
    }
}

#[derive(Clone)]
pub struct Message {
    ja: String,
    en: String,
}

impl Message {
    pub fn new(ja: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ja: ja.into(),
            en: en.into(),
        }
    }

    pub fn text(&self, locale: Locale) -> &str {
        match locale {
            Locale::Ja => &self.ja,
            Locale::En => &self.en,
        }
    }
}

pub struct ItemSelection {
    pub item: ParsedItem,
    pub mods: Vec<bool>,
    pub pseudos: Vec<bool>,
    pub equipment: Vec<EquipmentRow>,
    pub margin: u8,
    pub options: QueryOptions,
    pub scope_base: bool,
    pub preset: AppraisalPreset,
    pub influences: Vec<bool>,
    pub price_currency: Option<String>,
    pub price_range_texts: [String; 2],
    pub conditions_collapsed: bool,
    pub show_hidden_mods: bool,
    minimum_texts: [Option<String>; MinimumFilter::ALL.len()],
    mod_hidden: Vec<Option<HiddenModReason>>,
    mod_bounds: Vec<ModBounds>,
    pseudo_bounds: Vec<ModBounds>,
    mod_selection_source: ModSelectionSource,
    query_shape: Option<SavedAppraisalQueryShape>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModSelectionSource {
    Initial,
    Edited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModRow {
    Modifier(usize),
    Pseudo(usize),
    Equipment(usize),
}

#[derive(Clone, Copy)]
pub enum MinimumFilter {
    ItemLevel,
    GemLevel,
    Quality,
    Sockets,
    Links,
    RuneSockets,
    MemoryStrands,
    EmptyPrefixes,
    EmptySuffixes,
}

impl MinimumFilter {
    pub const ALL: [Self; 9] = [
        Self::ItemLevel,
        Self::GemLevel,
        Self::Quality,
        Self::Sockets,
        Self::Links,
        Self::RuneSockets,
        Self::MemoryStrands,
        Self::EmptyPrefixes,
        Self::EmptySuffixes,
    ];

    fn initial_text(self, item: &ParsedItem) -> Option<String> {
        let count = match (self, item.game) {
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
            (Self::EmptyPrefixes | Self::EmptySuffixes, _)
                if matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare) =>
            {
                Some(1)
            }
            _ => None,
        };
        count.map(|n| n.to_string())
    }

    pub fn minimum(self, options: &QueryOptions) -> Option<u32> {
        match self {
            Self::ItemLevel => options.min_item_level,
            Self::GemLevel => options.min_gem_level,
            Self::Quality => options.min_quality,
            Self::Sockets => options.equipment.min_sockets,
            Self::Links => options.equipment.min_links,
            Self::RuneSockets => options.equipment.min_rune_sockets,
            Self::MemoryStrands => options.min_memory_strands,
            Self::EmptyPrefixes => options.min_empty_prefixes,
            Self::EmptySuffixes => options.min_empty_suffixes,
        }
    }

    fn set_minimum(self, options: &mut QueryOptions, value: Option<u32>) {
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
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HiddenModReason {
    UniqueFixed,
    AggregatedByPseudo,
    FlaskUtilityEnchant,
    MapRoll,
    ReflectedInEquipment,
    RedundantMetric,
}

fn classify_modifiers(
    item: &ParsedItem,
    equipment: &[EquipmentRow],
) -> Vec<Option<HiddenModReason>> {
    let unique = item.rarity == ItemRarity::Unique;
    let advanced = unique
        && item.raw_text.lines().any(|line| {
            let line = line.trim();
            line.starts_with('{') && line.ends_with('}')
        });
    let category = item.category.as_deref().unwrap_or_default();
    let flask = category == "flask" || category.starts_with("flask.");
    let map = matches!(category, "map" | "map.waystone");
    let reflected = item.rarity == ItemRarity::Rare
        && equipment.iter().any(|row| {
            let family = if row.weapon { "weapon" } else { "armour" };
            category == family
                || category
                    .split_once('.')
                    .is_some_and(|(root, _)| root == family)
        });
    item.modifiers
        .iter()
        .map(|modifier| match modifier.kind {
            StatKind::Explicit
                if unique
                    && modifier.auto_bound_mode() != AutoBoundMode::ExactMax
                    && (modifier.values.is_empty()
                        || (advanced
                            && modifier.roll_min.is_none()
                            && modifier.roll_max.is_none())) =>
            {
                Some(HiddenModReason::UniqueFixed)
            }
            StatKind::Explicit if map && !unique => Some(HiddenModReason::MapRoll),
            StatKind::Explicit if reflected && modifier.is_local => {
                Some(HiddenModReason::ReflectedInEquipment)
            }
            StatKind::Enchant if flask && is_flask_automation(&modifier.raw_text) => {
                Some(HiddenModReason::FlaskUtilityEnchant)
            }
            _ => None,
        })
        .collect()
}

fn is_flask_automation(text: &str) -> bool {
    if ["時に使用される", "効果終了時に再使用される"]
        .iter()
        .any(|pattern| text.contains(pattern))
    {
        return true;
    }
    let text = text.to_ascii_lowercase();
    text.starts_with("used when ") || text.starts_with("reused at the end of this flask")
}

fn hide_aggregated_modifiers(
    item: &ParsedItem,
    catalog: Option<&dyn CatalogView>,
    mod_hidden: &mut [Option<HiddenModReason>],
) {
    let Some(catalog) = catalog else { return };
    for pseudo in &item.pseudos {
        let pure_ids: &[&str] = match pseudo.stat_id.as_str() {
            "pseudo.pseudo_total_elemental_resistance" => &[
                "explicit.stat_3372524247",
                "explicit.stat_4220027924",
                "explicit.stat_1671376347",
                "explicit.stat_2901986750",
            ],
            "pseudo.pseudo_total_chaos_resistance" => &["explicit.stat_2923486259"],
            _ => continue,
        };
        let Some(rule) = catalog
            .pseudo_rules()
            .find(|rule| rule.game == item.game && rule.pseudo_stat_id == pseudo.stat_id)
        else {
            continue;
        };
        let mut contributors = item.modifiers.iter().enumerate().filter(|(_, modifier)| {
            modifier
                .pseudo_contribution_with(|id| rule.weight_for(id))
                .is_some()
        });
        let (Some(first), Some(second)) = (contributors.next(), contributors.next()) else {
            continue;
        };
        for (index, modifier) in [first, second].into_iter().chain(contributors) {
            if modifier.kind == StatKind::Explicit
                && modifier
                    .stat_id
                    .as_deref()
                    .is_some_and(|id| pure_ids.contains(&id))
            {
                mod_hidden[index].get_or_insert(HiddenModReason::AggregatedByPseudo);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

fn parse_minimum(text: &str) -> Result<Option<u32>, ()> {
    match text.trim() {
        "" => Ok(None),
        digits if digits.bytes().all(|byte| byte.is_ascii_digit()) => {
            digits.parse().map(Some).map_err(|_| ())
        }
        _ => Err(()),
    }
}

fn parse_bound(text: &str) -> Result<Option<f64>, std::num::ParseFloatError> {
    let text = text.trim();
    if text.is_empty() {
        Ok(None)
    } else {
        text.parse().map(Some)
    }
}

fn edit_search_price(query: &mut TradeQuery, edits: &ConditionEdits) -> Result<(), &'static str> {
    use ConditionField::{Max, Min, Option as Currency};

    let parse = |field, current| match edits.price.get(&field) {
        Some(text) => parse_bound(text.as_deref().unwrap_or_default())
            .map_err(|_| "検索価格に有限の数値を入力してください / Enter a finite search price."),
        None => Ok(current),
    };
    let range = RangeFilter {
        min: parse(Min, query.price_range.min)?,
        max: parse(Max, query.price_range.max)?,
    };
    if !range.is_valid_price() {
        return Err(
            "検索価格は 0 以上の有限値で、最小値は最大値以下にしてください / Enter finite nonnegative search prices with Min ≤ Max.",
        );
    }
    query.price_range = range;
    if let Some(currency) = edits.price.get(&Currency) {
        query.price_currency.clone_from(currency);
    }
    Ok(())
}

impl ModBounds {
    pub fn effective_min(
        self,
        roll: Option<f64>,
        margin: u8,
        negated: bool,
        mode: AutoBoundMode,
    ) -> Option<f64> {
        if mode.uses_max() || (negated && self.max.is_some()) {
            return self.min;
        }
        self.min.or_else(|| {
            roll.and_then(|value| mode.automatic_min(value, f64::from(margin) / 100.0))
                .map(|auto| self.max.map_or(auto, |max| auto.min(max)))
        })
    }

    pub fn effective_max(self, roll: Option<f64>, margin: u8, mode: AutoBoundMode) -> Option<f64> {
        self.max.or_else(|| {
            roll.and_then(|value| mode.automatic_max(value, f64::from(margin) / 100.0))
                .map(|auto| self.min.map_or(auto, |min| auto.max(min)))
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RollRange {
    pub min: f64,
    pub max: f64,
    pub current: f64,
}

impl RollRange {
    pub fn ratio(self, value: f64) -> f64 {
        (value.clamp(self.min, self.max) - self.min) / (self.max - self.min)
    }

    fn value_at(self, ratio: f64) -> f64 {
        if ratio <= 0. {
            return self.min;
        }
        if ratio >= 1. {
            return self.max;
        }
        let value = (self.max - self.min).mul_add(ratio, self.min);
        let scale = self.tick_scale();
        let rounded = if value.fract() == 0. {
            value
        } else {
            (value * scale).round() / scale
        };
        rounded.clamp(self.min, self.max) + 0.
    }

    fn tick_scale(self) -> f64 {
        if self.min.fract() == 0. && self.max.fract() == 0. {
            1.
        } else {
            10.
        }
    }
}

impl ItemSelection {
    fn new(item: ParsedItem, catalog: Option<&dyn CatalogView>) -> Self {
        let equipment = equipment_rows(&item);
        let mut mod_hidden = classify_modifiers(&item, &equipment);
        hide_aggregated_modifiers(&item, catalog, &mut mod_hidden);
        Self {
            mods: vec![false; item.modifiers.len()],
            pseudos: vec![false; item.pseudos.len()],
            equipment,
            margin: 10,
            options: QueryOptions {
                fractured: if item.flags.fractured {
                    FracturedFilter::Yes
                } else {
                    FracturedFilter::Any
                },
                min_gem_level: item.gem_level(),
                min_quality: item
                    .quality
                    .filter(|&quality| item.rarity == ItemRarity::Gem && quality > 0),
                ..QueryOptions::default()
            },
            scope_base: true,
            preset: AppraisalPreset::Finished,
            influences: vec![false; item.flags.influences.len()],
            price_currency: None,
            price_range_texts: [String::new(), String::new()],
            conditions_collapsed: false,
            show_hidden_mods: false,
            minimum_texts: MinimumFilter::ALL.map(|filter| filter.initial_text(&item)),
            mod_hidden,
            mod_bounds: vec![ModBounds::default(); item.modifiers.len()],
            pseudo_bounds: vec![ModBounds::default(); item.pseudos.len()],
            mod_selection_source: ModSelectionSource::Initial,
            query_shape: None,
            item,
        }
    }

    fn refresh_item(
        &mut self,
        item: ParsedItem,
        catalog: Option<&dyn CatalogView>,
        auto_select_key_mods: bool,
    ) -> bool {
        let mut equipment = equipment_rows(&item);
        let mut mod_hidden = classify_modifiers(&item, &equipment);
        hide_aggregated_modifiers(&item, catalog, &mut mod_hidden);
        if item == self.item && mod_hidden == self.mod_hidden {
            return false;
        }
        self.mod_hidden = mod_hidden;
        if self.mod_selection_source == ModSelectionSource::Initial {
            self.mods.clear();
            self.mods.resize(item.modifiers.len(), false);
            self.mod_bounds
                .resize(item.modifiers.len(), ModBounds::default());
            self.pseudos.clear();
            self.pseudos.resize(item.pseudos.len(), false);
            self.pseudo_bounds
                .resize(item.pseudos.len(), ModBounds::default());
            self.equipment = equipment;
            self.item = item;
            if auto_select_key_mods {
                self.select_key_mods(catalog);
            }
            return true;
        }
        let mut previous = 0;
        let mut mods = vec![false; item.modifiers.len()];
        let mut mod_bounds = vec![ModBounds::default(); item.modifiers.len()];
        for (index, modifier) in item.modifiers.iter().enumerate() {
            if !modifier.is_matched() {
                continue;
            }
            let ids = modifier.matched_stat_ids();
            let Some(offset) = self.item.modifiers[previous..].iter().position(|old| {
                old.kind == modifier.kind
                    && old.raw_text == modifier.raw_text
                    && old.matched_stat_ids().iter().any(|id| ids.contains(id))
            }) else {
                continue;
            };
            let old_index = previous + offset;
            mods[index] = self.mods[old_index];
            mod_bounds[index] = self.mod_bounds[old_index];
            previous = old_index + 1;
        }
        let mut pseudos = vec![false; item.pseudos.len()];
        let mut pseudo_bounds = vec![ModBounds::default(); item.pseudos.len()];
        for (index, pseudo) in item.pseudos.iter().enumerate() {
            if let Some(old_index) = self
                .item
                .pseudos
                .iter()
                .position(|old| old.stat_id == pseudo.stat_id)
            {
                pseudos[index] = self.pseudos[old_index];
                pseudo_bounds[index] = self.pseudo_bounds[old_index];
            }
        }
        self.mods = mods;
        self.mod_bounds = mod_bounds;
        self.pseudos = pseudos;
        self.pseudo_bounds = pseudo_bounds;
        for row in &mut equipment {
            if let Some(old) = self.equipment.iter().find(|old| old.metric == row.metric) {
                row.enabled = old.enabled;
                row.bounds = old.bounds;
            }
        }
        self.equipment = equipment;
        self.item = item;
        true
    }

    fn restore_trade_filters(&mut self, settings: &Settings) {
        self.options.status = settings.saved_trade_status;
        self.price_currency = match (self.item.game, settings.saved_price_currency.as_deref()) {
            (GameVersion::Poe1, Some("exalted_divine")) => Some("chaos_divine".into()),
            (GameVersion::Poe2, Some("chaos_divine")) => Some("exalted_divine".into()),
            (_, currency) => currency.map(str::to_owned),
        };
        self.options.listed_within = settings.saved_listed_within;
        self.margin = settings.saved_mod_margin.min(100);
    }

    fn save_trade_filters(&self, settings: &mut Settings) {
        settings.saved_trade_status = self.options.status;
        settings
            .saved_price_currency
            .clone_from(&self.price_currency);
        settings.saved_listed_within = self.options.listed_within;
        settings.saved_mod_margin = self.margin;
    }

    pub fn bounds(&self, row: ModRow) -> ModBounds {
        match row {
            ModRow::Modifier(index) => self.mod_bounds[index],
            ModRow::Pseudo(index) => self.pseudo_bounds[index],
            ModRow::Equipment(index) => self.equipment[index].bounds,
        }
    }

    pub fn roll_range(&self, row: ModRow) -> Option<RollRange> {
        let ModRow::Modifier(index) = row else {
            return None;
        };
        let modifier = self.item.modifiers.get(index)?;
        let [current] = modifier.values.as_slice() else {
            return None;
        };
        let (min, max) = (modifier.roll_min?, modifier.roll_max?);
        (modifier.is_matched() && current.is_finite() && max > min && (max - min).is_finite())
            .then_some(RollRange {
                min,
                max,
                current: *current,
            })
    }

    pub fn row_auto_bound_mode(&self, row: ModRow) -> AutoBoundMode {
        match row {
            ModRow::Modifier(index) => self.item.modifiers[index].auto_bound_mode(),
            ModRow::Pseudo(_) | ModRow::Equipment(_) => AutoBoundMode::MinWithMargin,
        }
    }

    pub fn roll_search_min(&self, row: ModRow, range: RollRange) -> f64 {
        let (_, negated) = self.row_roll(row);
        self.bounds(row)
            .effective_min(
                Some(range.current),
                self.margin,
                negated,
                self.row_auto_bound_mode(row),
            )
            .unwrap_or(range.min)
    }

    pub fn roll_search_max(&self, row: ModRow, range: RollRange) -> f64 {
        self.bounds(row)
            .effective_max(
                Some(range.current),
                self.margin,
                self.row_auto_bound_mode(row),
            )
            .unwrap_or(range.max)
    }

    /// Moves the displayed bound on the automatic side of the filter.
    pub fn set_roll_bound(&mut self, row: ModRow, ratio: Option<f64>) -> bool {
        let Some(range) = self.roll_range(row) else {
            return false;
        };
        if self.preset != AppraisalPreset::Finished
            || self.conditions_collapsed
            || !self.is_row_visible(row)
        {
            return false;
        }
        let mut bounds = self.bounds(row);
        let uses_max = self.row_auto_bound_mode(row).uses_max();
        let value = if let Some(ratio) = ratio {
            if !ratio.is_finite() {
                return false;
            }
            let value = range.value_at(ratio);
            if uses_max {
                if bounds.min.is_some_and(|min| min > range.max) {
                    return false;
                }
                Some(bounds.min.filter(|&min| min > value).map_or(value, |min| {
                    let scale = range.tick_scale();
                    if min.fract() == 0. {
                        min
                    } else {
                        ((min * scale).ceil() / scale).min(range.max) + 0.
                    }
                }))
            } else {
                if bounds.max.is_some_and(|max| max < range.min) {
                    return false;
                }
                let limit = bounds.max.filter(|&max| max < value);
                Some(limit.map_or(value, |max| {
                    let scale = range.tick_scale();
                    if max.fract() == 0. {
                        max
                    } else {
                        ((max * scale).floor() / scale).max(range.min) + 0.
                    }
                }))
            }
        } else {
            None
        };
        let bound = if uses_max {
            &mut bounds.max
        } else {
            &mut bounds.min
        };
        if value == *bound && (value.is_none() || self.row_selected(row)) {
            return false;
        }
        *bound = value;
        let keep_unchecked = value.is_none() && !self.row_selected(row);
        let updated = self.set_bounds(row, bounds);
        if updated && keep_unchecked {
            self.set_row_selected(row, false);
        }
        updated
    }

    pub fn set_bounds(&mut self, row: ModRow, bounds: ModBounds) -> bool {
        if !(RangeFilter {
            min: bounds.min,
            max: bounds.max,
        })
        .is_valid()
        {
            return false;
        }
        let (stored, selected) = match row {
            ModRow::Modifier(index) => {
                if !self.item.modifiers[index].is_matched() {
                    return false;
                }
                (&mut self.mod_bounds[index], &mut self.mods[index])
            }
            ModRow::Pseudo(index) => (&mut self.pseudo_bounds[index], &mut self.pseudos[index]),
            ModRow::Equipment(index) => {
                let row = &mut self.equipment[index];
                (&mut row.bounds, &mut row.enabled)
            }
        };
        self.mod_selection_source = ModSelectionSource::Edited;
        *stored = bounds;
        if bounds != ModBounds::default() {
            *selected = true;
        }
        true
    }

    pub fn edit_bounds(&mut self, row: ModRow, min: &str, max: &str) -> bool {
        let (Ok(min), Ok(max)) = (parse_bound(min), parse_bound(max)) else {
            return false;
        };
        self.set_bounds(row, ModBounds { min, max })
    }

    pub fn edit_price_range(&mut self, min: &str, max: &str) -> bool {
        let [min_text, max_text] = &mut self.price_range_texts;
        min.clone_into(min_text);
        max.clone_into(max_text);
        let Some(range) = self.parse_price_range() else {
            return false;
        };
        self.options.price_range = range;
        true
    }

    fn parse_price_range(&self) -> Option<RangeFilter> {
        let [min, max] = &self.price_range_texts;
        let min = parse_bound(min).ok()?;
        let max = parse_bound(max).ok()?;
        let range = RangeFilter { min, max };
        range.is_valid_price().then_some(range)
    }

    pub fn invalid_price_range(&self) -> bool {
        self.parse_price_range().is_none()
    }

    pub fn rows(&self) -> impl Iterator<Item = ModRow> + use<> {
        (0..self.mods.len())
            .map(ModRow::Modifier)
            .chain((0..self.pseudos.len()).map(ModRow::Pseudo))
            .chain((0..self.equipment.len()).map(ModRow::Equipment))
    }

    pub fn row_roll(&self, row: ModRow) -> (Option<f64>, bool) {
        match row {
            ModRow::Modifier(index) => {
                let modifier = &self.item.modifiers[index];
                (modifier.trade_value(), modifier.negated)
            }
            ModRow::Pseudo(index) => (
                self.query_shape
                    .is_none()
                    .then_some(self.item.pseudos[index].value),
                false,
            ),
            ModRow::Equipment(index) => (self.equipment[index].value, false),
        }
    }

    pub fn minimum_text(&self, filter: MinimumFilter) -> Option<&str> {
        self.minimum_texts[filter as usize].as_deref()
    }

    pub fn edit_minimum(&mut self, filter: MinimumFilter, text: &str) -> bool {
        let Some(stored) = &mut self.minimum_texts[filter as usize] else {
            return false;
        };
        text.clone_into(stored);
        let Ok(minimum) = parse_minimum(text) else {
            return false;
        };
        filter.set_minimum(&mut self.options, minimum);
        true
    }

    pub fn set_minimum_enabled(&mut self, filter: MinimumFilter, enabled: bool) {
        let value = self.minimum_text(filter).and_then(|text| {
            parse_minimum(text)
                .ok()
                .flatten()
                .or_else(|| filter.initial_text(&self.item)?.parse().ok())
        });
        filter.set_minimum(&mut self.options, value.filter(|_| enabled));
    }

    pub fn invalid_minimum(&self, filter: MinimumFilter) -> bool {
        self.minimum_text(filter)
            .is_some_and(|text| parse_minimum(text).is_err())
    }

    pub fn has_uncommitted_minimum(&self) -> bool {
        MinimumFilter::ALL
            .into_iter()
            .any(|filter| self.invalid_minimum(filter))
    }

    pub fn hidden_reason(&self, row: ModRow) -> Option<HiddenModReason> {
        match row {
            ModRow::Modifier(index) => self.mod_hidden[index],
            ModRow::Pseudo(_) => None,
            ModRow::Equipment(index) => self.equipment[index].hidden,
        }
    }

    pub fn row_selected(&self, row: ModRow) -> bool {
        match row {
            ModRow::Modifier(index) => self.mods[index],
            ModRow::Pseudo(index) => self.pseudos[index],
            ModRow::Equipment(index) => self.equipment[index].enabled,
        }
    }

    pub fn is_row_visible(&self, row: ModRow) -> bool {
        self.show_hidden_mods || self.row_selected(row) || self.hidden_reason(row).is_none()
    }

    // Count unchecked low-priority rows in either toggle state.
    pub fn hidden_filter_count(&self) -> usize {
        self.rows()
            .filter(|&row| self.hidden_reason(row).is_some() && !self.row_selected(row))
            .count()
    }

    fn is_visible_selectable(&self, row: ModRow) -> bool {
        self.is_row_visible(row)
            && match row {
                ModRow::Modifier(index) => self.item.modifiers[index].is_matched(),
                ModRow::Pseudo(_) | ModRow::Equipment(_) => true,
            }
    }

    fn visible_selectable_rows(&self) -> impl Iterator<Item = ModRow> {
        self.rows().filter(|&row| self.is_visible_selectable(row))
    }

    pub fn selectable_filter_count(&self) -> usize {
        self.visible_selectable_rows().count()
    }

    pub fn all_filters_selected(&self) -> bool {
        let mut rows = self.visible_selectable_rows().peekable();
        rows.peek().is_some() && rows.all(|row| self.row_selected(row))
    }

    pub fn set_all_filters(&mut self, enabled: bool) {
        for row in self.rows() {
            let selected = enabled && self.is_visible_selectable(row);
            self.set_row_selected(row, selected);
        }
    }

    pub fn set_row_selected(&mut self, row: ModRow, selected: bool) {
        self.mod_selection_source = ModSelectionSource::Edited;
        self.assign_row_selected(row, selected);
    }

    fn assign_row_selected(&mut self, row: ModRow, selected: bool) {
        match row {
            ModRow::Modifier(index) => self.mods[index] = selected,
            ModRow::Pseudo(index) => self.pseudos[index] = selected,
            ModRow::Equipment(index) => self.equipment[index].enabled = selected,
        }
    }

    fn has_auto_search_filters(&self) -> bool {
        self.rows().any(|row| self.row_selected(row))
            || (self.scope_base
                && (self.item.item_identity.is_some()
                    || (matches!(self.item.rarity, ItemRarity::Normal | ItemRarity::Rare)
                        && self.item.source_locale == Locale::En
                        && !self.item.base_type.is_empty())))
    }

    fn can_auto_search(&self, rare_enabled: bool) -> bool {
        is_confirmed_item(&self.item)
            || match self.item.rarity {
                ItemRarity::Normal => self.has_auto_search_filters(),
                ItemRarity::Rare | ItemRarity::Magic => {
                    rare_enabled && self.has_auto_search_filters()
                }
                _ => false,
            }
    }

    pub fn query(&self) -> TradeQuery {
        let options = QueryOptions {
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
        };
        if self.preset == AppraisalPreset::BaseItem || self.query_shape.is_some() {
            let mut query = build_trade_query(
                &self.item,
                &QueryOptions {
                    selected_stat_ids: Some(Vec::new()),
                    ..options
                },
            );
            if self.preset == AppraisalPreset::BaseItem {
                query.rarity = None;
                if self.item.rarity == ItemRarity::Unique {
                    query.item_identity = None;
                    query.name = None;
                    query.base_type = self.scope_base.then(|| self.english_base_type()).flatten();
                }
            } else {
                self.apply_equipment_bounds(&mut query);
            }
            self.apply_query_shape(&mut query);
            return query;
        }
        let mut item = self.item.clone();
        item.modifiers = item
            .modifiers
            .into_iter()
            .zip(&self.mods)
            .filter_map(|(modifier, enabled)| enabled.then_some(modifier))
            .collect();
        let selected_stat_ids = item
            .modifiers
            .iter()
            .filter_map(|modifier| {
                modifier
                    .stat_id
                    .as_ref()
                    .or(modifier.ambiguous_stat_ids.first())
                    .cloned()
            })
            .chain(
                item.pseudos
                    .iter()
                    .zip(&self.pseudos)
                    .filter(|(_, enabled)| **enabled)
                    .map(|(pseudo, _)| pseudo.stat_id.clone()),
            )
            .collect();
        let mut query = build_trade_query(
            &item,
            &QueryOptions {
                selected_stat_ids: Some(selected_stat_ids),
                ..options
            },
        );
        self.apply_bounds(&mut query);
        self.apply_equipment_bounds(&mut query);
        query
    }

    fn apply_equipment_bounds(&self, query: &mut TradeQuery) {
        for row in self.equipment.iter().filter(|row| row.enabled) {
            *row.metric.bounds(&mut query.equipment) = RangeFilter {
                min: row.bounds.effective_min(
                    row.value,
                    self.margin,
                    false,
                    AutoBoundMode::MinWithMargin,
                ),
                max: row.bounds.max,
            };
        }
    }

    fn english_base_type(&self) -> Option<String> {
        self.item
            .localized_base_type
            .as_ref()
            .map(|name| name.en.as_str())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                (self.item.source_locale == Locale::En && self.item.base_type != self.item.name)
                    .then_some(self.item.base_type.as_str())
            })
            .map(str::to_owned)
    }

    fn apply_bounds(&self, query: &mut TradeQuery) {
        if self
            .mod_bounds
            .iter()
            .chain(&self.pseudo_bounds)
            .all(|bounds| *bounds == ModBounds::default())
        {
            return;
        }
        let rows = self
            .item
            .modifiers
            .iter()
            .zip(&self.mods)
            .zip(&self.mod_bounds)
            .filter(|((modifier, selected), _)| **selected && modifier.is_matched())
            .map(|((modifier, _), bounds)| {
                (
                    modifier.matched_stat_ids(),
                    modifier.trade_value(),
                    *bounds,
                    modifier.negated,
                    modifier.auto_bound_mode(),
                )
            })
            .chain(
                self.item
                    .pseudos
                    .iter()
                    .zip(&self.pseudos)
                    .zip(&self.pseudo_bounds)
                    .filter(|((_, selected), _)| **selected)
                    .map(|((pseudo, _), bounds)| {
                        (
                            vec![pseudo.stat_id.as_str()],
                            Some(pseudo.value),
                            *bounds,
                            false,
                            AutoBoundMode::MinWithMargin,
                        )
                    }),
            )
            .collect::<Vec<_>>();
        for filter in &mut query.stats {
            let ids = std::iter::once(filter.stat_id.as_str())
                .chain(filter.alternate_stat_ids.iter().map(String::as_str));
            let mut total = StatBounds::default();
            let mut edited = false;
            for (_, roll, bounds, negated, mode) in rows
                .iter()
                .filter(|(row_ids, _, _, _, _)| row_ids.iter().copied().eq(ids.clone()))
            {
                edited |= *bounds != ModBounds::default();
                total.add(
                    bounds.effective_min(*roll, self.margin, *negated, *mode),
                    bounds.effective_max(*roll, self.margin, *mode),
                    *roll,
                    *negated,
                );
            }
            if edited {
                let bounds = total.range();
                filter.min = bounds.min;
                filter.max = bounds.max;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardLoad {
    New,
    Same,
    Ignored,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PendingResult {
    Price,
    ReferencePrice { automatic: bool },
    WatchedRates,
}

#[derive(Default)]
struct AppraisalRequests {
    trade: bool,
    reference: bool,
}

type SavedItemNames =
    HashMap<GameVersion, HashMap<String, (faustx_data::LocalizedText, [String; 2])>>;

pub struct Model {
    pub market: MarketScope,
    pub locale: Locale,
    pub dictionary: Option<Dictionary>,
    saved_item_names: OnceCell<SavedItemNames>,
    catalog_file_modified_at: Option<u64>,
    pub item: Option<ItemSelection>,
    pub item_revision: u64,
    pub prices: Option<PriceCheckResult>,
    price_filters_dirty: bool,
    pub price_results_revision: u64,
    pub reference_price: Option<Result<ReferencePriceResult, ReferenceError>>,
    pub workflow: WorkflowModel,
    pub local: LocalData,
    saved_folders: [Option<String>; 2],
    pub editing_bookmark: Option<BookmarkKey>,
    pub external_search: Option<Search>,
    external_bookmark_id: Option<BookmarkKey>,
    pub price_search_status: TradeStatus,
    pub pinned_only: bool,
    pub warnings: Vec<String>,
    pub status: Message,
    pub active_hotkey: Option<String>,
    pub unpinned_hotkey: Option<String>,
    pub hotkey_status: Option<Message>,
    pub data_dir: Option<PathBuf>,
    pub settings: Settings,
    pub themes: Themes,
    available_fonts: Option<Vec<String>>,
    pub settings_warning: Option<String>,
    pub settings_save_warning: Option<String>,
    pub update_check: update_check::UpdateCheck,
    saved_settings: Settings,
    pub busy: bool,
    leagues: HashMap<GameVersion, Vec<String>>,
    manual_league_updates: HashSet<GameVersion>,
    currency_rates: CurrencyRates,
    jobs: Option<Jobs>,
    catalog_syncing: HashSet<GameVersion>,
    clipboard_pending: Option<(String, Option<GameVersion>, bool)>,
    pub clipboard_trade: ClipboardTrade,
    appraisal_requests: AppraisalRequests,
    trade_retry_at: Option<Instant>,
    pending_result: Option<PendingResult>,
}

impl Model {
    #[cfg(test)]
    pub fn new(jobs: Option<Jobs>, data_dir: Option<PathBuf>) -> Self {
        let loaded_settings = Settings::load(data_dir.as_deref());
        Self::with_settings(jobs, data_dir, loaded_settings)
    }

    pub fn with_settings(
        jobs: Option<Jobs>,
        data_dir: Option<PathBuf>,
        (settings, settings_warning): (Settings, Option<String>),
    ) -> Self {
        let themes = Themes::load(data_dir.as_deref());
        for warning in settings_warning.iter().chain(&themes.warnings) {
            eprintln!("{warning}");
        }
        let mut workflow = WorkflowModel::default();
        workflow.log_path = settings.client_log_path.clone().unwrap_or_default();
        workflow.active_leagues = settings.active_leagues();
        let status = if jobs.is_some() {
            Message::new("ローカルデータを読み込み中…", "Loading local data…")
        } else {
            Message::new(
                "ワーカーを起動できませんでした",
                "Could not start the worker",
            )
        };
        Self {
            market: MarketScope {
                game: settings.game,
                league: settings.resolved_league(settings.game).into(),
            },
            locale: settings.locale,
            dictionary: None,
            saved_item_names: OnceCell::new(),
            catalog_file_modified_at: None,
            item: None,
            item_revision: 0,
            prices: None,
            price_filters_dirty: false,
            price_results_revision: 0,
            reference_price: None,
            workflow,
            local: LocalData::default(),
            saved_folders: [None, None],
            editing_bookmark: None,
            external_search: None,
            external_bookmark_id: None,
            price_search_status: TradeStatus::default(),
            pinned_only: false,
            warnings: Vec::new(),
            status,
            active_hotkey: None,
            unpinned_hotkey: None,
            hotkey_status: None,
            data_dir,
            saved_settings: settings.clone(),
            settings,
            settings_warning,
            settings_save_warning: None,
            update_check: update_check::UpdateCheck::default(),
            themes,
            available_fonts: None,
            busy: false,
            leagues: HashMap::new(),
            manual_league_updates: HashSet::new(),
            currency_rates: CurrencyRates::default(),
            jobs,
            catalog_syncing: HashSet::new(),
            clipboard_pending: None,
            clipboard_trade: ClipboardTrade::default(),
            appraisal_requests: AppraisalRequests::default(),
            trade_retry_at: None,
            pending_result: None,
        }
    }

    pub fn switch_game(&mut self, game: GameVersion) {
        if self.market.game != game {
            self.market = MarketScope {
                game,
                league: self.settings.resolved_league(game).into(),
            };
            self.editing_bookmark = None;
            self.set_item(None);
            self.clipboard_pending = None;
            self.clear_market_results();
            if self.catalog_needs_sync(game) {
                self.sync_catalog(game);
            }
        }
    }

    pub fn catalog_syncing(&self, game: GameVersion) -> bool {
        self.catalog_syncing.contains(&game)
    }

    pub fn catalog_needs_sync(&self, game: GameVersion) -> bool {
        self.dictionary
            .as_ref()
            .is_some_and(|catalog| catalog_needs_sync(catalog.as_ref(), game))
    }

    pub fn catalog_synced_at(&self, game: GameVersion) -> Option<u64> {
        if self.dictionary.is_none() || self.catalog_needs_sync(game) {
            return None;
        }
        self.settings
            .catalog_synced_at
            .get(game_key(game))
            .copied()
            .or(self.catalog_file_modified_at)
    }

    pub fn catalog_update_recommended(&self, game: GameVersion, now_unix_secs: u64) -> bool {
        self.catalog_synced_at(game)
            .is_some_and(|synced_at| now_unix_secs.saturating_sub(synced_at) >= 7 * SECONDS_PER_DAY)
    }

    fn record_catalog_sync(&mut self, game: GameVersion) {
        if let Ok(synced_at) = now() {
            self.settings
                .catalog_synced_at
                .insert(game_key(game).into(), synced_at);
            self.persist_settings();
        }
    }

    pub fn can_sync_catalog(&self, game: GameVersion) -> bool {
        self.jobs.is_some() && self.data_dir.is_some() && !self.catalog_syncing(game)
    }

    pub fn sync_catalog(&mut self, game: GameVersion) {
        if !self.can_sync_catalog(game) {
            return;
        }
        if self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(Job::Catalog(game)).is_ok())
        {
            self.catalog_syncing.insert(game);
        } else {
            self.worker_stopped();
        }
    }

    pub fn price_window_dimensions(&self) -> (u16, u16) {
        self.settings
            .price_window_size
            .unwrap_or_default()
            .dimensions(self.settings.price_window_height)
    }

    pub fn persist_settings(&mut self) {
        self.settings.game = self.market.game;
        self.settings.locale = self.locale;
        if self.settings.league(self.market.game) != self.market.league {
            self.settings.leagues.insert(
                game_key(self.market.game).into(),
                self.market.league.clone(),
            );
        }
        if self.data_dir.is_some() {
            let mut leagues = self.settings.active_leagues();
            leagues.set(self.market.game, &self.market.league);
            if leagues != self.workflow.active_leagues
                && let Some(jobs) = &self.jobs
            {
                self.workflow.active_leagues = leagues.clone();
                drop(jobs.send(Job::ActiveLeagues(leagues)));
            }
        }
        self.settings.client_log_path =
            (!self.workflow.log_path.is_empty()).then(|| self.workflow.log_path.clone());
        self.save_settings();
        self.run_pending_watched_rates();
    }

    pub fn set_grouped_listings(&mut self, grouped: bool) {
        self.settings.grouped_listings = grouped;
        self.save_settings();
    }

    pub fn set_unique_seller_listings(&mut self, unique: bool) {
        self.settings.unique_seller_listings = unique;
        self.save_settings();
    }

    pub fn resume_settings_saving(&mut self) {
        let Some(directory) = self.data_dir.as_deref() else {
            return;
        };
        if self.settings_warning.is_none() {
            return;
        }
        match self.settings.resume_saving(directory) {
            Ok(()) => {
                self.saved_settings = self.settings.clone();
                self.settings_warning = None;
                self.settings_save_warning = None;
            }
            Err(error) => {
                let warning = format!("settings.json · {error}");
                eprintln!("{warning}");
                self.settings_save_warning = Some(warning);
            }
        }
    }

    fn save_settings(&mut self) {
        if let Some(directory) = &self.data_dir
            && self.settings_warning.is_none()
            && self.settings != self.saved_settings
        {
            match self.settings.save(directory) {
                Ok(()) => {
                    self.saved_settings = self.settings.clone();
                    self.settings_save_warning = None;
                }
                Err(error) => {
                    let warning = format!("settings.json · {error}");
                    if self.settings_save_warning.as_deref() != Some(&warning) {
                        eprintln!("{warning}");
                    }
                    self.settings_save_warning = Some(warning);
                }
            }
        }
    }

    pub fn reload_themes(&mut self) {
        self.themes = Themes::load(self.data_dir.as_deref());
        for warning in &self.themes.warnings {
            eprintln!("{warning}");
        }
    }

    pub fn selected_theme_id(&self) -> &str {
        if self.themes.find(&self.settings.theme_id).is_some() {
            &self.settings.theme_id
        } else {
            theme::DEFAULT_ID
        }
    }

    pub fn configured_font_family(&self) -> Option<&str> {
        self.settings.font_family.as_deref().or_else(|| {
            self.themes
                .find(self.selected_theme_id())?
                .font_family
                .as_deref()
        })
    }

    pub fn load_available_fonts(&mut self, list: impl FnOnce() -> Vec<String>) -> bool {
        if self.available_fonts.is_some() {
            return false;
        }
        let mut fonts = list();
        fonts.sort_unstable();
        fonts.dedup();
        self.available_fonts = Some(fonts);
        true
    }

    pub fn available_fonts(&self) -> &[String] {
        self.available_fonts.as_deref().unwrap_or_default()
    }

    pub fn installed_font_family(&self, family: &str) -> Option<&str> {
        self.available_fonts()
            .iter()
            .find(|name| name.as_str() == family)
            .or_else(|| {
                self.available_fonts()
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(family))
            })
            .map(String::as_str)
    }

    pub fn resolved_font_family(&self) -> &str {
        let family = self
            .configured_font_family()
            .unwrap_or(theme::DEFAULT_FONT_FAMILY);
        if self.available_fonts().is_empty() {
            return family;
        }
        self.installed_font_family(family)
            .or_else(|| self.installed_font_family(theme::DEFAULT_FONT_FAMILY))
            .unwrap_or(".SystemUIFont")
    }

    pub fn unavailable_font_family(&self) -> Option<&str> {
        self.configured_font_family().filter(|family| {
            !self.available_fonts().is_empty() && self.installed_font_family(family).is_none()
        })
    }

    pub fn resolved_font_size(&self) -> u8 {
        self.settings
            .font_size
            .or_else(|| self.themes.find(self.selected_theme_id())?.font_size)
            .unwrap_or(theme::DEFAULT_FONT_SIZE)
            .clamp(theme::MIN_FONT_SIZE, theme::MAX_FONT_SIZE)
    }

    pub fn appearance(&self) -> theme::Appearance {
        theme::Appearance {
            palette: self.themes.palette(self.selected_theme_id()),
            font_family: self.resolved_font_family().into(),
            font_size: self.resolved_font_size(),
        }
    }

    pub fn select_font_family(&mut self, family: Option<String>) {
        self.settings.font_family = family;
        self.settings.normalize_typography();
    }

    pub fn select_font_size(&mut self, size: Option<u8>) {
        self.settings.font_size = size;
        self.settings.normalize_typography();
    }

    pub fn select_theme(&mut self, id: &str) {
        if self.themes.find(id).is_some() {
            id.clone_into(&mut self.settings.theme_id);
        }
    }

    pub fn clear_prices(&mut self) {
        self.replace_prices(None);
        self.appraisal_requests.trade = false;
        if self.pending_result == Some(PendingResult::Price) {
            self.pending_result = None;
        }
    }

    pub fn replace_prices(&mut self, prices: Option<PriceCheckResult>) {
        self.prices = prices;
        self.price_results_revision = self.price_results_revision.wrapping_add(1);
    }

    fn clear_market_results(&mut self) {
        self.external_search = None;
        self.external_bookmark_id = None;
        self.clear_prices();
        self.clear_reference_price();
        self.clear_watched_prices();
    }

    fn clear_reference_price(&mut self) {
        self.reference_price = None;
        self.appraisal_requests.reference = false;
        if matches!(
            self.pending_result,
            Some(PendingResult::ReferencePrice { .. })
        ) {
            self.pending_result = None;
        }
    }

    fn refresh_item_from_dictionary(&mut self, game: GameVersion) {
        if let Some(catalog) = &self.dictionary
            && let Some(selection) = &mut self.item
            && selection.item.game == game
            && !selection.item.raw_text.is_empty()
            && let Ok(item) = parse_item_text(&selection.item.raw_text, catalog, Some(game))
        {
            let unidentified = item.is_unidentified_unique();
            if selection.refresh_item(item, Some(catalog), self.settings.auto_select_key_mods) {
                self.item_revision = self.item_revision.wrapping_add(1);
                let pending_trade = self.appraisal_requests.trade;
                let pending_reference = self.appraisal_requests.reference
                    || matches!(
                        self.pending_result,
                        Some(PendingResult::ReferencePrice { automatic: true })
                    );
                self.clear_prices();
                self.appraisal_requests.trade = pending_trade;
                self.clear_reference_price();
                self.appraisal_requests.reference = pending_reference;
            }
            if unidentified {
                self.appraisal_requests.reference = true;
            }
            self.run_pending_appraisal();
        }
    }

    fn set_item(&mut self, item: Option<ParsedItem>) {
        self.external_search = None;
        self.external_bookmark_id = None;
        self.price_filters_dirty = false;
        self.item = item.map(|item| {
            let catalog = self
                .dictionary
                .as_ref()
                .map(|catalog| catalog.as_ref() as &dyn CatalogView);
            let mut selection = ItemSelection::new(item, catalog);
            if self.settings.auto_select_key_mods {
                selection.select_key_mods(catalog);
            }
            if self.settings.remember_trade_filters {
                selection.restore_trade_filters(&self.settings);
            }
            selection
        });
        self.item_revision = self.item_revision.wrapping_add(1);
        self.clear_reference_price();
    }

    pub fn remember_trade_filters(&mut self, enabled: bool) {
        self.settings.remember_trade_filters = enabled;
        self.capture_trade_filters();
    }

    pub fn update_trade_filters(&mut self, update: impl FnOnce(&mut ItemSelection)) {
        if let Some(selection) = &mut self.item {
            update(selection);
            self.capture_trade_filters();
            self.price_filters_changed();
        }
    }

    pub fn edit_trade_filters(&mut self, edit: impl FnOnce(&mut ItemSelection) -> bool) -> bool {
        let changed = self.item.as_mut().is_some_and(edit);
        if changed {
            self.price_filters_changed();
        }
        changed
    }

    pub fn edit_price_minimum(&mut self, filter: MinimumFilter, value: &str) {
        if let Some(item) = &mut self.item
            && item.minimum_text(filter).is_some_and(|text| text != value)
        {
            self.price_filters_dirty = true;
            if item.edit_minimum(filter, value) {
                self.clear_prices();
            }
        }
    }

    pub fn edit_price_range(&mut self, min: &str, max: &str) -> bool {
        let was_invalid = self.has_invalid_price_range();
        let changed = self.edit_trade_filters(|item| {
            let previous = item.options.price_range;
            item.edit_price_range(min, max) && item.options.price_range != previous
        });
        changed || was_invalid != self.has_invalid_price_range()
    }

    fn has_invalid_price_range(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(ItemSelection::invalid_price_range)
    }

    fn price_filters_changed(&mut self) {
        self.price_filters_dirty = true;
        self.clear_prices();
    }

    pub fn select_locale(&mut self, locale: Locale) {
        if self.locale != locale {
            self.locale = locale;
            self.clear_prices();
            self.mark_market_filter_changed();
        }
    }

    fn mark_market_filter_changed(&mut self) {
        if self
            .item
            .as_ref()
            .is_some_and(|selection| selection.item.rarity != ItemRarity::Currency)
        {
            self.price_filters_dirty = true;
        }
    }

    fn capture_trade_filters(&mut self) {
        if self.settings.remember_trade_filters
            && let Some(selection) = &self.item
        {
            selection.save_trade_filters(&mut self.settings);
        }
    }

    pub fn available_leagues(&self) -> Vec<String> {
        let official = self
            .settings
            .league_lists
            .get(game_key(self.market.game))
            .into_iter()
            .flatten();
        let observed = self.leagues.get(&self.market.game).into_iter().flatten();
        let mut leagues = trade_leagues(official.chain(observed).cloned());
        if is_trade_league_name(&self.market.league) && !leagues.contains(&self.market.league) {
            leagues.insert(0, self.market.league.clone());
        }
        if leagues.is_empty() {
            leagues.push("Standard".into());
        }
        leagues
    }

    pub fn select_league(&mut self, league: String) {
        if self.available_leagues().contains(&league) {
            self.settings
                .leagues
                .insert(game_key(self.market.game).into(), league.clone());
            if league != self.market.league {
                self.market.league = league;
                self.clear_market_results();
                self.mark_market_filter_changed();
                if self
                    .item
                    .as_ref()
                    .is_some_and(|selection| selection.item.rarity == ItemRarity::Currency)
                {
                    self.appraisal_requests.reference = true;
                    self.run_pending_appraisal();
                }
            }
        }
    }

    pub fn load_manual_clipboard(&mut self, result: Result<Option<String>, String>) {
        self.apply_clipboard(result, None, false);
    }

    pub fn apply_hotkey_copy(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
    ) -> ClipboardLoad {
        self.apply_clipboard(result, game, true)
    }

    fn apply_clipboard(
        &mut self,
        result: Result<Option<String>, String>,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                self.parse_clipboard(text, game, automatic)
            }
            Ok(_) if automatic => {
                self.status = Message::new(
                    "コピーできませんでした。PoE でアイテムにカーソルを合わせて再試行してください。PoE を管理者として実行している場合、Windows が自動コピーをブロックします。Faustx も同じ権限で起動するか、手動コピーを使ってください。",
                    "Could not copy the item. Hover over an item in PoE and try again. If PoE runs as administrator, Windows blocks automatic copy unless Faustx runs with matching privileges. You can also use Manual Copy mode.",
                );
                ClipboardLoad::Ignored
            }
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードにテキストがありません",
                    "The clipboard contains no text",
                );
                ClipboardLoad::Ignored
            }
            Err(error) => {
                self.status = Message::new(
                    format!("クリップボード読込に失敗しました · {error}"),
                    format!("Could not read the clipboard · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }

    fn parse_clipboard(
        &mut self,
        text: String,
        game: Option<GameVersion>,
        automatic: bool,
    ) -> ClipboardLoad {
        let game = game.unwrap_or(self.market.game);
        if automatic {
            if game == self.market.game
                && self
                    .item
                    .as_ref()
                    .is_some_and(|item| item.item.raw_text.trim().lines().eq(text.trim().lines()))
            {
                return ClipboardLoad::Same;
            }
            if faustx_core::detect_locale(text.trim_start().trim_start_matches('\u{feff}'))
                .is_none()
            {
                return ClipboardLoad::Ignored;
            }
        }
        let Some(catalog) = &self.dictionary else {
            if self.jobs.is_some() {
                self.clipboard_pending = Some((text, Some(game), automatic));
                return ClipboardLoad::New;
            }
            return ClipboardLoad::Ignored;
        };
        match parse_item_text(&text, catalog, Some(game)) {
            Ok(item) => {
                self.switch_game(game);
                self.set_item(Some(item));
                self.clear_prices();
                self.status = Message::new("アイテムを読み込みました", "Item loaded");
                self.appraisal_requests.trade = automatic && self.can_auto_search_item();
                self.appraisal_requests.reference = self.item.as_ref().is_some_and(|selection| {
                    let item = &selection.item;
                    item.is_unidentified_unique()
                        || match item.rarity {
                            ItemRarity::Currency => {
                                !automatic || self.settings.auto_search_on_hotkey
                            }
                            ItemRarity::Unique | ItemRarity::DivinationCard | ItemRarity::Gem => {
                                automatic && self.settings.auto_search_on_hotkey
                            }
                            _ => false,
                        }
                });
                self.run_pending_appraisal();
                ClipboardLoad::New
            }
            Err(error) => {
                self.status = Message::new(
                    format!("PoE アイテムを読み込めませんでした · {error}"),
                    format!("Could not parse a PoE item · {error}"),
                );
                ClipboardLoad::Ignored
            }
        }
    }

    pub fn trade_retry_wait(&self) -> Option<Duration> {
        self.trade_retry_at
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|wait| !wait.is_zero())
    }

    pub(crate) fn trade_retry_deadline(&self) -> Option<Instant> {
        self.trade_retry_at
    }

    fn trade_rate_limited(&self) -> bool {
        self.trade_retry_wait().is_some()
    }

    pub fn can_hover_search(&self, input_pending: bool, roll_dragging: bool) -> bool {
        self.price_filters_dirty
            && (self.item.is_some() || self.external_search.is_some())
            && self.can_submit()
            && !self.trade_rate_limited()
            && !input_pending
            && !roll_dragging
            && !self.has_uncommitted_price_filters()
    }

    fn can_auto_search_item(&self) -> bool {
        self.settings.auto_search_on_hotkey
            && !self.trade_rate_limited()
            && self
                .item
                .as_ref()
                .is_some_and(|item| item.can_auto_search(self.settings.auto_search_rare_on_hotkey))
    }

    fn defer_trade_searches(&mut self, seconds: u64) {
        self.trade_retry_at = self
            .trade_retry_at
            .max(Instant::now().checked_add(Duration::from_secs(seconds)));
        self.appraisal_requests.trade = false;
    }

    fn run_pending_appraisal(&mut self) {
        if self.appraisal_requests.trade && self.can_submit() {
            self.appraisal_requests.trade = false;
            if self.can_auto_search_item() {
                self.search_prices();
            }
        }
        if self.appraisal_requests.reference && self.can_submit() {
            self.appraisal_requests.reference = false;
            self.request_reference_price(true);
        }
    }

    pub fn can_submit(&self) -> bool {
        !self.busy && self.jobs.is_some() && self.dictionary.is_some()
    }

    pub fn submit(&mut self, job: Job, message: Message) {
        if !self.can_submit() {
            return;
        }
        let prices = matches!(job, Job::Prices(..));
        if self
            .jobs
            .as_ref()
            .is_some_and(|sender| sender.send(job).is_ok())
        {
            self.busy = true;
            self.status = message;
            if prices {
                self.price_filters_dirty = false;
                self.replace_prices(None);
                self.pending_result = Some(PendingResult::Price);
            }
        } else {
            self.worker_stopped();
        }
    }

    pub fn search_prices(&mut self) {
        if !self.has_uncommitted_price_filters()
            && let Some(search) = self.current_search()
        {
            self.submit(Job::Prices(search, self.locale), searching());
        }
    }

    pub fn official_external_search(&self) -> Option<&Search> {
        self.external_search
            .as_ref()
            .filter(|search| self.item.is_none() && search.query.raw_official_payload.is_some())
    }

    fn edited_external_search(
        &self,
        edits: &ConditionEdits,
    ) -> Result<Option<Search>, &'static str> {
        let Some(mut search) = self.official_external_search().cloned() else {
            return Ok(None);
        };
        if !edits.is_empty()
            && let Some(payload) = &search.query.raw_official_payload
        {
            search.query.raw_official_payload = Some(apply_edits(payload, edits)?);
        }
        Ok(Some(search))
    }

    pub fn search_external_prices(&mut self, edits: &ConditionEdits) -> Result<(), &'static str> {
        if self.can_submit()
            && let Some(search) = self.edited_external_search(edits)?
        {
            self.submit(Job::Prices(search.clone(), self.locale), searching());
            if self.busy {
                self.external_search = Some(search);
                if !edits.is_empty() {
                    // Removals can shift group and filter indices in the draft.
                    self.item_revision = self.item_revision.wrapping_add(1);
                }
            }
        }
        Ok(())
    }

    fn has_uncommitted_price_filters(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(|item| item.invalid_price_range() || item.has_uncommitted_minimum())
    }

    pub fn fetch_more_prices(&mut self) {
        if !self.can_submit() || self.trade_rate_limited() {
            return;
        }
        if let Some(prices) = &self.prices
            && !prices.remaining_ids.is_empty()
        {
            self.submit(
                Job::FetchMorePrices {
                    game: self
                        .external_search
                        .as_ref()
                        .map_or(self.market.game, |search| search.query.game),
                    search_id: prices.search_id.clone(),
                    ids: prices.remaining_ids[..prices.remaining_ids.len().min(LISTINGS_PER_FETCH)]
                        .to_vec(),
                    locale: self.locale,
                },
                Message::new("追加の出品を取得中…", "Loading more listings…"),
            );
        }
    }

    pub fn search_reference_price(&mut self) {
        if self.reference_price.is_some() {
            self.refresh_reference_price();
        } else {
            self.request_reference_price(false);
        }
    }

    pub fn refresh_reference_price(&mut self) {
        self.submit_reference_price(false, true);
    }

    fn request_reference_price(&mut self, automatic: bool) {
        self.submit_reference_price(automatic, false);
    }

    fn submit_reference_price(&mut self, automatic: bool, force_refresh: bool) {
        if self.can_submit()
            && let Some(selection) = &self.item
        {
            let message = if automatic {
                self.status.clone()
            } else if force_refresh {
                Message::new("参考価格を更新中…", "Refreshing reference price…")
            } else {
                Message::new("参考価格を取得中…", "Loading reference price…")
            };
            self.submit(
                Job::ReferencePrice {
                    market: self.market.clone(),
                    item: Box::new(selection.item.clone()),
                    force_refresh,
                },
                message,
            );
            if self.busy {
                if !force_refresh {
                    self.reference_price = None;
                }
                self.pending_result = Some(PendingResult::ReferencePrice { automatic });
            }
        }
    }

    fn current_search(&self) -> Option<Search> {
        self.item.as_ref().map_or_else(
            || self.external_search.clone(),
            |item| {
                Some(Search {
                    query: item.query(),
                    league: self.market.league.clone(),
                    title: display_item_name(&item.item, self.locale),
                    appraisal: Some(item.snapshot()),
                })
            },
        )
    }

    pub fn history_title(&self, entry: &faustx_core::SearchHistoryEntry) -> String {
        let query = &entry.query;
        if matches!(
            query.rarity,
            Some(ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare)
        ) {
            if let Some(id) = &query.item_identity
                && let Some(catalog) = &self.dictionary
                && let Some(base) = catalog.items().find(|item| {
                    item.game == query.game
                        && item.id == *id
                        && item.kind == faustx_data::ItemKind::BaseType
                })
            {
                return bilingual_name(Some(&base.name.to_owned()), &entry.title, self.locale);
            }
            if let Some(base) = &query.base_type
                && !entry.title.contains(" / ")
            {
                return base.clone();
            }
        }
        entry.title.clone()
    }

    pub fn replay_search(&mut self, search: Search) {
        self.replay_search_from(search, None);
    }

    pub fn replay_bookmark(&mut self, mut search: Search, id: String) {
        self.active_league(search.query.game)
            .clone_into(&mut search.league);
        self.replay_search_from(search, Some(id));
    }

    fn replay_search_from(&mut self, mut search: Search, bookmark_id: Option<String>) {
        if !self.can_submit() {
            return;
        }
        if self.market.game != search.query.game {
            self.editing_bookmark = None;
        }
        self.market = MarketScope {
            game: search.query.game,
            league: search.league.clone(),
        };
        self.clipboard_pending = None;
        self.clear_market_results();
        let catalog = self
            .dictionary
            .as_ref()
            .map(|catalog| catalog.as_ref() as &dyn CatalogView);
        self.item = if search.query.raw_official_payload.is_some() {
            None
        } else if let Some(snapshot) = search.appraisal.take() {
            Some(ItemSelection::from_snapshot(snapshot, catalog))
        } else {
            catalog.map(|catalog| ItemSelection::from_query(&search.query, &search.title, catalog))
        };
        self.item_revision = self.item_revision.wrapping_add(1);
        self.price_filters_dirty = false;
        if let Some(item) = &self.item {
            search.appraisal = Some(item.snapshot());
        } else {
            if search.query.raw_official_payload.is_some() {
                self.external_bookmark_id = bookmark_id.map(|id| (search.query.game, id));
            }
            self.external_search = Some(search.clone());
        }
        // The first request uses the saved query, even if the snapshot includes
        // an uncommitted input. Subsequent searches use the current controls.
        self.submit(Job::Prices(search, self.locale), searching());
    }

    pub fn lookup_browser_url(&self, hit: &LookupHit) -> Option<String> {
        let catalog = self.dictionary.as_ref()?;
        let query = faustx_core::query_from_lookup_hit(hit, catalog)?;
        Some(query.official_browser_url(catalog, self.locale, self.active_league(hit.game), None))
    }

    pub fn save_lookup(&mut self, hit: LookupHit) {
        let league = self.active_league(hit.game).to_owned();
        let folder = self.saved_folder(hit.game).map(str::to_owned);
        self.submit(
            Job::LookupSave(hit, league, self.locale, folder),
            Message::new("条件を保存中…", "Saving search conditions…"),
        );
    }

    pub fn price_browser_url(&self) -> String {
        if let Some(prices) = &self.prices {
            return prices.official_trade_url.clone();
        }
        if let Some(catalog) = &self.dictionary
            && let Some(search) = self.current_search()
        {
            return search
                .query
                .official_browser_url(catalog, self.locale, &search.league, None);
        }
        let page = official_trade_url(self.market.game, self.locale, &self.market.league, "");
        page.trim_end_matches('/').to_owned()
    }

    pub async fn open_trade_url(
        model: WeakEntity<Self>,
        url: String,
        cx: &mut AsyncApp,
    ) -> Message {
        // The shell can dispatch Windows messages while it resolves the default
        // browser. Keep it off GPUI's thread, even when called from a click handler.
        let result = Self::launch_browser(cx.background_executor(), url, open_url_in_browser).await;
        let message = match result {
            Ok(()) => Message::new(
                "公式 Trade をブラウザで開きました",
                "Opened official Trade in the browser",
            ),
            Err(error) => Message::new(
                format!("ブラウザ起動に失敗しました · {error}"),
                format!("Could not open the browser · {error}"),
            ),
        };
        drop(model.update(cx, |model, cx| {
            model.status = message.clone();
            cx.notify();
        }));
        message
    }

    fn launch_browser(
        executor: &BackgroundExecutor,
        url: String,
        open: impl FnOnce(&str) -> std::io::Result<()> + Send + 'static,
    ) -> Task<std::io::Result<()>> {
        executor.spawn(async move { open(&url) })
    }

    pub fn save_prices(&mut self) {
        if let Some(search) = self.current_search() {
            let folder = self.saved_folder(search.query.game).map(str::to_owned);
            self.save_action(SavedAction::Add(search, folder));
        }
    }

    pub fn active_league(&self, game: GameVersion) -> &str {
        if game == self.market.game {
            &self.market.league
        } else {
            self.settings.resolved_league(game)
        }
    }

    pub fn import_official_clipboard(&mut self, result: Result<Option<String>, String>) {
        if !self.can_submit() {
            return;
        }
        let text = match result {
            Ok(Some(text))
                if !text
                    .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .is_empty() =>
            {
                text
            }
            Ok(_) => {
                self.status = Message::new(
                    "クリップボードに公式 Trade URL または JSON がありません",
                    "The clipboard contains no official Trade URL or JSON",
                );
                return;
            }
            Err(error) => {
                self.status = error.split_once(" / ").map_or_else(
                    || {
                        Message::new(
                            format!("クリップボード読込に失敗しました · {error}"),
                            format!("Could not read the clipboard · {error}"),
                        )
                    },
                    |(ja, en)| Message::new(ja, en),
                );
                return;
            }
        };
        let Some(catalog) = &self.dictionary else {
            return;
        };
        match faustx_core::trade_import::parse_trade_import(
            &text,
            self.market.game,
            self.locale,
            catalog,
        ) {
            Ok(imported) => {
                let folder = self.saved_folder(imported.query.game).map(str::to_owned);
                self.save_action(SavedAction::ImportOfficial(
                    self.imported_search(imported),
                    OfficialImport::Manual(folder),
                ));
            }
            Err(error) => {
                let (ja, en) = error.split_once(" / ").unwrap_or((error, error));
                self.status = Message::new(ja, en);
            }
        }
    }

    pub fn saved_folder(&self, game: GameVersion) -> Option<&str> {
        self.saved_folders[usize::from(game == GameVersion::Poe2)].as_deref()
    }

    pub fn set_saved_folder(&mut self, game: GameVersion, folder: Option<String>) {
        self.saved_folders[usize::from(game == GameVersion::Poe2)] = folder;
    }

    fn saved_item_name(
        &self,
        query: &TradeQuery,
    ) -> Option<&(faustx_data::LocalizedText, [String; 2])> {
        let (Some(id), Some(catalog)) = (query.item_identity.as_deref(), &self.dictionary) else {
            return None;
        };
        let names = self.saved_item_names.get_or_init(|| {
            let mut names = HashMap::<_, HashMap<_, _>>::new();
            let items = catalog
                .items()
                .map(|entry| (entry.game, entry.id, entry.name));
            let currencies = catalog
                .currencies()
                .map(|entry| (entry.game, entry.id, entry.name));
            for (game, id, name) in items.chain(currencies) {
                names
                    .entry(game)
                    .or_default()
                    .entry(id.to_owned())
                    .or_insert_with(|| (name.to_owned(), [normalize(name.ja), normalize(name.en)]));
            }
            names
        });
        names.get(&query.game).and_then(|entries| entries.get(id))
    }

    pub fn saved_item_name_matches(&self, query: &TradeQuery, normalized_text: &str) -> bool {
        self.saved_item_name(query)
            .is_some_and(|(_, names)| names.iter().any(|name| name.contains(normalized_text)))
    }

    pub fn saved_bookmark_title(&self, bookmark: &SavedTradeBookmark) -> String {
        if let Some((name, _)) = self.saved_item_name(&bookmark.query) {
            let title = bookmark.title.trim();
            if title == name.ja || title == name.en {
                return bilingual_name(Some(name), &bookmark.title, self.locale);
            }
        }
        bookmark.title.clone()
    }

    fn replace_dictionary(&mut self, dictionary: Dictionary) {
        self.dictionary = Some(dictionary);
        self.saved_item_names.take();
    }

    #[cfg(test)]
    pub fn saved_bookmarks(
        &self,
        query: &str,
    ) -> impl Iterator<Item = (&SavedTradeFolder, &SavedTradeBookmark)> {
        self.local
            .saved
            .get(self.market.game)
            .filter_bookmarks(None, query)
            .into_iter()
            .filter(|(folder, _)| {
                self.saved_folder(self.market.game)
                    .is_none_or(|id| folder.id == id)
            })
    }

    pub fn save_action(&mut self, action: SavedAction) {
        self.submit(
            Job::Saved(action),
            Message::new("保存トレードを処理中…", "Working with saved trades…"),
        );
    }

    pub fn external_bookmark_id(&self) -> Option<&str> {
        self.external_bookmark_id
            .as_ref()
            .map(|(_, id)| id.as_str())
    }

    pub fn can_save_external_bookmark(&self) -> bool {
        self.can_submit()
            && self.official_external_search().is_some()
            && self
                .external_bookmark_id
                .as_ref()
                .is_some_and(|(game, id)| self.saved_bookmark(*game, id).is_some())
    }

    pub fn save_external_bookmark(&mut self, edits: &ConditionEdits) -> Result<(), &'static str> {
        // The active query still identifies the displayed search results.
        if self.can_save_external_bookmark()
            && let Some((game, id)) = self.external_bookmark_id.clone()
            && let Some(search) = self.edited_external_search(edits)?
        {
            self.save_action(SavedAction::Edit(
                game,
                id,
                BookmarkPatch {
                    query: Some(search.query),
                    ..BookmarkPatch::default()
                },
            ));
        }
        Ok(())
    }

    fn saved_bookmark(&self, game: GameVersion, id: &str) -> Option<&SavedTradeBookmark> {
        self.local.saved.find_bookmark(game, id)
    }

    pub fn save_bookmark_edit(
        &mut self,
        game: GameVersion,
        id: &str,
        mut patch: BookmarkPatch,
        edits: &ConditionEdits,
    ) -> Result<(), &'static str> {
        if !edits.is_empty() {
            let Some(query) = self
                .saved_bookmark(game, id)
                .map(|bookmark| &bookmark.query)
            else {
                return Err("保存トレードが見つかりません / The saved trade was not found.");
            };
            let mut updated = query.clone();
            if let Some(payload) = &query.raw_official_payload {
                updated.raw_official_payload = Some(apply_edits(payload, edits)?);
            } else {
                edit_search_price(&mut updated, edits)?;
            }
            if updated != *query {
                patch.query = Some(updated);
            }
        }
        self.save_action(SavedAction::Edit(game, id.to_owned(), patch));
        Ok(())
    }

    pub fn import_clipboard(&mut self, result: Result<Option<String>, String>) {
        if self.can_submit() {
            match result {
                Ok(Some(text)) if !text.trim().is_empty() => {
                    self.save_action(SavedAction::Import(self.market.game, text));
                }
                Ok(_) => {
                    self.status = Message::new(
                        "クリップボードに JSON がありません",
                        "The clipboard contains no JSON",
                    );
                }
                Err(error) => {
                    self.status = Message::new(
                        format!("クリップボード読込に失敗しました · {error}"),
                        format!("Could not read the clipboard · {error}"),
                    );
                }
            }
        }
    }

    pub fn worker_stopped(&mut self) {
        self.jobs = None;
        self.catalog_syncing.clear();
        self.busy = false;
        self.appraisal_requests.trade = false;
        self.appraisal_requests.reference = false;
        self.workflow.stop_monitors();
        self.status = Message::new("ワーカーの接続が終了しました", "Worker disconnected");
        self.finish_copied_trade_save(None);
    }

    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Ready {
                dictionary,
                catalog_file_modified_at,
                catalog_syncing,
                local,
                warnings,
            } => {
                self.replace_dictionary(dictionary);
                self.catalog_file_modified_at = catalog_file_modified_at;
                self.catalog_syncing.extend(catalog_syncing);
                self.local = local;
                self.warnings = warnings;
                self.status = Message::new("準備完了", "Ready");
                if let Some((text, game, automatic)) = self.clipboard_pending.take() {
                    self.parse_clipboard(text, game, automatic);
                }
            }
            Event::Complete(result) => {
                self.busy = false;
                let copied_trade_result = match &result {
                    Ok(Output::Saved { saved_game, .. }) => Some(saved_game.is_some()),
                    _ => None,
                };
                if result.is_err() && self.pending_result == Some(PendingResult::WatchedRates) {
                    self.pending_result = None;
                }
                self.status = match result {
                    Ok(output) => self.apply(output),
                    Err(JobError::RateLimit(seconds)) => {
                        self.defer_trade_searches(seconds);
                        Message::new(
                            format!(
                                "公式 Trade のレート制限（429） · {seconds} 秒待って再試行してください"
                            ),
                            format!("Official Trade rate limit (429) · retry in {seconds} s"),
                        )
                    }
                    Err(JobError::Detail(detail)) => Message::new(
                        format!("処理に失敗しました · {detail}"),
                        format!("Operation failed · {detail}"),
                    ),
                };
                self.finish_copied_trade_save(copied_trade_result);
                self.run_pending_appraisal();
            }
            Event::LeaguesSynced(game, leagues) => {
                if !self.manual_league_updates.contains(&game) {
                    self.apply_league_list(game, leagues, false);
                }
            }
            Event::CatalogSynced(game, dictionary, report, warning) => {
                self.catalog_syncing.remove(&game);
                self.replace_dictionary(dictionary);
                self.record_catalog_sync(game);
                self.refresh_item_from_dictionary(game);
                self.warnings
                    .retain(|warning| !warning.starts_with("catalog.json ·"));
                if let Some(error) = &warning {
                    self.warnings.push(format!("catalog.json · {error}"));
                }
                if self.market.game == game && !self.busy {
                    self.status = if warning.is_some() {
                        Message::new(
                            "辞書を更新しました。キャッシュの保存に失敗しました",
                            "Dictionary updated. Could not save the cache.",
                        )
                    } else {
                        let unpaired = report.unpaired_items;
                        Message::new(
                            format!("辞書を同期しました · 対訳未対応のアイテム {unpaired} 件"),
                            format!("Dictionary synced · {unpaired} unpaired items"),
                        )
                    };
                }
            }
            Event::CatalogSyncFailed(game, error) => {
                self.catalog_syncing.remove(&game);
                if self.market.game == game && !self.busy {
                    self.status = match error {
                        JobError::RateLimit(seconds) => Message::new(
                            format!(
                                "辞書の同期はレート制限中です · {seconds} 秒後に再試行してください"
                            ),
                            format!("Dictionary sync rate limited · retry in {seconds} s"),
                        ),
                        JobError::Detail(detail) => Message::new(
                            format!("辞書の同期に失敗しました · {detail}"),
                            format!("Dictionary sync failed · {detail}"),
                        ),
                    };
                }
            }
            Event::Workflow(update) => {
                self.apply_workflow(update);
            }
        }
        self.run_pending_watched_rates();
    }

    fn apply(&mut self, output: Output) -> Message {
        match output {
            Output::Leagues(game, leagues) => {
                if self.apply_league_list(game, leagues, true) {
                    self.manual_league_updates.insert(game);
                    Message::new("リーグ一覧を更新しました", "Leagues updated")
                } else {
                    Message::new("リーグが見つかりませんでした", "No leagues found")
                }
            }
            Output::Prices(output) => self.apply_prices(*output),
            Output::MorePrices {
                search_id,
                listings,
                consumed,
            } => {
                if let Some(prices) = &mut self.prices
                    && prices.search_id == search_id
                {
                    prices.append_listings(listings, consumed);
                    self.price_results_revision = self.price_results_revision.wrapping_add(1);
                    let count = prices.summary.count;
                    Message::new(
                        format!("価格付き出品を合計 {count} 件取得しました"),
                        format!("Fetched {count} priced listings in total"),
                    )
                } else {
                    self.status.clone()
                }
            }
            Output::ReferencePrice(result) => self.apply_reference_price(result),
            Output::WatchedRates(output) => self.apply_watched_rates(output),
            Output::Saved {
                saved,
                imported,
                edited,
                saved_game,
            } => self.apply_saved(saved, imported, edited.as_ref(), saved_game),
            Output::Export(result) => match result {
                Ok(()) => Message::new("JSON をコピーしました", "Copied JSON"),
                Err(error) => Message::new(
                    format!("JSON をコピーできませんでした · {error}"),
                    format!("Could not copy JSON · {error}"),
                ),
            },
            Output::History(history) => {
                self.local.history = history;
                self.clear_warning(HISTORY_FILE);
                Message::new("検索履歴を更新しました", "Search history updated")
            }
            Output::Workflow(update) => self.apply_workflow(update),
        }
    }

    fn apply_reference_price(
        &mut self,
        result: Result<ReferencePriceResult, ReferenceError>,
    ) -> Message {
        let Some(PendingResult::ReferencePrice { automatic }) = self.pending_result else {
            return conditions_changed();
        };
        self.pending_result = None;
        if automatic && matches!(result, Err(ReferenceError::Unavailable)) {
            return self.status.clone();
        }
        let message = match &result {
            Ok(ReferencePriceResult::Quote(_)) => {
                Message::new("参考価格を取得しました", "Reference price loaded")
            }
            Ok(ReferencePriceResult::Unidentified { .. }) => {
                Message::new("未鑑定候補を表示しました", "Unidentified candidates loaded")
            }
            Err(_) => Message::new(
                "参考価格を取得できませんでした",
                "Reference price unavailable",
            ),
        };
        let keep_trade_status = automatic && self.prices.is_some();
        self.reference_price = Some(result);
        if keep_trade_status {
            self.status.clone()
        } else {
            message
        }
    }

    fn apply_prices(&mut self, output: PricesOutput) -> Message {
        self.local.history = output.history;
        self.clear_warning(HISTORY_FILE);
        if let Some(error) = output.history_warning {
            self.warnings.push(format!("{HISTORY_FILE} · {error}"));
        }
        if self.pending_result != Some(PendingResult::Price) {
            return conditions_changed();
        }
        let count = output.prices.summary.count;
        self.price_search_status = output.search.query.status;
        if self.item.is_none() {
            self.external_search = Some(output.search);
        }
        self.replace_prices(Some(output.prices));
        Message::new(
            format!("価格付き出品を {count} 件取得しました"),
            format!("Fetched {count} priced listings"),
        )
    }

    fn apply_saved(
        &mut self,
        store: GameSavedTrades,
        imported: Option<SavedImportSummary>,
        edited: Option<&BookmarkKey>,
        saved_game: Option<GameVersion>,
    ) -> Message {
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            if self
                .saved_folder(game)
                .is_some_and(|id| !store.get(game).folders.iter().any(|folder| folder.id == id))
            {
                self.set_saved_folder(game, None);
            }
        }
        if self
            .editing_bookmark
            .as_ref()
            .is_some_and(|key| edited == Some(key) || store.find_bookmark(key.0, &key.1).is_none())
        {
            self.editing_bookmark = None;
        }
        self.workflow.reconcile(&store, edited);
        self.local.saved = store;
        self.clear_warning(LEGACY_SAVED_TRADES_FILE);
        if let Some(game) = saved_game.filter(|&game| game != self.market.game) {
            let game = crate::overlay::game_label(game);
            return Message::new(
                format!("{game} の保存トレードに追加しました（上部の切替で確認できます）"),
                format!("Added to {game} saved trades (switch game above to view)"),
            );
        }
        if let Some(SavedImportSummary { poe1, poe2 }) = imported {
            return Message::new(
                format!(
                    "PoE 1 に {} フォルダ・{} 件、PoE 2 に {} フォルダ・{} 件を追加しました",
                    poe1.added_folders,
                    poe1.added_bookmarks,
                    poe2.added_folders,
                    poe2.added_bookmarks,
                ),
                format!(
                    "PoE 1 (folders +{}, saved +{}) · PoE 2 (folders +{}, saved +{})",
                    poe1.added_folders,
                    poe1.added_bookmarks,
                    poe2.added_folders,
                    poe2.added_bookmarks,
                ),
            );
        }
        Message::new("保存トレードを更新しました", "Saved trades updated")
    }

    fn clear_warning(&mut self, file: &str) {
        self.warnings.retain(|warning| {
            !warning
                .strip_prefix(file)
                .is_some_and(|tail| tail.starts_with(" ·"))
        });
    }

    fn update_leagues(&mut self, game: GameVersion, leagues: impl IntoIterator<Item = String>) {
        let mut ids = trade_leagues(leagues);
        if !ids.iter().any(|id| id == "Standard") {
            ids.push("Standard".to_owned());
        }
        self.leagues.insert(game, ids);
    }

    fn apply_league_list(&mut self, game: GameVersion, leagues: Vec<String>, manual: bool) -> bool {
        let leagues = trade_leagues(leagues);
        if leagues.is_empty() {
            return false;
        }
        self.settings
            .league_lists
            .insert(game_key(game).into(), leagues);
        if let Ok(synced_at) = now() {
            self.settings
                .leagues_synced_at
                .insert(game_key(game).into(), synced_at);
        }
        self.leagues.remove(&game);
        // Keep the market used by a foreground operation or a displayed result.
        if game == self.market.game
            && (manual
                || !(self.busy
                    || self.prices.is_some()
                    || self.reference_price.is_some()
                    || !self.currency_rates.prices.is_empty()))
        {
            let league = self.settings.resolved_league(game);
            if self.market.league != league {
                self.market.league = league.to_owned();
                self.clear_market_results();
            }
        }
        self.persist_settings();
        true
    }
}

fn is_confirmed_item(item: &ParsedItem) -> bool {
    match item.rarity {
        ItemRarity::Currency => false,
        ItemRarity::Unique => !item.is_unidentified_unique(),
        ItemRarity::DivinationCard | ItemRarity::Gem => true,
        _ => {
            item.category
                .as_deref()
                .and_then(|category| category.split('.').next())
                == Some("map")
        }
    }
}

fn searching() -> Message {
    Message::new("公式 Trade を検索中…", "Searching official Trade…")
}

fn conditions_changed() -> Message {
    Message::new(
        "条件が変更されました。新しい条件で実行できます",
        "Conditions changed. Run again with the current values.",
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn caches_installed_fonts_on_first_use_even_if_empty() {
        let mut model = Model::new(None, None);
        let calls = std::cell::Cell::new(0);
        assert!(model.available_fonts.is_none());
        assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
        assert_eq!(calls.get(), 0);

        model.load_available_fonts(|| {
            calls.set(calls.get() + 1);
            vec!["Segoe UI".into(), "Meiryo UI".into(), "Segoe UI".into()]
        });
        model.load_available_fonts(|| {
            calls.set(calls.get() + 1);
            Vec::new()
        });
        assert_eq!(model.available_fonts(), ["Meiryo UI", "Segoe UI"]);
        assert_eq!(calls.get(), 1);

        let mut empty = Model::new(None, None);
        empty.load_available_fonts(Vec::new);
        empty.load_available_fonts(|| vec!["Meiryo UI".into()]);
        assert_eq!(empty.available_fonts, Some(Vec::new()));
    }

    #[test]
    fn typography_resolves_settings_theme_and_installed_fallbacks() {
        let mut model = Model::new(None, None);
        assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
        assert_eq!(model.resolved_font_size(), theme::DEFAULT_FONT_SIZE);

        let choice = &mut model.themes.choices[0];
        choice.font_family = Some("meiryo ui".into());
        choice.font_size = Some(18);
        model.available_fonts = Some(
            [
                "Meiryo UI",
                "MEIRYO UI",
                "Segoe UI",
                theme::DEFAULT_FONT_FAMILY,
            ]
            .map(str::to_owned)
            .to_vec(),
        );
        assert_eq!(model.configured_font_family(), Some("meiryo ui"));
        assert_eq!(model.resolved_font_family(), "Meiryo UI");
        assert_eq!(model.resolved_font_size(), 18);

        model.select_font_family(Some(" MEIRYO UI ".into()));
        model.select_font_size(Some(u8::MAX));
        assert_eq!(model.resolved_font_family(), "MEIRYO UI");
        assert_eq!(model.resolved_font_size(), theme::MAX_FONT_SIZE);
        model.select_font_family(Some("Missing".into()));
        assert_eq!(model.unavailable_font_family(), Some("Missing"));
        assert_eq!(model.resolved_font_family(), theme::DEFAULT_FONT_FAMILY);
        model
            .available_fonts
            .as_mut()
            .unwrap()
            .retain(|name| name != theme::DEFAULT_FONT_FAMILY);
        assert_eq!(model.resolved_font_family(), ".SystemUIFont");

        model.select_font_family(None);
        model.select_font_size(None);
        assert_eq!(model.unavailable_font_family(), None);
        assert_eq!(model.resolved_font_size(), 18);
        model
            .available_fonts
            .as_mut()
            .unwrap()
            .retain(|name| name == "Segoe UI");
        assert_eq!(model.unavailable_font_family(), Some("meiryo ui"));
        model.available_fonts.as_mut().unwrap().clear();
        assert_eq!(model.unavailable_font_family(), None);
        assert_eq!(model.resolved_font_family(), "meiryo ui");
    }

    use super::*;
    use crate::worker::{
        HistoryAction, RATES_FILE,
        workflow::{WorkflowJob, WorkflowUpdate},
    };
    use faustx_core::{
        CoreService, SearchHistoryEntry, live_search::LiveSearchNotification,
        trade_client::PriceSummary, whisper::parse_client_log_line,
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::{Arc, mpsc},
    };

    const ITEM: &str = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\nItem Level: 84\n--------\n+80 to maximum Life\n+20 to maximum Life";

    #[test]
    fn browser_launch_dispatches_off_the_gpui_thread() {
        let app = gpui_kit::application();
        let calling_thread = std::thread::current().id();
        let task = Model::launch_browser(
            &app.background_executor(),
            "https://www.pathofexile.com/trade".into(),
            move |url| {
                assert_ne!(std::thread::current().id(), calling_thread);
                assert_eq!(url, "https://www.pathofexile.com/trade");
                Ok(())
            },
        );
        futures::executor::block_on(task).unwrap();
    }

    #[test]
    fn display_item_name_uses_unique_names_and_equipment_base_types() {
        let catalog = Catalog::builtin_seed();
        for (text, ja, en) in [
            (
                "Rarity: Unique\nHeadhunter\nLeather Belt",
                "ヘッドハンター",
                "Headhunter",
            ),
            (
                "Rarity: Rare\nStorm Coil\nLeather Belt",
                "革のベルト",
                "Leather Belt",
            ),
            (
                "Rarity: Magic\nShining Leather Belt of the Whale",
                "革のベルト",
                "Leather Belt",
            ),
            ("Rarity: Normal\nLeather Belt", "革のベルト", "Leather Belt"),
            ("Rarity: Currency\nChaos Orb", "カオスオーブ", "Chaos Orb"),
        ] {
            let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
            assert_eq!(display_item_name(&item, Locale::Ja), format!("{ja} / {en}"));
            assert_eq!(display_item_name(&item, Locale::En), format!("{en} / {ja}"));
        }
        let item = parse_item_text(
            "Rarity: Rare\nStorm Coil\nUncatalogued Ring",
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert_eq!(display_item_name(&item, Locale::En), "Uncatalogued Ring");
        let item = parse_item_text(
            "Rarity: Magic\nShining Uncatalogued Ring of the Whale",
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert_eq!(display_item_name(&item, Locale::En), "Unknown base type");
    }

    fn ready_model() -> (Model, mpsc::Receiver<Job>) {
        let (sender, jobs) = mpsc::channel();
        let mut model = Model::new(Some(Arc::new(sender)), None);
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        (model, jobs)
    }

    #[test]
    fn copied_compressed_trade_url_offers_to_save_the_search() {
        let (mut model, _) = ready_model();
        model.settings.toast_notifications = true;
        model.set_offer_copied_trade_urls(true);

        let url = "https://jp.pathofexile.com/trade/search/Covens/H4sIAAAAAAAC_6tWKqksSFWyUnLJLMvMS1XwL0pSqgUA3oIeOxUAAAA";
        assert!(model.notice_copied_trade_url(1, url));
        assert!(matches!(
            &model.clipboard_trade.notice,
            Some((1, ClipboardTradeNotice::Offer(search)))
                if search.league == "Covens" && search.query.game == GameVersion::Poe1
        ));
        let empty_url =
            "https://jp.pathofexile.com/trade/search/Covens/H4sIAAAAAAAC_6uuBQBDv6ajAgAAAA";
        assert!(model.notice_copied_trade_url(2, empty_url));
        assert!(matches!(
            model.clipboard_trade.notice,
            Some((2, ClipboardTradeNotice::InvalidQuery))
        ));
    }

    #[test]
    fn hover_search_is_armed_by_filter_edits_and_reset_when_search_starts() {
        let (mut model, jobs) = ready_model();
        assert!(!model.price_filters_dirty);
        let item_text = ITEM.replace("+80", "+80(60-100)");
        model.load_manual_clipboard(Ok(Some(item_text.clone())));
        assert!(!model.price_filters_dirty);
        assert!(!model.can_hover_search(false, false));

        model.search_prices();
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.receive(Event::Complete(Err(JobError::Detail("test result".into()))));

        let mut check_edit = |edit: &dyn Fn(&mut Model)| {
            edit(&mut model);
            assert!(model.price_filters_dirty);
            assert!(model.can_hover_search(false, false));
            model.search_prices();
            assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
            assert!(!model.price_filters_dirty);
            model.receive(Event::Complete(Err(JobError::Detail("test result".into()))));
            assert!(!model.can_hover_search(false, false));
        };
        let row = ModRow::Modifier(0);
        check_edit(&|model| model.update_trade_filters(|item| item.margin = 20));
        check_edit(&|model| {
            assert!(model.edit_trade_filters(|item| item.edit_bounds(row, "70", "100")));
        });
        check_edit(&|model| {
            assert!(model.edit_trade_filters(|item| item.set_roll_bound(row, Some(0.5))));
        });
        check_edit(&|model| model.edit_price_minimum(MinimumFilter::ItemLevel, "80"));
        check_edit(&|model| assert!(model.edit_price_range("1", "5")));
        check_edit(&|model| {
            model.update_leagues(model.market.game, ["Current".into()]);
            model.select_league("Current".into());
        });
        check_edit(&|model| {
            model.select_locale(match model.locale {
                Locale::Ja => Locale::En,
                Locale::En => Locale::Ja,
            });
        });

        assert!(!model.edit_trade_filters(|item| item.set_roll_bound(row, Some(0.5))));
        assert!(!model.edit_price_range("1.0", "5"));
        model.select_league(model.market.league.clone());
        model.select_locale(model.locale);
        assert!(!model.price_filters_dirty);

        model.update_trade_filters(|item| item.margin = 30);
        model.load_manual_clipboard(Ok(Some(item_text.replace("Storm Coil", "Storm Eye"))));
        assert!(!model.price_filters_dirty);
        assert!(!model.can_hover_search(false, false));
    }

    #[test]
    fn hover_search_waits_for_valid_inputs_and_trade_availability() {
        let (mut model, jobs) = ready_model();
        model.load_manual_clipboard(Ok(Some(ITEM.into())));
        model.update_trade_filters(|item| item.margin = 20);
        assert!(!model.can_hover_search(true, false));
        assert!(!model.can_hover_search(false, true));

        model.edit_price_minimum(MinimumFilter::ItemLevel, "未確定");
        assert!(!model.can_hover_search(false, false));
        model.edit_price_minimum(MinimumFilter::ItemLevel, "80");
        assert!(model.edit_price_range("5", "1"));
        assert!(!model.can_hover_search(false, false));
        assert!(model.edit_price_range("1", "5"));
        assert!(model.can_hover_search(false, false));

        model.busy = true;
        assert!(!model.can_hover_search(false, false));
        model.search_prices();
        assert!(model.price_filters_dirty);
        assert!(jobs.try_recv().is_err());
        model.receive(Event::Complete(Err(JobError::RateLimit(60))));
        assert!(!model.busy);
        assert!(!model.can_hover_search(false, false));
        assert!(model.price_filters_dirty);
    }

    #[test]
    fn catalog_sync_reparses_open_item_and_preserves_checked_filters() {
        use faustx_data::TradeData;

        let game = GameVersion::Poe1;
        let (mut model, _) = ready_model();
        let text = "アイテムクラス: 鎧\nレアリティ: マジック\n逃亡する シンジケートの服\n--------\n{ プレフィックスモッド「逃亡する」 (ティア: 1) — 防御, 回避力 }\n回避力 +462(401-500)\n最大ライフ +80";
        model.catalog_syncing.insert(game);
        assert_eq!(
            model.parse_clipboard(text.into(), Some(game), false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        assert!(unknown_base_type(&selection.item));
        assert!(selection.item.modifiers[0].stat_id.is_none());
        let life_row = ModRow::Modifier(1);
        let bounds = ModBounds {
            min: Some(75.0),
            max: None,
        };
        assert!(selection.set_bounds(life_row, bounds));
        selection.margin = 25;
        selection.show_hidden_mods = true;

        let mut catalog = Catalog::builtin_seed();
        let report = catalog.merge_trade_data(
            game,
            TradeData {
                items: r#"{"result":[{"id":"armour","entries":[{"type":"Syndicate's Garb"}]}]}"#,
                stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"+# to Evasion Rating (Local)"}]}]}"#,
                static_data: r#"{"result":[]}"#,
            },
            TradeData {
                items: r#"{"result":[{"id":"armour","entries":[{"type":"シンジケートの服"}]}]}"#,
                stats: r#"{"result":[{"id":"explicit","entries":[{"id":"explicit.stat_53045048","text":"回避力 +# (ローカル)"}]}]}"#,
                static_data: r#"{"result":[]}"#,
            },
        ).unwrap();
        model.receive(Event::CatalogSynced(
            game,
            CoreService::new(catalog).dictionary(),
            report,
            None,
        ));

        assert!(!model.catalog_syncing(game));
        let selection = model.item.as_mut().unwrap();
        assert_eq!(selection.item.base_type, "シンジケートの服");
        assert_eq!(
            selection.item.modifiers[0].stat_id.as_deref(),
            Some("explicit.stat_53045048")
        );
        assert_eq!(selection.mods, [false, true]);
        assert_eq!(selection.bounds(life_row), bounds);
        assert_eq!(selection.margin, 25);
        assert!(selection.show_hidden_mods);
        selection.set_all_filters(true);
        assert_eq!(selection.mods, [true, true]);
    }

    #[test]
    fn reports_hotkey_copy_failure_and_recognized_item_parse_errors() {
        let (mut model, _) = ready_model();
        let game = Some(GameVersion::Poe1);
        assert_eq!(
            model.apply_hotkey_copy(Ok(None), game),
            ClipboardLoad::Ignored
        );
        assert!(model.status.text(Locale::En).contains("Manual Copy"));
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some("Rarity: Rare".into())), game),
            ClipboardLoad::Ignored
        );
        assert!(model.status.text(Locale::En).contains("missing item name"));
    }

    #[test]
    fn lookup_browser_url_uses_hit_game_league_and_localized_filters() {
        use faustx_core::trade_import::parse_trade_import;
        use faustx_data::{LookupKind, LookupRequest};

        let (mut model, _) = ready_model();
        model.market = MarketScope {
            game: GameVersion::Poe1,
            league: "Current League".into(),
        };
        model
            .settings
            .leagues
            .insert(game_key(GameVersion::Poe2).into(), "Other League".into());
        model.settings.saved_trade_status = TradeStatus::Any;
        let service = CoreService::default();

        for (game, path, league) in [
            (GameVersion::Poe1, "trade/search", "Current League"),
            (GameVersion::Poe2, "trade2/search/poe2", "Other League"),
        ] {
            for (kind, name, japanese) in [
                (LookupKind::Item, "Headhunter", "ヘッドハンター"),
                (LookupKind::Currency, "Divine Orb", "神のオーブ"),
                (LookupKind::Stat, "maximum Life", ""),
            ] {
                let hit = service
                    .lookup_cross_locale(&LookupRequest {
                        query: name.into(),
                        game: Some(game),
                        kind: Some(kind),
                        limit: Some(1),
                    })
                    .remove(0);
                for (locale, host, selector) in
                    [(Locale::Ja, "jp", japanese), (Locale::En, "www", name)]
                {
                    model.locale = locale;
                    let url = model.lookup_browser_url(&hit).unwrap();
                    let page = format!(
                        "https://{host}.pathofexile.com/{path}/{}?q=",
                        league.replace(' ', "%20")
                    );
                    assert!(url.starts_with(&page), "{url}");
                    let parsed =
                        parse_trade_import(&url, model.market.game, locale, service.catalog())
                            .unwrap();
                    assert_eq!(parsed.league.as_deref(), Some(league));
                    assert_eq!(parsed.query.game, game);
                    let payload = parsed.query.raw_official_payload.unwrap();
                    let query = &payload["query"];
                    assert_eq!(query["status"]["option"], "available");
                    match kind {
                        LookupKind::Item => {
                            assert_eq!(query["name"], selector);
                            let base = match (game, locale) {
                                (GameVersion::Poe1, Locale::Ja) => "革のベルト",
                                (GameVersion::Poe1, Locale::En) => "Leather Belt",
                                (GameVersion::Poe2, Locale::Ja) => "ヘビーベルト",
                                (GameVersion::Poe2, Locale::En) => "Heavy Belt",
                            };
                            assert_eq!(query["type"], base);
                        }
                        LookupKind::Currency => assert_eq!(query["type"], selector),
                        LookupKind::Stat => {
                            assert_eq!(query["stats"][0]["filters"][0]["id"], hit.id);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lookup_browser_url_requires_dictionary_and_trade_selector() {
        use faustx_data::{LookupKind, LookupRequest};

        let service = CoreService::default();
        let mut hit = service
            .lookup_cross_locale(&LookupRequest {
                query: "Headhunter".into(),
                game: Some(GameVersion::Poe1),
                kind: Some(LookupKind::Item),
                limit: Some(1),
            })
            .remove(0);
        assert_eq!(Model::new(None, None).lookup_browser_url(&hit), None);

        let (model, _) = ready_model();
        hit.id = "stale-id".into();
        assert_eq!(model.lookup_browser_url(&hit), None);
    }

    #[test]
    fn official_trade_button_uses_results_then_current_filters_then_league() {
        let (mut model, _) = ready_model();
        model.locale = Locale::Ja;
        model.market = MarketScope {
            game: GameVersion::Poe1,
            league: "A/B League".into(),
        };
        let page = "https://jp.pathofexile.com/trade/search/A%2FB%20League";
        assert_eq!(model.price_browser_url(), page);
        assert_eq!(
            model.parse_clipboard(ITEM.to_owned(), Some(GameVersion::Poe1), false),
            ClipboardLoad::New,
        );
        model.item.as_mut().unwrap().options.min_item_level = Some(84);
        let url = model.price_browser_url();
        assert!(url.starts_with(&format!("{page}?q=")));
        assert!(url.contains("%22ilvl%22%3A%7B%22min%22%3A84%7D"));
        model.prices = Some(empty_result());
        assert_eq!(model.price_browser_url(), empty_result().official_trade_url);
    }

    #[test]
    fn disabling_key_mods_starts_unchecked_and_bulk_selection_skips_unmatched() {
        for text in [ITEM.to_owned(), ITEM.replace("Rare", "Magic")] {
            let (mut model, _) = ready_model();
            model.settings.auto_select_key_mods = false;
            assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
            let item = model.item.as_mut().unwrap();
            assert_eq!(item.mods, [false, false]);
            assert!(!item.pseudos.is_empty());
            assert!(item.pseudos.iter().all(|selected| !selected));
            item.item.modifiers[1].stat_id = None;
            item.show_hidden_mods = true;
            assert!(!item.all_filters_selected());
            item.set_all_filters(true);
            assert!(item.all_filters_selected());
            assert_eq!(item.mods, [true, false]);
            assert!(item.pseudos.iter().all(|selected| *selected));
            item.mods[0] = false;
            assert!(!item.all_filters_selected());
            item.set_all_filters(true);
            assert!(item.all_filters_selected());
            item.set_all_filters(false);
            assert!(!item.all_filters_selected());
            assert!(item.query().stats.is_empty());
        }
    }

    #[test]
    fn item_level_edit_enables_minimum_and_retains_text_when_disabled() {
        let filter = MinimumFilter::ItemLevel;
        let mut item =
            parse_item_text(ITEM, &Catalog::builtin_seed(), Some(GameVersion::Poe1)).unwrap();
        item.item_level = Some(85);
        for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
            let mut selection = ItemSelection::new(item.clone(), None);
            selection.preset = preset;
            assert_eq!(selection.minimum_text(filter), Some("85"));
            assert_eq!(selection.query().min_item_level, None);
            assert!(selection.edit_minimum(filter, "84"));
            assert_eq!(selection.query().min_item_level, Some(84));
            selection.set_minimum_enabled(filter, false);
            assert_eq!(selection.query().min_item_level, None);
            assert_eq!(selection.minimum_text(filter), Some("84"));
            selection.set_minimum_enabled(filter, true);
            assert_eq!(selection.query().min_item_level, Some(84));
            for invalid in ["8x", "84.5", "-84", "4294967296"] {
                assert!(!selection.edit_minimum(filter, invalid));
                assert!(selection.has_uncommitted_minimum());
                assert_eq!(selection.query().min_item_level, Some(84));
            }
            assert!(selection.edit_minimum(filter, ""));
            assert!(!selection.has_uncommitted_minimum());
            assert_eq!(selection.query().min_item_level, None);
            selection.set_minimum_enabled(filter, true);
            assert_eq!(selection.query().min_item_level, Some(85));
        }
        item.item_level = None;
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.minimum_text(filter), Some(""));
        assert!(selection.edit_minimum(filter, "84"));
        assert_eq!(selection.query().min_item_level, Some(84));
    }

    #[test]
    fn memory_strands_edit_updates_poe1_payload_for_both_presets() {
        let filter = MinimumFilter::MemoryStrands;
        let catalog = Catalog::builtin_seed();
        let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(
            ItemSelection::new(item.clone(), None).minimum_text(filter),
            None
        );
        item.memory_strands = Some(78);

        for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
            let mut selection = ItemSelection::new(item.clone(), None);
            selection.preset = preset;
            assert_eq!(selection.minimum_text(filter), Some("78"));
            assert_eq!(selection.query().min_memory_strands, None);
            assert!(selection.edit_minimum(filter, "56"));
            assert_eq!(selection.query().min_memory_strands, Some(56));
            selection.set_minimum_enabled(filter, false);
            assert_eq!(selection.query().min_memory_strands, None);
            assert_eq!(selection.minimum_text(filter), Some("56"));
            selection.set_minimum_enabled(filter, true);
            assert_eq!(selection.query().min_memory_strands, Some(56));
            assert!(!selection.edit_minimum(filter, "-1"));
            assert!(selection.has_uncommitted_minimum());
            assert!(selection.edit_minimum(filter, "56"));
            assert!(!selection.has_uncommitted_minimum());

            let payload = selection.query().to_official_payload(&catalog);
            assert_eq!(
                payload["query"]["filters"]["misc_filters"]["filters"]["memory_level"]["min"],
                56
            );
        }

        item.game = GameVersion::Poe2;
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.minimum_text(filter), None);
        assert!(!selection.edit_minimum(filter, "56"));
        assert_eq!(selection.query().min_memory_strands, None);
    }

    #[test]
    fn gem_and_equipment_quality_minimums_start_with_expected_selection() {
        let catalog = Catalog::default();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let item = parse_item_text("Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20 (Max)\nQuality: +20%", &catalog, Some(game)).unwrap();
            let mut selection = ItemSelection::new(item, None);
            assert_eq!(selection.minimum_text(MinimumFilter::GemLevel), Some("20"));
            assert_eq!(selection.query().min_gem_level, Some(20));
            assert_eq!(selection.query().min_quality, Some(20));
            selection.set_minimum_enabled(MinimumFilter::GemLevel, false);
            assert_eq!(selection.query().min_gem_level, None);
            assert!(selection.edit_minimum(MinimumFilter::GemLevel, "19"));
            assert_eq!(selection.query().min_gem_level, Some(19));
            assert!(selection.edit_minimum(MinimumFilter::Quality, "0"));
            assert_eq!(selection.query().min_quality, Some(0));
            let item = parse_item_text(
                "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20",
                &catalog,
                Some(game),
            )
            .unwrap();
            let selection = ItemSelection::new(item, None);
            assert_eq!(selection.minimum_text(MinimumFilter::Quality), Some(""));
            assert_eq!(selection.query().min_quality, None);
            let item = parse_item_text(
                "Item Class: Bows\nRarity: Normal\nBow\n--------\nQuality: +20%",
                &catalog,
                Some(game),
            )
            .unwrap();
            let mut selection = ItemSelection::new(item, None);
            assert_eq!(selection.minimum_text(MinimumFilter::GemLevel), None);
            assert_eq!(selection.minimum_text(MinimumFilter::Quality), Some("20"));
            assert_eq!(selection.query().min_quality, None);
            selection.set_minimum_enabled(MinimumFilter::Quality, true);
            assert_eq!(selection.query().min_quality, Some(20));
        }
    }

    #[test]
    fn socket_minimum_edits_apply_in_both_presets() {
        let catalog = Catalog::builtin_seed();
        for (game, property, cases) in [
            (
                GameVersion::Poe1,
                "Sockets: W-W-W-W-W W",
                &[
                    (MinimumFilter::Sockets, "6", 5),
                    (MinimumFilter::Links, "5", 4),
                ][..],
            ),
            (
                GameVersion::Poe2,
                "Rune Sockets: S S",
                &[(MinimumFilter::RuneSockets, "2", 1)][..],
            ),
        ] {
            let text = format!("Item Class: Bows\nRarity: Normal\nBow\n--------\n{property}");
            let item = parse_item_text(&text, &catalog, Some(game)).unwrap();
            for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
                let mut selection = ItemSelection::new(item.clone(), Some(&catalog));
                selection.preset = preset;
                for &(filter, initial, edited) in cases {
                    let query_minimum = |selection: &ItemSelection| {
                        let filters = selection.query().equipment;
                        match filter {
                            MinimumFilter::Sockets => filters.min_sockets,
                            MinimumFilter::Links => filters.min_links,
                            MinimumFilter::RuneSockets => filters.min_rune_sockets,
                            MinimumFilter::ItemLevel
                            | MinimumFilter::GemLevel
                            | MinimumFilter::Quality
                            | MinimumFilter::MemoryStrands
                            | MinimumFilter::EmptyPrefixes
                            | MinimumFilter::EmptySuffixes => unreachable!(),
                        }
                    };
                    assert_eq!(selection.minimum_text(filter), Some(initial));
                    assert_eq!(query_minimum(&selection), None);
                    selection.set_minimum_enabled(filter, true);
                    assert_eq!(query_minimum(&selection), initial.parse().ok());
                    assert!(selection.edit_minimum(filter, &edited.to_string()));
                    assert_eq!(query_minimum(&selection), Some(edited));
                    assert!(!selection.edit_minimum(filter, "2.5"));
                    assert!(selection.has_uncommitted_minimum());
                    assert_eq!(query_minimum(&selection), Some(edited));
                    assert!(selection.edit_minimum(filter, ""));
                    assert!(!selection.has_uncommitted_minimum());
                    assert_eq!(query_minimum(&selection), None);
                }
            }
        }
    }

    #[test]
    fn equipment_bounds_auto_select_and_pause_in_base_preset() {
        let catalog = Catalog::builtin_seed();
        let item = parse_item_text(
            "Item Class: Bows\nRarity: Rare\nStorm Volley\nBow\n--------\nPhysical Damage: 100-200\nAttacks per Second: 2\n--------\n{ Prefix Modifier \"Tyrannical\" (Tier: 1) }\n100% increased Physical Damage",
            &catalog,
            Some(GameVersion::Poe1),
        ).unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        selection.select_key_mods(Some(&catalog));
        let total = ModRow::Equipment(0);
        let physical = ModRow::Equipment(1);
        assert_eq!(
            selection.hidden_reason(physical),
            Some(HiddenModReason::RedundantMetric)
        );
        assert!(!selection.is_row_visible(physical));
        assert_eq!(
            selection.hidden_reason(ModRow::Modifier(0)),
            Some(HiddenModReason::ReflectedInEquipment)
        );
        assert_eq!(
            selection
                .rows()
                .filter(|&row| selection.row_selected(row))
                .collect::<Vec<_>>(),
            [total]
        );
        selection.set_all_filters(true);
        assert!(selection.all_filters_selected());
        let query = selection.query();
        assert_eq!(query.equipment.dps.min, Some(270.0));
        assert_eq!(query.equipment.aps.min, Some(1.8));
        assert!(query.equipment.pdps.is_empty());
        selection.set_all_filters(false);
        assert!(!selection.row_selected(total));
        assert!(!selection.edit_bounds(total, "310", "300"));
        assert!(selection.edit_bounds(total, "260.5", "340"));
        assert!(selection.row_selected(total));
        let bounds = RangeFilter {
            min: Some(260.5),
            max: Some(340.0),
        };
        assert_eq!(selection.query().equipment.dps, bounds);
        selection.show_hidden_mods = true;
        selection.set_row_selected(physical, true);
        selection.show_hidden_mods = false;
        assert!(selection.is_row_visible(physical));
        selection.preset = AppraisalPreset::BaseItem;
        assert!(selection.query().equipment.dps.is_empty());
        selection.preset = AppraisalPreset::Finished;
        assert_eq!(selection.query().equipment.dps, bounds);
    }

    #[test]
    fn direct_bound_edits_apply_to_each_row_and_empty_text_clears_overrides() {
        let (mut model, _) = ready_model();
        assert_eq!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        let first = ModRow::Modifier(0);
        let second = ModRow::Modifier(1);
        let pseudo = ModRow::Pseudo(0);
        assert!(selection.edit_bounds(first, " 70 ", ""));
        assert!(selection.edit_bounds(first, " 70 ", "90"));
        assert!(selection.edit_bounds(second, "14", ""));
        assert!(selection.edit_bounds(pseudo, "", "120"));
        assert!(!selection.edit_bounds(first, "100", "90"));
        assert!(!selection.edit_bounds(first, "70", "NaN"));
        assert!(!selection.edit_bounds(first, "-", "90"));
        assert_eq!(
            selection.bounds(first),
            ModBounds {
                min: Some(70.),
                max: Some(90.)
            }
        );
        assert_eq!(
            selection.bounds(second),
            ModBounds {
                min: Some(14.),
                max: None
            }
        );
        assert_eq!(
            selection.bounds(pseudo),
            ModBounds {
                min: None,
                max: Some(120.)
            }
        );
        assert!(selection.edit_bounds(first, "100", "125"));
        assert!(selection.edit_bounds(first, "", "125"));
        assert_eq!(
            selection.bounds(first),
            ModBounds {
                min: None,
                max: Some(125.)
            }
        );
        assert!(selection.edit_bounds(first, "", " "));
        assert_eq!(selection.bounds(first), ModBounds::default());
        assert!(
            selection
                .query()
                .stats
                .iter()
                .any(|stat| stat.min == Some(86.) && stat.max.is_none())
        );
    }

    #[test]
    fn roll_range_maps_displayed_values_to_clamped_ratios_and_rounded_values() {
        let integer = RollRange {
            min: 5.,
            max: 10.,
            current: 6.,
        };
        assert!((integer.ratio(integer.current) - 0.2).abs() < f64::EPSILON);
        assert!(integer.ratio(1.).abs() < f64::EPSILON);
        assert!((integer.ratio(12.) - 1.).abs() < f64::EPSILON);
        for (ratio, expected) in [(-1., 5.), (0.49, 7.), (0.51, 8.), (1.2, 10.)] {
            assert!((integer.value_at(ratio) - expected).abs() < f64::EPSILON);
        }
        let fractional = RollRange {
            min: -3.5,
            max: -1.,
            current: -2.,
        };
        assert!((fractional.ratio(fractional.current) - 0.6).abs() < f64::EPSILON);
        assert!((fractional.value_at(0.26) - (-2.9)).abs() < f64::EPSILON);
        assert!((fractional.value_at(-0.2) - (-3.5)).abs() < f64::EPSILON);
    }

    #[test]
    fn roll_slider_uses_matched_scalar_mods_with_a_valid_roll_range() {
        let (mut model, _) = ready_model();
        model.load_manual_clipboard(Ok(Some(ITEM.replace("+80", "+80(60-100)"))));
        let selection = model.item.as_mut().unwrap();
        let row = ModRow::Modifier(0);
        assert!(selection.roll_range(row).is_some());
        assert!(selection.roll_range(ModRow::Pseudo(0)).is_none());
        assert!(selection.roll_range(ModRow::Modifier(1)).is_none());
        selection.item.modifiers[0].values.push(1.);
        assert!(selection.roll_range(row).is_none());
        assert!(!selection.set_roll_bound(row, Some(0.5)));
        assert_eq!(selection.item.modifiers[0].values.pop(), Some(1.));
        selection.item.modifiers[0].roll_max = Some(60.);
        assert!(selection.roll_range(row).is_none());
        selection.item.modifiers[0].roll_max = Some(100.);
        selection.item.modifiers[0].stat_id = None;
        selection.item.modifiers[0].ambiguous_stat_ids.clear();
        assert!(selection.roll_range(row).is_none());
    }

    #[test]
    fn roll_slider_updates_selection_and_query_in_the_displayed_direction() {
        let (mut model, jobs) = ready_model();
        model.load_manual_clipboard(Ok(Some(ITEM.replace("+80", "+80(60-100)"))));
        let selection = model.item.as_mut().unwrap();
        let row = ModRow::Modifier(0);
        selection.set_row_selected(row, false);
        selection.set_row_selected(ModRow::Modifier(1), false);
        assert!(selection.set_roll_bound(row, Some(0.75)));
        assert!(selection.row_selected(row));
        assert_eq!(selection.bounds(row).min, Some(90.));
        assert!(!selection.set_roll_bound(row, Some(0.75)));
        let id = selection.item.modifiers[0].stat_id.clone().unwrap();
        let stat = |selection: &ItemSelection| {
            selection
                .query()
                .stats
                .into_iter()
                .find(|stat| stat.stat_id == id)
                .unwrap()
        };
        assert_eq!(stat(selection).min, Some(90.));
        assert!(selection.set_roll_bound(row, None));
        assert_eq!(selection.bounds(row), ModBounds::default());
        assert!(selection.row_selected(row));
        assert_eq!(stat(selection).min, Some(72.));

        selection.item.modifiers[0].negated = true;
        assert!(selection.edit_bounds(row, "", "85.5"));
        assert!(selection.set_roll_bound(row, Some(1.2)));
        assert_eq!(
            selection.bounds(row),
            ModBounds {
                min: Some(85.),
                max: Some(85.5)
            }
        );
        assert!(selection.set_roll_bound(row, Some(0.5)));
        assert_eq!(
            (stat(selection).min, stat(selection).max),
            (Some(-85.5), Some(-80.))
        );
        assert!(selection.set_roll_bound(row, None));
        assert_eq!(selection.bounds(row).max, Some(85.5));
        assert_eq!(
            (stat(selection).min, stat(selection).max),
            (Some(-85.5), None)
        );
        assert!(selection.set_roll_bound(row, Some(0.5)));
        selection.set_row_selected(row, false);
        assert!(selection.set_roll_bound(row, None));
        assert!(!selection.row_selected(row));
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn automatic_maximum_can_be_edited_clamped_and_restored() {
        let mut selection = damage_taken_selection();
        let row = ModRow::Modifier(0);
        let range = |selection: &ItemSelection| {
            let query = selection.query();
            let stat = query
                .stats
                .iter()
                .find(|stat| stat.stat_id == "explicit.stat_3853018505")
                .unwrap();
            (stat.min, stat.max)
        };
        assert_eq!(range(&selection), (None, Some(46.2)));
        assert!(selection.edit_bounds(row, "", "44"));
        assert_eq!(range(&selection), (None, Some(44.)));
        assert!(selection.edit_bounds(row, "48", ""));
        assert_eq!(range(&selection), (Some(48.), Some(48.)));
        assert!(selection.edit_bounds(row, "", ""));
        assert_eq!(range(&selection), (None, Some(46.2)));
    }

    #[test]
    fn maximum_roll_slider_edits_and_resets_the_upper_bound() {
        let mut selection = damage_taken_selection();
        let row = ModRow::Modifier(0);
        let range = selection.roll_range(row).unwrap();
        selection.set_row_selected(row, false);
        assert!((selection.roll_search_min(row, range) - 40.).abs() < f64::EPSILON);
        assert!((selection.roll_search_max(row, range) - 46.2).abs() < f64::EPSILON);
        assert!(selection.set_roll_bound(row, Some(0.4)));
        assert!(selection.row_selected(row));
        assert_eq!(selection.bounds(row).min, None);
        assert_eq!(selection.bounds(row).max, Some(44.));

        assert!(selection.edit_bounds(row, "43.5", "44"));
        assert!(!selection.set_roll_bound(row, Some(0.)));
        assert!(selection.set_roll_bound(row, Some(0.7)));
        assert!(selection.set_roll_bound(row, Some(0.)));
        assert_eq!(selection.bounds(row).max, Some(44.));

        // A right click sends no ratio and clears only the active bound.
        assert!(selection.set_roll_bound(row, None));
        assert_eq!(selection.bounds(row).min, Some(43.5));
        assert_eq!(selection.bounds(row).max, None);
        assert!((selection.roll_search_max(row, range) - 46.2).abs() < f64::EPSILON);
    }

    fn damage_taken_selection() -> ItemSelection {
        use faustx_data::{LocalizedText, StatEntry};

        let catalog = Catalog {
            stats: vec![StatEntry {
                game: GameVersion::Poe1,
                stat_id: "explicit.stat_3853018505".into(),
                template: LocalizedText::new("", "#% increased Physical Damage taken"),
                kind: StatKind::Explicit,
                local_categories: Vec::new(),
            }],
            ..Catalog::default()
        };
        let text = "Item Class: Helmets\nRarity: Unique\nAbyssus\nEzomyte Burgonet\n--------\n42(40-50)% increased Physical Damage taken";
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        selection.set_row_selected(ModRow::Modifier(0), true);
        selection
    }

    #[test]
    fn individual_mod_and_pseudo_bounds_reach_the_trade_query() {
        let (mut model, _) = ready_model();
        assert_eq!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        let id = selection.item.modifiers[0].stat_id.clone().unwrap();
        let pseudo_id = selection.item.pseudos[0].stat_id.clone();
        selection.options.listed_within = faustx_core::ListedWithin::OneWeek;
        assert!(selection.set_bounds(
            ModRow::Modifier(0),
            ModBounds {
                min: Some(70.0),
                max: Some(90.0)
            }
        ));
        assert!(selection.set_bounds(
            ModRow::Pseudo(0),
            ModBounds {
                min: Some(95.0),
                max: Some(120.0)
            }
        ));
        selection.mods[1] = true;
        let query = selection.query();
        assert_eq!(query.listed_within, faustx_core::ListedWithin::OneWeek);
        assert!(query.stats.contains(&faustx_core::StatFilter {
            stat_id: id.clone(),
            alternate_stat_ids: Vec::new(),
            min: Some(88.0),
            max: Some(110.0),
        }));
        assert!(query.stats.contains(&faustx_core::StatFilter {
            stat_id: pseudo_id,
            alternate_stat_ids: Vec::new(),
            min: Some(95.0),
            max: Some(120.0),
        }));
        assert!(!selection.set_bounds(
            ModRow::Modifier(0),
            ModBounds {
                min: Some(100.0),
                max: Some(90.0)
            }
        ));
        assert!(selection.set_bounds(ModRow::Modifier(0), ModBounds::default()));
        assert!(selection.query().stats.contains(&faustx_core::StatFilter {
            stat_id: id,
            alternate_stat_ids: Vec::new(),
            min: Some(90.0),
            max: None,
        }));
    }

    #[test]
    fn duplicate_mods_are_selectable_and_keep_bounds_after_dictionary_refresh() {
        const TEXT: &str = include_str!("../../faustx-core/tests/fixtures/abyss_jewel_ja.txt");
        let catalog = Catalog::read_json(
            &include_bytes!("../../faustx-core/tests/fixtures/duplicate_mod_catalog.json")[..],
        )
        .unwrap();
        let mut initial = catalog.clone();
        initial
            .stats
            .retain(|stat| stat.stat_id != "explicit.stat_1330109706");
        let text = TEXT.replace(
            "毎秒17(17-20)のエナジーシールドを自動回復する",
            "毎秒17(17-20)のエナジーシールドを自動回復する\n毎秒20(17-20)のエナジーシールドを自動回復する",
        );
        let (mut model, _) = ready_model();
        model.dictionary = Some(CoreService::new(initial).dictionary());
        assert_eq!(
            model.parse_clipboard(text.clone(), Some(GameVersion::Poe1), false),
            ClipboardLoad::New
        );
        let selection = model.item.as_mut().unwrap();
        selection.set_all_filters(true);
        assert!(selection.edit_bounds(ModRow::Modifier(1), "17", "19"));
        assert!(selection.edit_bounds(ModRow::Modifier(2), "18", "20"));
        let refreshed = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert!(selection.refresh_item(refreshed, Some(&catalog), true));
        assert!(selection.all_filters_selected());
        assert_eq!(selection.bounds(ModRow::Modifier(1)).max, Some(19.0));
        assert!(selection.edit_bounds(ModRow::Modifier(1), "18", "19"));
        assert!(selection.query().stats.contains(&faustx_core::StatFilter {
            stat_id: "explicit.stat_1330109706".into(),
            alternate_stat_ids: vec!["explicit.stat_2561836520".into()],
            min: Some(36.0),
            max: Some(39.0),
        }));
    }

    #[test]
    fn divine_life_flask_rows_are_selectable_and_invert_edited_bounds() {
        const JA: &str = include_str!("../../faustx-core/tests/fixtures/divine_life_flask_ja.txt");
        const EN: &str = include_str!("../../faustx-core/tests/fixtures/divine_life_flask_en.txt");
        const RATE: &str = "explicit.stat_173226756";
        let catalog = Catalog::read_json(
            &include_bytes!("../../faustx-core/tests/fixtures/divine_life_flask_catalog.json")[..],
        )
        .unwrap();
        let (mut model, _) = ready_model();
        model.dictionary = Some(CoreService::new(catalog).dictionary());
        for (text, base) in [(JA, "神々しいライフフラスコ"), (EN, "Divine Life Flask")] {
            assert_eq!(
                model.parse_clipboard(text.into(), Some(GameVersion::Poe1), false),
                ClipboardLoad::New,
            );
            let selection = model.item.as_mut().unwrap();
            assert_eq!(selection.item.base_type, base);
            assert_eq!(selection.selectable_filter_count(), 3);
            selection.set_all_filters(true);
            assert_eq!(selection.mods, [true, true, true]);
            let rate = ModRow::Modifier(1);
            assert!(selection.item.modifiers[1].negated);
            let expected = |min, max| faustx_core::StatFilter {
                stat_id: RATE.into(),
                alternate_stat_ids: Vec::new(),
                min,
                max,
            };
            assert_eq!(selection.bounds(rate), ModBounds::default());
            assert!(
                selection
                    .query()
                    .stats
                    .contains(&expected(None, Some(-29.7)))
            );
            assert!(selection.edit_bounds(rate, "30", "35"));
            assert!(
                selection
                    .query()
                    .stats
                    .contains(&expected(Some(-35.0), Some(-30.0)))
            );
            assert!(selection.edit_bounds(rate, "", "35"));
            assert!(
                selection
                    .query()
                    .stats
                    .contains(&expected(Some(-35.0), None))
            );
            assert!(selection.edit_bounds(rate, "30", ""));
            assert!(
                selection
                    .query()
                    .stats
                    .contains(&expected(None, Some(-30.0)))
            );
            assert!(selection.edit_bounds(rate, "", ""));
            assert!(
                selection
                    .query()
                    .stats
                    .contains(&expected(None, Some(-29.7)))
            );
        }

        let text = format!("{EN}\n--------\n50% increased Recovery rate");
        assert_eq!(
            model.parse_clipboard(text, Some(GameVersion::Poe1), false),
            ClipboardLoad::New,
        );
        let selection = model.item.as_mut().unwrap();
        selection.set_all_filters(true);
        assert!(selection.edit_bounds(ModRow::Modifier(1), "30", "35"));
        assert!(selection.query().stats.contains(&faustx_core::StatFilter {
            stat_id: RATE.into(),
            alternate_stat_ids: Vec::new(),
            min: Some(10.0),
            max: Some(20.0),
        }));
    }

    #[test]
    fn appraisal_presets_preserve_mod_bounds_and_apply_scope_and_influence() {
        let (mut model, jobs) = ready_model();
        let text = format!("{ITEM}\n--------\nShaper Item\nElder Item");
        assert_eq!(model.parse_clipboard(text, None, false), ClipboardLoad::New);
        let catalog = Catalog::builtin_seed();
        let selection = model.item.as_mut().unwrap();
        let bounds = ModBounds {
            min: Some(70.0),
            max: Some(90.0),
        };
        assert!(selection.set_bounds(ModRow::Modifier(0), bounds));
        selection.pseudos[0] = true;
        selection.options.min_item_level = Some(84);
        selection.influences[1] = true;
        let finished = selection.query();
        assert_eq!(
            finished.to_official_payload(&catalog)["query"]["type"],
            "Two-Stone Ring"
        );
        assert_eq!(finished.influences, [faustx_core::Influence::Elder]);
        assert_eq!(finished.stats.len(), 2);

        selection.preset = AppraisalPreset::BaseItem;
        selection.scope_base = false;
        selection.price_currency = Some("divine".into());
        model.search_prices();
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a price search");
        };
        assert!(search.query.stats.is_empty());
        assert!(search.query.rarity.is_none());
        assert_eq!(search.query.min_item_level, Some(84));
        assert_eq!(search.query.influences, [faustx_core::Influence::Elder]);
        let payload = search.query.to_official_payload(&catalog);
        assert!(payload["query"].get("type").is_none());
        assert_eq!(
            payload["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "accessory.ring"
        );
        assert_eq!(
            payload["query"]["filters"]["trade_filters"]["filters"]["price"]["option"],
            "divine"
        );

        let selection = model.item.as_mut().unwrap();
        selection.preset = AppraisalPreset::Finished;
        assert_eq!(selection.bounds(ModRow::Modifier(0)), bounds);
        assert_eq!(selection.query().stats, finished.stats);
    }

    #[test]
    fn base_item_preset_uses_english_base_instead_of_the_unique_name() {
        let catalog = Catalog::builtin_seed();
        let item = parse_item_text(
            "アイテムクラス: ベルト\nレアリティ：ユニーク\nヘッドハンター\n革のベルト",
            &catalog,
            Some(GameVersion::Poe1),
        )
        .unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        assert_eq!(
            selection.query().to_official_payload(&catalog)["query"]["name"],
            "Headhunter"
        );
        selection.preset = AppraisalPreset::BaseItem;
        let query = selection.query().to_official_payload(&catalog);
        assert_eq!(query["query"]["type"], "Leather Belt");
        assert!(query["query"].get("name").is_none());
        assert!(
            query["query"]["filters"]["type_filters"]["filters"]
                .get("rarity")
                .is_none()
        );
    }

    #[test]
    fn restores_the_primary_dual_currency_for_the_copied_items_game() {
        let (mut model, _) = ready_model();
        let catalog = Catalog::builtin_seed();
        for (game, saved, restored) in [
            (GameVersion::Poe1, "exalted_divine", "chaos_divine"),
            (GameVersion::Poe2, "chaos_divine", "exalted_divine"),
            (GameVersion::Poe1, "chaos_divine", "chaos_divine"),
            (GameVersion::Poe2, "exalted_divine", "exalted_divine"),
        ] {
            model.settings.saved_price_currency = Some(saved.into());
            model.set_item(Some(parse_item_text(ITEM, &catalog, Some(game)).unwrap()));
            let selection = model.item.as_ref().unwrap();
            assert_eq!(selection.price_currency.as_deref(), Some(restored));
            assert_eq!(
                selection.query().to_official_payload(&catalog)["query"]["filters"]["trade_filters"]
                    ["filters"]["price"]["option"],
                restored
            );
        }
    }

    #[test]
    fn price_range_blocks_invalid_searches_and_resets_for_new_items() {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.parse_clipboard(ITEM.into(), None, false),
            ClipboardLoad::New
        );
        assert!(model.settings.remember_trade_filters);
        model.update_trade_filters(|item| {
            item.price_currency = Some("divine".into());
            assert!(item.edit_price_range("0", "5.5"));
        });
        for (min, max) in [
            ("-1", "5"),
            ("1", "-2"),
            ("7", "5"),
            ("NaN", ""),
            ("", "inf"),
            ("未確定", ""),
        ] {
            assert!(!model.item.as_mut().unwrap().edit_price_range(min, max));
            model.search_prices();
            assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));
        }
        let item = model.item.as_mut().unwrap();
        assert!(item.edit_price_range("", "5.5"));
        assert_eq!(
            item.query().price_range,
            RangeFilter {
                min: None,
                max: Some(5.5)
            }
        );
        assert!(item.edit_price_range("0", "5.5"));
        model.search_prices();
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a price search");
        };
        assert_eq!(
            search.query.price_range,
            RangeFilter {
                min: Some(0.0),
                max: Some(5.5)
            }
        );
        assert_eq!(
            model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Eye"), None, false),
            ClipboardLoad::New
        );
        let item = model.item.as_ref().unwrap();
        assert_eq!(item.price_range_texts, ["", ""]);
        assert!(!item.invalid_price_range());
        assert!(item.query().price_range.is_empty());
        assert_eq!(item.price_currency.as_deref(), Some("divine"));
    }

    #[test]
    fn fractured_state_defaults_to_the_item_and_can_be_changed_in_either_preset() {
        let catalog = Catalog::builtin_seed();
        let item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(
            ItemSelection::new(item.clone(), None).query().fractured,
            FracturedFilter::Any
        );
        let mut item = item;
        item.flags.fractured = true;
        let mut selection = ItemSelection::new(item, None);
        assert_eq!(selection.query().fractured, FracturedFilter::Yes);
        for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
            selection.preset = preset;
            for value in [
                FracturedFilter::No,
                FracturedFilter::Any,
                FracturedFilter::Yes,
            ] {
                selection.options.fractured = value;
                assert_eq!(selection.query().fractured, value);
            }
        }
    }

    #[test]
    fn empty_affix_minimums_are_optional_for_magic_and_rare_items_in_either_preset() {
        let catalog = Catalog::builtin_seed();
        let mut item = parse_item_text(ITEM, &catalog, Some(GameVersion::Poe1)).unwrap();
        for rarity in [ItemRarity::Normal, ItemRarity::Magic, ItemRarity::Rare] {
            item.rarity = rarity;
            let mut selection = ItemSelection::new(item.clone(), None);
            let available = matches!(rarity, ItemRarity::Magic | ItemRarity::Rare);
            for filter in [MinimumFilter::EmptyPrefixes, MinimumFilter::EmptySuffixes] {
                assert_eq!(selection.minimum_text(filter), available.then_some("1"));
                assert_eq!(filter.minimum(&selection.options), None);
            }
            if !available {
                continue;
            }
            for preset in [AppraisalPreset::Finished, AppraisalPreset::BaseItem] {
                selection.preset = preset;
                selection.set_minimum_enabled(MinimumFilter::EmptyPrefixes, true);
                selection.set_minimum_enabled(MinimumFilter::EmptySuffixes, true);
                let query = selection.query();
                assert_eq!(query.min_empty_prefixes, Some(1));
                assert_eq!(query.min_empty_suffixes, Some(1));
                selection.set_minimum_enabled(MinimumFilter::EmptyPrefixes, false);
                selection.set_minimum_enabled(MinimumFilter::EmptySuffixes, false);
                let query = selection.query();
                assert_eq!(query.min_empty_prefixes, None);
                assert_eq!(query.min_empty_suffixes, None);
            }
        }
    }

    #[test]
    fn listing_display_preferences_survive_new_items_and_restarts() -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let (mut model, _) = ready_model();
        model.data_dir = Some(directory.0.clone());

        model.set_grouped_listings(false);
        let (saved, warning) = Settings::load(Some(&directory.0));
        assert!(warning.is_none());
        assert!(!saved.grouped_listings);
        assert!(saved.unique_seller_listings);

        model.set_unique_seller_listings(false);
        assert_eq!(
            model.parse_clipboard(ITEM.into(), None, false),
            ClipboardLoad::New
        );
        assert!(!model.settings.grouped_listings);
        assert!(!model.settings.unique_seller_listings);
        let restarted = Model::new(None, Some(directory.0.clone()));
        assert!(!restarted.settings.grouped_listings);
        assert!(!restarted.settings.unique_seller_listings);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.0.join("settings.json"))?)?;
        assert_eq!(json["schema_version"], 1);
        Ok(())
    }

    #[test]
    fn listing_filters_persist_across_items_and_restarts_only_when_enabled() -> std::io::Result<()>
    {
        use faustx_core::{CorruptedFilter, ListedWithin, TradeStatus};

        let directory = crate::settings::tests::TestDirectory::new()?;
        let (mut model, _) = ready_model();
        model.data_dir = Some(directory.0.clone());
        assert_eq!(
            model.parse_clipboard(ITEM.into(), None, false),
            ClipboardLoad::New
        );
        model.update_trade_filters(|item| {
            item.options.status = TradeStatus::Instant;
            item.options.listed_within = ListedWithin::TwoWeeks;
            item.options.corrupted = CorruptedFilter::No;
            item.options.min_item_level = Some(84);
            item.price_currency = Some("exalted".into());
            item.margin = 15;
        });
        model.persist_settings();
        assert_eq!(
            model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Eye"), None, false),
            ClipboardLoad::New
        );
        let selection = model.item.unwrap();
        assert_eq!(selection.options.min_item_level, None);
        assert_eq!(selection.options.corrupted, CorruptedFilter::Any);
        let mut restored = Model::new(None, Some(directory.0.clone()));
        restored.set_item(Some(selection.item.clone()));
        let item = restored.item.as_ref().unwrap();
        assert_eq!(item.options.status, TradeStatus::Instant);
        assert_eq!(item.options.listed_within, ListedWithin::TwoWeeks);
        assert_eq!(item.options.corrupted, CorruptedFilter::Any);
        assert_eq!(item.price_currency.as_deref(), Some("exalted"));
        assert_eq!(item.margin, 15);

        restored.remember_trade_filters(false);
        restored.update_trade_filters(|item| item.margin = 20);
        restored.persist_settings();
        let mut disabled = Model::new(None, Some(directory.0.clone()));
        disabled.set_item(Some(selection.item));
        let item = disabled.item.unwrap();
        assert!(!disabled.settings.remember_trade_filters);
        assert_eq!(disabled.settings.saved_mod_margin, 15);
        assert_eq!(item.options, QueryOptions::default());
        assert_eq!(item.price_currency, None);
        assert_eq!(item.margin, 10);
        Ok(())
    }

    #[test]
    fn hotkey_searches_confirmed_items_and_maps_once() {
        for (copy, game) in [
            (
                "Rarity: Unique\nHeadhunter\nLeather Belt\n--------\n+80 to maximum Life",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Divination Cards\nRarity: Divination Card\nThe Doctor",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Skill Gems\nRarity: Gem\nFireball",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Maps\nRarity: Rare\nGrim Coast\nBeach Map\n--------\n+80 to maximum Life",
                GameVersion::Poe1,
            ),
            (
                "Item Class: Waystones\nRarity: Rare\nGrim Trail\nWaystone (Tier 12)\n--------\n+80 to maximum Life",
                GameVersion::Poe2,
            ),
        ] {
            let (mut model, jobs) = ready_model();
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(copy.into())), Some(game)),
                ClipboardLoad::New
            );
            let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
                unreachable!("expected Trade before a reference lookup");
            };
            assert_eq!(search.query.game, game);
            let item = model.item.as_ref().unwrap();
            let expects_reference = item.item.rarity != ItemRarity::Rare;
            if copy.contains("maximum Life") {
                assert!(
                    item.item
                        .modifiers
                        .iter()
                        .any(faustx_core::ParsedModifier::is_matched)
                );
            }
            assert!(item.rows().all(|row| !item.row_selected(row)));
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(copy.replace('\n', "\r\n"))), Some(game)),
                ClipboardLoad::Same
            );
            assert!(jobs.try_recv().is_err());
            model.receive(Event::Complete(Ok(Output::Prices(Box::new(
                PricesOutput {
                    search,
                    prices: empty_result(),
                    history: vec![],
                    history_warning: None,
                },
            )))));
            assert!(model.prices.is_some());
            if expects_reference {
                assert!(
                    matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: false })
                    if market.game == game && item.raw_text == copy)
                );
                let trade_status = model.status.ja.clone();
                model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
                    ReferenceError::Unavailable,
                )))));
                assert!(model.prices.is_some());
                assert!(model.reference_price.is_none());
                assert_eq!(model.status.ja, trade_status);
            }
            assert!(jobs.try_recv().is_err());
        }
    }

    #[test]
    fn currency_reads_reference_price_and_allows_manual_trade_search() {
        let copy = "Rarity: Currency\nChaos Orb";
        for automatic in [true, false] {
            let (mut model, jobs) = ready_model();
            if automatic {
                model.defer_trade_searches(60);
                assert_eq!(
                    model.apply_hotkey_copy(Ok(Some(copy.into())), None),
                    ClipboardLoad::New
                );
            } else {
                model.settings.auto_search_on_hotkey = false;
                model.load_manual_clipboard(Ok(Some(copy.into())));
            }
            assert!(
                matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: false })
                if market == model.market && item.raw_text == copy)
            );
            assert!(jobs.try_recv().is_err());
            model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
                ReferenceError::Unavailable,
            )))));
            assert!(model.reference_price.is_none());
            model.trade_retry_at = None;
            model.search_prices();
            assert!(matches!(jobs.try_recv(), Ok(Job::Prices(search, _))
                if search.title == "カオスオーブ / Chaos Orb"));
        }
    }

    #[test]
    fn normal_hotkey_searches_only_with_usable_filters() {
        use faustx_data::{ItemEntry, ItemKind, LocalizedText, StatEntry};
        let mut catalog = Catalog::builtin_seed();
        catalog.items.push(ItemEntry {
            game: GameVersion::Poe1,
            id: "Medium Cluster Jewel".into(),
            kind: ItemKind::BaseType,
            category: "jewel".into(),
            name: LocalizedText::new("ミディアムクラスタージュエル", "Medium Cluster Jewel"),
            base_type: None,
            aliases: vec![],
            discriminator: None,
            trade_type: None,
        });
        catalog.stats.push(StatEntry {
            game: GameVersion::Poe1,
            stat_id: "enchant.stat_3086156145".into(),
            template: LocalizedText::new("パッシブスキルを#個追加する", "Adds # Passive Skills"),
            kind: StatKind::Enchant,
            local_categories: vec![],
        });
        let dictionary = CoreService::new(catalog).dictionary();
        let text = "アイテムクラス: ジュエル\nレアリティ: ノーマル\nミディアムクラスタージュエル\n\n--------\nアイテムレベル: 72\n\n--------\nパッシブスキルを4個追加する (enchant)\n(追加されたパッシブスキルは他のジュエルの範囲内にあるとみなされることはない) (enchant)\n(追加されたパッシブスキルは別途明記されない限り通常パッシブである) (enchant)\nジュエルソケット1個がパッシブスキルに追加される (enchant)\n追加される通常パッシブスキルは付与: フラスコによるライフ回復量が10%増加する (enchant)\n追加される通常パッシブスキルは付与: フラスコによるマナ回復量が10%増加する (enchant)\n(特殊パッシブ、マスタリー、キーストーン、ジュエルソケット以外のパッシブスキルを通常パッシブという) (enchant)\n\n--------\nパッシブツリーで割り当てられたラージ、ミディアムジュエルソケットにはめる。追加されたパッシブは他の半径を持つジュエルと相互作用しない。右クリックしてソケットから取り外すことができる。";

        let (mut model, jobs) = ready_model();
        model.dictionary = Some(dictionary.clone());
        model.settings.auto_search_rare_on_hotkey = false;
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(text.into())), Some(GameVersion::Poe1)),
            ClipboardLoad::New
        );
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected prices");
        };
        assert_eq!(search.query.rarity, Some(ItemRarity::Normal));
        assert_eq!(
            search.query.item_identity.as_deref(),
            Some("Medium Cluster Jewel")
        );

        let (mut model, jobs) = ready_model();
        model.dictionary = Some(dictionary);
        model.settings.auto_search_on_hotkey = false;
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(text.into())), Some(GameVersion::Poe1)),
            ClipboardLoad::New
        );
        assert!(jobs.try_recv().is_err());

        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(
                Ok(Some("Rarity: Normal\nUncatalogued Ring".into())),
                Some(GameVersion::Poe1),
            ),
            ClipboardLoad::New
        );
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Prices(search, _)) if search.query.base_type.as_deref() == Some("Uncatalogued Ring")
        ));

        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(
                Ok(Some("レアリティ: ノーマル\n未知の指輪".into())),
                Some(GameVersion::Poe1),
            ),
            ClipboardLoad::New
        );
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn rare_hotkey_submits_the_default_pseudo_query_once() {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), Some(GameVersion::Poe1)),
            ClipboardLoad::New
        );
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a price search");
        };
        assert_eq!(search.query.stats.len(), 1);
        assert_eq!(search.query.stats[0].stat_id, "pseudo.pseudo_total_life");
        assert_eq!(search.query.stats[0].min, Some(90.0));
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
            ClipboardLoad::Same
        );
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn manual_copy_disabled_auto_search_and_rate_limit_skip_the_worker() {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.parse_clipboard(ITEM.into(), None, false),
            ClipboardLoad::New
        );
        assert!(
            model
                .item
                .as_ref()
                .unwrap()
                .pseudos
                .iter()
                .any(|&selected| selected)
        );
        model.settings.auto_search_rare_on_hotkey = false;
        model.apply_hotkey_copy(Ok(Some(ITEM.replace("Storm Coil", "Storm Loop"))), None);
        assert!(
            model
                .item
                .as_ref()
                .unwrap()
                .pseudos
                .iter()
                .any(|&selected| selected)
        );
        model.settings.auto_search_on_hotkey = false;
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some("Rarity: Currency\nDivine Orb".into())), None),
            ClipboardLoad::New
        );
        model.settings.auto_search_on_hotkey = true;
        model.settings.auto_search_rare_on_hotkey = true;
        model.defer_trade_searches(60);
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
            ClipboardLoad::New
        );
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn hotkey_with_selection_disabled_requires_a_resolved_base() {
        let (mut model, jobs) = ready_model();
        model.settings.auto_select_key_mods = false;
        let unknown = "アイテムクラス: ベルト\nレアリティ: マジック\n未知のベルト";
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(unknown.into())), None),
            ClipboardLoad::New
        );
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
            ClipboardLoad::New
        );
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Prices(search, _)) if search.query.stats.is_empty()
            && (search.query.item_identity.is_some() || search.query.base_type.is_some()))
        );
    }

    #[test]
    fn magic_hotkey_can_search_an_unresolved_base_by_key_mods() {
        let (mut model, jobs) = ready_model();
        let text =
            "アイテムクラス: ベルト\nレアリティ: マジック\n未知のベルト\n--------\n最大ライフ +70";
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(text.into())), None),
            ClipboardLoad::New
        );
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(search, _)) if
            search.query.rarity == Some(ItemRarity::Magic) && search.query.item_identity.is_none()
            && search.query.stats.first().is_some_and(|stat| stat.stat_id == "pseudo.pseudo_total_life")));
    }

    #[test]
    fn continuous_appraisal_keeps_only_the_latest_search_and_stops_on_rate_limit() {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
            ClipboardLoad::New
        );
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("hotkey dispatched a different job");
        };
        model.prices = Some(empty_result());
        model.external_search = Some(search.clone());
        model.reference_price = Some(Err(ReferenceError::Unavailable));
        for name in ["Divine Orb", "Exalted Orb"] {
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(format!("Rarity: Currency\n{name}"))), None),
                ClipboardLoad::New
            );
        }
        assert_eq!(model.item.as_ref().unwrap().item.name, "Exalted Orb");
        assert!(model.prices.is_none());
        assert!(model.external_search.is_none());
        assert!(model.reference_price.is_none());
        assert!(jobs.try_recv().is_err());
        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search,
                prices: empty_result(),
                history: vec![],
                history_warning: None,
            },
        )))));
        assert!(model.prices.is_none());
        assert!(
            matches!(jobs.try_recv(), Ok(Job::ReferencePrice { item, force_refresh: false, .. }) if item.name == "Exalted Orb")
        );
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None);
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.apply_hotkey_copy(Ok(Some(ITEM.replace("Storm Coil", "Storm Ring"))), None);
        model.receive(Event::Complete(Err(JobError::RateLimit(60))));
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None);
        assert!(jobs.try_recv().is_err());
        assert!(!model.appraisal_requests.trade);
    }

    #[test]
    fn manual_copy_queues_reference_lookup_for_unidentified_unique() {
        let (mut model, jobs) = ready_model();
        let text = "Item Class: Belts\nRarity: Unique\nHeavy Belt\n--------\nUnidentified";
        model.load_manual_clipboard(Ok(Some(text.into())));
        let Job::ReferencePrice {
            market,
            item,
            force_refresh: false,
        } = jobs.try_recv().unwrap()
        else {
            unreachable!("expected reference lookup");
        };
        assert_eq!(market, model.market);
        assert!(item.is_unidentified_unique());
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Ok(
            ReferencePriceResult::Unidentified {
                unidentified_candidates: vec![faustx_core::UnidentifiedCandidate {
                    name: faustx_core::LocalizedText::new("候補", "Candidate"),
                    price: None,
                }],
            },
        )))));
        assert!(matches!(
            model.reference_price,
            Some(Ok(ReferencePriceResult::Unidentified { .. }))
        ));
    }

    #[test]
    fn discards_reference_price_completion_for_a_previous_item() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        model.search_reference_price();
        let Job::ReferencePrice {
            market,
            item,
            force_refresh: false,
        } = jobs.try_recv().unwrap()
        else {
            unreachable!("reference job");
        };
        assert_eq!(market, model.market);
        assert_eq!(item.raw_text, ITEM);
        assert_ne!(
            model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Ring"), None, false),
            ClipboardLoad::Ignored
        );
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert!(model.reference_price.is_none());
        model.search_reference_price();
        assert!(matches!(jobs.try_recv(), Ok(Job::ReferencePrice { .. })));
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert_eq!(
            model.reference_price,
            Some(Err(ReferenceError::Unavailable))
        );
    }

    #[test]
    fn refresh_reference_price_forces_revalidation_and_keeps_the_displayed_quote() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        let price = serde_json::from_value(serde_json::json!({
            "name": "Storm Coil", "source": "poe_ninja",
            "base_amount": 20.0, "base_currency": "Chaos Orb", "fetched_at_unix_secs": 1000,
        }))
        .unwrap();
        let result = Some(Ok(ReferencePriceResult::Quote(price)));
        model.reference_price.clone_from(&result);

        model.refresh_reference_price();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: true })
            if market == model.market && item.raw_text == ITEM)
        );
        assert_eq!(model.reference_price, result);

        model.receive(Event::Complete(Ok(Output::ReferencePrice(
            result.clone().unwrap(),
        ))));
        model.search_reference_price();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::ReferencePrice {
                force_refresh: true,
                ..
            })
        ));
        assert_eq!(model.reference_price, result);
    }

    #[test]
    fn leagues_preserve_order_and_selection() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        assert_eq!(model.available_leagues(), ["Standard"]);
        model.update_leagues(
            game,
            ["Current", "Current", "", "HC SSF Current"].map(str::to_owned),
        );
        assert_eq!(model.available_leagues(), ["Current", "Standard"]);
        model.pending_result = Some(PendingResult::Price);
        model.select_league("Standard".into());
        model.select_league("HC SSF Current".into());
        assert_eq!(model.market.league, "Standard");
        assert!(model.pending_result == Some(PendingResult::Price));
        model.select_league("Current".into());
        assert_eq!(model.market.league, "Current");
        assert!(model.pending_result.is_none());
    }

    #[test]
    fn observed_exchange_leagues_are_public_fallback_candidates() {
        let (mut model, _) = ready_model();
        let market = model.market.clone();
        model.apply(Output::WatchedRates(crate::worker::WatchedRatesOutput {
            market,
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: [
                "Current",
                "Hardcore",
                "HC Solo Self-Found",
                "Other (PL88398)",
            ]
            .map(str::to_owned)
            .into(),
        }));
        let leagues = model.available_leagues();
        assert!(leagues.iter().any(|league| league == "Current"));
        assert!(leagues.iter().any(|league| league == "Hardcore"));
        assert!(!leagues.iter().any(|league| league.contains("PL88398")));
        assert!(!leagues.iter().any(|league| league == "HC Solo Self-Found"));
    }

    #[test]
    fn observed_exchange_leagues_do_not_extend_official_candidates() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        model.apply(Output::Leagues(
            game,
            ["Current", "Standard", "Official (PL12345)"]
                .map(str::to_owned)
                .to_vec(),
        ));
        model.apply(Output::WatchedRates(crate::worker::WatchedRatesOutput {
            market: model.market.clone(),
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: ["Event", "Other (PL88398)"].map(str::to_owned).into(),
        }));
        assert_eq!(
            model.available_leagues(),
            ["Current", "Standard", "Official (PL12345)"]
        );
    }

    #[test]
    fn watched_currency_pairs_save_immediately_and_stay_separate_per_game() -> std::io::Result<()> {
        use crate::settings::{MajorCurrency, WatchedCurrencyRate};

        let directory = crate::settings::tests::TestDirectory::new()?;
        let (mut model, jobs) = ready_model();
        model.data_dir = Some(directory.0.clone());
        let pair = WatchedCurrencyRate {
            from_id: "divine".into(),
            to: MajorCurrency::Base,
        };
        assert_eq!(
            model.add_watched_rate(WatchedCurrencyRate {
                from_id: "chaos".into(),
                to: MajorCurrency::Base
            }),
            Err(WatchPairError::SameCurrency)
        );
        assert_eq!(
            model.add_watched_rate(WatchedCurrencyRate {
                from_id: "divine".into(),
                to: MajorCurrency::Divine
            }),
            Err(WatchPairError::SameCurrency)
        );
        assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
        assert_eq!(
            model.add_watched_rate(pair.clone()),
            Err(WatchPairError::Duplicate)
        );
        assert!(
            matches!(jobs.try_recv(), Ok(Job::WatchedRates { market, currency_ids, force_sync: false })
            if market.game == GameVersion::Poe1 && currency_ids == ["divine".into()].into())
        );
        assert_eq!(
            Settings::load(Some(&directory.0)).0.watched_currency_rates["poe1"].as_slice(),
            std::slice::from_ref(&pair)
        );

        let poe1 = model.market.clone();
        model.switch_game(GameVersion::Poe2);
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Catalog(GameVersion::Poe2))
        ));
        assert!(model.watched_rates().is_empty());
        assert_eq!(
            model.add_watched_rate(WatchedCurrencyRate {
                from_id: "exalted".into(),
                to: MajorCurrency::Base
            }),
            Err(WatchPairError::SameCurrency)
        );
        assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
        model.receive(Event::Complete(Ok(Output::WatchedRates(
            crate::worker::WatchedRatesOutput {
                market: poe1,
                prices: HashMap::new(),
                trends: HashMap::new(),
                latest_hour: None,
                observed_leagues: BTreeSet::new(),
            },
        ))));
        assert!(
            matches!(jobs.try_recv(), Ok(Job::WatchedRates { market, .. }) if market.game == GameVersion::Poe2)
        );
        model.remove_watched_rate(&pair);
        assert!(model.watched_rates().is_empty());
        let (saved, warning) = Settings::load(Some(&directory.0));
        assert_eq!(warning, None);
        assert_eq!(saved.watched_currency_rates.len(), 1);
        assert_eq!(
            saved.watched_currency_rates["poe1"].as_slice(),
            std::slice::from_ref(&pair)
        );
        model.switch_game(GameVersion::Poe1);
        assert_eq!(model.watched_rates(), &[pair]);
        Ok(())
    }

    #[test]
    fn japanese_app_and_incoming_whisper_use_english_reply_commands() {
        use faustx_core::whisper::{WhisperAction, WhisperDirection};

        let mut model = Model::new(None, None);
        assert_eq!(model.settings.locale, Locale::Ja);
        assert_eq!(model.locale, Locale::Ja);
        let incoming = parse_client_log_line(
            "@From Buyer: こんにちは、Standardで3カオスで出品しているあなたの指輪を購入したいです",
        )
        .unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![incoming])));
        let row = model.workflow.whispers.front().unwrap();
        assert_eq!(row.trade.locale, Locale::Ja);
        assert_eq!(row.trade.direction, WhisperDirection::Incoming);
        for (action, expected) in [
            (WhisperAction::Thanks, "@Buyer Thanks!"),
            (WhisperAction::Wait, "@Buyer One moment, please."),
            (WhisperAction::Sold, "@Buyer Sorry, already sold."),
            (WhisperAction::Invite, "/invite Buyer"),
            (WhisperAction::Trade, "/tradewith Buyer"),
            (WhisperAction::Kick, "/kick Buyer"),
        ] {
            assert_eq!(
                model.whisper_command(row.id, action).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn market_changes_clear_watched_rates_and_ignore_an_old_result_on_return() {
        use crate::settings::{MajorCurrency, WatchedCurrencyRate};
        use crate::worker::WatchedRatesOutput;
        use faustx_core::{CustomRateEntry, exchange::DIVINE_METADATA};

        let (mut model, jobs) = ready_model();
        let market = model.market.clone();
        model.update_leagues(market.game, ["Current".into()]);
        let mut service = CoreService::default();
        service
            .set_custom_rate(CustomRateEntry {
                game: market.game,
                league: market.league.clone(),
                currency_id: DIVINE_METADATA.into(),
                base_amount: 120.0,
                note: String::new(),
            })
            .unwrap();
        let price = service
            .resolve_currency_reference(&market, "divine")
            .unwrap();
        let trend = faustx_core::exchange::PriceTrend {
            currency_id: DIVINE_METADATA.into(),
            quote_currency: MajorCurrency::Base.metadata_id(market.game).into(),
            points: Vec::new(),
            min_price: 120.0,
            max_price: 120.0,
            latest_price: 120.0,
            change_percent: None,
        };
        let output = || {
            Event::Complete(Ok(Output::WatchedRates(WatchedRatesOutput {
                market: market.clone(),
                prices: HashMap::from([("divine".into(), price.clone())]),
                trends: HashMap::from([("divine".into(), trend.clone())]),
                latest_hour: Some(3600),
                observed_leagues: BTreeSet::new(),
            })))
        };
        model.set_currency_rates_visible(true);
        model
            .add_watched_rate(WatchedCurrencyRate {
                from_id: "divine".into(),
                to: MajorCurrency::Base,
            })
            .unwrap();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::WatchedRates {
                force_sync: false,
                ..
            })
        ));
        model.receive(output());
        assert_eq!(model.watched_rate_price("divine"), Some(&price));
        assert_eq!(model.watched_rate_trend("divine"), Some(&trend));
        assert_eq!(model.watched_rates_latest_hour(), Some(3600));

        model.refresh_watched_rates();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::WatchedRates {
                force_sync: true,
                ..
            })
        ));
        model.select_league("Current".into());
        assert!(model.watched_rate_price("divine").is_none());
        assert!(model.watched_rate_trend("divine").is_none());
        assert_eq!(model.watched_rates_latest_hour(), None);
        model.select_league(market.league.clone());
        model.receive(output());
        assert!(model.watched_rate_price("divine").is_none());
        assert!(model.watched_rate_trend("divine").is_none());
        assert!(
            matches!(jobs.try_recv(), Ok(Job::WatchedRates { market: requested, force_sync: false, .. })
            if requested == market)
        );
        model.receive(output());
        assert_eq!(model.watched_rate_price("divine"), Some(&price));
        assert_eq!(model.watched_rate_trend("divine"), Some(&trend));
        model.switch_game(GameVersion::Poe2);
        assert!(model.watched_rate_trend("divine").is_none());
        assert_eq!(model.watched_rates_latest_hour(), None);
    }

    #[test]
    fn watched_trends_survive_one_pair_removal_and_clear_after_the_last_pair() {
        use crate::settings::{MajorCurrency, WatchedCurrencyRate};
        use crate::worker::WatchedRatesOutput;
        use faustx_core::exchange::PriceTrend;

        let (mut model, _) = ready_model();
        let pair = WatchedCurrencyRate {
            from_id: "mirror".into(),
            to: MajorCurrency::Base,
        };
        let mirror_divine = WatchedCurrencyRate {
            to: MajorCurrency::Divine,
            ..pair.clone()
        };
        let chaos_divine = WatchedCurrencyRate {
            from_id: "chaos".into(),
            to: MajorCurrency::Divine,
        };
        let market = model.market.clone();
        model.settings.watched_currency_rates.insert(
            game_key(market.game).into(),
            vec![pair.clone(), mirror_divine.clone(), chaos_divine.clone()],
        );
        let output = || WatchedRatesOutput {
            market: market.clone(),
            prices: HashMap::new(),
            trends: ["mirror", "divine"]
                .into_iter()
                .map(|id| {
                    (
                        id.into(),
                        PriceTrend {
                            currency_id: id.into(),
                            quote_currency: "Chaos Orb".into(),
                            points: Vec::new(),
                            min_price: 1.0,
                            max_price: 1.0,
                            latest_price: 1.0,
                            change_percent: None,
                        },
                    )
                })
                .collect(),
            latest_hour: Some(3600),
            observed_leagues: BTreeSet::new(),
        };
        model.pending_result = Some(PendingResult::WatchedRates);
        model.apply_watched_rates(output());
        model.remove_watched_rate(&pair);
        assert!(model.watched_rate_trend("mirror").is_some());
        model.remove_watched_rate(&mirror_divine);
        assert!(model.watched_rate_trend("mirror").is_none());
        assert!(model.watched_rate_trend("divine").is_some());
        model.pending_result = Some(PendingResult::WatchedRates);
        model.apply_watched_rates(output());
        assert!(model.watched_rate_trend("mirror").is_none());
        model.pending_result = Some(PendingResult::WatchedRates);
        model.remove_watched_rate(&chaos_divine);
        model.apply_watched_rates(output());
        assert!(model.watched_rate_trend("divine").is_none());
        assert_eq!(model.watched_rates_latest_hour(), None);
    }

    #[test]
    fn startup_league_sync_persists_lists_without_interrupting_foreground_work()
    -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let (mut model, jobs) = ready_model();
        model.data_dir = Some(directory.0.clone());
        model.select_league("Standard".into());
        let game = model.market.game;
        let message = Message::new("取得中", "Fetching");
        model.submit(Job::Leagues(game), message);
        assert!(matches!(jobs.try_recv(), Ok(Job::Leagues(_))));
        model.receive(Event::LeaguesSynced(
            game,
            ["Current", "Standard"].map(str::to_owned).to_vec(),
        ));
        assert!(model.busy);
        assert_eq!(model.status.text(Locale::En), "Fetching");
        assert_eq!(model.market.league, "Standard");
        model.receive(Event::Complete(Err(JobError::Detail("offline".into()))));
        model.receive(Event::LeaguesSynced(
            GameVersion::Poe2,
            ["Standard", "Hardcore", "Dawn"].map(str::to_owned).to_vec(),
        ));
        assert!(model.can_submit());
        assert_eq!(model.status.text(Locale::En), "Operation failed · offline");
        let restored = Model::new(None, Some(directory.0.clone()));
        assert_eq!(restored.market.league, "Standard");
        assert_eq!(restored.available_leagues(), ["Current", "Standard"]);
        assert_eq!(restored.settings.resolved_league(GameVersion::Poe2), "Dawn");
        assert!(
            restored
                .settings
                .leagues_synced_at
                .contains_key(game_key(game))
        );
        assert!(restored.settings.leagues_synced_at.contains_key("poe2"));
        Ok(())
    }

    #[test]
    fn startup_league_sync_preserves_unreadable_settings() -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let path = directory.0.join("settings.json");
        for original in ["{", r#"{"schema_version":2,"theme_id":"tokyo-night"}"#] {
            std::fs::write(&path, original)?;
            let mut model = Model::new(None, Some(directory.0.clone()));
            let warning = model.settings_warning.clone().unwrap();
            model.receive(Event::LeaguesSynced(
                model.market.game,
                vec!["Current".into()],
            ));
            assert_eq!(model.available_leagues(), ["Current"]);
            assert_eq!(std::fs::read_to_string(&path)?, original);
            assert_eq!(model.settings_warning.as_deref(), Some(warning.as_str()));
        }
        Ok(())
    }

    #[test]
    fn settings_recovery_preserves_original_and_saves_current_settings() -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let original = b"{ broken JSON";
        std::fs::write(directory.0.join("settings.json"), original)?;
        let mut model = Model::new(None, Some(directory.0.clone()));
        model.resume_settings_saving();
        assert!(model.settings_warning.is_none());
        assert_eq!(
            Settings::load(Some(&directory.0)),
            (Settings::default(), None)
        );
        let backup = std::fs::read_dir(&directory.0)?
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.broken-")
            })
            .unwrap();
        assert_eq!(std::fs::read(backup.path())?, original);
        model.set_grouped_listings(!model.settings.grouped_listings);
        assert_eq!(Settings::load(Some(&directory.0)), (model.settings, None));
        Ok(())
    }

    #[test]
    fn league_sync_replaces_expired_selection_and_keeps_newer_manual_list() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        model
            .settings
            .leagues
            .insert(game_key(game).into(), "Expired".into());
        model.market.league = "Expired".into();
        model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
        assert_eq!(model.market.league, "Current");
        model.receive(Event::Complete(Ok(Output::Leagues(
            game,
            vec!["New".into()],
        ))));
        model.receive(Event::LeaguesSynced(game, vec!["Current".into()]));
        assert_eq!(model.available_leagues(), ["New"]);
        assert_eq!(model.status.text(Locale::En), "Leagues updated");
    }

    #[test]
    fn league_sync_prefers_a_public_challenge_and_preserves_explicit_private_selection() {
        let (mut model, _) = ready_model();
        let game = model.market.game;
        let leagues = [
            "Private Gauntlet (PL12345)",
            "Standard (PL999)",
            "Standard",
            "Current",
        ]
        .map(str::to_owned)
        .to_vec();
        model.receive(Event::LeaguesSynced(game, leagues.clone()));
        assert_eq!(model.market.league, "Current");
        assert_eq!(model.available_leagues(), leagues);
        model.select_league(leagues[0].clone());
        model.receive(Event::LeaguesSynced(game, leagues));
        assert_eq!(model.market.league, "Private Gauntlet (PL12345)");
    }

    #[test]
    fn independent_modifier_toggles_and_margin_reach_the_price_request() {
        let (mut model, jobs) = ready_model();
        model.settings.auto_select_key_mods = false;
        model.settings.auto_search_rare_on_hotkey = false;
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        let item = model.item.as_mut().unwrap();
        assert_eq!(item.mods, [false, false]);
        item.set_row_selected(ModRow::Modifier(0), true);
        item.margin = 25;
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        model.search_prices();
        let Job::Prices(request, _) = jobs.try_recv().unwrap() else {
            unreachable!("search dispatched a different job");
        };
        assert_eq!(request.query.stats.len(), 1);
        assert!((request.query.stats[0].min.unwrap() - 60.0).abs() < f64::EPSILON);
    }

    #[test]
    fn switching_games_discards_an_in_flight_price_result() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, true),
            ClipboardLoad::Ignored
        );
        let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
            unreachable!("search dispatched a different job");
        };
        model.switch_game(GameVersion::Poe2);
        let entry = SearchHistoryEntry {
            id: "mock".into(),
            title: search.title.clone(),
            game: search.query.game,
            league: search.league.clone(),
            query: search.query.clone(),
            pinned: false,
            appraisal: search.appraisal.clone(),
            searched_at_unix_secs: 0,
            total_matches: Some(0),
            summary_label: None,
            official_trade_url: None,
        };
        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search,
                prices: empty_result(),
                history: vec![entry],
                history_warning: None,
            },
        )))));
        assert!(model.prices.is_none());
        assert_eq!(model.local.history[0].game, GameVersion::Poe1);
        assert!(!model.busy);
    }

    #[test]
    fn replay_restores_the_saved_market_and_keeps_the_query_available() {
        let (mut model, jobs) = ready_model();
        assert_ne!(
            model.parse_clipboard(ITEM.to_owned(), None, false),
            ClipboardLoad::Ignored
        );
        let mut search = model.current_search().unwrap();
        search.league = "Saved League".into();
        model.switch_game(GameVersion::Poe2);
        model.replay_search(search.clone());
        let Job::Prices(request, _) = jobs.try_recv().unwrap() else {
            unreachable!("replay dispatched a different job");
        };
        assert_eq!(model.market.game, search.query.game);
        assert_eq!(request.league, "Saved League");
        assert_eq!(request.query, search.query);
        let item = model.item.as_ref().unwrap();
        assert!(item.mod_selection_source == ModSelectionSource::Edited);
        assert_eq!(item.query(), search.query);
        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search,
                prices: empty_result(),
                history: Vec::new(),
                history_warning: Some("disk full".into()),
            },
        )))));
        assert!(model.prices.is_some());
        assert_eq!(model.warnings, ["search-history.json · disk full"]);
        model.save_prices();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Saved(SavedAction::Add(..)))
        ));
    }

    #[test]
    fn legacy_replay_preserves_selectors_and_stat_groups_while_allowing_edits() {
        use faustx_core::{CorruptedFilter, Influence, ListedWithin, StatFilter};

        let (mut model, jobs) = ready_model();
        model.load_manual_clipboard(Ok(Some(ITEM.into())));
        let mut search = model.current_search().unwrap();
        search.appraisal = None;
        let query = &mut search.query;
        query.status = TradeStatus::Online;
        query.listed_within = ListedWithin::TwoWeeks;
        query.corrupted = CorruptedFilter::No;
        query.fractured = FracturedFilter::Yes;
        query.min_item_level = Some(83);
        query.min_quality = Some(20);
        query.min_empty_prefixes = Some(2);
        query.min_empty_suffixes = Some(1);
        query.min_memory_strands = Some(4);
        query.equipment.min_sockets = Some(6);
        query.equipment.min_links = Some(5);
        query.equipment.dps = RangeFilter {
            min: None,
            max: Some(450.),
        };
        query.equipment.armour = RangeFilter {
            min: Some(0.),
            max: None,
        };
        query.price_currency = Some("divine".into());
        query.price_range = RangeFilter {
            min: Some(2.5),
            max: Some(15.),
        };
        query.influences = vec![Influence::Hunter, Influence::Shaper];
        query.stats = vec![
            StatFilter {
                stat_id: "pseudo.pseudo_total_life".into(),
                alternate_stat_ids: vec!["pseudo.other".into()],
                min: None,
                max: None,
            },
            StatFilter {
                stat_id: "explicit.stat_3299347043".into(),
                alternate_stat_ids: vec![
                    "explicit.a".into(),
                    "explicit.0".into(),
                    "explicit.a".into(),
                ],
                min: Some(23.),
                max: Some(70.),
            },
            StatFilter {
                stat_id: "explicit.stat_3299347043".into(),
                alternate_stat_ids: Vec::new(),
                min: None,
                max: Some(40.),
            },
        ];
        let mut category_search = search.clone();
        category_search.query.item_identity = None;
        category_search.query.base_type = None;
        for (source, exact) in [(search, true), (category_search, false)] {
            let original = source.query.clone();
            model.replay_search(source);
            let Job::Prices(replayed, _) = jobs.try_recv().unwrap() else {
                unreachable!("expected a legacy replay job");
            };
            assert_eq!(replayed.query, original);
            let item = model.item.as_ref().unwrap();
            assert_eq!(item.item.base_type, "Two-Stone Ring");
            assert!(item.item.raw_text.is_empty());
            assert_eq!(item.scope_base, exact);
            assert_eq!(item.minimum_text(MinimumFilter::ItemLevel), Some("83"));
            assert_eq!(item.minimum_text(MinimumFilter::Quality), Some("20"));
            assert_eq!(item.minimum_text(MinimumFilter::EmptyPrefixes), Some("2"));
            assert_eq!(item.price_range_texts, ["2.5", "15"]);
            assert!(item.item.modifiers[0].values.is_empty());
            assert_eq!(item.query(), original);
            let catalog = model
                .dictionary
                .as_ref()
                .map(|catalog| catalog.as_ref() as &dyn CatalogView);
            assert_eq!(
                ItemSelection::from_snapshot(replayed.appraisal.unwrap(), catalog).query(),
                original
            );

            model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
            model.update_trade_filters(|item| {
                assert!(item.edit_bounds(ModRow::Modifier(0), "30", "70"));
                item.set_row_selected(ModRow::Pseudo(0), false);
                item.set_row_selected(ModRow::Equipment(0), false);
            });
            model.search_prices();
            let Job::Prices(edited, _) = jobs.try_recv().unwrap() else {
                unreachable!("expected an edited search job");
            };
            let mut expected = original;
            expected.stats.remove(0);
            expected.stats[0].min = Some(30.);
            expected.equipment.dps = RangeFilter::default();
            assert_eq!(edited.query, expected);
            model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
        }
    }

    #[test]
    fn dictionary_base_replay_uses_catalog_category_without_adding_a_selector() {
        use faustx_data::{LookupKind, LookupRequest};

        let (mut model, jobs) = ready_model();
        let service = CoreService::default();
        let hit = service
            .lookup_cross_locale(&LookupRequest {
                query: "Two-Stone Ring".into(),
                game: Some(GameVersion::Poe1),
                kind: Some(LookupKind::Item),
                limit: Some(1),
            })
            .remove(0);
        let expected = service.query_from_lookup_hit(&hit).unwrap();
        model.replay_search(Search {
            query: expected.clone(),
            league: model.market.league.clone(),
            title: hit.text.en,
            appraisal: None,
        });
        let Job::Prices(replayed, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a replay job");
        };
        assert_eq!(replayed.query, expected);
        let item = model.item.as_mut().unwrap();
        assert!(item.item.category.is_some());
        assert_eq!(item.preset, AppraisalPreset::BaseItem);
        assert_eq!(item.query(), expected);
        item.scope_base = false;
        let broad = item.query();
        assert!(broad.item_identity.is_none());
        assert_eq!(broad.category, item.item.category);
        assert_eq!(broad.rarity, None);
    }

    #[test]
    fn official_payload_replay_keeps_using_the_external_search() {
        let (mut model, jobs) = ready_model();
        model.load_manual_clipboard(Ok(Some(ITEM.into())));
        let mut search = model.current_search().unwrap();
        search.appraisal = None;
        search.query.raw_official_payload = Some(serde_json::json!({
            "query": { "type": "Divine Orb", "stats": [{ "type": "weighted", "value": { "min": 12 } }] },
            "sort": { "price": "asc" }
        }));
        let query = search.query.clone();
        model.replay_search(search);
        let Job::Prices(replayed, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected a replay job");
        };
        assert!(model.item.is_none());
        assert_eq!(model.external_search.as_ref().unwrap().query, query);
        assert_eq!(replayed.query, query);
        assert!(replayed.appraisal.is_none());
    }

    fn imported_bookmark_store(
        payload: &serde_json::Value,
        catalog: &dyn CatalogView,
    ) -> (SavedTradeStore, String) {
        let imported = faustx_core::trade_import::parse_trade_import(
            &payload.to_string(),
            GameVersion::Poe1,
            Locale::En,
            catalog,
        )
        .unwrap();
        let mut store = SavedTradeStore::default();
        let folder = store.create_folder("Imported").unwrap();
        let id = store
            .add_bookmark(
                &folder,
                SavedTradeBookmark {
                    id: String::new(),
                    title: imported.title,
                    game: GameVersion::Poe1,
                    league: "Covens".into(),
                    query: imported.query,
                    appraisal: None,
                    tags: vec![],
                    note: String::new(),
                    target_price_note: "unchanged".into(),
                    follow_active_league: false,
                    target_price: None,
                    alert_only_under_target: false,
                },
            )
            .unwrap();
        (store, id)
    }

    fn receive_poe1_saved(model: &mut Model, store: SavedTradeStore, edited: Option<BookmarkKey>) {
        model.receive(Event::Complete(Ok(Output::Saved {
            saved: GameSavedTrades {
                poe1: store,
                ..GameSavedTrades::default()
            },
            imported: None,
            edited,
            saved_game: None,
        })));
    }

    #[test]
    fn official_clipboard_import_rejects_empty_or_invalid_searches_before_submission() {
        let (mut model, jobs) = ready_model();
        for input in [None, Some(""), Some(" \t\n"), Some(" \u{feff} \n")] {
            model.import_official_clipboard(Ok(input.map(str::to_owned)));
            assert_eq!(
                model.status.text(Locale::En),
                "The clipboard contains no official Trade URL or JSON"
            );
            assert!(jobs.try_recv().is_err());
        }
        for (input, error) in [
            ("ordinary text", "Invalid official search JSON"),
            (
                "https://example.com/trade/search/Standard?q=%7B%7D",
                "Paste an official Trade URL",
            ),
            (
                "https://www.pathofexile.com/trade/search/Standard/abc",
                "A search ID alone",
            ),
            ("{}", "Cannot import an empty search"),
            (r#"{"query":{}}"#, "Cannot import an empty search"),
            (
                r#"{"query":{"status":{"option":"online"},"stats":[]}}"#,
                "Cannot import an empty search",
            ),
            (
                r#"{"query":{"status":{"option":"online"},"stats":[{"type":"and","filters":[]}]}}"#,
                "Cannot import an empty search",
            ),
            (
                r#"{"query":{"filters":{}}}"#,
                "Cannot import an empty search",
            ),
            (r#"{"foo":"bar"}"#, "Invalid official search JSON"),
            (
                r#"{"schema_version":1,"folders":[{"id":"x","title":"X","bookmarks":[]}]}"#,
                "This is a saved trades JSON",
            ),
            (
                "https://www.pathofexile.com/trade/search/Standard?q=%7B%7D",
                "Cannot import an empty search",
            ),
        ] {
            model.import_official_clipboard(Ok(Some(input.into())));
            assert!(model.status.text(Locale::En).starts_with(error), "{input}");
            assert!(jobs.try_recv().is_err(), "{input}");
        }
        assert!(model.local.saved.all_bookmarks().next().is_none());
    }

    fn external_bookmark_fixture(model: &Model) -> (SavedTradeStore, String, Search) {
        let payload = serde_json::json!({
            "query": {
                "type": "Divine Orb",
                "status": { "option": "online" },
                "stats": [
                    { "type": "count", "value": { "min": 1 }, "filters": [] },
                    { "type": "future", "extra": true }
                ]
            },
            "sort": { "price": "asc" }
        });
        let catalog = model.dictionary.as_ref().unwrap();
        let (store, id) = imported_bookmark_store(&payload, catalog.as_ref());
        let bookmark = &store.folders[0].bookmarks[0];
        let search = Search {
            query: bookmark.query.clone(),
            league: bookmark.league.clone(),
            title: bookmark.title.clone(),
            appraisal: bookmark.appraisal.clone(),
        };
        (store, id, search)
    }

    fn external_price_edits(maximum: &str) -> ConditionEdits {
        use faustx_core::trade_conditions::ConditionField::{Max, Option};
        ConditionEdits {
            price: [
                (Max, Some(maximum.to_owned())),
                (Option, Some("divine".into())),
            ]
            .into(),
            ..ConditionEdits::default()
        }
    }

    #[test]
    fn external_research_uses_edited_payload_for_search_link_and_save_as() {
        use faustx_core::trade_conditions::{ConditionField, GroupEdits, StatEdits};
        use serde_json::json;

        let (mut model, jobs) = ready_model();
        let (store, _, search) = external_bookmark_fixture(&model);
        model.local.saved.poe1 = store;
        model.replay_search(search.clone());
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        assert!(model.external_bookmark_id().is_none());
        assert!(!model.can_save_external_bookmark());
        model
            .save_external_bookmark(&external_price_edits("3"))
            .unwrap();
        assert!(jobs.try_recv().is_err());

        let original_url = model.price_browser_url();
        let revision = model.item_revision;
        let mut edits = external_price_edits("3");
        edits
            .status
            .insert(ConditionField::Option, Some("any".into()));
        edits.groups.insert(
            0,
            GroupEdits {
                row: StatEdits {
                    remove: true,
                    ..StatEdits::default()
                },
                ..GroupEdits::default()
            },
        );
        model.search_external_prices(&edits).unwrap();
        let Job::Prices(request, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected edited search job");
        };
        let mut expected = search.query.raw_official_payload.unwrap();
        expected["query"]["status"]["option"] = json!("any");
        expected["query"]["filters"] = json!({
            "trade_filters": { "filters": { "price": { "option": "divine", "max": 3 } } }
        });
        expected["query"]["stats"] = json!([{ "type": "future", "extra": true }]);
        assert_eq!(request.query.raw_official_payload.as_ref(), Some(&expected));
        assert_eq!(
            model.official_external_search().unwrap().query,
            request.query
        );
        assert_ne!(revision, model.item_revision);
        let url = model.price_browser_url();
        assert_ne!(original_url, url);
        let catalog = model.dictionary.as_ref().unwrap();
        let imported = faustx_core::trade_import::parse_trade_import(
            &url,
            request.query.game,
            model.locale,
            catalog.as_ref(),
        )
        .unwrap();
        assert_eq!(
            imported.query.raw_official_payload.as_ref(),
            Some(&expected)
        );

        model.receive(Event::Complete(Ok(Output::Prices(Box::new(
            PricesOutput {
                search: request.clone(),
                prices: empty_result(),
                history: Vec::new(),
                history_warning: None,
            },
        )))));
        let revision = model.item_revision;
        model
            .search_external_prices(&ConditionEdits::default())
            .unwrap();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Prices(repeated, _)) if repeated.query == request.query)
        );
        assert_eq!(model.item_revision, revision);
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        model.save_prices();
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Saved(SavedAction::Add(saved, _))) if saved.query == request.query)
        );
    }

    #[test]
    fn invalid_external_edits_dispatch_neither_search_nor_overwrite() {
        let (mut model, jobs) = ready_model();
        let (store, id, search) = external_bookmark_fixture(&model);
        model.local.saved.poe1 = store;
        model.replay_bookmark(search.clone(), id);
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        let revision = model.item_revision;
        let invalid = external_price_edits("-1");
        let error = model.search_external_prices(&invalid).unwrap_err();
        assert!(error.contains("Prices must be nonnegative"));
        assert_eq!(model.save_external_bookmark(&invalid), Err(error));
        assert!(jobs.try_recv().is_err());
        assert!(model.can_submit());
        assert_eq!(
            model.official_external_search().unwrap().query,
            search.query
        );
        assert_eq!(model.item_revision, revision);
    }

    #[test]
    fn external_bookmark_overwrite_includes_pending_edits_without_changing_active_search() {
        let (mut model, jobs) = ready_model();
        let (mut store, id, search) = external_bookmark_fixture(&model);
        model.local.saved.poe1 = store.clone();
        model.replay_bookmark(search.clone(), id.clone());
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        assert_eq!(model.external_bookmark_id(), Some(id.as_str()));
        assert!(model.can_save_external_bookmark());
        model
            .workflow
            .watched
            .insert((GameVersion::Poe1, id.clone()));

        model
            .save_external_bookmark(&external_price_edits("4"))
            .unwrap();
        let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited_id, patch)) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected bookmark overwrite");
        };
        assert_eq!(edited_id, id);
        let stored_query = patch.query.clone().unwrap();
        assert_eq!(
            stored_query
                .raw_official_payload
                .as_ref()
                .unwrap()
                .pointer("/query/filters/trade_filters/filters/price"),
            Some(&serde_json::json!({ "option": "divine", "max": 4 }))
        );
        store.update_bookmark(&id, patch).unwrap();
        receive_poe1_saved(
            &mut model,
            store.clone(),
            Some((GameVersion::Poe1, edited_id)),
        );
        let bookmark = model.saved_bookmark(GameVersion::Poe1, &id).unwrap();
        assert_eq!(bookmark.query, stored_query);
        assert_eq!(bookmark.target_price_note, "unchanged");
        assert!(
            model
                .workflow
                .watched
                .contains(&(GameVersion::Poe1, id.clone()))
        );
        assert_eq!(
            model.official_external_search().unwrap().query,
            search.query
        );

        store.delete_bookmark(&id).unwrap();
        receive_poe1_saved(&mut model, store, None);
        assert_eq!(model.external_bookmark_id(), Some(id.as_str()));
        assert!(!model.can_save_external_bookmark());
        model
            .save_external_bookmark(&ConditionEdits::default())
            .unwrap();
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn edited_official_bookmark_round_trips_through_storage_and_replay() {
        use faustx_core::trade_conditions::{ConditionField, GroupEdits, StatEdits};
        use serde_json::json;

        let (mut model, jobs) = ready_model();
        let directory = crate::settings::tests::TestDirectory::new().unwrap();
        let saved_path = directory
            .0
            .join(faustx_core::saved_trades_file_name(GameVersion::Poe1));
        let catalog = Catalog::builtin_seed();
        let payload = json!({
            "query": {
                "status": {"option": "online"},
                "stats": [{"type": "weight", "value": {"min": 5}, "filters": [
                    {"id": "explicit.fixture", "value": {"weight": 1}}
                ]}],
                "filters": {"misc_filters": {"filters": {"corrupted": {"option": "false"}}}}
            },
            "sort": {"price": "desc"}
        });
        let (mut store, id) = imported_bookmark_store(&payload, &catalog);
        model.local.saved.poe1 = store.clone();
        let key = (GameVersion::Poe1, id.clone());
        model.editing_bookmark = Some(key.clone());
        model.workflow.watched.insert(key.clone());
        let edits = ConditionEdits {
            status: [(ConditionField::Option, Some("any".into()))].into(),
            groups: [(
                0,
                GroupEdits {
                    row: StatEdits {
                        values: [(ConditionField::Min, Some("15".into()))].into(),
                        ..StatEdits::default()
                    },
                    filters: [(
                        0,
                        StatEdits {
                            values: [(ConditionField::Weight, Some("2.5".into()))].into(),
                            ..StatEdits::default()
                        },
                    )]
                    .into(),
                },
            )]
            .into(),
            ..ConditionEdits::default()
        };
        let invalid = ConditionEdits {
            price: [(ConditionField::Max, Some("-1".into()))].into(),
            ..ConditionEdits::default()
        };
        assert!(
            model
                .save_bookmark_edit(GameVersion::Poe1, &id, BookmarkPatch::default(), &invalid)
                .is_err()
        );
        assert!(jobs.try_recv().is_err());
        model
            .save_bookmark_edit(
                GameVersion::Poe1,
                &id,
                BookmarkPatch {
                    title: Some("Updated title".into()),
                    ..BookmarkPatch::default()
                },
                &edits,
            )
            .unwrap();
        let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited, patch)) =
            jobs.try_recv().unwrap()
        else {
            unreachable!("expected bookmark edit job");
        };
        assert_eq!(id, edited);
        store.update_bookmark(&edited, patch).unwrap();
        store.save_to_path(&saved_path).unwrap();
        let store = SavedTradeStore::load_from_path(&saved_path).unwrap();
        assert_eq!(store.schema_version, 1);
        receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, edited)));
        assert!(model.editing_bookmark.is_none());
        assert!(model.workflow.watched.contains(&key));
        let bookmark = model.saved_bookmarks("").next().unwrap().1;
        assert_eq!(bookmark.target_price_note, "unchanged");
        let search = Search {
            league: bookmark.league.clone(),
            title: bookmark.title.clone(),
            query: bookmark.query.clone(),
            appraisal: bookmark.appraisal.clone(),
        };
        assert_eq!(search.league, "Covens");
        assert!(!bookmark.follow_active_league);
        model.replay_bookmark(search, bookmark.id.clone());
        let Job::Prices(replayed, _) = jobs.try_recv().unwrap() else {
            unreachable!("expected replay search job");
        };
        let mut expected = payload;
        expected["query"]["status"]["option"] = json!("any");
        expected["query"]["stats"][0]["value"]["min"] = json!(15);
        expected["query"]["stats"][0]["filters"][0]["value"]["weight"] = json!(2.5);
        assert_eq!(replayed.query.to_official_payload(&catalog), expected);
        assert_eq!(replayed.title, "Updated title");
        assert_eq!(replayed.league, "Standard");
    }

    fn assert_appraisal_price_edit(
        bookmark: &SavedTradeBookmark,
        original: Option<&faustx_core::SavedAppraisal>,
        bound_texts: [&str; 2],
    ) {
        let expected = original.cloned().map(|mut appraisal| {
            appraisal
                .price_currency
                .clone_from(&bookmark.query.price_currency);
            appraisal
                .options
                .price_currency
                .clone_from(&bookmark.query.price_currency);
            appraisal.options.price_range = bookmark.query.price_range;
            appraisal.price_range_texts = bound_texts.map(str::to_owned);
            appraisal
        });
        assert_eq!(bookmark.appraisal, expected);
    }

    #[test]
    fn edited_structured_bookmark_price_round_trips_through_storage_and_replay() {
        use ConditionField::{Max, Min, Option as Currency};
        use serde_json::json;

        let catalog = Catalog::builtin_seed();
        for with_snapshot in [false, true] {
            let (mut model, jobs) = ready_model();
            model.parse_clipboard(ITEM.to_owned(), None, false);
            let item = model.item.as_mut().unwrap();
            item.price_currency = Some("chaos".into());
            assert!(item.edit_price_range("", "10"));
            let search = model.current_search().unwrap();
            let store = &mut model.local.saved.poe1;
            let folder = store.create_folder("Appraisals").unwrap();
            let original_snapshot = search.appraisal.filter(|_| with_snapshot);
            let id = store
                .add_bookmark(
                    &folder,
                    SavedTradeBookmark {
                        id: String::new(),
                        title: search.title,
                        game: search.query.game,
                        league: search.league,
                        query: search.query,
                        appraisal: original_snapshot.clone(),
                        tags: vec![],
                        note: String::new(),
                        target_price_note: String::new(),
                        follow_active_league: false,
                        target_price: None,
                        alert_only_under_target: false,
                    },
                )
                .unwrap();
            for invalid in ["invalid", "NaN", "inf", "-1", "11"] {
                let edits = ConditionEdits {
                    price: [(Min, Some(invalid.into()))].into(),
                    ..ConditionEdits::default()
                };
                let error = model
                    .save_bookmark_edit(GameVersion::Poe1, &id, BookmarkPatch::default(), &edits)
                    .unwrap_err();
                assert!(error.contains("検索価格") && error.contains(" / Enter "));
                assert!(jobs.try_recv().is_err());
            }

            let price_path = "/query/filters/trade_filters/filters/price";
            for (expected, bound_texts, edits) in [
                (
                    Some(json!({"min": 0.0, "max": 2.0, "option": "divine"})),
                    ["0", "2"],
                    [
                        (Min, Some("0".into())),
                        (Max, Some("2".into())),
                        (Currency, Some("divine".into())),
                    ],
                ),
                (None, ["", ""], [(Min, None), (Max, None), (Currency, None)]),
            ] {
                model
                    .save_bookmark_edit(
                        GameVersion::Poe1,
                        &id,
                        BookmarkPatch::default(),
                        &ConditionEdits {
                            price: edits.into(),
                            ..ConditionEdits::default()
                        },
                    )
                    .unwrap();
                let Job::Saved(SavedAction::Edit(GameVersion::Poe1, edited, patch)) =
                    jobs.try_recv().unwrap()
                else {
                    unreachable!("expected bookmark edit job");
                };
                assert_eq!(id, edited);
                let mut store = model.local.saved.poe1.clone();
                store.update_bookmark(&edited, patch).unwrap();
                let store = SavedTradeStore::import_json(&store.export_json().unwrap()).unwrap();
                assert_eq!(store.schema_version, 1);
                receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, edited)));
                let bookmark = model.saved_bookmarks("").next().unwrap().1;
                assert_appraisal_price_edit(bookmark, original_snapshot.as_ref(), bound_texts);
                model.replay_search(Search {
                    league: bookmark.league.clone(),
                    title: bookmark.title.clone(),
                    query: bookmark.query.clone(),
                    appraisal: bookmark.appraisal.clone(),
                });
                for replay in [true, false] {
                    if !replay {
                        model.search_prices();
                    }
                    let Job::Prices(search, _) = jobs.try_recv().unwrap() else {
                        unreachable!("expected price search job");
                    };
                    let payload = search.query.to_official_payload(&catalog);
                    assert_eq!(payload.pointer(price_path), expected.as_ref());
                    model.receive(Event::Complete(Err(JobError::Detail("fixture".into()))));
                }
            }
        }
    }

    #[test]
    fn deleting_a_folder_clears_filter_and_editor_after_persistence() {
        let (mut model, jobs) = ready_model();
        model.set_saved_folder(GameVersion::Poe1, Some("folder".into()));
        model.editing_bookmark = Some((GameVersion::Poe1, "bookmark".into()));
        model.save_action(SavedAction::DeleteFolder(
            GameVersion::Poe1,
            "folder".into(),
        ));
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Saved(SavedAction::DeleteFolder(..)))
        ));
        model.receive(Event::Complete(Err(JobError::Detail(
            "write failed".into(),
        ))));
        assert_eq!(model.saved_folder(GameVersion::Poe1), Some("folder"));
        assert_eq!(
            model.editing_bookmark,
            Some((GameVersion::Poe1, "bookmark".into()))
        );
        model.receive(Event::Complete(Ok(Output::Saved {
            saved: GameSavedTrades::default(),
            imported: None,
            edited: None,
            saved_game: None,
        })));
        assert!(model.saved_folder(GameVersion::Poe1).is_none());
        assert!(model.editing_bookmark.is_none());
    }

    #[test]
    fn history_update_replaces_local_entries_and_clears_its_warning() {
        let (mut model, jobs) = ready_model();
        model.warnings = vec![
            format!("{HISTORY_FILE} · invalid JSON"),
            format!("{RATES_FILE} · invalid JSON"),
        ];
        model.submit(Job::History(HistoryAction::ClearUnpinned), searching());
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::History(HistoryAction::ClearUnpinned))
        ));
        model.receive(Event::Complete(Ok(Output::History(Vec::new()))));
        assert!(model.local.history.is_empty());
        assert_eq!(model.warnings, [format!("{RATES_FILE} · invalid JSON")]);
        assert!(!model.busy);
    }

    #[test]
    fn log_events_preserve_pending_jobs_and_track_area_by_player() {
        let (mut model, jobs) = ready_model();
        assert!(!model.workflow.monitoring_log);
        model.monitor_log(r#" "C:\fixture\Client.txt" "#);
        let Job::Workflow(WorkflowJob::MonitorLog(Some(path))) = jobs.try_recv().unwrap() else {
            unreachable!("expected a log path");
        };
        assert_eq!(path, std::path::Path::new(r"C:\fixture\Client.txt"));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::MonitoringLog(true),
        ))));
        model.submit(Job::Leagues(model.market.game), searching());
        let joined = parse_client_log_line("Buyer has joined the area.").unwrap();
        let whisper = parse_client_log_line(
            "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(
            std::iter::once(joined)
                .chain(std::iter::repeat_n(whisper, 31))
                .collect(),
        )));
        assert!(model.busy);
        assert!(model.workflow.player_in_area("buyer"));
        assert_eq!(model.workflow.whispers.len(), 30);
        assert_eq!(model.workflow.whispers.front().unwrap().id, 30);
        assert_eq!(model.workflow.whispers.back().unwrap().id, 1);
        model.workflow.dismiss_whisper(30);
        assert_eq!(model.workflow.whispers.front().unwrap().id, 29);
        let left = parse_client_log_line("Buyer has left the area.").unwrap();
        model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![left])));
        assert!(!model.workflow.player_in_area("Buyer"));
        model.receive(Event::Workflow(WorkflowUpdate::LogStopped(
            "read failed".into(),
        )));
        assert!(!model.workflow.monitoring_log);
        assert!(model.workflow.log_error.is_some());
        assert!(model.busy);
    }

    #[test]
    fn only_incoming_whispers_received_with_monitoring_and_toasts_enabled_are_shown() {
        let mut model = Model::new(None, None);
        let incoming = parse_client_log_line(
            "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        let outgoing = parse_client_log_line(
            "@To Seller: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
        )
        .unwrap();
        let event = |entries| Event::Workflow(WorkflowUpdate::LogEvents(entries));

        model.receive(event(vec![incoming.clone()]));
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
        model.set_toast_notifications(false);
        model.receive(event(vec![incoming.clone()]));
        model.set_toast_notifications(true);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        model.receive(event(vec![outgoing, incoming.clone()]));

        let row = model.workflow.toast_whispers().next().unwrap();
        assert_eq!(row.trade.player, "Buyer");
        let id = row.id;
        assert!(!model.workflow.player_in_area("Buyer"));
        model.receive(event(vec![
            parse_client_log_line("Buyer has joined the area.").unwrap(),
        ]));
        assert!(model.workflow.player_in_area("Buyer"));
        model.workflow.dismiss_whisper(id);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        assert_eq!(model.workflow.whispers.len(), 2);
        assert_eq!(model.workflow.purchases.len(), 1);

        model.receive(event(vec![incoming]));
        model.set_toast_notifications(false);
        model.set_toast_notifications(true);
        assert_eq!(model.workflow.toast_whispers().count(), 0);
        assert_eq!(model.workflow.whispers.len(), 3);
    }

    #[test]
    fn live_toasts_require_periodic_monitoring_and_can_be_dismissed_by_id() {
        let mut model = Model::new(None, None);
        let notice = LiveSearchNotification {
            game: GameVersion::Poe1,
            bookmark_id: "watch".into(),
            title: "Watch".into(),
            league: "Standard".into(),
            official_trade_url: empty_result().official_trade_url,
            matched_target_count: 0,
            matched_target_listings: Vec::new(),
            new_listings: vec![faustx_core::trade_client::PriceListing {
                id: "new".into(),
                amount: 2.,
                currency: "chaos".into(),
                account_name: None,
                seller_status: faustx_core::trade_client::SellerStatus::Unknown,
                tab_wide_price: false,
                instant_buyout: false,
                whisper: None,
                item_details: None,
                indexed_at: None,
                item_name: "Ring".into(),
                item_level: None,
            }],
            checked_at_unix_secs: 0,
        };
        let check = |periodic| WorkflowUpdate::LiveChecked {
            notifications: vec![notice.clone()],
            periodic,
            checking: false,
            error: None,
        };
        model.receive(Event::Complete(Ok(Output::Workflow(check(false)))));
        assert_eq!(model.workflow.toast_live_notices().count(), 0);

        model.receive(Event::Workflow(WorkflowUpdate::Periodic(true)));
        model.receive(Event::Workflow(check(true)));
        model.receive(Event::Workflow(check(true)));
        let id = model.workflow.toast_live_notices().next().unwrap().id;
        model.workflow.dismiss_live_notice(id);
        assert_eq!(model.workflow.toast_live_notices().count(), 1);
        model.workflow.dismiss_toasts();
        assert_eq!(model.workflow.toast_live_notices().count(), 0);
        assert_eq!(model.workflow.notifications.len(), 1);
    }

    #[test]
    fn rate_limit_stops_periodic_checks_and_keeps_delivered_notifications() {
        let (mut model, jobs) = ready_model();
        assert!(!model.workflow.periodic);
        model.watch_bookmark((GameVersion::Poe1, "watch".into()));
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::WatchBookmark(_, true)))
        ));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::WatchingBookmark((GameVersion::Poe1, "watch".into()), true),
        ))));
        model.toggle_periodic_live();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::Periodic(Some(_))))
        ));
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::Periodic(true),
        ))));
        model.receive(Event::Workflow(WorkflowUpdate::LiveChecked {
            notifications: vec![LiveSearchNotification {
                game: GameVersion::Poe1,
                bookmark_id: "watch".into(),
                title: "Watch".into(),
                league: "Standard".into(),
                official_trade_url: empty_result().official_trade_url,
                matched_target_count: 0,
                matched_target_listings: Vec::new(),
                new_listings: Vec::new(),
                checked_at_unix_secs: 0,
            }],
            periodic: false,
            checking: false,
            error: Some(JobError::RateLimit(19)),
        }));
        assert!(!model.workflow.periodic);
        assert!(
            model
                .workflow
                .watched
                .contains(&(GameVersion::Poe1, "watch".into()))
        );
        assert_eq!(model.workflow.notifications.len(), 1);
        assert!(
            model
                .workflow
                .live_status
                .as_ref()
                .unwrap()
                .text(Locale::En)
                .contains("rate limit")
        );
        assert!(model.trade_retry_wait().is_some());
        assert!(!model.can_start_live());
        model.check_live();
        model.toggle_periodic_live();
        assert!(jobs.try_recv().is_err());
        model.workflow.periodic = true;
        model.workflow.checking_live = true;
        model.busy = true;
        model.toggle_periodic_live();
        model.check_live();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::Periodic(None)))
        ));
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::Workflow(WorkflowJob::CancelLiveCheck))
        ));
        model.busy = false;
        model.workflow.periodic = false;
        model.workflow.checking_live = false;
        model.trade_retry_at = Some(Instant::now());
        assert!(model.can_start_live());
        model.receive(Event::Complete(Ok(Output::Saved {
            saved: GameSavedTrades::default(),
            imported: None,
            edited: None,
            saved_game: None,
        })));
        assert!(model.workflow.watched.is_empty());
        assert!(model.workflow.notifications.is_empty());
    }

    #[test]
    fn restored_settings_keep_both_leagues_and_start_monitors_off() -> std::io::Result<()> {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let mut model = Model::new(None, Some(directory.0.clone()));
        model.update_leagues(GameVersion::Poe1, ["League One".into()]);
        model.select_league("League One".into());
        model.persist_settings();
        model.switch_game(GameVersion::Poe2);
        model.update_leagues(GameVersion::Poe2, ["League Two".into()]);
        model.select_league("League Two".into());
        model.locale = Locale::En;
        model.workflow.log_path = "fixtures/Client.txt".into();
        model.workflow.monitoring_log = true;
        model.workflow.periodic = true;
        model.select_theme("tokyo-night");
        model.persist_settings();

        let mut restored = Model::new(None, Some(directory.0.clone()));
        assert_eq!(restored.locale, Locale::En);
        assert_eq!(restored.selected_theme_id(), "tokyo-night");
        assert_eq!(restored.market.game, GameVersion::Poe2);
        assert_eq!(restored.market.league, "League Two");
        assert_eq!(restored.workflow.log_path, "fixtures/Client.txt");
        assert!(!restored.workflow.monitoring_log);
        assert!(!restored.workflow.periodic);
        restored.switch_game(GameVersion::Poe1);
        assert_eq!(restored.market.league, "League One");
        restored.update_leagues(GameVersion::Poe1, ["New League".into()]);
        assert_eq!(
            restored.available_leagues(),
            ["League One", "New League", "Standard"]
        );
        Ok(())
    }

    #[test]
    fn saved_trade_filter_preserves_watch_after_moving_the_bookmark()
    -> Result<(), faustx_core::SavedTradeError> {
        let (mut model, jobs) = ready_model();
        model.parse_clipboard(ITEM.to_owned(), None, false);
        let search = model.current_search().unwrap();
        let mut store = SavedTradeStore::default();
        let source = store.create_folder("Source")?;
        let target = store.create_folder("Target")?;
        let id = store.add_bookmark(
            &source,
            SavedTradeBookmark {
                id: String::new(),
                title: search.title,
                game: search.query.game,
                league: search.league,
                query: search.query,
                tags: vec!["fixture".into()],
                appraisal: search.appraisal,
                note: String::new(),
                target_price_note: "3 chaos".into(),
                follow_active_league: false,
                target_price: None,
                alert_only_under_target: false,
            },
        )?;
        model.local.saved.poe1 = store.clone();
        model.set_saved_folder(GameVersion::Poe1, Some(source));
        let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
        model.watch_bookmark((bookmark.game, bookmark.id.clone()));
        assert!(
            matches!(jobs.try_recv(), Ok(Job::Workflow(WorkflowJob::WatchBookmark(watched, true))) if watched == (GameVersion::Poe1, id.clone()))
        );
        model.receive(Event::Complete(Ok(Output::Workflow(
            WorkflowUpdate::WatchingBookmark((GameVersion::Poe1, id.clone()), true),
        ))));
        store.update_bookmark(
            &id,
            BookmarkPatch {
                folder_id: Some(target.clone()),
                ..Default::default()
            },
        )?;
        receive_poe1_saved(&mut model, store, Some((GameVersion::Poe1, id.clone())));
        assert_eq!(model.saved_bookmarks("fixture").count(), 0);
        model.set_saved_folder(GameVersion::Poe1, Some(target));
        let bookmark = model.saved_bookmarks("fixture").next().unwrap().1;
        assert_eq!(bookmark.id, id);
        assert_eq!(bookmark.target_price_note, "3 chaos");
        assert!(
            model
                .workflow
                .watched
                .contains(&(bookmark.game, bookmark.id.clone()))
        );
        Ok(())
    }

    #[test]
    fn more_prices_keeps_candidates_on_retry_and_ignores_a_replaced_search() {
        let (mut model, jobs) = ready_model();
        model.locale = Locale::Ja;
        let mut first = empty_result();
        first.remaining_ids = (0..15).map(|id| format!("r{id}")).collect();
        model.prices = Some(first.clone());

        model.fetch_more_prices();
        let Job::FetchMorePrices {
            game,
            search_id,
            ids,
            locale,
        } = jobs.try_recv().unwrap()
        else {
            unreachable!("additional fetch job");
        };
        assert_eq!(game, model.market.game);
        assert_eq!(search_id, first.search_id);
        assert_eq!(ids, first.remaining_ids[..10]);
        assert_eq!(locale, Locale::Ja);
        model.fetch_more_prices();
        assert!(jobs.try_recv().is_err());

        model.receive(Event::Complete(Err(JobError::RateLimit(30))));
        assert_eq!(model.prices.as_ref(), Some(&first));
        model.fetch_more_prices();
        assert!(jobs.try_recv().is_err());

        model.trade_retry_at = Some(Instant::now());
        model.locale = Locale::En;
        model.fetch_more_prices();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::FetchMorePrices {
                locale: Locale::En,
                ..
            })
        ));
        assert_ne!(
            model.parse_clipboard(ITEM.into(), None, false),
            ClipboardLoad::Ignored
        );
        assert!(model.prices.is_none());
        let mut replacement = empty_result();
        replacement.search_id = "other-search".into();
        replacement.remaining_ids = vec!["other-listing".into()];
        model.prices = Some(replacement.clone());
        model.receive(Event::Complete(Ok(Output::MorePrices {
            search_id,
            listings: Vec::new(),
            consumed: 10,
        })));
        assert_eq!(model.prices.as_ref(), Some(&replacement));

        model.receive(Event::Complete(Ok(Output::MorePrices {
            search_id: replacement.search_id,
            listings: Vec::new(),
            consumed: 1,
        })));
        assert!(model.prices.as_ref().unwrap().remaining_ids.is_empty());
    }

    fn empty_result() -> PriceCheckResult {
        PriceCheckResult {
            search_id: "mock".into(),
            remaining_ids: Vec::new(),
            total: Some(0),
            listings: Vec::new(),
            summary: PriceSummary {
                count: 0,
                by_currency: BTreeMap::new(),
            },
            official_trade_url: "https://www.pathofexile.com/trade/search/Standard/mock".into(),
        }
    }
}
