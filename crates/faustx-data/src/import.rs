use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::{
    Catalog, CurrencyEntry, GameVersion, ItemEntry, ItemKind, LocalizedText, StatEntry, StatKind,
};

/// The three official Trade data responses in one language.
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
    /// Item groups without IDs join by position when both snapshots have the same
    /// group size and entry layout. Unpaired entries retain English names and any
    /// translations already in the catalog.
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
        let (items, unpaired_items) = import_items(game, &en.items, &ja.items);
        let stats = import_stats(game, &en.stats, &ja.stats);
        let currencies = import_currencies(game, &en.static_data, &ja.static_data, &items);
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

fn import_items(
    game: GameVersion,
    en: &Response<TradeItem>,
    ja: &Response<TradeItem>,
) -> (Vec<ItemEntry>, usize) {
    let ja_groups: HashMap<_, _> = ja.result.iter().map(|group| (&group.id, group)).collect();
    let mut items = Vec::new();
    let mut unpaired = 0;
    for group in &en.result {
        let translated = ja_groups
            .get(&group.id)
            .map_or(&[][..], |group| &group.entries);
        let by_id: HashMap<_, _> = translated
            .iter()
            .filter_map(|entry| Some((entry.id.as_deref()?, entry)))
            .collect();
        let positional = group.entries.len() == translated.len()
            && group
                .entries
                .iter()
                .zip(translated)
                .all(|(en, ja)| en.same_shape(ja));
        for (index, entry) in group.entries.iter().enumerate() {
            let ja = if let Some(id) = &entry.id {
                by_id.get(id.as_str()).copied()
            } else {
                translated.get(index).filter(|_| positional)
            };
            unpaired += usize::from(ja.is_none());
            let base = entry.is_unique().then_some(entry.base.as_str());
            items.push(ItemEntry {
                game,
                id: entry.id.clone().unwrap_or_else(|| {
                    item_id(&group.id, entry.name(), base, entry.disc.as_deref())
                }),
                kind: item_kind(&group.id, entry.is_unique()),
                category: trade_category(game, &group.id).to_owned(),
                name: LocalizedText::new(ja.map_or("", TradeItem::name), entry.name()),
                base_type: base
                    .map(|base| LocalizedText::new(ja.map_or("", |item| &item.base), base)),
                aliases: Vec::new(),
                discriminator: entry.disc.clone(),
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
    items: &[ItemEntry],
) -> Vec<CurrencyEntry> {
    let item_names: HashSet<_> = items
        .iter()
        .filter(|item| item.kind == ItemKind::Currency)
        .map(|item| item.name.en.as_str())
        .collect();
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
        .flat_map(|group| {
            group.entries.iter().filter_map(|entry| {
                let id = entry
                    .id
                    .as_deref()
                    .filter(|id| !id.is_empty() && *id != "sep")?;
                let name = entry.text.as_deref().filter(|name| !name.is_empty())?;
                if group.id != "Currency" && !item_names.contains(name) {
                    return None;
                }
                Some(CurrencyEntry {
                    game,
                    id: id.to_owned(),
                    metadata_id: entry.metadata_id.clone().unwrap_or_default(),
                    exchange_icon_stem: entry
                        .image
                        .as_deref()
                        .and_then(exchange_icon_stem)
                        .map(str::to_owned),
                    name: LocalizedText::new(
                        translations
                            .get(&(group.id.as_str(), id))
                            .copied()
                            .unwrap_or_default(),
                        name,
                    ),
                    aliases: Vec::new(),
                })
            })
        })
        .collect()
}

fn exchange_icon_stem(image: &str) -> Option<&str> {
    let path = image.split(['?', '#']).next()?;
    let stem = path.rsplit('/').next()?.strip_suffix(".png")?;
    (!stem.is_empty()).then_some(stem)
}

fn merge_entries<T, K: Eq + Hash>(
    current: &mut Vec<T>,
    incoming: Vec<T>,
    key: impl Fn(&T) -> K,
    merge: impl Fn(&mut T, T),
) {
    let mut positions: HashMap<_, _> = current
        .iter()
        .enumerate()
        .map(|(index, entry)| (key(entry), index))
        .collect();
    for entry in incoming {
        let index = *positions.entry(key(&entry)).or_insert(current.len());
        if let Some(previous) = current.get_mut(index) {
            merge(previous, entry);
        } else {
            current.push(entry);
        }
    }
}

fn merge_localized(current: &mut LocalizedText, incoming: LocalizedText) {
    if !incoming.ja.is_empty() {
        current.ja = incoming.ja;
    }
    current.en = incoming.en;
}

fn merge_item(current: &mut ItemEntry, incoming: ItemEntry) {
    merge_localized(&mut current.name, incoming.name);
    match (&mut current.base_type, incoming.base_type) {
        (Some(current), Some(incoming)) => merge_localized(current, incoming),
        (current, incoming) => *current = incoming,
    }
    if !incoming.category.is_empty()
        && !current
            .category
            .strip_prefix(&incoming.category)
            .is_some_and(|suffix| suffix.starts_with('.'))
    {
        current.category = incoming.category;
    }
    current.kind = incoming.kind;
    current.discriminator = incoming.discriminator;
}

fn merge_stat(current: &mut StatEntry, incoming: StatEntry) {
    merge_localized(&mut current.template, incoming.template);
    current.kind = incoming.kind;
}

fn merge_currency(current: &mut CurrencyEntry, incoming: CurrencyEntry) {
    merge_localized(&mut current.name, incoming.name);
    if !incoming.metadata_id.is_empty() {
        current.metadata_id = incoming.metadata_id;
    }
    if incoming.exchange_icon_stem.is_some() {
        current.exchange_icon_stem = incoming.exchange_icon_stem;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_both_games_uses_ids_and_preserves_seed_metadata() {
        let en = TradeData {
            items: r#"{"result":[{"id":"accessory","entries":[{"type":"Leather Belt","name":"Headhunter","flags":{"unique":true}}]},{"id":"gem","entries":[{"id":"skill-a","type":"Skill A"},{"id":"skill-b","type":"Skill B"}]}]}"#,
            stats: r##"{"result":[{"id":"rune","entries":[{"id":"rune.stat_1","text":"# to Strength","type":"augment"}]}]}"##,
            static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"chaos","text":"Chaos Orb"},{"id":"sep"}]}]}"#,
        };
        let ja = TradeData {
            items: r#"{"result":[{"id":"gem","entries":[{"id":"skill-b","type":"スキルB"},{"id":"skill-a","type":"スキルA"}]},{"id":"accessory","entries":[{"type":"革のベルト","name":"ヘッドハンター","flags":{"unique":true}}]}]}"#,
            stats: r#"{"result":[{"id":"rune","entries":[{"id":"rune.stat_1","text":"筋力 #"}]}]}"#,
            static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"chaos","text":"カオスオーブ"}]}]}"#,
        };
        let mut catalog = Catalog::builtin_seed();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let report = catalog.merge_trade_data(game, en, ja).unwrap();
            assert_eq!(
                report,
                ImportReport {
                    items: 3,
                    stats: 1,
                    currencies: 1,
                    unpaired_items: 0
                }
            );
            assert!(catalog.items.iter().any(|item| item.game == game
                && item.id == "skill-a"
                && item.name.ja == "スキルA"));
            assert!(catalog.stats.iter().any(|stat| stat.game == game
                && stat.kind == StatKind::Rune
                && stat.template.ja == "筋力 #"));
        }
        assert!(
            catalog
                .currencies
                .iter()
                .filter(|currency| currency.id == "chaos")
                .all(|currency| !currency.metadata_id.is_empty())
        );
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.category == "accessory.belt" && item.name.en == "Headhunter")
        );
    }

    #[test]
    fn reports_unaligned_groups_and_never_partially_applies_bad_json() {
        let empty = r#"{"result":[]}"#;
        let en = TradeData {
            items: r#"{"result":[{"id":"armour","entries":[{"type":"Heavy Armour"},{"type":"Light Armour"}]}]}"#,
            stats: empty,
            static_data: empty,
        };
        let ja = TradeData {
            items: r#"{"result":[{"id":"armour","entries":[{"type":"軽装鎧"}]}]}"#,
            ..en
        };
        let mut catalog = Catalog::default();
        let report = catalog.merge_trade_data(GameVersion::Poe1, en, ja).unwrap();
        assert_eq!(report.unpaired_items, 2);
        assert!(catalog.items.iter().all(|item| item.name.ja.is_empty()));
        let before = catalog.clone();
        assert!(
            catalog
                .merge_trade_data(
                    GameVersion::Poe2,
                    en,
                    TradeData {
                        stats: "invalid",
                        ..ja
                    }
                )
                .is_err()
        );
        assert_eq!(catalog, before);
    }
}
