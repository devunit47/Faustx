use faustx_data::{CatalogView, CurrencyRef, ItemKind, ItemRef};
use serde_json::{Value, json};

use crate::model::{
    CorruptedFilter, EquipmentFilters, FracturedFilter, GameVersion, Influence, MapBlight,
    RangeFilter, SanctifiedFilter, TradeQuery, TradeRarity,
};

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
        }) && self.excluded_stats.iter().all(|id| !id.trim().is_empty())
            && self.price_range.is_valid_price()
            && self
                .equipment
                .ranges()
                .into_iter()
                .flatten()
                .all(|(_, range)| range.is_valid())
            && self
                .map_filters
                .ranges()
                .into_iter()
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
            "stats": self.stat_groups(catalog)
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
        if let Some(rarity) = self.rarity {
            let rarity = match rarity {
                TradeRarity::Normal => "normal",
                TradeRarity::Magic => "magic",
                TradeRarity::Rare => "rare",
                TradeRarity::Unique => "unique",
                TradeRarity::NonUnique => "nonunique",
            };
            query["filters"]["type_filters"]["filters"]["rarity"] = json!({ "option": rarity });
        }
        self.apply_trade_filters(&mut query);
        json!({ "query": query, "sort": { "price": "asc" } })
    }

    pub(super) fn catalog_item<'a>(&self, catalog: &'a dyn CatalogView) -> Option<ItemRef<'a>> {
        let id = self.item_identity.as_deref()?;
        catalog
            .items()
            .find(|entry| entry.game == self.game && entry.id == id)
    }

    pub(super) fn catalog_currency<'a>(
        &self,
        catalog: &'a dyn CatalogView,
    ) -> Option<CurrencyRef<'a>> {
        let id = self.item_identity.as_deref()?;
        catalog
            .currencies()
            .find(|entry| entry.game == self.game && entry.id == id)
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
        if self.price_currency.is_some()
            || (!self.price_range.is_empty() && self.price_range.is_valid())
        {
            let mut price = json!(self.price_range);
            if let Some(currency) = &self.price_currency {
                price["option"] = json!(currency);
            }
            query["filters"]["trade_filters"]["filters"]["price"] = price;
        }
        self.apply_map_filters(query);
        if self.game == GameVersion::Poe1 {
            self.apply_poe1_filters(query);
        } else {
            self.apply_poe2_item_states(query);
        }
        if let Some(identified) = self.identified {
            query["filters"]["misc_filters"]["filters"]["identified"] =
                json!({ "option": if identified { "true" } else { "false" } });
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
        if self.game == GameVersion::Poe1 && self.not_catalysed && self.min_quality.is_none() {
            query["filters"]["misc_filters"]["filters"]["quality"] = json!({ "max": 0 });
        }
    }

    fn apply_poe2_item_states(&self, query: &mut Value) {
        let sanctified = match self.sanctified {
            SanctifiedFilter::Any => None,
            SanctifiedFilter::No => Some(false),
            SanctifiedFilter::Yes => Some(true),
        };
        for (key, state) in [("sanctified", sanctified), ("mutated", self.mutated)] {
            if let Some(state) = state {
                query["filters"]["misc_filters"]["filters"][key] =
                    json!({ "option": if state { "true" } else { "false" } });
            }
        }
    }

    fn apply_poe1_filters(&self, query: &mut Value) {
        if let Some(min) = self.min_stored_experience {
            query["filters"]["misc_filters"]["filters"]["stored_experience"] =
                json!({ "min": min });
        }
        if let Some(tier) = self
            .unidentified_tier
            .filter(|&tier| tier > 0 && self.identified != Some(true))
        {
            let misc = &mut query["filters"]["misc_filters"]["filters"];
            misc["identified"] = json!({ "option": "false" });
            misc["unidentified_tier"] = json!({ "min": tier, "max": tier });
        }
        if self.corrupted == CorruptedFilter::Yes
            && let Some(twice) = self.twice_corrupted
        {
            query["filters"]["misc_filters"]["filters"]["twice_corrupted"] =
                json!({ "option": if twice { "true" } else { "false" } });
        }
        if let Some(level) = self.min_memory_strands {
            query["filters"]["misc_filters"]["filters"]["memory_level"] = json!({ "min": level });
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

    fn apply_map_filters(&self, query: &mut Value) {
        if let Some(min) = self.map_filters.min_area_level {
            let group = match self.game {
                GameVersion::Poe1 => "map_filters",
                GameVersion::Poe2 => "misc_filters",
            };
            query["filters"][group]["filters"]["area_level"] = json!({ "min": min });
        }
        for (key, range) in self.map_filters.ranges() {
            if !range.is_empty() && range.is_valid() {
                query["filters"]["map_filters"]["filters"][key] = json!(range);
            }
        }
        if self.game == GameVersion::Poe1
            && let Some(blight) = self.map_filters.blight
        {
            let key = match blight {
                MapBlight::Blighted => "map_blighted",
                MapBlight::Uberblighted => "map_uberblighted",
            };
            query["filters"]["map_filters"]["filters"][key] = json!({ "option": "true" });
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
