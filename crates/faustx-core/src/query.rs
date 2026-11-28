use std::collections::BTreeMap;
use std::fmt::Write as _;

use faustx_data::{Catalog, ItemKind, LookupHit, LookupKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::{
    CorruptedFilter, GameVersion, ItemRarity, ListedWithin, Locale, ParsedItem, StatFilter,
    TradeQuery, TradeStatus,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct QueryOptions {
    pub status: TradeStatus,
    pub listed_within: ListedWithin,
    pub corrupted: CorruptedFilter,
    pub min_item_level: Option<u32>,
    /// Fraction subtracted from the magnitude of the displayed roll (0.10 is 10%).
    pub min_margin: f64,
    /// Absent selects matched mods for magic and rare items. An empty list selects none.
    /// Explicit selections can include pseudo stats.
    pub selected_stat_ids: Option<Vec<String>>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            status: TradeStatus::Available,
            listed_within: ListedWithin::Any,
            corrupted: CorruptedFilter::Any,
            min_item_level: None,
            min_margin: 0.1,
            selected_stat_ids: None,
        }
    }
}

#[must_use]
pub fn build_trade_query(item: &ParsedItem, options: &QueryOptions) -> TradeQuery {
    let margin = if options.min_margin.is_finite() {
        options.min_margin.clamp(0.0, 1.0)
    } else {
        QueryOptions::default().min_margin
    };
    let mut selected: BTreeMap<&str, Option<f64>> = BTreeMap::new();
    for modifier in &item.modifiers {
        if let Some(id) = modifier.stat_id.as_deref()
            && options.selected_stat_ids.as_ref().map_or_else(
                || matches!(item.rarity, ItemRarity::Magic | ItemRarity::Rare),
                |ids| ids.iter().any(|selected| selected == id),
            )
        {
            let total = selected.entry(id).or_default();
            if let Some(value) = modifier.trade_value() {
                *total = Some(total.unwrap_or_default() + value);
            }
        }
    }
    if let Some(ids) = &options.selected_stat_ids {
        for pseudo in &item.pseudos {
            if ids.contains(&pseudo.stat_id) {
                selected.insert(&pseudo.stat_id, Some(pseudo.value));
            }
        }
    }
    let stats = selected
        .into_iter()
        .map(|(id, value)| StatFilter {
            stat_id: id.to_owned(),
            min: value
                .map(|value| value - value.abs() * margin)
                .filter(|value| value.is_finite()),
            max: None,
        })
        .collect();
    let english = item.source_locale == Locale::En && item.item_identity.is_none();
    TradeQuery {
        game: item.game,
        item_identity: item.item_identity.clone(),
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
        min_item_level: options.min_item_level,
        stats,
        base_type: (english
            && !item.base_type.is_empty()
            && !matches!(item.rarity, ItemRarity::Unique | ItemRarity::Magic))
        .then(|| item.base_type.clone()),
        name: (english && item.rarity == ItemRarity::Unique).then(|| item.name.clone()),
    }
}

/// Resolves a dictionary hit by game, kind and ID so its display language
/// does not affect the resulting official search.
#[must_use]
pub fn query_from_lookup_hit(hit: &LookupHit, catalog: &Catalog) -> Option<TradeQuery> {
    let mut query = TradeQuery {
        game: hit.game,
        item_identity: None,
        category: None,
        rarity: None,
        status: TradeStatus::default(),
        listed_within: ListedWithin::default(),
        corrupted: CorruptedFilter::default(),
        min_item_level: None,
        stats: Vec::new(),
        base_type: None,
        name: None,
    };
    match hit.kind {
        LookupKind::Item => {
            let item = catalog.items.iter().find(|entry| {
                entry.game == hit.game && entry.id == hit.id && !entry.name.en.trim().is_empty()
            })?;
            query.item_identity = Some(item.id.clone());
            query.rarity = (item.kind == ItemKind::Unique).then_some(ItemRarity::Unique);
        }
        LookupKind::Currency => {
            let currency = catalog.currencies.iter().find(|entry| {
                entry.game == hit.game && entry.id == hit.id && !entry.name.en.trim().is_empty()
            })?;
            query.item_identity = Some(currency.id.clone());
        }
        LookupKind::Stat => {
            let stat = catalog.stats.iter().find(|entry| {
                entry.game == hit.game
                    && entry.stat_id == hit.id
                    && !entry.stat_id.trim().is_empty()
            })?;
            query.stats.push(StatFilter {
                stat_id: stat.stat_id.clone(),
                min: None,
                max: None,
            });
        }
    }
    Some(query)
}

impl TradeQuery {
    pub(crate) fn has_valid_stat_filters(&self) -> bool {
        self.stats.iter().all(|filter| {
            !filter.stat_id.trim().is_empty()
                && filter.min.is_none_or(f64::is_finite)
                && filter.max.is_none_or(f64::is_finite)
                && filter
                    .min
                    .zip(filter.max)
                    .is_none_or(|(min, max)| min <= max)
        })
    }

    /// Builds the request body for the corresponding game's official Trade search endpoint.
    #[must_use]
    pub fn to_official_payload(&self, catalog: &Catalog) -> Value {
        let matches = |id: &str| self.item_identity.as_deref() == Some(id);
        let item = catalog
            .items
            .iter()
            .find(|entry| entry.game == self.game && matches(&entry.id));
        let mut query = json!({
            "status": { "option": match self.status {
                TradeStatus::Instant => "securable",
                TradeStatus::Available => "available",
                TradeStatus::Online => "online",
                TradeStatus::Any => "any",
            }},
            "stats": [{ "type": "and", "filters": self.stats.iter().map(stat_payload).collect::<Vec<_>>() }]
        });
        if let Some(item) = item {
            let selector = item.discriminator.as_ref().map_or_else(
                || json!(item.name.en),
                |disc| json!({ "option": item.name.en, "discriminator": disc }),
            );
            let key = if item.kind == ItemKind::Unique {
                "name"
            } else {
                "type"
            };
            query[key] = selector;
        } else if let Some(currency) = catalog
            .currencies
            .iter()
            .find(|entry| entry.game == self.game && matches(&entry.id))
        {
            query["type"] = json!(currency.name.en);
        } else if let Some(name) = &self.name {
            query["name"] = json!(name);
        } else if let Some(base) = &self.base_type {
            query["type"] = json!(base);
        }
        if let Some(category) = self
            .category
            .as_deref()
            .or_else(|| item.map(|item| item.category.as_str()))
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

    fn apply_trade_filters(&self, query: &mut Value) {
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
        let corrupted = match self.corrupted {
            CorruptedFilter::Any => None,
            CorruptedFilter::No => Some("false"),
            CorruptedFilter::Yes => Some("true"),
        };
        if let Some(corrupted) = corrupted {
            query["filters"]["misc_filters"]["filters"]["corrupted"] =
                json!({ "option": corrupted });
        }
        if let Some(level) = self.min_item_level {
            let group = match self.game {
                GameVersion::Poe1 => "misc_filters",
                GameVersion::Poe2 => "type_filters",
            };
            query["filters"][group]["filters"]["ilvl"] = json!({ "min": level });
        }
    }
}

fn stat_payload(stat: &StatFilter) -> Value {
    let mut filter = json!({ "id": stat.stat_id });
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

    const OLD_QUERY: &str = r#"{"game":"poe1","rarity":"rare","status":"available","stats":[]}"#;

    #[test]
    fn legacy_query_omits_new_filters() -> serde_json::Result<()> {
        let query: TradeQuery = serde_json::from_str(OLD_QUERY)?;
        assert_eq!(query.listed_within, ListedWithin::Any);
        assert_eq!(query.corrupted, CorruptedFilter::Any);
        assert_eq!(query.min_item_level, None);
        let payload = query.to_official_payload(&Catalog::default());
        assert_eq!(
            payload["query"]["filters"],
            json!({"type_filters":{"filters":{"rarity":{"option":"rare"}}}})
        );
        Ok(())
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
