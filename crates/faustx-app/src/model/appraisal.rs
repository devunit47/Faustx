use std::collections::BTreeMap;

use faustx_core::{
    EquipmentFilters, ItemFlags, ItemRarity, Locale, ParsedItem, ParsedModifier, PseudoStat,
    QueryOptions, RangeFilter, SavedAppraisal, SavedAppraisalQueryShape, SavedAppraisalStatRow,
    SavedEquipmentFilter, StatFilter, StatKind, TradeQuery,
};
use faustx_data::{CatalogView, ItemKind, ItemRef, LocalizedText, normalize};

use super::{
    AppraisalPreset, ItemSelection, MinimumFilter, ModBounds, ModRow, ModSelectionSource,
    equipment::equipment_rows_with,
};

impl From<ModBounds> for RangeFilter {
    fn from(bounds: ModBounds) -> Self {
        Self {
            min: bounds.min,
            max: bounds.max,
        }
    }
}

impl From<RangeFilter> for ModBounds {
    fn from(range: RangeFilter) -> Self {
        Self {
            min: range.min,
            max: range.max,
        }
    }
}

impl MinimumFilter {
    const fn key(self) -> &'static str {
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
        }
    }
}

impl ItemSelection {
    pub(super) fn snapshot(&self) -> SavedAppraisal {
        SavedAppraisal {
            item: self.item.clone(),
            mods: self.mods.clone(),
            mod_bounds: self
                .mod_bounds
                .iter()
                .copied()
                .map(RangeFilter::from)
                .collect(),
            pseudos: self.pseudos.clone(),
            pseudo_bounds: self
                .pseudo_bounds
                .iter()
                .copied()
                .map(RangeFilter::from)
                .collect(),
            equipment: self
                .equipment
                .iter()
                .map(|row| {
                    (
                        row.metric,
                        SavedEquipmentFilter {
                            enabled: row.enabled,
                            bounds: row.bounds.into(),
                        },
                    )
                })
                .collect(),
            margin: self.margin,
            options: self.options.clone(),
            scope_base: self.scope_base,
            preset: self.preset,
            influences: self.influences.clone(),
            price_currency: self.price_currency.clone(),
            price_range_texts: self.price_range_texts.clone(),
            minimum_texts: MinimumFilter::ALL
                .into_iter()
                .filter_map(|filter| {
                    Some((
                        filter.key().to_owned(),
                        self.minimum_text(filter)?.to_owned(),
                    ))
                })
                .collect(),
            show_hidden_mods: self.show_hidden_mods,
            conditions_collapsed: self.conditions_collapsed,
            query_shape: self.query_shape.clone(),
        }
    }

    pub(super) fn from_snapshot(
        mut snapshot: SavedAppraisal,
        catalog: Option<&dyn CatalogView>,
    ) -> Self {
        let mut selection = Self::new(snapshot.item, catalog);
        for (selected, saved) in selection.mods.iter_mut().zip(snapshot.mods) {
            *selected = saved;
        }
        for (bounds, saved) in selection.mod_bounds.iter_mut().zip(snapshot.mod_bounds) {
            *bounds = saved.into();
        }
        for (selected, saved) in selection.pseudos.iter_mut().zip(snapshot.pseudos) {
            *selected = saved;
        }
        for (bounds, saved) in selection
            .pseudo_bounds
            .iter_mut()
            .zip(snapshot.pseudo_bounds)
        {
            *bounds = saved.into();
        }
        for (enabled, saved) in selection.influences.iter_mut().zip(snapshot.influences) {
            *enabled = saved;
        }
        if snapshot.query_shape.is_some() {
            selection.equipment = equipment_rows_with(&selection.item, |metric| {
                snapshot.equipment.contains_key(&metric)
            });
        }
        for row in &mut selection.equipment {
            if let Some(saved) = snapshot.equipment.get(&row.metric) {
                row.enabled = saved.enabled;
                row.bounds = saved.bounds.into();
            }
        }
        selection.margin = snapshot.margin;
        selection.options = snapshot.options;
        selection.scope_base = snapshot.scope_base;
        selection.preset = snapshot.preset;
        selection.price_currency = snapshot.price_currency;
        selection.price_range_texts = snapshot.price_range_texts;
        selection.minimum_texts =
            MinimumFilter::ALL.map(|filter| snapshot.minimum_texts.remove(filter.key()));
        selection.show_hidden_mods = snapshot.show_hidden_mods;
        selection.conditions_collapsed = snapshot.conditions_collapsed;
        selection.mod_selection_source = ModSelectionSource::Edited;
        selection.query_shape = snapshot.query_shape;
        selection
    }

    pub(super) fn from_query(query: &TradeQuery, title: &str, catalog: &dyn CatalogView) -> Self {
        let mut item = item_from_query(query, title, catalog);
        let stat_rows: Vec<_> = query
            .stats
            .iter()
            .map(|filter| add_stat_row(&mut item, filter, catalog))
            .collect();
        let mut selection = Self::new(item, Some(catalog));
        for (row, stat) in stat_rows.iter().zip(&query.stats) {
            let row = match *row {
                SavedAppraisalStatRow::Modifier(index) => ModRow::Modifier(index),
                SavedAppraisalStatRow::Pseudo { index, .. } => ModRow::Pseudo(index),
            };
            selection.set_row_selected(row, true);
            selection.set_bounds(
                row,
                ModBounds {
                    min: stat.min,
                    max: stat.max,
                },
            );
        }
        let mut equipment = query.equipment.clone();
        selection.equipment = equipment_rows_with(&selection.item, |metric| {
            !metric.bounds(&mut equipment).is_empty()
        });
        for row in &mut selection.equipment {
            row.bounds = std::mem::take(row.metric.bounds(&mut equipment)).into();
            row.enabled = row.bounds != ModBounds::default();
        }
        selection.scope_base = query.category.is_none()
            || query.item_identity.is_some()
            || query.base_type.is_some()
            || query.name.is_some();
        if query.rarity.is_none()
            && matches!(
                selection.item.rarity,
                ItemRarity::Normal | ItemRarity::Unknown
            )
            && selection.item.category.is_some()
            && query.stats.is_empty()
            && selection.equipment.is_empty()
        {
            selection.preset = AppraisalPreset::BaseItem;
        }
        selection.margin = 0;
        selection.mod_selection_source = ModSelectionSource::Edited;
        selection.influences.fill(true);
        selection.price_currency.clone_from(&query.price_currency);
        selection.price_range_texts = [query.price_range.min, query.price_range.max]
            .map(|bound| bound.map_or_else(String::new, |value| value.to_string()));
        selection.options = query_options(query, equipment, selection.scope_base);
        if matches!(
            selection.item.rarity,
            ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare | ItemRarity::Unique
        ) {
            selection.minimum_texts[MinimumFilter::Quality as usize] = Some(String::new());
        }
        for filter in MinimumFilter::ALL {
            if let Some(minimum) = filter.minimum(&selection.options) {
                selection.minimum_texts[filter as usize] = Some(minimum.to_string());
            }
        }
        selection.query_shape = Some(SavedAppraisalQueryShape {
            scope_base: selection.scope_base,
            preset: selection.preset,
            item_identity: query.item_identity.clone(),
            category: query.category.clone(),
            rarity: query.rarity,
            base_type: query.base_type.clone(),
            name: query.name.clone(),
            stat_rows,
        });
        selection
    }

    pub(super) fn apply_query_shape(&self, query: &mut TradeQuery) {
        let Some(shape) = &self.query_shape else {
            return;
        };
        if self.preset == shape.preset {
            query.rarity = shape.rarity;
            if self.scope_base == shape.scope_base {
                query.item_identity.clone_from(&shape.item_identity);
                query.category.clone_from(&shape.category);
                query.base_type.clone_from(&shape.base_type);
                query.name.clone_from(&shape.name);
            }
        }
        if self.preset == AppraisalPreset::Finished {
            query.stats = shape
                .stat_rows
                .iter()
                .filter_map(|row| self.restored_stat(row))
                .collect();
        }
    }

    /// The query already supplies API bounds. Clipboard aggregation sorts and
    /// merges IDs, which would change the order and grouping of saved filters.
    fn restored_stat(&self, row: &SavedAppraisalStatRow) -> Option<StatFilter> {
        let (stat_id, alternate_stat_ids, row) = match row {
            &SavedAppraisalStatRow::Modifier(index) => {
                let modifier = self.item.modifiers.get(index)?;
                (
                    modifier.stat_id.as_ref()?,
                    &modifier.ambiguous_stat_ids,
                    ModRow::Modifier(index),
                )
            }
            SavedAppraisalStatRow::Pseudo {
                index,
                alternate_stat_ids,
            } => (
                &self.item.pseudos.get(*index)?.stat_id,
                alternate_stat_ids,
                ModRow::Pseudo(*index),
            ),
        };
        self.row_selected(row).then(|| {
            let bounds = self.bounds(row);
            StatFilter {
                stat_id: stat_id.clone(),
                alternate_stat_ids: alternate_stat_ids.clone(),
                min: bounds.min,
                max: bounds.max,
            }
        })
    }
}

fn query_options(
    query: &TradeQuery,
    equipment: EquipmentFilters,
    scope_base: bool,
) -> QueryOptions {
    QueryOptions {
        status: query.status,
        listed_within: query.listed_within,
        corrupted: query.corrupted,
        fractured: query.fractured,
        min_item_level: query.min_item_level,
        min_gem_level: query.min_gem_level,
        min_quality: query.min_quality,
        min_memory_strands: query.min_memory_strands,
        min_empty_prefixes: query.min_empty_prefixes,
        min_empty_suffixes: query.min_empty_suffixes,
        equipment,
        match_base_type: scope_base,
        price_currency: query.price_currency.clone(),
        price_range: query.price_range,
        influences: query.influences.clone(),
        min_margin: 0.,
        selected_stat_ids: None,
    }
}

fn catalog_item<'a>(
    query: &TradeQuery,
    title: &str,
    catalog: &'a dyn CatalogView,
) -> Option<ItemRef<'a>> {
    let same_game = catalog.items().filter(|entry| entry.game == query.game);
    if let Some(id) = &query.item_identity {
        return same_game.into_iter().find(|entry| entry.id == id);
    }
    let names: Vec<_> = query
        .name
        .as_deref()
        .or(query.base_type.as_deref())
        .map_or_else(
            || title.split(" / ").map(normalize).collect(),
            |name| vec![normalize(name)],
        );
    same_game.into_iter().find(|entry| {
        query
            .category
            .as_ref()
            .is_none_or(|category| category == entry.category)
            && match query.rarity {
                Some(ItemRarity::Unique) => entry.kind == ItemKind::Unique,
                Some(ItemRarity::Normal | ItemRarity::Magic | ItemRarity::Rare) => {
                    entry.kind != ItemKind::Unique
                }
                _ => true,
            }
            && [entry.name.en, entry.name.ja]
                .into_iter()
                .chain(entry.aliases.iter())
                .any(|name| !name.is_empty() && names.contains(&normalize(name)))
    })
}

fn item_from_query(query: &TradeQuery, title: &str, catalog: &dyn CatalogView) -> ParsedItem {
    let entry = catalog_item(query, title, catalog);
    let currency = query.item_identity.as_ref().and_then(|id| {
        catalog
            .currencies()
            .find(|entry| entry.game == query.game && entry.id == id)
    });
    let rarity = query
        .rarity
        .unwrap_or_else(|| match (entry.map(|entry| entry.kind), currency) {
            (Some(ItemKind::Unique), _) => ItemRarity::Unique,
            (Some(ItemKind::BaseType | ItemKind::Map), _) => ItemRarity::Normal,
            (Some(ItemKind::Gem), _) => ItemRarity::Gem,
            (Some(ItemKind::DivinationCard), _) => ItemRarity::DivinationCard,
            (Some(ItemKind::Currency), _) | (_, Some(_)) => ItemRarity::Currency,
            _ if query.name.is_some() => ItemRarity::Unique,
            _ => ItemRarity::Unknown,
        });
    let localized_name = entry
        .map(|entry| entry.name.to_owned())
        .or_else(|| currency.map(|entry| entry.name.to_owned()));
    let localized_base_type = entry.and_then(|entry| {
        entry
            .base_type
            .or_else(|| (entry.kind != ItemKind::Unique).then_some(entry.name))
            .map(faustx_data::TextRef::to_owned)
    });
    let name = query
        .name
        .clone()
        .or_else(|| localized_name.as_ref().map(|text| text.en.clone()))
        .unwrap_or_else(|| title.to_owned());
    let base_type = query
        .base_type
        .clone()
        .or_else(|| localized_base_type.as_ref().map(|text| text.en.clone()))
        .unwrap_or_default();
    let category = query.category.clone().or_else(|| {
        entry
            .map(|entry| entry.category.to_owned())
            .filter(|category| !category.is_empty())
    });
    ParsedItem {
        game: query.game,
        source_locale: Locale::En,
        item_class: category
            .as_deref()
            .and_then(|category| faustx_core::trade_category_names(query.game, category))
            .map_or_else(String::new, |(_, en)| en.to_owned()),
        category,
        rarity,
        name,
        base_type,
        item_identity: query
            .item_identity
            .clone()
            .or_else(|| entry.map(|entry| entry.id.to_owned())),
        localized_name,
        localized_base_type,
        item_level: None,
        memory_strands: None,
        quality: None,
        sockets: None,
        properties: BTreeMap::new(),
        metrics: None,
        augment_sections: 0,
        modifiers: Vec::new(),
        pseudos: Vec::new(),
        flags: ItemFlags {
            influences: query.influences.clone(),
            ..ItemFlags::default()
        },
        raw_text: String::new(),
    }
}

fn add_stat_row(
    item: &mut ParsedItem,
    filter: &StatFilter,
    catalog: &dyn CatalogView,
) -> SavedAppraisalStatRow {
    let stat = catalog
        .stats()
        .find(|stat| stat.game == item.game && stat.stat_id == filter.stat_id);
    let rule = catalog
        .pseudo_rules()
        .find(|rule| rule.game == item.game && rule.pseudo_stat_id == filter.stat_id);
    let kind = stat.map_or_else(
        || StatKind::from_trade_kind(filter.stat_id.split('.').next().unwrap_or_default()),
        |stat| stat.kind,
    );
    let template = stat.map(|stat| stat.template.to_owned());
    if kind == StatKind::Pseudo || rule.is_some() {
        let index = item.pseudos.len();
        item.pseudos.push(PseudoStat {
            stat_id: filter.stat_id.clone(),
            label: rule
                .map(|rule| rule.label.to_owned())
                .or(template)
                .unwrap_or_else(|| LocalizedText::new(&filter.stat_id, &filter.stat_id)),
            value: 0.,
        });
        return SavedAppraisalStatRow::Pseudo {
            index,
            alternate_stat_ids: filter.alternate_stat_ids.clone(),
        };
    }
    let index = item.modifiers.len();
    item.modifiers.push(ParsedModifier {
        raw_text: template
            .as_ref()
            .map_or_else(|| filter.stat_id.clone(), |text| text.en.clone()),
        kind,
        values: Vec::new(),
        negated: false,
        tier: None,
        affix: None,
        affix_kind: None,
        quality_effect_percent: None,
        roll_ranges: Vec::new(),
        roll_min: None,
        roll_max: None,
        stat_id: Some(filter.stat_id.clone()),
        ambiguous_stat_ids: filter.alternate_stat_ids.clone(),
        matched_template: template,
        is_local: stat.is_some_and(|stat| {
            item.category
                .as_ref()
                .is_some_and(|category| stat.local_categories.iter().any(|local| local == category))
        }),
    });
    SavedAppraisalStatRow::Modifier(index)
}
