use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use faustx_data::{CatalogView, CurrencyRef, ItemKind, ItemRef, LookupHit, LookupKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::appraisal::{AppraisalConditions, AppraisalRows};
use crate::model::{
    AutoBoundMode, CorruptedFilter, EquipmentFilters, FracturedFilter, GameVersion, Influence,
    ItemRarity, ListedWithin, Locale, ParsedItem, RangeFilter, StatFilter, TradeQuery, TradeStatus,
};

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

/// Combines selected rows that share the same set of trade stat IDs.
#[derive(Debug, Default)]
pub struct StatBounds {
    min: f64,
    max: f64,
    has_min: bool,
    has_max: bool,
}

impl StatBounds {
    /// Converts a row to API bounds before adding its contribution.
    pub fn add(&mut self, min: Option<f64>, max: Option<f64>, roll: Option<f64>, negated: bool) {
        let (min, max, roll) = if negated {
            (
                max.map(|value| -value),
                min.map(|value| -value),
                roll.map(|value| -value),
            )
        } else {
            (min, max, roll)
        };
        // When another row supplies a bound, this row contributes its copied roll
        // to that side. Clamp the fallback to any bound supplied by this row.
        let roll = roll.map(|roll| {
            let roll = min.map_or(roll, |min| roll.max(min));
            max.map_or(roll, |max| roll.min(max))
        });
        self.min += min.or(roll).or(max).unwrap_or_default();
        self.max += max.or(roll).or(min).unwrap_or_default();
        self.has_min |= min.is_some();
        self.has_max |= max.is_some();
    }

    #[must_use]
    pub fn into_filter(self, stat_id: String) -> StatFilter {
        let range = self.range();
        StatFilter {
            stat_id,
            alternate_stat_ids: Vec::new(),
            min: range.min,
            max: range.max,
        }
    }

    #[must_use]
    pub fn range(self) -> RangeFilter {
        RangeFilter {
            min: (self.has_min && self.min.is_finite()).then_some(self.min),
            max: (self.has_max && self.max.is_finite()).then_some(self.max),
        }
    }
}

#[must_use]
pub fn build_trade_query(item: &ParsedItem, options: &QueryOptions) -> TradeQuery {
    AppraisalConditions::from(options.clone()).build_query(item)
}

#[derive(Default)]
struct StatGroup {
    automatic: StatBounds,
    with_overrides: StatBounds,
    has_override: bool,
}

impl StatGroup {
    fn add_override(
        &mut self,
        bounds: RangeFilter,
        roll: Option<f64>,
        margin: f64,
        negated: bool,
        mode: AutoBoundMode,
    ) {
        self.has_override |= !bounds.is_empty();
        self.with_overrides.add(
            bounds.effective_min(roll, margin, negated, mode),
            bounds.effective_max(roll, margin, mode),
            roll,
            negated,
        );
    }
}

pub(crate) fn collect_stats(
    item: &ParsedItem,
    options: &QueryOptions,
    rows: Option<&AppraisalRows>,
) -> Vec<StatFilter> {
    let margin = if options.min_margin.is_finite() {
        options.min_margin.clamp(0.0, 1.0)
    } else {
        QueryOptions::default().min_margin
    };
    let mut selected: BTreeMap<Vec<&str>, StatGroup> = BTreeMap::new();
    let mut selected_ids = HashSet::new();
    let has_overrides = rows.is_some_and(|rows| {
        rows.modifiers
            .iter()
            .chain(&rows.pseudos)
            .flatten()
            .any(|bounds| !bounds.is_empty())
    });
    for (index, modifier) in item.modifiers.iter().enumerate() {
        let bounds = rows.and_then(|rows| rows.modifier(index));
        if rows.is_some() && bounds.is_none() {
            continue;
        }
        let matched_ids = modifier.matched_stat_ids();
        if matched_ids.is_empty()
            || (rows.is_none()
                && !options.selected_stat_ids.as_ref().map_or_else(
                    || matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare),
                    |ids| {
                        ids.iter()
                            .any(|selected| matched_ids.contains(&selected.as_str()))
                    },
                ))
        {
            continue;
        }
        if rows.is_some()
            && !item.pseudos.is_empty()
            && let Some(id) = modifier
                .stat_id
                .as_ref()
                .or(modifier.ambiguous_stat_ids.first())
        {
            selected_ids.insert(id.as_str());
        }
        let roll = modifier.trade_value();
        let mode = modifier.auto_bound_mode();
        let group = selected.entry(matched_ids).or_default();
        group.automatic.add(
            roll.and_then(|value| mode.automatic_min(value, margin)),
            roll.and_then(|value| mode.automatic_max(value, margin)),
            roll,
            modifier.negated,
        );
        if has_overrides && let Some(bounds) = bounds {
            group.add_override(bounds, roll, options.min_margin, modifier.negated, mode);
        }
    }
    for (index, pseudo) in item.pseudos.iter().enumerate() {
        if rows.is_some_and(|rows| rows.pseudo(index).is_some()) {
            selected_ids.insert(pseudo.stat_id.as_str());
        }
    }
    for (index, pseudo) in item.pseudos.iter().enumerate() {
        let id = pseudo.stat_id.as_str();
        let enabled = if rows.is_some() {
            selected_ids.contains(id)
        } else {
            options
                .selected_stat_ids
                .as_ref()
                .is_some_and(|ids| ids.contains(&pseudo.stat_id))
        };
        if !enabled {
            continue;
        }
        let group = selected.entry(vec![id]).or_default();
        let mode = AutoBoundMode::MinWithMargin;
        let roll = Some(pseudo.value);
        // For an unedited filter the last pseudo with the same ID takes precedence.
        group.automatic = StatBounds::default();
        group
            .automatic
            .add(mode.automatic_min(pseudo.value, margin), None, roll, false);
        if has_overrides && let Some(bounds) = rows.and_then(|rows| rows.pseudo(index)) {
            group.add_override(bounds, roll, options.min_margin, false, mode);
        }
    }
    selected
        .into_iter()
        .filter_map(|(ids, group)| {
            let (first, rest) = ids.split_first()?;
            let bounds = if group.has_override {
                group.with_overrides
            } else {
                group.automatic
            };
            let mut filter = bounds.into_filter((*first).to_owned());
            filter.alternate_stat_ids = rest.iter().copied().map(str::to_owned).collect();
            Some(filter)
        })
        .collect()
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

pub(crate) fn valid_raw_official_payload(payload: &Value) -> bool {
    payload.get("sort").is_none_or(Value::is_object)
        && payload.get("query").is_some_and(|query| {
            let optional_type = |key, valid: fn(&Value) -> bool| query.get(key).is_none_or(valid);
            query.is_object()
                && optional_type("term", Value::is_string)
                && ["name", "type", "category"].into_iter().all(|key| {
                    optional_type(key, |value| {
                        value.is_string()
                            || (value.is_object()
                                && value.get("option").is_none_or(Value::is_string))
                    })
                })
                && optional_type("status", |status| {
                    status.is_object() && status.get("option").is_none_or(Value::is_string)
                })
                && optional_type("stats", |stats| {
                    stats
                        .as_array()
                        .is_some_and(|groups| groups.iter().all(valid_stat_group))
                })
                && optional_type("filters", |filters| {
                    filters.as_object().is_some_and(|groups| {
                        groups.values().all(|group| {
                            group.is_object()
                                && group.get("disabled").is_none_or(Value::is_boolean)
                                && group.get("filters").is_none_or(Value::is_object)
                        })
                    })
                })
        })
}

fn valid_stat_group(group: &Value) -> bool {
    let valid_options = |value: &Value| {
        value.is_object()
            && value.get("disabled").is_none_or(Value::is_boolean)
            && value.get("value").is_none_or(Value::is_object)
    };
    valid_options(group)
        && group.get("type").is_none_or(Value::is_string)
        && group.get("filters").is_none_or(|filters| {
            filters.as_array().is_some_and(|filters| {
                filters.iter().all(|filter| {
                    valid_options(filter) && filter.get("id").is_some_and(Value::is_string)
                })
            })
        })
}

impl TradeQuery {
    pub(crate) fn has_valid_raw_official_payload(&self) -> bool {
        self.raw_official_payload
            .as_ref()
            .is_none_or(valid_raw_official_payload)
    }

    pub(crate) fn has_valid_stat_filters(&self) -> bool {
        if let Some(payload) = &self.raw_official_payload {
            return payload.get("query").is_some_and(Value::is_object);
        }
        self.stats.iter().all(|filter| {
            !filter.stat_id.trim().is_empty()
                && filter
                    .alternate_stat_ids
                    .iter()
                    .all(|id| !id.trim().is_empty())
                && RangeFilter {
                    min: filter.min,
                    max: filter.max,
                }
                .is_valid()
        }) && self.price_range.is_valid_price()
            && self
                .equipment
                .ranges()
                .into_iter()
                .flatten()
                .all(|(_, range)| range.is_valid())
    }

    /// Builds the request body for the corresponding game's official Trade search endpoint.
    #[must_use]
    pub fn to_official_payload(&self, catalog: &dyn CatalogView) -> Value {
        if let Some(payload) = &self.raw_official_payload {
            return payload.clone();
        }
        let item = self.catalog_item(catalog);
        let mut query = json!({
            "status": { "option": self.status.official_option() },
            "stats": self.stat_groups()
        });
        if let Some(item) = item {
            let selector = |option: &str| {
                item.discriminator.map_or_else(
                    || json!(option),
                    |disc| json!({ "option": option, "discriminator": disc }),
                )
            };
            let primary = selector(item.trade_type.unwrap_or(item.name.en));
            if item.kind == ItemKind::Unique {
                query["name"] = primary;
                if let Some(base) = item.base_type.filter(|base| !base.en.trim().is_empty()) {
                    query["type"] = selector(base.en);
                }
            } else {
                query["type"] = primary;
            }
        } else if let Some(currency) = self.catalog_currency(catalog) {
            query["type"] = json!(currency.name.en);
        } else {
            for (key, value) in [("name", &self.name), ("type", &self.base_type)] {
                if let Some(value) = value.as_deref().filter(|value| !value.trim().is_empty()) {
                    query[key] = json!(value);
                }
            }
        }
        if let Some(category) = self
            .category
            .as_deref()
            .or_else(|| item.map(|item| item.category))
            .filter(|category| !category.is_empty())
        {
            query["filters"]["type_filters"]["filters"]["category"] = json!({ "option": category });
        }
        let rarity = match self.rarity {
            Some(ItemRarity::Normal) => Some("normal"),
            Some(ItemRarity::Magic) => Some("magic"),
            Some(ItemRarity::Rare) => Some("rare"),
            Some(ItemRarity::Unique) => Some("unique"),
            _ => None,
        };
        if let Some(rarity) = rarity {
            query["filters"]["type_filters"]["filters"]["rarity"] = json!({ "option": rarity });
        }
        self.apply_trade_filters(&mut query);
        json!({ "query": query, "sort": { "price": "asc" } })
    }

    fn stat_groups(&self) -> Vec<Value> {
        let mut and_filters = Vec::new();
        let mut groups = vec![Value::Null];
        for stat in &self.stats {
            if stat.alternate_stat_ids.is_empty() {
                and_filters.push(stat_payload(&stat.stat_id, stat));
            } else {
                let mut ids = vec![stat.stat_id.as_str()];
                ids.extend(stat.alternate_stat_ids.iter().map(String::as_str));
                ids.sort_unstable();
                ids.dedup();
                let filters: Vec<_> = ids.into_iter().map(|id| stat_payload(id, stat)).collect();
                groups.push(json!({ "type": "count", "value": { "min": 1 }, "filters": filters }));
            }
        }
        for (id, min) in [
            (
                "pseudo.pseudo_number_of_empty_prefix_mods",
                self.min_empty_prefixes,
            ),
            (
                "pseudo.pseudo_number_of_empty_suffix_mods",
                self.min_empty_suffixes,
            ),
        ] {
            if let Some(min) = min
                && !self.stats.iter().any(|stat| stat.stat_id == id)
            {
                and_filters.push(json!({ "id": id, "value": { "min": min } }));
            }
        }
        groups[0] = json!({ "type": "and", "filters": and_filters });
        groups
    }

    /// Builds a browser link using an English-host search ID or a localized query payload.
    #[must_use]
    pub fn official_browser_url(
        &self,
        catalog: &dyn CatalogView,
        locale: Locale,
        league: &str,
        en_search_id: Option<&str>,
    ) -> String {
        if let Some(payload) = &self.raw_official_payload {
            let source = self.official_payload_locale();
            return match en_search_id.filter(|id| !id.trim().is_empty()) {
                Some(id) => official_trade_url(self.game, Locale::En, league, id),
                None => official_trade_query_url(self.game, source, league, payload),
            };
        }
        let mut payload = self.to_official_payload(catalog);
        if locale == Locale::Ja && self.localize_selector(catalog, &mut payload["query"]) {
            return official_trade_query_url(self.game, Locale::Ja, league, &payload);
        }
        if let Some(id) = en_search_id.filter(|id| !id.trim().is_empty()) {
            return official_trade_url(self.game, Locale::En, league, id);
        }
        official_trade_query_url(self.game, Locale::En, league, &payload)
    }

    pub(crate) fn official_payload_locale(&self) -> Locale {
        self.raw_official_payload
            .as_ref()
            .and_then(|payload| {
                ["name", "type"].into_iter().find_map(|key| {
                    crate::trade_import::selector(&payload["query"][key]).filter(|text| {
                        text.chars().any(
                            |ch| matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'),
                        )
                    })
                })
            })
            .map_or(Locale::En, |_| Locale::Ja)
    }

    fn catalog_item<'a>(&self, catalog: &'a dyn CatalogView) -> Option<ItemRef<'a>> {
        let id = self.item_identity.as_deref()?;
        catalog
            .items()
            .find(|entry| entry.game == self.game && entry.id == id)
    }

    fn catalog_currency<'a>(&self, catalog: &'a dyn CatalogView) -> Option<CurrencyRef<'a>> {
        let id = self.item_identity.as_deref()?;
        catalog
            .currencies()
            .find(|entry| entry.game == self.game && entry.id == id)
    }

    fn localize_selector(&self, catalog: &dyn CatalogView, query: &mut Value) -> bool {
        let keys = ["name", "type"];
        if keys.iter().all(|key| query.get(*key).is_none()) {
            return true;
        }
        let item = self.catalog_item(catalog);
        let currency = if item.is_none() {
            self.catalog_currency(catalog)
        } else {
            None
        };
        let mut translations = [None; 2];
        for (key, translation) in keys.into_iter().zip(&mut translations) {
            let Some(selector) = query.get(key) else {
                continue;
            };
            let japanese = if let Some(entry) = item {
                if entry.kind == ItemKind::Unique && key == "type" {
                    entry.base_type.map(|base| base.ja)
                } else {
                    Some(entry.trade_type.unwrap_or(entry.name.ja))
                }
            } else if let Some(entry) = currency {
                Some(entry.name.ja)
            } else {
                crate::trade_import::selector(selector).and_then(|english| {
                    self.translate_raw_selector(catalog, english, key == "name")
                })
            };
            let Some(japanese) = japanese.filter(|name| !name.trim().is_empty()) else {
                return false;
            };
            *translation = Some(japanese);
        }
        for (key, japanese) in keys.into_iter().zip(translations) {
            if let Some(japanese) = japanese {
                let selector = &mut query[key];
                if let Some(option) = selector.get_mut("option") {
                    *option = json!(japanese);
                } else {
                    *selector = json!(japanese);
                }
            }
        }
        true
    }

    fn translate_raw_selector<'a>(
        &self,
        catalog: &'a dyn CatalogView,
        english: &str,
        is_name: bool,
    ) -> Option<&'a str> {
        let items = catalog
            .items()
            .filter(|entry| entry.game == self.game && (entry.kind == ItemKind::Unique) == is_name)
            .map(|entry| entry.name);
        let currencies = catalog
            .currencies()
            .filter(|entry| !is_name && entry.game == self.game)
            .map(|entry| entry.name);
        let mut translations = items
            .chain(currencies)
            .filter(|name| name.en == english)
            .map(|name| name.ja);
        let japanese = translations.next()?;
        translations
            .all(|other| other == japanese)
            .then_some(japanese)
    }

    fn apply_trade_filters(&self, query: &mut Value) {
        let groups = match self.game {
            GameVersion::Poe1 => ["weapon_filters", "armour_filters"],
            GameVersion::Poe2 => ["equipment_filters"; 2],
        };
        for (group, ranges) in groups.into_iter().zip(self.equipment.ranges()) {
            for (key, range) in ranges {
                if !range.is_empty() && range.is_valid() {
                    query["filters"][group]["filters"][key] = json!(range);
                }
            }
        }
        let counts: &[(&str, &str, Option<u32>)] = match self.game {
            GameVersion::Poe1 => &[
                ("socket_filters", "sockets", self.equipment.min_sockets),
                ("socket_filters", "links", self.equipment.min_links),
            ],
            GameVersion::Poe2 => &[(
                "equipment_filters",
                "rune_sockets",
                self.equipment.min_rune_sockets,
            )],
        };
        for &(group, key, min) in counts {
            if let Some(min) = min {
                query["filters"][group]["filters"][key] = json!({ "min": min });
            }
        }
        let indexed = match self.listed_within {
            ListedWithin::Any => None,
            ListedWithin::OneDay => Some("1day"),
            ListedWithin::ThreeDays => Some("3days"),
            ListedWithin::OneWeek => Some("1week"),
            ListedWithin::TwoWeeks => Some("2weeks"),
        };
        if let Some(indexed) = indexed {
            query["filters"]["trade_filters"]["filters"]["indexed"] = json!({ "option": indexed });
        }
        if self.price_currency.is_some()
            || (!self.price_range.is_empty() && self.price_range.is_valid())
        {
            let mut price = json!(self.price_range);
            if let Some(currency) = &self.price_currency {
                price["option"] = json!(currency);
            }
            query["filters"]["trade_filters"]["filters"]["price"] = price;
        }
        if self.game == GameVersion::Poe1 {
            if let Some(level) = self.min_memory_strands {
                query["filters"]["misc_filters"]["filters"]["memory_level"] =
                    json!({ "min": level });
            }
            for influence in &self.influences {
                let key = match influence {
                    Influence::Shaper => "shaper_item",
                    Influence::Elder => "elder_item",
                    Influence::Crusader => "crusader_item",
                    Influence::Hunter => "hunter_item",
                    Influence::Redeemer => "redeemer_item",
                    Influence::Warlord => "warlord_item",
                };
                query["filters"]["misc_filters"]["filters"][key] = json!({ "option": "true" });
            }
        }
        let corrupted = match self.corrupted {
            CorruptedFilter::Any => None,
            CorruptedFilter::No => Some("false"),
            CorruptedFilter::Yes => Some("true"),
        };
        if let Some(corrupted) = corrupted {
            query["filters"]["misc_filters"]["filters"]["corrupted"] =
                json!({ "option": corrupted });
        }
        let fractured = match self.fractured {
            FracturedFilter::Any => None,
            FracturedFilter::No => Some("false"),
            FracturedFilter::Yes => Some("true"),
        };
        if let Some(fractured) = fractured {
            query["filters"]["misc_filters"]["filters"]["fractured_item"] =
                json!({ "option": fractured });
        }
        let level_and_quality_group = match self.game {
            GameVersion::Poe1 => "misc_filters",
            GameVersion::Poe2 => "type_filters",
        };
        for (group, key, minimum) in [
            (level_and_quality_group, "ilvl", self.min_item_level),
            ("misc_filters", "gem_level", self.min_gem_level),
            (level_and_quality_group, "quality", self.min_quality),
        ] {
            if let Some(min) = minimum {
                query["filters"][group]["filters"][key] = json!({ "min": min });
            }
        }
    }
}

impl EquipmentFilters {
    fn ranges(&self) -> [[(&'static str, RangeFilter); 5]; 2] {
        [
            [
                ("dps", self.dps),
                ("pdps", self.pdps),
                ("edps", self.edps),
                ("aps", self.aps),
                ("crit", self.crit),
            ],
            [
                ("ar", self.armour),
                ("ev", self.evasion),
                ("es", self.energy_shield),
                ("ward", self.ward),
                ("block", self.block),
            ],
        ]
    }
}

fn stat_payload(id: &str, stat: &StatFilter) -> Value {
    let mut filter = json!({ "id": id });
    if let Some(min) = stat.min.filter(|value| value.is_finite()) {
        filter["value"]["min"] = json!(min);
    }
    if let Some(max) = stat.max.filter(|value| value.is_finite()) {
        filter["value"]["max"] = json!(max);
    }
    filter
}

/// Returns a localized search results URL with each path component encoded independently.
#[must_use]
pub fn official_trade_url(
    game: GameVersion,
    locale: Locale,
    league: &str,
    search_id: &str,
) -> String {
    format!(
        "{}/{}",
        trade_search_page(game, locale, league),
        encode_segment(search_id)
    )
}

/// Builds a browser link with the search payload embedded in its query string.
#[must_use]
pub fn official_trade_query_url(
    game: GameVersion,
    locale: Locale,
    league: &str,
    payload: &Value,
) -> String {
    format!(
        "{}?q={}",
        trade_search_page(game, locale, league),
        encode_segment(&payload.to_string())
    )
}

fn trade_search_page(game: GameVersion, locale: Locale, league: &str) -> String {
    let host = match locale {
        Locale::Ja => "jp",
        Locale::En => "www",
    };
    let path = match game {
        GameVersion::Poe1 => "trade/search",
        GameVersion::Poe2 => "trade2/search/poe2",
    };
    format!(
        "https://{host}.pathofexile.com/{path}/{}",
        encode_segment(league)
    )
}

pub(crate) fn encode_segment(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    let dot_segment = matches!(text, "." | "..");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'~')
            || (byte == b'.' && !dot_segment)
        {
            encoded.push(char::from(byte));
        } else if write!(encoded, "%{byte:02X}").is_err() {
            // Formatting into a String is infallible.
            return encoded;
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_data::Catalog;

    const OLD_QUERY: &str = r#"{"game":"poe1","rarity":"rare","status":"available","stats":[]}"#;

    #[test]
    fn smaller_rolls_use_automatic_maximum_in_trade_queries() {
        use faustx_data::{LocalizedText, StatEntry, StatKind};

        for (game, kind, id, template, line, negated, maximum) in [
            (
                GameVersion::Poe1,
                StatKind::Enchant,
                "enchant.stat_3086156145",
                "Adds # Passive Skills",
                "Adds 8 Passive Skills (enchant)",
                false,
                8.,
            ),
            (
                GameVersion::Poe1,
                StatKind::Explicit,
                "explicit.stat_1085446536",
                "Adds # Small Passive Skills which grant nothing",
                "Adds 3 Small Passive Skills which grant nothing",
                false,
                3.,
            ),
            (
                GameVersion::Poe1,
                StatKind::Crafted,
                "crafted.stat_677564538",
                "Non-Channelling Skills have # to Total Mana Cost",
                "Non-Channelling Skills have -7 to Total Mana Cost (crafted)",
                false,
                -6.3,
            ),
            (
                GameVersion::Poe2,
                StatKind::Explicit,
                "explicit.stat_396200591",
                "Skills have # seconds to Cooldown",
                "Skills have -3.5 seconds to Cooldown",
                false,
                -3.15,
            ),
            (
                GameVersion::Poe1,
                StatKind::Explicit,
                "explicit.stat_3853018505",
                "#% increased Physical Damage taken",
                "42% increased Physical Damage taken",
                false,
                46.2,
            ),
            (
                GameVersion::Poe1,
                StatKind::Explicit,
                "explicit.stat_3639275092",
                "#% increased Attribute Requirements",
                "30% increased Attribute Requirements",
                false,
                33.,
            ),
            (
                GameVersion::Poe1,
                StatKind::Explicit,
                "explicit.stat_3639275092",
                "#% increased Attribute Requirements",
                "30% reduced Attribute Requirements",
                true,
                -27.,
            ),
        ] {
            let catalog = Catalog {
                stats: vec![StatEntry {
                    game,
                    stat_id: id.into(),
                    template: LocalizedText::new("", template),
                    kind,
                    local_categories: Vec::new(),
                }],
                ..Catalog::default()
            };
            let item = crate::parse_item_text(
                &format!("Rarity: Rare\nTest Item\nUnknown Base\n--------\n{line}"),
                &catalog,
                Some(game),
            )
            .unwrap();
            assert_eq!(item.modifiers[0].negated, negated, "{line}");
            let query = build_trade_query(
                &item,
                &QueryOptions {
                    min_margin: 0.1,
                    ..QueryOptions::default()
                },
            );
            assert_eq!(query.stats.len(), 1, "{line}");
            let filter = &query.stats[0];
            assert_eq!(filter.stat_id, id, "{line}");
            assert_eq!((filter.min, filter.max), (None, Some(maximum)), "{line}");
        }
    }

    #[test]
    fn automatic_maximum_requires_agreement_between_stat_candidates() {
        let mut item = crate::parse_item_text(
            "Item Class: Rings\nRarity: Rare\nTest Ring\nTwo-Stone Ring\n--------\n+80 to maximum Life",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        ).unwrap();
        let modifier = &mut item.modifiers[0];
        modifier.stat_id = Some("enchant.stat_3086156145".into());
        modifier.ambiguous_stat_ids = vec!["explicit.stat_1085446536|1".into()];
        assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::ExactMax);
        modifier
            .ambiguous_stat_ids
            .push("implicit.stat_3853018505".into());
        assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
        modifier.stat_id = None;
        modifier.ambiguous_stat_ids = vec![
            "fractured.stat_3853018505".into(),
            "crafted.stat_677564538".into(),
        ];
        assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MaxWithMargin);
        modifier.ambiguous_stat_ids.push("explicit.stat_1".into());
        assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
        modifier.ambiguous_stat_ids.clear();
        assert_eq!(modifier.auto_bound_mode(), AutoBoundMode::MinWithMargin);
    }

    #[test]
    fn equipment_filters_use_game_specific_groups_and_integer_socket_minima() {
        let catalog = Catalog::default();
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
        assert_eq!(query.equipment, EquipmentFilters::default());
        let only_min = |min| RangeFilter {
            min: Some(min),
            max: None,
        };
        query.equipment = EquipmentFilters {
            dps: RangeFilter {
                min: Some(300.5),
                max: Some(600.5),
            },
            pdps: only_min(210.0),
            edps: RangeFilter {
                min: None,
                max: Some(120.5),
            },
            aps: only_min(1.6),
            crit: only_min(6.5),
            armour: only_min(800.0),
            evasion: only_min(900.0),
            energy_shield: only_min(200.0),
            ward: only_min(340.0),
            block: only_min(25.0),
            min_sockets: Some(6),
            min_links: Some(5),
            min_rune_sockets: Some(2),
        };
        let poe1 = query.to_official_payload(&catalog);
        let poe1 = &poe1["query"]["filters"];
        let weapon = json!({
            "dps": {"min": 300.5, "max": 600.5}, "pdps": {"min": 210.0},
            "edps": {"max": 120.5}, "aps": {"min": 1.6}, "crit": {"min": 6.5}
        });
        let armour = json!({
            "ar": {"min": 800.0}, "ev": {"min": 900.0}, "es": {"min": 200.0},
            "ward": {"min": 340.0}, "block": {"min": 25.0}
        });
        assert_eq!(poe1["weapon_filters"]["filters"], weapon);
        assert_eq!(poe1["armour_filters"]["filters"], armour);
        assert_eq!(
            poe1["socket_filters"]["filters"],
            json!({"sockets":{"min":6}, "links":{"min":5}})
        );
        assert!(poe1.get("equipment_filters").is_none());
        query.game = GameVersion::Poe2;
        let poe2 = query.to_official_payload(&catalog);
        let poe2 = &poe2["query"]["filters"];
        let mut combined = weapon;
        combined
            .as_object_mut()
            .unwrap()
            .extend(armour.as_object().unwrap().clone());
        combined["rune_sockets"] = json!({"min": 2});
        assert_eq!(poe2["equipment_filters"]["filters"], combined);
        for group in ["weapon_filters", "armour_filters", "socket_filters"] {
            assert!(poe2.get(group).is_none());
        }
        assert!(query.has_valid_stat_filters());
        assert_eq!(
            serde_json::from_value::<TradeQuery>(serde_json::to_value(&query).unwrap()).unwrap(),
            query
        );
    }

    #[test]
    fn invalid_equipment_bounds_fail_saved_query_validation() {
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
        for bounds in [
            RangeFilter {
                min: Some(f64::NAN),
                max: None,
            },
            RangeFilter {
                min: None,
                max: Some(f64::INFINITY),
            },
            RangeFilter {
                min: Some(100.0),
                max: Some(99.0),
            },
        ] {
            query.equipment.armour = bounds;
            assert!(!query.has_valid_stat_filters());
        }
    }

    #[test]
    fn dictionary_searches_keep_numeric_type_in_api_and_japanese_browser_payloads() {
        let en = faustx_data::TradeData {
            items: r#"{"result":[{"id":"map","entries":[
                {"type":"10021","text":"Blighted Map (Strand)","disc":"blighted"}
            ]}]}"#,
            stats: r#"{"result":[]}"#,
            static_data: r#"{"result":[]}"#,
        };
        let ja = faustx_data::TradeData {
            items: r#"{"result":[{"id":"map","entries":[
                {"type":"10021","text":"荒廃したマップ (海岸)","disc":"blighted"}
            ]}]}"#,
            ..en
        };
        let mut catalog = Catalog::default();
        catalog.merge_trade_data(GameVersion::Poe1, en, ja).unwrap();
        let hits =
            faustx_data::CrossLocaleIndex::new(&catalog).lookup(&faustx_data::LookupRequest {
                query: "荒廃したマップ".into(),
                ..faustx_data::LookupRequest::default()
            });
        let query = query_from_lookup_hit(&hits[0], &catalog).unwrap();
        let payload = query.to_official_payload(&catalog);
        assert_eq!(
            payload["query"]["type"],
            json!({"option": "10021", "discriminator": "blighted"}),
        );
        assert_eq!(
            query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
            official_trade_query_url(GameVersion::Poe1, Locale::Ja, "Standard", &payload),
        );
    }

    #[test]
    fn browser_links_use_japanese_selectors_and_preserve_filters_for_both_games() {
        let mut catalog = Catalog::builtin_seed();
        for item in &mut catalog.items {
            if item.name.en == "Headhunter" {
                item.discriminator = Some("variant".into());
            }
        }
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
        query.min_item_level = Some(84);
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            query.game = game;
            let ring = match game {
                GameVersion::Poe1 => "二つ石の指輪",
                GameVersion::Poe2 => "ツーストーンリング",
            };
            let (mageblood_base, headhunter_base) = match game {
                GameVersion::Poe1 => (
                    ("Heavy Belt", "ヘビーベルト"),
                    ("Leather Belt", "革のベルト"),
                ),
                GameVersion::Poe2 => (
                    ("Utility Belt", "実用的なベルト"),
                    ("Heavy Belt", "ヘビーベルト"),
                ),
            };
            for (english, selectors_en, selectors_ja) in [
                (
                    "Two-Stone Ring",
                    json!({"type": "Two-Stone Ring"}),
                    json!({"type": ring}),
                ),
                (
                    "Mageblood",
                    json!({"name": "Mageblood", "type": mageblood_base.0}),
                    json!({"name": "メイジブラッド", "type": mageblood_base.1}),
                ),
                (
                    "Headhunter",
                    json!({
                        "name": {"option": "Headhunter", "discriminator": "variant"},
                        "type": {"option": headhunter_base.0, "discriminator": "variant"},
                    }),
                    json!({
                        "name": {"option": "ヘッドハンター", "discriminator": "variant"},
                        "type": {"option": headhunter_base.1, "discriminator": "variant"},
                    }),
                ),
            ] {
                let item = catalog
                    .items
                    .iter()
                    .find(|entry| entry.game == game && entry.name.en == english)
                    .unwrap();
                query.item_identity = Some(item.id.clone());
                let mut expected = query.to_official_payload(&catalog);
                for key in ["name", "type"] {
                    assert_eq!(expected["query"].get(key), selectors_en.get(key));
                }
                assert_eq!(
                    query.official_browser_url(&catalog, Locale::En, "A/B League", None),
                    official_trade_query_url(game, Locale::En, "A/B League", &expected),
                );
                expected["query"]
                    .as_object_mut()
                    .unwrap()
                    .extend(selectors_ja.as_object().unwrap().clone());
                assert_eq!(
                    query.official_browser_url(&catalog, Locale::Ja, "A/B League", Some("www-id")),
                    official_trade_query_url(game, Locale::Ja, "A/B League", &expected),
                );
            }
            let currency = catalog
                .currencies
                .iter()
                .find(|entry| entry.game == game && entry.name.en == "Chaos Orb")
                .unwrap();
            query.item_identity = Some(currency.id.clone());
            let mut expected = query.to_official_payload(&catalog);
            expected["query"]["type"] = json!("カオスオーブ");
            assert_eq!(
                query.official_browser_url(&catalog, Locale::Ja, "Standard", Some("www-id")),
                official_trade_query_url(game, Locale::Ja, "Standard", &expected),
            );
        }
    }

    #[test]
    fn browser_links_choose_host_by_id_and_translation_availability() {
        let mut catalog = Catalog::builtin_seed();
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
        query.category = Some("accessory.belt".into());
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            query.game = game;
            query.item_identity = None;
            query.base_type = None;
            let payload = query.to_official_payload(&catalog);
            assert_eq!(
                query.official_browser_url(&catalog, Locale::Ja, "Standard", Some("www-id")),
                official_trade_query_url(game, Locale::Ja, "Standard", &payload),
            );
            let item = catalog
                .items
                .iter_mut()
                .find(|entry| entry.game == game && entry.name.en == "Headhunter")
                .unwrap();
            item.name.ja.clear();
            for (identity, base_type) in [
                (Some(item.id.clone()), None),
                (None, Some("An Uncatalogued Belt".into())),
            ] {
                query.item_identity = identity;
                query.base_type = base_type;
                let payload = query.to_official_payload(&catalog);
                for locale in [Locale::Ja, Locale::En] {
                    assert_eq!(
                        query.official_browser_url(&catalog, locale, "Standard", Some("www-id")),
                        official_trade_url(game, Locale::En, "Standard", "www-id"),
                    );
                    for id in [None, Some("")] {
                        assert_eq!(
                            query.official_browser_url(&catalog, locale, "Standard", id),
                            official_trade_query_url(game, Locale::En, "Standard", &payload),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn browser_links_keep_both_english_selectors_if_a_unique_translation_is_missing() {
        let mut catalog = Catalog::builtin_seed();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let item = catalog
                .items
                .iter_mut()
                .find(|entry| entry.game == game && entry.name.en == "Headhunter")
                .unwrap();
            item.discriminator = Some("variant".into());
            let original = item.clone();
            let mut query: TradeQuery = serde_json::from_str(OLD_QUERY).unwrap();
            query.game = game;
            query.item_identity = Some(original.id.clone());
            let expected = query.to_official_payload(&catalog);

            for missing_name in [true, false] {
                let item = catalog
                    .items
                    .iter_mut()
                    .find(|item| item.id == original.id && item.game == game)
                    .unwrap();
                *item = original.clone();
                if missing_name {
                    item.name.ja.clear();
                } else {
                    item.base_type.as_mut().unwrap().ja.clear();
                }
                assert_eq!(
                    query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
                    official_trade_query_url(game, Locale::En, "Standard", &expected),
                );
            }
        }
    }

    #[test]
    fn uncatalogued_english_unique_keeps_both_selectors_and_localizes_them_together() {
        let item = crate::parse_item_text(
            "Item Class: Belts\nRarity: Unique\nHeadhunter\nLeather Belt",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        let mut query = build_trade_query(&item, &QueryOptions::default());
        assert!(query.item_identity.is_none());
        assert_eq!(query.name.as_deref(), Some("Headhunter"));
        assert_eq!(query.base_type.as_deref(), Some("Leather Belt"));

        let catalog = Catalog::builtin_seed();
        let mut expected = query.to_official_payload(&catalog);
        assert_eq!(expected["query"]["name"], "Headhunter");
        assert_eq!(expected["query"]["type"], "Leather Belt");
        expected["query"]["name"] = json!("ヘッドハンター");
        expected["query"]["type"] = json!("革のベルト");
        assert_eq!(
            query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
            official_trade_query_url(query.game, Locale::Ja, "Standard", &expected),
        );

        query.base_type = Some("An Uncatalogued Belt".into());
        assert_eq!(
            query.official_browser_url(&catalog, Locale::Ja, "Standard", None),
            official_trade_query_url(
                query.game,
                Locale::En,
                "Standard",
                &query.to_official_payload(&catalog),
            ),
        );
    }

    #[test]
    fn legacy_query_omits_new_filters() -> serde_json::Result<()> {
        let query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        assert_eq!(query.listed_within, ListedWithin::Any);
        assert_eq!(query.corrupted, CorruptedFilter::Any);
        assert_eq!(query.fractured, FracturedFilter::Any);
        assert!(query.price_range.is_empty());
        assert_eq!(query.min_empty_prefixes, None);
        assert_eq!(query.min_empty_suffixes, None);
        assert_eq!(query.min_item_level, None);
        assert_eq!(query.min_gem_level, None);
        assert_eq!(query.min_quality, None);
        let options: QueryOptions = serde_json::from_str("{}")?;
        assert_eq!(options, QueryOptions::default());
        let serialized = [
            serde_json::to_value(&query)?,
            serde_json::to_value(options)?,
        ];
        for value in serialized {
            assert!(value.get("min_gem_level").is_none());
            assert!(value.get("min_quality").is_none());
            assert!(value.get("price_range").is_none());
            assert!(value.get("min_empty_prefixes").is_none());
            assert!(value.get("min_empty_suffixes").is_none());
        }
        let payload = query.to_official_payload(&Catalog::default());
        assert_eq!(
            payload["query"]["filters"],
            json!({"type_filters":{"filters":{"rarity":{"option":"rare"}}}})
        );
        Ok(())
    }

    #[test]
    fn price_range_and_currency_share_the_price_filter() -> serde_json::Result<()> {
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        let catalog = Catalog::default();
        for (currency, min, max, expected) in [
            (None, None, None, Value::Null),
            (Some("divine"), None, None, json!({ "option": "divine" })),
            (None, Some(0.0), None, json!({ "min": 0.0 })),
            (None, None, Some(7.5), json!({ "max": 7.5 })),
            (
                Some("divine"),
                Some(1.5),
                Some(7.5),
                json!({ "option": "divine", "min": 1.5, "max": 7.5 }),
            ),
        ] {
            query.price_currency = currency.map(str::to_owned);
            query.price_range = RangeFilter { min, max };
            assert!(query.has_valid_stat_filters());
            let payload = query.to_official_payload(&catalog);
            let price = payload["query"]["filters"]["trade_filters"]["filters"].get("price");
            assert_eq!(price, (!expected.is_null()).then_some(&expected));
        }
        for (min, max) in [
            (Some(-1.0), None),
            (None, Some(-1.0)),
            (Some(3.0), Some(2.0)),
            (None, Some(f64::INFINITY)),
            (Some(f64::NAN), None),
        ] {
            query.price_range = RangeFilter { min, max };
            assert!(!query.has_valid_stat_filters());
        }
        Ok(())
    }

    #[test]
    fn fractured_state_is_sent_for_both_games() -> serde_json::Result<()> {
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        let catalog = Catalog::default();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            query.game = game;
            for (fractured, option) in [
                (FracturedFilter::Any, None),
                (FracturedFilter::No, Some("false")),
                (FracturedFilter::Yes, Some("true")),
            ] {
                query.fractured = fractured;
                let payload = query.to_official_payload(&catalog);
                assert_eq!(
                    payload["query"]["filters"]["misc_filters"]["filters"].get("fractured_item"),
                    option.map(|option| json!({ "option": option })).as_ref(),
                );
            }
        }
        Ok(())
    }

    #[test]
    fn empty_affix_minimums_respect_selected_stats_for_both_games() -> serde_json::Result<()> {
        const PREFIX: &str = "pseudo.pseudo_number_of_empty_prefix_mods";
        const SUFFIX: &str = "pseudo.pseudo_number_of_empty_suffix_mods";
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        let catalog = Catalog::default();
        query.min_empty_prefixes = Some(1);
        query.min_empty_suffixes = Some(2);
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            query.game = game;
            query.stats.clear();
            let payload = query.to_official_payload(&catalog);
            assert_eq!(
                payload["query"]["stats"][0],
                json!({ "type": "and", "filters": [
                    { "id": PREFIX, "value": { "min": 1 } },
                    { "id": SUFFIX, "value": { "min": 2 } },
                ]}),
            );
            query.stats.push(StatFilter {
                stat_id: PREFIX.to_owned(),
                alternate_stat_ids: Vec::new(),
                min: Some(3.0),
                max: None,
            });
            assert_eq!(
                query.to_official_payload(&catalog)["query"]["stats"][0]["filters"],
                json!([
                    { "id": PREFIX, "value": { "min": 3.0 } },
                    { "id": SUFFIX, "value": { "min": 2 } },
                ]),
            );
        }
        Ok(())
    }

    #[test]
    fn alternate_ids_are_optional_validated_and_use_the_same_bounds() -> serde_json::Result<()> {
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        let legacy = json!({"stat_id":"explicit.a","min":10.0,"max":20.0});
        query.stats.push(serde_json::from_value(legacy.clone())?);
        assert_eq!(serde_json::to_value(&query.stats[0])?, legacy);
        query.stats[0].alternate_stat_ids = vec!["explicit.b".into(), "explicit.b".into()];
        assert!(query.has_valid_stat_filters());
        assert_eq!(
            query.to_official_payload(&Catalog::default())["query"]["stats"][1],
            json!({"type":"count","value":{"min":1},"filters":[
                {"id":"explicit.a","value":{"min":10.0,"max":20.0}},
                {"id":"explicit.b","value":{"min":10.0,"max":20.0}}
            ]})
        );
        query.stats[0].alternate_stat_ids.push(" ".into());
        assert!(!query.has_valid_stat_filters());
        Ok(())
    }

    #[test]
    fn puts_gem_level_and_quality_in_verified_official_groups() {
        let catalog = Catalog::default();
        for (game, quality_group, other_group) in [
            (GameVersion::Poe1, "misc_filters", "type_filters"),
            (GameVersion::Poe2, "type_filters", "misc_filters"),
        ] {
            let item = crate::parse_item_text(
                "Item Class: Skill Gems\nRarity: Gem\nFireball\n--------\nLevel: 20\nQuality: +23%",
                &catalog,
                Some(game),
            )
            .unwrap();
            let query = build_trade_query(
                &item,
                &QueryOptions {
                    min_gem_level: item.gem_level(),
                    min_quality: item.quality,
                    ..QueryOptions::default()
                },
            );
            let payload = query.to_official_payload(&catalog);
            let filters = &payload["query"]["filters"];
            assert_eq!(
                filters["misc_filters"]["filters"]["gem_level"],
                json!({"min": 20})
            );
            assert_eq!(
                filters[quality_group]["filters"]["quality"],
                json!({"min": 23})
            );
            assert!(filters[other_group]["filters"].get("quality").is_none());
            assert!(
                filters["type_filters"]["filters"]
                    .get("gem_level")
                    .is_none()
            );
        }
    }

    #[test]
    fn emits_trade_filters_in_the_correct_groups_for_each_game() -> serde_json::Result<()> {
        let mut query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        query.min_item_level = Some(84);
        for (game, stats_group) in [
            (GameVersion::Poe1, "misc_filters"),
            (GameVersion::Poe2, "type_filters"),
        ] {
            query.game = game;
            for (status, status_option, listed, indexed, corrupted, corrupted_option) in [
                (
                    TradeStatus::Instant,
                    "securable",
                    ListedWithin::OneDay,
                    "1day",
                    CorruptedFilter::No,
                    "false",
                ),
                (
                    TradeStatus::Online,
                    "online",
                    ListedWithin::ThreeDays,
                    "3days",
                    CorruptedFilter::Yes,
                    "true",
                ),
                (
                    TradeStatus::Available,
                    "available",
                    ListedWithin::OneWeek,
                    "1week",
                    CorruptedFilter::No,
                    "false",
                ),
                (
                    TradeStatus::Any,
                    "any",
                    ListedWithin::TwoWeeks,
                    "2weeks",
                    CorruptedFilter::Yes,
                    "true",
                ),
            ] {
                query.status = status;
                query.listed_within = listed;
                query.corrupted = corrupted;
                let payload = query.to_official_payload(&Catalog::default());
                let filters = &payload["query"]["filters"];
                assert_eq!(payload["query"]["status"]["option"], status_option);
                assert_eq!(
                    filters["trade_filters"]["filters"]["indexed"]["option"],
                    indexed
                );
                assert_eq!(
                    filters["misc_filters"]["filters"]["corrupted"]["option"],
                    corrupted_option
                );
                assert_eq!(filters[stats_group]["filters"]["ilvl"]["min"], 84);
                let other_group = if game == GameVersion::Poe1 {
                    "type_filters"
                } else {
                    "misc_filters"
                };
                assert!(filters[other_group]["filters"].get("ilvl").is_none());
            }
        }
        Ok(())
    }
}
