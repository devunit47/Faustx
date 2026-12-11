use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    Catalog, CurrencyEntry, GameVersion, ItemEntry, ItemKind, LocalizedText, StatEntry, StatKind,
};

mod merge;
mod pairing;
mod poe2;

use merge::{merge_currency, merge_entries, merge_item, merge_stat};
use pairing::{pair_group, static_translations, unique_values};

#[derive(Clone, Copy, Debug)]
pub struct TradeData<'a> {
    pub items: &'a str,
    pub stats: &'a str,
    pub static_data: &'a str,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ImportReport {
    pub items: usize,
    pub stats: usize,
    pub currencies: usize,
    /// English items for which the import could not establish a Japanese pairing.
    pub unpaired_items: usize,
}

#[derive(Deserialize)]
struct Response<T> {
    result: Vec<Group<T>>,
}

#[derive(Deserialize)]
struct Group<T> {
    id: String,
    entries: Vec<T>,
}

#[derive(Deserialize)]
struct TradeItem {
    id: Option<String>,
    #[serde(rename = "type")]
    base: String,
    name: Option<String>,
    text: Option<String>,
    disc: Option<String>,
    flags: Option<ItemFlags>,
}

#[derive(Deserialize)]
struct ItemFlags {
    #[serde(default)]
    unique: bool,
}

impl TradeItem {
    fn is_unique(&self) -> bool {
        self.flags.as_ref().is_some_and(|flags| flags.unique) || self.name.is_some()
    }

    fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.base)
    }

    fn numeric_type(&self) -> Option<&str> {
        (self.name.is_none()
            && !self.base.is_empty()
            && self.base.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(self.base.as_str())
    }

    fn display_name(&self) -> &str {
        if self.numeric_type().is_some()
            && let Some(text) = self.text.as_deref().filter(|text| !text.trim().is_empty())
        {
            return text;
        }
        self.name()
    }

    fn same_shape(&self, other: &Self) -> bool {
        self.id == other.id && self.disc == other.disc && self.is_unique() == other.is_unique()
    }
}

#[derive(Deserialize)]
struct TradeStat {
    id: String,
    text: String,
}

#[derive(Deserialize)]
struct StaticEntry {
    id: Option<String>,
    text: Option<String>,
    metadata_id: Option<String>,
    image: Option<String>,
}

struct Snapshot {
    items: Response<TradeItem>,
    stats: Response<TradeStat>,
    static_data: Response<StaticEntry>,
}

impl Snapshot {
    fn read(data: TradeData<'_>) -> serde_json::Result<Self> {
        Ok(Self {
            items: serde_json::from_str(data.items)?,
            stats: serde_json::from_str(data.stats)?,
            static_data: serde_json::from_str(data.static_data)?,
        })
    }
}

impl Catalog {
    /// Merges a pair of same-revision official Trade data snapshots into this catalog.
    ///
    /// English entries define the canonical IDs. Stats and static entries join by ID.
    /// Unique items use shared IDs, names, static translations and unambiguous
    /// discriminator groups. Base items also use structurally aligned runs.
    /// Path of Exile 2 uses known base names to split runs around gaps, then resolves
    /// additional uniques by their matched base, variant and name.
    /// Unpaired entries retain English names and any existing translations.
    ///
    /// # Errors
    /// Returns an error if any response is malformed. The catalog is then unchanged.
    pub fn merge_trade_data(
        &mut self,
        game: GameVersion,
        en: TradeData<'_>,
        ja: TradeData<'_>,
    ) -> serde_json::Result<ImportReport> {
        let en = Snapshot::read(en)?;
        let ja = Snapshot::read(ja)?;
        let (items, unpaired_items) = import_items(game, &en, &ja);
        let stats = import_stats(game, &en.stats, &ja.stats);
        let currencies = import_currencies(game, &en.static_data, &ja.static_data);
        let report = ImportReport {
            items: items.len(),
            stats: stats.len(),
            currencies: currencies.len(),
            unpaired_items,
        };
        merge_entries(
            &mut self.items,
            items,
            |row| (row.game, row.id.clone()),
            merge_item,
        );
        merge_entries(
            &mut self.stats,
            stats,
            |row| (row.game, row.stat_id.clone()),
            merge_stat,
        );
        merge_entries(
            &mut self.currencies,
            currencies,
            |row| (row.game, row.id.clone()),
            merge_currency,
        );
        Ok(report)
    }
}

pub(crate) fn item_id(
    category: &str,
    name: &str,
    base: Option<&str>,
    disc: Option<&str>,
) -> String {
    let base = base.unwrap_or("");
    // Length-prefix display strings so embedded delimiters cannot collide.
    format!(
        "{category}:{}:{name}:{}:{base}:{}",
        name.len(),
        base.len(),
        disc.unwrap_or("")
    )
}

fn import_items(game: GameVersion, en: &Snapshot, ja: &Snapshot) -> (Vec<ItemEntry>, usize) {
    let ja_groups = unique_values(ja.items.result.iter().map(|group| (&group.id, group)));
    let static_names = static_translations(game, &en.static_data, &ja.static_data);
    let mut items = Vec::new();
    let mut unpaired = 0;
    for group in &en.items.result {
        let translated = ja_groups
            .get(&group.id)
            .copied()
            .flatten()
            .map_or(&[][..], |group| &group.entries);
        let pairs = pair_group(game, &group.id, &group.entries, translated, &static_names);
        for (entry, ja) in group.entries.iter().zip(pairs) {
            unpaired += usize::from(ja.is_none());
            let base = entry.is_unique().then_some(entry.base.as_str());
            items.push(ItemEntry {
                game,
                id: entry.id.clone().unwrap_or_else(|| {
                    item_id(&group.id, entry.name(), base, entry.disc.as_deref())
                }),
                kind: item_kind(&group.id, entry.is_unique()),
                category: trade_category(game, &group.id).to_owned(),
                name: LocalizedText::new(
                    ja.map_or("", TradeItem::display_name),
                    entry.display_name(),
                ),
                base_type: base
                    .map(|base| LocalizedText::new(ja.map_or("", |item| &item.base), base)),
                aliases: Vec::new(),
                discriminator: entry.disc.clone(),
                trade_type: entry.numeric_type().map(str::to_owned),
            });
        }
    }
    (items, unpaired)
}

fn trade_category(game: GameVersion, group: &str) -> &str {
    match group {
        "accessory" | "armour" | "card" | "currency" | "flask" | "gem" | "jewel" | "map"
        | "weapon" => group,
        "leaguestone" | "heistequipment" | "heistmission" | "logbook" | "tincture" | "corpse"
        | "idol" | "graft" | "wombgift" | "enshrouded" | "chart" | "viscera"
            if game == GameVersion::Poe1 =>
        {
            group
        }
        "sanctum" if game == GameVersion::Poe2 => "sanctum.relic",
        // Some item groups span multiple filters or have no filter.
        _ => "",
    }
}

fn item_kind(group: &str, unique: bool) -> ItemKind {
    if unique {
        return ItemKind::Unique;
    }
    match group {
        "currency" => ItemKind::Currency,
        "gem" => ItemKind::Gem,
        "card" => ItemKind::DivinationCard,
        "map" => ItemKind::Map,
        "accessory" | "armour" | "weapon" | "jewel" | "flask" | "tincture" => ItemKind::BaseType,
        _ => ItemKind::Other,
    }
}

fn import_stats(
    game: GameVersion,
    en: &Response<TradeStat>,
    ja: &Response<TradeStat>,
) -> Vec<StatEntry> {
    let translations: HashMap<_, _> = ja
        .result
        .iter()
        .flat_map(|group| &group.entries)
        .map(|entry| (&entry.id, &entry.text))
        .collect();
    en.result
        .iter()
        .flat_map(|group| {
            group.entries.iter().map(|entry| StatEntry {
                game,
                stat_id: entry.id.clone(),
                template: LocalizedText::new(
                    translations.get(&entry.id).map_or("", |text| text.as_str()),
                    &entry.text,
                ),
                kind: StatKind::from_trade_kind(&group.id),
                local_categories: Vec::new(),
            })
        })
        .collect()
}

fn import_currencies(
    game: GameVersion,
    en: &Response<StaticEntry>,
    ja: &Response<StaticEntry>,
) -> Vec<CurrencyEntry> {
    let translations: HashMap<_, _> = ja
        .result
        .iter()
        .flat_map(|group| {
            group.entries.iter().filter_map(|entry| {
                Some((
                    (group.id.as_str(), entry.id.as_deref()?),
                    entry.text.as_deref()?,
                ))
            })
        })
        .collect();
    en.result
        .iter()
        .filter(|group| {
            !matches!(
                (game, group.id.as_str()),
                (
                    GameVersion::Poe1,
                    "Sanctum"
                        | "Heist"
                        | "Beasts"
                        | "MapKey"
                        | "MapsSpecial"
                        | "MapsUnique"
                        | "Misc"
                ) | (GameVersion::Poe2, "Waystones" | "Misc")
            )
        })
        .flat_map(|group| {
            group.entries.iter().filter_map(|entry| {
                let id = entry
                    .id
                    .as_deref()
                    .filter(|id| !id.is_empty() && *id != "sep")?;
                let name = entry.text.as_deref().filter(|name| !name.is_empty())?;
                Some(CurrencyEntry {
                    game,
                    id: id.to_owned(),
                    category: Some(group.id.clone()),
                    metadata_id: entry.metadata_id.clone().unwrap_or_default(),
                    exchange_icon_stem: entry
                        .image
                        .as_deref()
                        .and_then(exchange_icon_stem)
                        .map(str::to_owned),
                    icon_path: entry.image.clone(),
                    name: LocalizedText::new(
                        static_currency_ja(
                            game,
                            id,
                            name,
                            translations
                                .get(&(group.id.as_str(), id))
                                .copied()
                                .unwrap_or_default(),
                        ),
                        name,
                    ),
                    aliases: Vec::new(),
                })
            })
        })
        .collect()
}

fn static_currency_ja<'a>(game: GameVersion, id: &str, en: &str, ja: &'a str) -> &'a str {
    if game == GameVersion::Poe1 && (ja.trim().is_empty() || ja.trim() == en) {
        match id {
            "primordial-exalted-orb" => "原初の高貴なオーブ",
            "originators-exalted-orb" => "オリジネーターの高貴なオーブ",
            _ => ja,
        }
    } else {
        ja
    }
}

fn exchange_icon_stem(image: &str) -> Option<&str> {
    let path = image.split(['?', '#']).next()?;
    let stem = path.rsplit('/').next()?.strip_suffix(".png")?;
    (!stem.is_empty()).then_some(stem)
}

#[cfg(test)]
mod tests;
