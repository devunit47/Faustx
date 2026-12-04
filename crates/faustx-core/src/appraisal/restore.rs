use std::collections::BTreeMap;

use faustx_data::{CatalogView, ItemKind, ItemRef, LocalizedText, normalize};

use crate::{
    CorruptedFilter, EquipmentFilters, GameVersion, ItemFlags, ItemRarity, ParsedItem,
    ParsedModifier, PseudoStat, QueryOptions, RangeFilter, SanctifiedFilter, SavedAppraisal,
    SavedAppraisalPreset, SavedAppraisalQueryShape, SavedAppraisalStatRow, SavedEquipmentFilter,
    SavedEquipmentMetric, StatFilter, StatKind, TradeQuery, TradeRarity, VisceraGrade,
    trade_category_names,
};

use super::AppraisalMinimum;
use crate::parser::maps::named_area;

impl SavedAppraisal {
    pub(super) fn from_query(query: &TradeQuery, title: &str, catalog: &dyn CatalogView) -> Self {
        let mut item = item_from_query(query, title, catalog);
        let mut mod_bounds = Vec::new();
        let mut pseudo_bounds = Vec::new();
        let stat_rows = query
            .stats
            .iter()
            .map(|stat| {
                let row = add_stat_row(&mut item, stat, catalog);
                let bounds = RangeFilter {
                    min: stat.min,
                    max: stat.max,
                };
                let bounds = if bounds.is_valid() {
                    bounds
                } else {
                    RangeFilter::default()
                };
                match row {
                    SavedAppraisalStatRow::Modifier(_) => mod_bounds.push(bounds),
                    SavedAppraisalStatRow::Pseudo { .. } => pseudo_bounds.push(bounds),
                }
                row
            })
            .collect();
        let mut equipment = query.equipment.clone();
        let equipment_rows: BTreeMap<_, _> = SavedEquipmentMetric::ALL
            .into_iter()
            .filter_map(|metric| {
                let bounds = std::mem::take(metric.bounds(&mut equipment));
                (!bounds.is_empty()).then_some((
                    metric,
                    SavedEquipmentFilter {
                        enabled: true,
                        bounds,
                    },
                ))
            })
            .collect();
        let scope_base = query.category.is_none()
            || query.item_identity.is_some()
            || query.base_type.is_some()
            || query.name.is_some();
        let mut options = query_options(query, equipment, scope_base);
        if item.is_unidentified_unique() {
            options
                .selected_unique_identity
                .clone_from(&query.item_identity);
        }
        Self {
            mods: vec![true; item.modifiers.len()],
            mod_bounds,
            pseudos: vec![true; item.pseudos.len()],
            pseudo_bounds,
            equipment: equipment_rows,
            margin: 0,
            scope_base,
            preset: SavedAppraisalPreset::Finished,
            influences: vec![true; item.flags.influences.len()],
            price_currency: query.price_currency.clone(),
            price_range_texts: [query.price_range.min, query.price_range.max]
                .map(|bound| bound.map_or_else(String::new, |value| value.to_string())),
            minimum_texts: restore_minimum_texts(&item, &options),
            show_hidden_mods: false,
            conditions_collapsed: false,
            query_shape: Some(SavedAppraisalQueryShape {
                scope_base,
                preset: SavedAppraisalPreset::Finished,
                item_identity: query.item_identity.clone(),
                category: query.category.clone(),
                rarity: query.rarity,
                base_type: query.base_type.clone(),
                name: query.name.clone(),
                stat_rows,
            }),
            options,
            item,
        }
    }
}

fn restore_minimum_texts(item: &ParsedItem, options: &QueryOptions) -> BTreeMap<String, String> {
    AppraisalMinimum::ALL
        .into_iter()
        .filter_map(|filter| {
            let text = filter
                .minimum(options)
                .map(|value| value.to_string())
                .or_else(|| {
                    if matches!(filter, AppraisalMinimum::Quality)
                        && matches!(
                            item.rarity,
                            ItemRarity::Normal
                                | ItemRarity::Magic
                                | ItemRarity::Rare
                                | ItemRarity::Unique
                        )
                    {
                        Some(String::new())
                    } else {
                        filter.initial_text(item)
                    }
                })?;
            Some((filter.key().to_owned(), text))
        })
        .collect()
}

fn query_options(
    query: &TradeQuery,
    equipment: EquipmentFilters,
    scope_base: bool,
) -> QueryOptions {
    QueryOptions {
        status: query.status,
        corrupted: query.corrupted,
        twice_corrupted: query.twice_corrupted,
        identified: query.identified,
        selected_unique_identity: None,
        unidentified_tier: query.unidentified_tier,
        fractured: query.fractured,
        sanctified: query.sanctified,
        mutated: query.mutated,
        min_item_level: query.min_item_level,
        min_gem_level: query.min_gem_level,
        min_quality: query.min_quality,
        not_catalysed: query.not_catalysed,
        min_memory_strands: query.min_memory_strands,
        min_stored_experience: query.min_stored_experience,
        min_empty_prefixes: query.min_empty_prefixes,
        min_empty_suffixes: query.min_empty_suffixes,
        equipment,
        map_filters: (!query.map_filters.is_empty()).then_some(query.map_filters),
        viscera_grade: query.viscera_grade,
        match_base_type: scope_base,
        price_currency: query.price_currency.clone(),
        price_range: query.price_range,
        influences: query.influences.clone(),
        min_margin: 0.,
        selected_stat_ids: None,
        excluded_stats: query.excluded_stats.clone(),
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
                Some(TradeRarity::Unique) => entry.kind == ItemKind::Unique,
                Some(_) => entry.kind != ItemKind::Unique,
                None => true,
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
    let rarity = match query.rarity {
        Some(TradeRarity::Normal | TradeRarity::NonUnique) => ItemRarity::Normal,
        Some(TradeRarity::Magic) => ItemRarity::Magic,
        Some(TradeRarity::Rare) => ItemRarity::Rare,
        Some(TradeRarity::Unique) => ItemRarity::Unique,
        None => match (entry.map(|entry| entry.kind), currency) {
            (Some(ItemKind::Unique), _) => ItemRarity::Unique,
            (Some(ItemKind::BaseType | ItemKind::Map), _) => ItemRarity::Normal,
            (Some(ItemKind::Gem), _) => ItemRarity::Gem,
            (Some(ItemKind::DivinationCard), _) => ItemRarity::DivinationCard,
            (Some(ItemKind::Currency), _) | (_, Some(_)) => ItemRarity::Currency,
            _ if query.name.is_some() => ItemRarity::Unique,
            _ => ItemRarity::Unknown,
        },
    };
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
        .unwrap_or_else(|| restored_title(query, title).to_owned());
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
    let unidentified_tier = query
        .unidentified_tier
        .filter(|&tier| query.game == GameVersion::Poe1 && tier > 0);
    let corrupted = query.game == GameVersion::Poe1
        && query.corrupted == CorruptedFilter::Yes
        && query.twice_corrupted.is_some();
    ParsedItem {
        game: query.game,
        source_locale: query.official_payload_locale(),
        item_class: category
            .as_deref()
            .and_then(|category| trade_category_names(query.game, category))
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
        stored_experience: None,
        quality: None,
        sockets: None,
        properties: entry
            .filter(|entry| matches!(entry.discriminator, Some("blighted" | "uberblighted")))
            .and_then(|entry| named_area(entry.name.en))
            .map(|area| ("map_area".into(), area.into()))
            .into_iter()
            .collect(),
        metrics: None,
        augment_sections: 0,
        modifiers: Vec::new(),
        pseudos: Vec::new(),
        flags: ItemFlags {
            corrupted,
            twice_corrupted: corrupted && query.twice_corrupted == Some(true),
            unidentified: !query.identified.unwrap_or(unidentified_tier.is_none()),
            sanctified: query.game == GameVersion::Poe2
                && query.sanctified == SanctifiedFilter::Yes,
            mutated: query.mutated.filter(|_| query.game == GameVersion::Poe2),
            influences: query.influences.clone(),
            ..ItemFlags::default()
        },
        unidentified_tier,
        map_blight: (query.game == GameVersion::Poe1)
            .then_some(query.map_filters.blight)
            .flatten(),
        viscera_grade: query.viscera_grade,
        raw_text: String::new(),
    }
}

fn restored_title<'a>(query: &TradeQuery, title: &'a str) -> &'a str {
    if query.viscera_grade.is_some() {
        VisceraGrade::split_from(title).0
    } else {
        title
    }
}

fn add_stat_row(
    item: &mut ParsedItem,
    filter: &StatFilter,
    catalog: &dyn CatalogView,
) -> SavedAppraisalStatRow {
    let stat_id = if filter.stat_id == PseudoStat::MAP_MORE_DIVINATION_CARDS {
        PseudoStat::OFFICIAL_MAP_MORE_CARDS
    } else {
        &filter.stat_id
    };
    let stat = catalog
        .stats()
        .find(|stat| stat.game == item.game && stat.stat_id == stat_id);
    let rule = catalog
        .pseudo_rules()
        .find(|rule| rule.game == item.game && rule.pseudo_stat_id == filter.stat_id);
    let kind = stat.map_or_else(
        || StatKind::from_trade_kind(filter.stat_id.split('.').next().unwrap_or_default()),
        |stat| stat.kind,
    );
    let template = stat.map(|stat| stat.template.to_owned());
    let room = crate::TempleRoomPriority::from_stat_id(&filter.stat_id).is_some();
    if !room && (kind == StatKind::Pseudo || rule.is_some()) {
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
    let template = if room {
        template.map(|text| {
            use crate::parser::atzoatl::room_label;
            LocalizedText::new(room_label(&text.ja), room_label(&text.en))
        })
    } else {
        template
    };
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
        rare_only: false,
        quality_effect_percent: None,
        effective_values: Vec::new(),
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
