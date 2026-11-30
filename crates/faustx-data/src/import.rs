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
    let static_names = static_translations(&en.static_data, &ja.static_data);
    let mut items = Vec::new();
    let mut unpaired = 0;
    for group in &en.items.result {
        let translated = ja_groups
            .get(&group.id)
            .copied()
            .flatten()
            .map_or(&[][..], |group| &group.entries);
        let pairs = pair_group(&group.entries, translated, &static_names);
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

fn unique_values<K: Eq + Hash, V>(rows: impl Iterator<Item = (K, V)>) -> HashMap<K, Option<V>> {
    let mut values = HashMap::new();
    for (key, value) in rows {
        values
            .entry(key)
            .and_modify(|value| *value = None)
            .or_insert(Some(value));
    }
    values
}

type NameMap<'a> = HashMap<&'a str, Option<&'a str>>;

fn static_translations<'a>(
    en: &'a Response<StaticEntry>,
    ja: &'a Response<StaticEntry>,
) -> NameMap<'a> {
    fn labels(data: &Response<StaticEntry>) -> impl Iterator<Item = ((&str, &str), &str)> {
        data.result.iter().flat_map(|group| {
            group.entries.iter().filter_map(|entry| {
                let id = entry
                    .id
                    .as_deref()
                    .filter(|id| !id.is_empty() && *id != "sep")?;
                let text = entry.text.as_deref().filter(|text| !text.is_empty())?;
                Some(((group.id.as_str(), id), text))
            })
        })
    }
    let ja = unique_values(labels(ja));
    let en = unique_values(labels(en));
    bijective_names(
        en.into_iter()
            .filter_map(|(id, en)| Some((en?, ja.get(&id).copied().flatten()?))),
    )
}

// Identical evidence can occur on several variants. Conflicting evidence is unusable.
fn bijective_names<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> NameMap<'a> {
    let pairs: HashSet<_> = pairs.collect();
    let reverse = unique_values(pairs.iter().map(|&(en, ja)| (ja, en)));
    let mut forward = unique_values(pairs.into_iter());
    for ja in forward.values_mut() {
        if ja.is_some_and(|name| reverse.get(name) == Some(&None)) {
            *ja = None;
        }
    }
    forward
}

fn pair_group<'a>(
    en: &[TradeItem],
    ja: &'a [TradeItem],
    static_names: &NameMap<'_>,
) -> Vec<Option<&'a TradeItem>> {
    let mut pairs = vec![None; en.len()];
    let en_ids = unique_values(en.iter().enumerate().filter_map(item_id_index));
    let ja_ids = unique_values(ja.iter().enumerate().filter_map(item_id_index));
    for (id, index) in en_ids {
        if let (Some(i), Some(j)) = (index, ja_ids.get(&id).copied().flatten())
            && en[i].same_shape(&ja[j])
        {
            pairs[i] = Some(j);
        }
    }
    let indices = |entries: &[TradeItem], unique| {
        entries
            .iter()
            .enumerate()
            .filter(|(_, item)| item.is_unique() == unique && item.id.is_none())
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    let en_unique = indices(en, true);
    let ja_unique = indices(ja, true);
    let en_base = indices(en, false);
    let ja_base = indices(ja, false);
    pair_uniques(en, ja, &en_unique, &ja_unique, static_names, &mut pairs);
    let known_bases = bijective_names(en.iter().zip(&pairs).filter_map(|(en, ja_index)| {
        let translated = &ja[(*ja_index)?];
        en.is_unique()
            .then_some((en.base.as_str(), translated.base.as_str()))
    }));
    pair_bases(
        en,
        ja,
        &en_base,
        &ja_base,
        static_names,
        &known_bases,
        &mut pairs,
    );
    pairs
        .into_iter()
        .map(|index| index.map(|i| &ja[i]))
        .collect()
}

fn item_id_index((index, entry): (usize, &TradeItem)) -> Option<(&str, usize)> {
    Some((entry.id.as_deref().filter(|id| !id.is_empty())?, index))
}

fn pair_uniques(
    en: &[TradeItem],
    ja: &[TradeItem],
    left: &[usize],
    right: &[usize],
    static_names: &NameMap<'_>,
    pairs: &mut [Option<usize>],
) {
    let en_names = unique_values(unique_name_keys(en, left));
    let ja_names = unique_values(unique_name_keys(ja, right));
    let candidates: Vec<_> = en_names
        .iter()
        .filter_map(|(&(name, disc), &i)| {
            let target = static_names.get(name).copied().unwrap_or(Some(name))?;
            Some((i?, ja_names.get(&(target, disc)).copied().flatten()?))
        })
        .collect();
    let targets = unique_values(candidates.iter().map(|&(i, j)| (j, i)));
    let mut used = HashSet::new();
    for (i, j) in candidates {
        if targets.get(&j) == Some(&Some(i)) {
            pairs[i] = Some(j);
            used.insert(j);
        }
    }
    let en_remaining = unique_values(
        left.iter()
            .copied()
            .filter(|&i| pairs[i].is_none())
            .map(|i| (en[i].disc.as_deref(), i)),
    );
    let ja_remaining = unique_values(
        right
            .iter()
            .copied()
            .filter(|j| !used.contains(j))
            .map(|j| (ja[j].disc.as_deref(), j)),
    );
    // Only a single remaining row on each side of a discriminator can match
    // without a name anchor. Identical sequences of discriminators give no order evidence.
    for (disc, i) in en_remaining {
        if let (Some(i), Some(j)) = (i, ja_remaining.get(&disc).copied().flatten())
            && !static_names.contains_key(en[i].name())
            && !ja_names.contains_key(&(en[i].name(), disc))
            && !en_names.contains_key(&(ja[j].name(), disc))
        {
            pairs[i] = Some(j);
        }
    }
}

fn unique_name_keys<'a>(
    entries: &'a [TradeItem],
    indices: &'a [usize],
) -> impl Iterator<Item = ((&'a str, Option<&'a str>), usize)> {
    indices
        .iter()
        .map(|&i| ((entries[i].name(), entries[i].disc.as_deref()), i))
}

fn align_run(
    en: &[TradeItem],
    ja: &[TradeItem],
    left: &[usize],
    right: &[usize],
    pairs: &mut [Option<usize>],
) {
    // Shared literals inside a run are additional anchors. A reorder invalidates the run.
    let right_names: HashSet<_> = right.iter().map(|&j| ja[j].name()).collect();
    let left_names: HashSet<_> = left.iter().map(|&i| en[i].name()).collect();
    if left.len() == right.len()
        && left.iter().zip(right).all(|(&i, &j)| {
            let (en, ja) = (&en[i], &ja[j]);
            en.same_shape(ja)
                && (en.name() == ja.name()
                    || (!right_names.contains(en.name()) && !left_names.contains(ja.name())))
        })
    {
        for (&i, &j) in left.iter().zip(right) {
            pairs[i] = Some(j);
        }
    }
}

fn pair_bases(
    en: &[TradeItem],
    ja: &[TradeItem],
    left: &[usize],
    right: &[usize],
    static_names: &NameMap<'_>,
    known_bases: &NameMap<'_>,
    pairs: &mut [Option<usize>],
) {
    let en_positions = unique_values(base_keys(en, left));
    let ja_positions = unique_values(base_keys(ja, right));
    let mut candidates = Vec::new();
    let mut blocked = HashSet::new();
    for &i in left {
        let entry = &en[i];
        let disc = entry.disc.as_deref();
        let name = entry.base.as_str();
        let via_static = static_names.get(name);
        let via_unique = known_bases.get(name);
        let target = via_static.or(via_unique).copied().unwrap_or(Some(name));
        let position = target.and_then(|name| ja_positions.get(&(name, disc)).copied().flatten());
        if let Some(j) = position
            && en_positions.get(&(name, disc)) == Some(&Some(i))
        {
            let inferred = via_static.is_none() && name != ja[j].base;
            candidates.push((i, j, inferred));
        } else if via_static.is_some() || via_unique.is_some() {
            // A known translation absent from this snapshot must not slide to another row.
            blocked.insert(i);
        }
    }
    let targets = unique_values(candidates.iter().map(|&(i, j, _)| (j, i)));
    let mut inferred = HashSet::new();
    for (i, j, via_unique) in candidates {
        if targets.get(&j) == Some(&Some(i)) {
            pairs[i] = Some(j);
            if via_unique {
                inferred.insert(i);
            }
        } else {
            blocked.insert(i);
        }
    }
    let mut anchors: Vec<_> = left
        .iter()
        .enumerate()
        .filter_map(|(index, &i)| Some((index, right.binary_search(&pairs[i]?).ok()?)))
        .collect();
    let mut rejected_target = None;
    if let Some(crossing) = anchors.windows(2).position(|rows| rows[0].1 >= rows[1].1) {
        // An individual unique can change its base between snapshots. Discard an
        // inferred anchor only if it is the sole explanation for the order conflict.
        let mut outliers = [crossing, crossing + 1].into_iter().filter(|&skip| {
            let (i, _) = anchors[skip];
            inferred.contains(&left[i])
                && anchors
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != skip)
                    .map(|(_, &(_, j))| j)
                    .is_sorted()
        });
        let outlier = outliers.next().filter(|_| outliers.next().is_none());
        let Some(outlier) = outlier else {
            for i in inferred {
                pairs[i] = None;
            }
            return;
        };
        let (i, j) = anchors.remove(outlier);
        rejected_target = Some(j);
        pairs[left[i]] = None;
        blocked.insert(left[i]);
    }
    if anchors.is_empty()
        && (en.len() != ja.len() || !en.iter().zip(ja).all(|(en, ja)| en.same_shape(ja)))
    {
        return;
    }
    let mut start = (0, 0);
    for end in anchors.into_iter().chain([(left.len(), right.len())]) {
        let left = &left[start.0..end.0];
        if left.iter().all(|i| !blocked.contains(i))
            && rejected_target.is_none_or(|j| !(start.1..end.1).contains(&j))
        {
            align_run(en, ja, left, &right[start.1..end.1], pairs);
        }
        start = (end.0 + 1, end.1 + 1);
    }
}

fn base_keys<'a>(
    entries: &'a [TradeItem],
    indices: &'a [usize],
) -> impl Iterator<Item = ((&'a str, Option<&'a str>), usize)> {
    indices
        .iter()
        .map(|&i| ((entries[i].base.as_str(), entries[i].disc.as_deref()), i))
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
    current.trade_type = incoming.trade_type;
}

fn merge_stat(current: &mut StatEntry, incoming: StatEntry) {
    merge_localized(&mut current.template, incoming.template);
    current.kind = incoming.kind;
}

fn merge_currency(current: &mut CurrencyEntry, incoming: CurrencyEntry) {
    merge_localized(&mut current.name, incoming.name);
    if incoming.category.is_some() {
        current.category = incoming.category;
    }
    if !incoming.metadata_id.is_empty() {
        current.metadata_id = incoming.metadata_id;
    }
    if incoming.exchange_icon_stem.is_some() {
        current.exchange_icon_stem = incoming.exchange_icon_stem;
    }
    if incoming.icon_path.is_some() {
        current.icon_path = incoming.icon_path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_currency_icon_and_accepts_catalogs_without_it() -> serde_json::Result<()> {
        let static_data: Response<StaticEntry> = serde_json::from_str(
            r#"{"result":[{"id":"Currency","entries":[{"id":"alchemy","text":"Orb of Alchemy","image":"/gen/image/token/Alchemy.png"}]}]}"#,
        )?;
        let imported = import_currencies(GameVersion::Poe1, &static_data, &static_data);
        assert_eq!(imported[0].category.as_deref(), Some("Currency"));
        assert_eq!(
            imported[0].icon_path.as_deref(),
            Some("/gen/image/token/Alchemy.png")
        );

        let mut json = serde_json::to_value(&imported[0])?;
        let object = json.as_object_mut().expect("serialized currency record");
        assert!(object.remove("icon_path").is_some());
        assert!(object.remove("category").is_some());
        let older: CurrencyEntry = serde_json::from_value(json)?;
        assert_eq!(older.icon_path, None);
        assert_eq!(older.category, None);
        assert!(serde_json::to_value(&older)?.get("icon_path").is_none());
        assert!(serde_json::to_value(&older)?.get("category").is_none());
        let mut merged = older.clone();
        merge_currency(&mut merged, imported[0].clone());
        merge_currency(&mut merged, older);
        assert_eq!(merged.icon_path, imported[0].icon_path);
        assert_eq!(merged.category, imported[0].category);
        let mut recategorized = imported[0].clone();
        recategorized.category = Some("Legacy".into());
        merge_currency(&mut merged, recategorized);
        assert_eq!(merged.category.as_deref(), Some("Legacy"));
        Ok(())
    }

    #[test]
    fn imports_static_exchange_groups_without_matching_item_names() -> serde_json::Result<()> {
        for (game, included, excluded) in [
            (
                GameVersion::Poe1,
                &[
                    ("Cards", "The Doctor"),
                    ("Fragments", "Crimson Thread"),
                    ("Fragments", "Sacrifice at Midnight"),
                    ("Fragments", "Cosmic Astrolabe"),
                    ("Fragments", "Allflame Ember of the Wildwood"),
                    ("DeliriumOrbs", "Fine Delirium Orb"),
                    ("Runegrafts", "Runegraft of the Warp"),
                    ("Keepers", "Wombgift"),
                    ("FuturePoE1Group", "Future Item"),
                ][..],
                &[
                    "Sanctum",
                    "Heist",
                    "Beasts",
                    "MapKey",
                    "MapsSpecial",
                    "MapsUnique",
                    "Misc",
                ][..],
            ),
            (
                GameVersion::Poe2,
                &[
                    ("UncutGems", "Uncut Skill Gem (Level 20)"),
                    ("LineageSupportGems", "Lineage Support"),
                    ("Fragments", "Ancient Crisis Fragment"),
                    ("Expedition", "Exotic Coinage"),
                    ("Delirium", "Simulacrum"),
                    ("FuturePoE2Group", "Future Item"),
                ][..],
                &["Waystones", "Misc"][..],
            ),
        ] {
            let groups = included
                .iter()
                .map(|&(group, name)| (group, name))
                .chain(excluded.iter().map(|&group| (group, group)))
                .map(|(group, name)| {
                    serde_json::json!({
                        "id": group,
                        "entries": [
                            {"id": name, "text": name},
                            {"id": "sep", "text": "Separator"},
                            {"id": "", "text": "Missing ID"},
                            {"id": "missing-name", "text": ""}
                        ]
                    })
                })
                .collect::<Vec<_>>();
            let data = serde_json::from_value(serde_json::json!({"result": groups}))?;
            let imported = import_currencies(game, &data, &data);
            assert_eq!(
                imported
                    .iter()
                    .map(|entry| (
                        entry.category.as_deref().unwrap_or_default(),
                        entry.name.en.as_str()
                    ))
                    .collect::<Vec<_>>(),
                included
            );
        }
        Ok(())
    }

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

    fn join_items(en: &str, ja: &str, en_static: &str, ja_static: &str) -> (Catalog, usize) {
        let mut catalog = Catalog::default();
        let report = catalog
            .merge_trade_data(
                GameVersion::Poe1,
                TradeData {
                    items: en,
                    static_data: en_static,
                    stats: EMPTY,
                },
                TradeData {
                    items: ja,
                    static_data: ja_static,
                    stats: EMPTY,
                },
            )
            .unwrap();
        (catalog, report.unpaired_items)
    }

    const EMPTY: &str = r#"{"result":[]}"#;

    #[test]
    fn sync_replaces_numeric_labels_in_old_catalog_and_preserves_ids() {
        let legacy = r#"{"result":[
            {"id":"currency","entries":[{"type":"10021","disc":"scrying_orb"}]},
            {"id":"map","entries":[{"type":"10021","disc":"blighted"},{"type":"10021","disc":"uberblighted"}]}
        ]}"#;
        let en = r#"{"result":[
            {"id":"currency","entries":[{"type":"10021","text":"Scrying Orb (Strand)","disc":"scrying_orb"}]},
            {"id":"map","entries":[
                {"type":"10021","text":"Blighted Map (Strand)","disc":"blighted"},
                {"type":"10021","text":"Blight-ravaged Map (Strand)","disc":"uberblighted"}
            ]}
        ]}"#;
        let ja = r#"{"result":[
            {"id":"map","entries":[
                {"type":"10021","text":"荒廃に侵されたマップ (海岸)","disc":"uberblighted"},
                {"type":"10021","text":"荒廃したマップ (海岸)","disc":"blighted"}
            ]},
            {"id":"currency","entries":[{"type":"10021","text":"占術のオーブ (海岸)","disc":"scrying_orb"}]}
        ]}"#;
        let (old_catalog, _) = join_items(legacy, legacy, EMPTY, EMPTY);
        let mut old_json = serde_json::to_value(&old_catalog).unwrap();
        for row in old_json["items"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("trade_type");
        }
        let mut catalog = Catalog::read_json(old_json.to_string().as_bytes()).unwrap();

        let data = |items| TradeData {
            items,
            stats: EMPTY,
            static_data: EMPTY,
        };
        let report = catalog
            .merge_trade_data(GameVersion::Poe1, data(en), data(ja))
            .unwrap();
        assert_eq!(report.unpaired_items, 0);
        assert_eq!(catalog.items.len(), 3);
        let index = crate::CrossLocaleIndex::new(&catalog);
        for (group, disc, en, ja) in [
            (
                "currency",
                "scrying_orb",
                "Scrying Orb (Strand)",
                "占術のオーブ (海岸)",
            ),
            (
                "map",
                "blighted",
                "Blighted Map (Strand)",
                "荒廃したマップ (海岸)",
            ),
            (
                "map",
                "uberblighted",
                "Blight-ravaged Map (Strand)",
                "荒廃に侵されたマップ (海岸)",
            ),
        ] {
            let id = format!("{group}:5:10021:0::{disc}");
            let row = catalog.items.iter().find(|row| row.id == id).unwrap();
            assert_eq!(row.trade_type.as_deref(), Some("10021"));
            assert_eq!(row.discriminator.as_deref(), Some(disc));
            let name = LocalizedText::new(ja, en);
            assert_eq!(row.name, name);
            for query in [en, ja] {
                let hits = index.lookup(&crate::LookupRequest {
                    query: query.into(),
                    ..crate::LookupRequest::default()
                });
                assert!(hits.iter().any(|hit| hit.id == id && hit.text == name));
            }
        }
        assert!(
            index
                .lookup(&crate::LookupRequest {
                    query: "10021".into(),
                    ..crate::LookupRequest::default()
                })
                .is_empty()
        );
        let mut saved = Vec::new();
        catalog.write_json(&mut saved).unwrap();
        assert_eq!(Catalog::read_json(saved.as_slice()).unwrap(), catalog);
    }

    #[test]
    fn uses_text_only_for_unnamed_numeric_types_with_labels() {
        let items = r#"{"result":[{"id":"map","entries":[
            {"type":"Strand","text":"Map (Strand)"},
            {"type":"10021","name":"Unique Strand","text":"Map (Strand)"},
            {"type":"12635","text":" "},
            {"type":"","text":"Empty type"}
        ]}]}"#;
        let (catalog, missed) = join_items(items, items, EMPTY, EMPTY);
        assert_eq!(missed, 0);
        assert_eq!(
            catalog
                .items
                .iter()
                .map(|row| row.name.en.as_str())
                .collect::<Vec<_>>(),
            ["Strand", "Unique Strand", "12635", ""],
        );
    }

    #[test]
    fn matches_static_ids_without_sliding_over_missing_or_reordered_cards() {
        let en = r#"{"result":[{"id":"card","entries":[{"type":"First"},{"type":"Second"},{"type":"Missing"},{"type":"Mystery"}]}]}"#;
        let ja = r#"{"result":[{"id":"card","entries":[{"type":"二番目"},{"type":"最初"},{"type":"別のカード"}]}]}"#;
        let en_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"First"},{"id":"2","text":"Second"},{"id":"3","text":"Missing"}]}]}"#;
        let ja_static = r#"{"result":[{"id":"Cards","entries":[{"id":"3","text":"欠落"},{"id":"2","text":"二番目"},{"id":"1","text":"最初"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, en_static, ja_static);
        assert_eq!(missed, 2);
        assert_eq!(
            catalog
                .items
                .iter()
                .map(|row| row.name.ja.as_str())
                .collect::<Vec<_>>(),
            ["最初", "二番目", "", ""],
        );
    }

    #[test]
    fn recovers_unique_variants_and_aligned_base_runs_across_a_gap() {
        let en = r#"{"result":[{"id":"armour","entries":[{"type":"Head"},{"type":"Gloves"},{"type":"Body"},{"type":"Extra"},{"type":"Shield"},{"type":"Head","name":"A"},{"type":"Body","name":"A","disc":"legacy"},{"type":"Shield","name":"B"}]}]}"#;
        let ja = r#"{"result":[{"id":"armour","entries":[{"type":"兜"},{"type":"手袋"},{"type":"鎧"},{"type":"盾"},{"type":"兜","name":"甲"},{"type":"鎧","name":"甲","disc":"legacy"},{"type":"盾","name":"乙"}]}]}"#;
        let en_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"A"}]}]}"#;
        let ja_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"甲"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, en_static, ja_static);
        assert_eq!(missed, 1);
        assert_eq!(
            catalog
                .items
                .iter()
                .map(|row| row.name.ja.as_str())
                .collect::<Vec<_>>(),
            ["兜", "手袋", "鎧", "", "盾", "甲", "甲", "乙"],
        );
        assert_eq!(catalog.items[6].discriminator.as_deref(), Some("legacy"));
        assert_eq!(catalog.items[6].base_type.as_ref().unwrap().ja, "鎧");
    }

    #[test]
    fn declines_ambiguous_ids_static_translations_and_variant_shapes() {
        let en = r#"{"result":[{"id":"gem","entries":[{"id":"duplicate","type":"Gem"},{"type":"Other","disc":"old"}]},{"id":"card","entries":[{"type":"A"},{"type":"B"}]}]}"#;
        let ja = r#"{"result":[{"id":"gem","entries":[{"id":"duplicate","type":"同じID"},{"id":"duplicate","type":"異なるジェム"},{"type":"その他","disc":"new"}]},{"id":"card","entries":[{"type":"甲"},{"type":"乙"}]}]}"#;
        let en_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"A"},{"id":"2","text":"A"},{"id":"3","text":"B"}]}]}"#;
        let ja_static = r#"{"result":[{"id":"Cards","entries":[{"id":"1","text":"甲"},{"id":"2","text":"乙"},{"id":"3","text":"甲"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, en_static, ja_static);
        assert_eq!(missed, 4);
        assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));
    }

    #[test]
    fn reordered_uniques_with_same_discriminator_require_pairing_evidence() {
        let en = r#"{"result":[{"id":"armour","entries":[{"type":"Helmet","name":"A","disc":"legacy"},{"type":"Gloves","name":"B","disc":"legacy"}]}]}"#;
        let ja = r#"{"result":[{"id":"armour","entries":[{"type":"手袋","name":"乙","disc":"legacy"},{"type":"兜","name":"甲","disc":"legacy"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, EMPTY, EMPTY);
        assert_eq!(missed, 2);
        assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));

        let en_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"A"}]}]}"#;
        let ja_static = r#"{"result":[{"id":"Uniques","entries":[{"id":"a","text":"甲"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, en_static, ja_static);
        assert_eq!(missed, 0);
        assert_eq!(catalog.items[0].name.ja, "甲");
        assert_eq!(catalog.items[1].name.ja, "乙");
    }

    #[test]
    fn shifted_unique_name_pattern_does_not_pair_despite_matching_counts_and_discs() {
        let en = r#"{"result":[{"id":"armour","entries":[{"type":"Helmet","name":"A"},{"type":"Gloves","name":"A"},{"type":"Body","name":"B"}]}]}"#;
        let ja = r#"{"result":[{"id":"armour","entries":[{"type":"手袋","name":"乙"},{"type":"鎧","name":"甲"},{"type":"兜","name":"甲"}]}]}"#;
        let (catalog, missed) = join_items(en, ja, EMPTY, EMPTY);
        assert_eq!(missed, 3);
        assert!(catalog.items.iter().all(|row| row.name.ja.is_empty()));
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
