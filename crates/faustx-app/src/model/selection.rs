mod rolls;

use std::collections::BTreeSet;

use faustx_core::{
    AutoBoundMode, CorruptedFilter, FracturedFilter, GameVersion, ItemRarity, Locale, ParsedItem,
    ParsedModifier, QueryOptions, RangeFilter, SanctifiedFilter, SavedAppraisalQueryShape,
    StatKind, TempleRoomPriority, TradeQuery, unidentified_unique_candidates,
};
use faustx_data::{CatalogView, LocalizedText};

use super::{
    MinimumFilter, ModBounds,
    equipment::{EquipmentRow, equipment_rows},
};
use crate::settings::Settings;

pub struct ItemSelection {
    pub item: ParsedItem,
    pub mods: Vec<bool>,
    pub pseudos: Vec<bool>,
    pub equipment: Vec<EquipmentRow>,
    pub margin: u8,
    pub options: QueryOptions,
    pub unique_candidates: Vec<(String, LocalizedText)>,
    pub other_mage_legacies: Vec<String>,
    scope_base_override: Option<bool>,
    pub influences: Vec<bool>,
    pub price_currency: Option<String>,
    pub price_range_texts: [String; 2],
    pub conditions_collapsed: bool,
    pub show_hidden_mods: bool,
    pub(super) minimum_texts: [Option<String>; MinimumFilter::ALL.len()],
    pub(super) mod_hidden: Vec<Option<HiddenModReason>>,
    pub(super) mod_bounds: Vec<ModBounds>,
    pub(super) pseudo_bounds: Vec<ModBounds>,
    pub(super) mod_selection_source: ModSelectionSource,
    pub(super) query_shape: Option<SavedAppraisalQueryShape>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModSelectionSource {
    Initial,
    Edited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModRow {
    Modifier(usize),
    Pseudo(usize),
    Equipment(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HiddenModReason {
    UniqueFixed,
    AggregatedByPseudo,
    FlaskUtilityEnchant,
    MapRoll,
    ReflectedInEquipment,
    RedundantMetric,
    TempleRoom,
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
            StatKind::Pseudo
                if modifier.temple_room_priority() == Some(TempleRoomPriority::Hidden) =>
            {
                Some(HiddenModReason::TempleRoom)
            }
            StatKind::Explicit
                if unique
                    && modifier.mage_legacy_id().is_none()
                    && modifier.auto_bound_mode() != AutoBoundMode::ExactMax
                    && (modifier.values.is_empty()
                        || (advanced
                            && modifier.roll_min.is_none()
                            && modifier.roll_max.is_none())) =>
            {
                Some(HiddenModReason::UniqueFixed)
            }
            StatKind::Explicit if map && !unique && !(item.is_poe1_map() && modifier.rare_only) => {
                Some(HiddenModReason::MapRoll)
            }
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

fn parse_minimum(filter: MinimumFilter, text: &str) -> Result<Option<u64>, ()> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        filter.parse_minimum(text).map(Some).ok_or(())
    }
}

pub(super) fn parse_bound(text: &str) -> Result<Option<f64>, std::num::ParseFloatError> {
    let text = text.trim();
    if text.is_empty() {
        Ok(None)
    } else {
        text.parse().map(Some)
    }
}

fn default_scope_base(item: &ParsedItem) -> bool {
    let Some(category) = item.category.as_deref() else {
        return true;
    };
    if item.is_poe2_waystone() {
        return item.rarity == ItemRarity::Unique;
    }
    let family = category.split('.').next().unwrap_or_default();
    let equipment = matches!(family, "weapon" | "armour" | "accessory")
        || matches!(category, "jewel" | "jewel.base" | "jewel.abyss");
    !(equipment
        && matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare)
        && !item.flags.unidentified)
}

fn default_fractured_filter(item: &ParsedItem) -> FracturedFilter {
    if item.flags.fractured {
        FracturedFilter::Yes
    } else if item.game == GameVersion::Poe2
        && matches!(
            item.rarity,
            ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare
        )
        && item.category.as_deref().is_some_and(|category| {
            matches!(
                category.split('.').next(),
                Some("weapon" | "armour" | "accessory" | "flask" | "jewel")
            )
        })
    {
        FracturedFilter::No
    } else {
        FracturedFilter::Any
    }
}

fn unique_choices(
    item: &ParsedItem,
    catalog: Option<&dyn CatalogView>,
) -> Vec<(String, LocalizedText)> {
    catalog.map_or_else(Vec::new, |catalog| {
        unidentified_unique_candidates(catalog, item)
            .into_iter()
            .map(|entry| (entry.id.to_owned(), entry.name.to_owned()))
            .collect()
    })
}

fn only_unique(choices: &[(String, LocalizedText)]) -> Option<String> {
    if let [(id, _)] = choices {
        Some(id.clone())
    } else {
        None
    }
}

fn other_mage_legacies(item: &ParsedItem, catalog: Option<&dyn CatalogView>) -> Vec<String> {
    if item.game != GameVersion::Poe2 {
        return Vec::new();
    }
    let present: BTreeSet<_> = item
        .modifiers
        .iter()
        .filter_map(ParsedModifier::mage_legacy_id)
        .collect();
    let Some(catalog) = catalog.filter(|_| !present.is_empty()) else {
        return Vec::new();
    };
    catalog
        .stats()
        .filter(|stat| {
            stat.game == item.game
                && stat.stat_id.starts_with(ParsedModifier::MAGE_LEGACY_PREFIX)
                && !present.contains(stat.stat_id)
        })
        .map(|stat| stat.stat_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

impl ItemSelection {
    pub(super) fn new(item: ParsedItem, catalog: Option<&dyn CatalogView>) -> Self {
        let equipment = equipment_rows(&item);
        let mut mod_hidden = classify_modifiers(&item, &equipment);
        hide_aggregated_modifiers(&item, catalog, &mut mod_hidden);
        let unique_candidates = unique_choices(&item, catalog);
        let other_mage_legacies = other_mage_legacies(&item, catalog);
        let mut selection = Self {
            mods: vec![false; item.modifiers.len()],
            pseudos: vec![false; item.pseudos.len()],
            equipment,
            margin: if item.is_viscera() { 0 } else { 10 },
            options: QueryOptions {
                identified: item.is_unidentified_unique().then_some(false),
                selected_unique_identity: only_unique(&unique_candidates),
                excluded_stats: other_mage_legacies.clone(),
                fractured: default_fractured_filter(&item),
                sanctified: if item.game == GameVersion::Poe2 && item.flags.sanctified {
                    SanctifiedFilter::Yes
                } else {
                    SanctifiedFilter::Any
                },
                mutated: item.flags.mutated.filter(|_| {
                    item.game == GameVersion::Poe2
                        && item.rarity == ItemRarity::Unique
                        && !item.flags.unidentified
                }),
                min_gem_level: item.gem_level(),
                unidentified_tier: item
                    .unidentified_tier
                    .filter(|&tier| item.game == GameVersion::Poe1 && tier > 0),
                min_quality: item
                    .quality
                    .filter(|&quality| item.rarity == ItemRarity::Gem && quality > 0),
                not_catalysed: item.can_filter_not_catalysed(),
                ..QueryOptions::default()
            },
            unique_candidates,
            other_mage_legacies,
            scope_base_override: None,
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
        };
        if selection.item.is_viscera() {
            selection.select_viscera_implicits();
        }
        selection.select_temple_rooms();
        selection.select_mage_legacies();
        for filter in [MinimumFilter::AreaLevel, MinimumFilter::StoredExperience] {
            if selection.minimum_text(filter).is_some() {
                selection.set_minimum_enabled(filter, true);
            }
        }
        selection
    }

    pub fn scope_base(&self) -> bool {
        self.scope_base_override
            .unwrap_or_else(|| default_scope_base(&self.item))
    }

    pub(crate) fn uses_currency_panel(&self) -> bool {
        self.item.rarity == ItemRarity::Currency
            && !self.item.is_atzoatl_chronicle()
            && !self.item.is_poe2_trial_item()
            && !self.item.is_poe2_logbook()
            && self.item.stored_experience.is_none()
    }

    pub fn set_scope_base(&mut self, scope_base: bool) {
        self.scope_base_override = Some(scope_base);
    }

    pub(super) fn refresh_item(
        &mut self,
        item: ParsedItem,
        catalog: Option<&dyn CatalogView>,
        auto_select_key_mods: bool,
    ) -> bool {
        let mut equipment = equipment_rows(&item);
        let mut mod_hidden = classify_modifiers(&item, &equipment);
        hide_aggregated_modifiers(&item, catalog, &mut mod_hidden);
        let candidates = unique_choices(&item, catalog);
        let exclusions = other_mage_legacies(&item, catalog);
        let choices_changed =
            candidates != self.unique_candidates || exclusions != self.other_mage_legacies;
        if candidates != self.unique_candidates {
            if self.unique_candidates.is_empty() && self.options.selected_unique_identity.is_none()
            {
                self.options.selected_unique_identity = only_unique(&candidates);
            }
            self.unique_candidates = candidates;
        }
        if exclusions != self.other_mage_legacies {
            if self.options.excluded_stats == self.other_mage_legacies {
                self.options.excluded_stats.clone_from(&exclusions);
            }
            self.other_mage_legacies = exclusions;
        }
        if item == self.item && mod_hidden == self.mod_hidden {
            return choices_changed;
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
            self.select_temple_rooms();
            self.select_mage_legacies();
            if self.item.is_viscera() {
                self.select_viscera_implicits();
            } else if auto_select_key_mods {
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

    pub(super) fn restore_trade_filters(&mut self, settings: &Settings) {
        self.options.status = settings.saved_trade_status;
        self.price_currency = match (self.item.game, settings.saved_price_currency.as_deref()) {
            (GameVersion::Poe1, Some("exalted_divine")) => Some("chaos_divine".into()),
            (GameVersion::Poe2, Some("chaos_divine")) => Some("exalted_divine".into()),
            (_, currency) => currency.map(str::to_owned),
        };
        if !self.item.is_viscera() {
            self.margin = settings.saved_mod_margin.min(100);
        }
    }

    pub(super) fn save_trade_filters(&self, settings: &mut Settings) {
        settings.saved_trade_status = self.options.status;
        settings
            .saved_price_currency
            .clone_from(&self.price_currency);
        if !self.item.is_viscera() {
            settings.saved_mod_margin = self.margin;
        }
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

    fn select_temple_rooms(&mut self) {
        if self.item.is_atzoatl_chronicle() {
            for (selected, modifier) in self.mods.iter_mut().zip(&self.item.modifiers) {
                *selected = modifier.temple_room_priority() == Some(TempleRoomPriority::Selected);
            }
        }
    }

    fn select_mage_legacies(&mut self) {
        for (selected, modifier) in self.mods.iter_mut().zip(&self.item.modifiers) {
            *selected |= modifier.mage_legacy_id().is_some();
        }
    }

    fn mage_legacy_id(&self, row: ModRow) -> Option<&str> {
        let ModRow::Modifier(index) = row else {
            return None;
        };
        self.query_shape
            .is_none()
            .then_some(())
            .and_then(|()| self.item.modifiers[index].mage_legacy_id())
    }

    pub fn mage_legacy_count(&self, row: ModRow) -> Option<usize> {
        let id = self.mage_legacy_id(row)?;
        Some(
            self.item
                .modifiers
                .iter()
                .filter(|modifier| modifier.mage_legacy_id() == Some(id))
                .count(),
        )
    }

    fn is_duplicate_mage_legacy(&self, row: ModRow) -> bool {
        let ModRow::Modifier(index) = row else {
            return false;
        };
        self.mage_legacy_id(row).is_some_and(|id| {
            self.item.modifiers[..index]
                .iter()
                .any(|modifier| modifier.mage_legacy_id() == Some(id))
        })
    }

    pub fn is_temple_room(&self, row: ModRow) -> bool {
        matches!(row, ModRow::Modifier(index) if self.item.modifiers[index].temple_room_priority().is_some())
    }

    fn is_excluded_temple_room(&self, row: ModRow) -> bool {
        matches!(row, ModRow::Modifier(index) if self.item.modifiers[index].temple_room_priority() == Some(TempleRoomPriority::Excluded))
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
        let Ok(minimum) = parse_minimum(filter, text) else {
            return false;
        };
        self.apply_minimum(filter, minimum);
        true
    }

    pub fn set_minimum_enabled(&mut self, filter: MinimumFilter, enabled: bool) {
        let value = self.minimum_text(filter).and_then(|text| {
            parse_minimum(filter, text)
                .ok()
                .flatten()
                .or_else(|| filter.initial_text(&self.item)?.parse().ok())
        });
        self.apply_minimum(filter, value.filter(|_| enabled));
    }

    fn apply_minimum(&mut self, filter: MinimumFilter, value: Option<u64>) {
        filter.set_minimum(&mut self.options, value);
        if matches!(filter, MinimumFilter::UnidentifiedTier)
            && value.is_some()
            && self.item.is_unidentified_unique()
        {
            self.options.identified = Some(false);
        }
    }

    pub fn invalid_minimum(&self, filter: MinimumFilter) -> bool {
        self.minimum_text(filter)
            .is_some_and(|text| parse_minimum(filter, text).is_err())
    }

    pub fn set_corruption_filter(&mut self, (corrupted, twice): (CorruptedFilter, Option<bool>)) {
        self.options.corrupted = corrupted;
        self.options.twice_corrupted = twice;
    }

    pub fn set_identification_filter(&mut self, identified: Option<bool>) {
        self.options.identified = identified;
        if identified != Some(false) {
            self.options.unidentified_tier = None;
        }
    }

    pub fn select_unique(&mut self, identity: Option<String>) {
        self.set_scope_base(true);
        if let Some(shape) = &mut self.query_shape {
            shape.item_identity.clone_from(&identity);
            shape.name = None;
            if shape.base_type.is_none() && !self.item.base_type.is_empty() {
                shape.base_type = Some(self.item.base_type.clone());
            }
        }
        self.options.selected_unique_identity = identity;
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
        if let Some(id) = self.mage_legacy_id(row) {
            return self
                .mods
                .iter()
                .zip(&self.item.modifiers)
                .any(|(selected, modifier)| *selected && modifier.mage_legacy_id() == Some(id));
        }
        match row {
            ModRow::Modifier(index) => self.mods[index],
            ModRow::Pseudo(index) => self.pseudos[index],
            ModRow::Equipment(index) => self.equipment[index].enabled,
        }
    }

    pub fn is_row_visible(&self, row: ModRow) -> bool {
        !self.is_excluded_temple_room(row)
            && !self.is_duplicate_mage_legacy(row)
            && (self.show_hidden_mods
                || self.row_selected(row)
                || self.hidden_reason(row).is_none())
    }

    // Count unchecked low-priority rows in either toggle state.
    pub fn hidden_filter_count(&self) -> usize {
        self.rows()
            .filter(|&row| self.hidden_reason(row).is_some() && !self.row_selected(row))
            .count()
    }

    pub fn candidate_filter_count(&self) -> usize {
        self.rows()
            .filter(|&row| {
                !self.is_excluded_temple_room(row) && !self.is_duplicate_mage_legacy(row)
            })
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
            if self.is_duplicate_mage_legacy(row) {
                continue;
            }
            let selected = enabled && self.is_visible_selectable(row);
            self.set_row_selected(row, selected);
        }
    }

    pub fn set_row_selected(&mut self, row: ModRow, selected: bool) {
        if self.is_excluded_temple_room(row) {
            return;
        }
        self.mod_selection_source = ModSelectionSource::Edited;
        if let Some(id) = self.mage_legacy_id(row).map(str::to_owned) {
            for (enabled, modifier) in self.mods.iter_mut().zip(&self.item.modifiers) {
                if modifier.mage_legacy_id() == Some(&id) {
                    *enabled = selected;
                }
            }
            return;
        }
        self.assign_row_selected(row, selected);
    }

    pub(super) fn assign_row_selected(&mut self, row: ModRow, selected: bool) {
        match row {
            ModRow::Modifier(index) => self.mods[index] = selected,
            ModRow::Pseudo(index) => self.pseudos[index] = selected,
            ModRow::Equipment(index) => self.equipment[index].enabled = selected,
        }
    }

    fn has_auto_search_filters(&self) -> bool {
        self.rows().any(|row| self.row_selected(row))
            || (self.scope_base()
                && (self.item.item_identity.is_some()
                    || (!self.item.base_type.is_empty()
                        && (self.item.is_viscera()
                            || (matches!(
                                self.item.rarity,
                                ItemRarity::Normal | ItemRarity::Rare
                            ) && self.item.source_locale == Locale::En)))))
    }

    pub(super) fn can_auto_search(&self, rare_enabled: bool) -> bool {
        is_confirmed_item(&self.item)
            || (self.item.is_viscera() && self.has_auto_search_filters())
            || match self.item.rarity {
                ItemRarity::Normal => self.has_auto_search_filters(),
                ItemRarity::Rare | ItemRarity::Magic => {
                    rare_enabled && self.has_auto_search_filters()
                }
                _ => false,
            }
    }

    pub fn query(&self) -> TradeQuery {
        self.snapshot().build_query()
    }
}

fn is_confirmed_item(item: &ParsedItem) -> bool {
    if item.is_atzoatl_chronicle()
        || (item.game == GameVersion::Poe1 && item.stored_experience.is_some())
    {
        return true;
    }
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
