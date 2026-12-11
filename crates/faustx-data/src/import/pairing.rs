use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use super::{GameVersion, Response, StaticEntry, TradeItem, poe2, static_currency_ja};

pub(super) fn unique_values<K: Eq + Hash, V>(
    rows: impl Iterator<Item = (K, V)>,
) -> HashMap<K, Option<V>> {
    let mut values = HashMap::new();
    for (key, value) in rows {
        values
            .entry(key)
            .and_modify(|value| *value = None)
            .or_insert(Some(value));
    }
    values
}

pub(super) type NameMap<'a> = HashMap<&'a str, Option<&'a str>>;

pub(super) fn static_translations<'a>(
    game: GameVersion,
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
    bijective_names(en.into_iter().filter_map(|(key @ (_, id), en)| {
        let en = en?;
        let ja = static_currency_ja(game, id, en, ja.get(&key).copied().unwrap_or(Some(""))?);
        (!ja.is_empty()).then_some((en, ja))
    }))
}

// Identical evidence can occur on several variants. Conflicting evidence is unusable.
pub(super) fn bijective_names<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> NameMap<'a> {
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

pub(super) fn pair_group<'a>(
    game: GameVersion,
    group: &str,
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
    let confirmed = en.iter().zip(&pairs).filter_map(|(en, ja_index)| {
        let translated = &ja[(*ja_index)?];
        en.is_unique()
            .then_some((en.base.as_str(), translated.base.as_str()))
    });
    let anchors = poe2::base_anchors(game, group);
    let known_bases = bijective_names(confirmed.chain(anchors.iter().copied()));
    let gear = game == GameVersion::Poe2 && matches!(group, "weapon" | "armour" | "accessory");
    pair_bases(
        en,
        ja,
        (&en_base, &ja_base),
        static_names,
        &known_bases,
        gear,
        &mut pairs,
    );
    if gear {
        poe2::pair_gear_uniques(group, en, ja, static_names, &mut pairs);
    }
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
    gear: bool,
    pairs: &mut [Option<usize>],
) {
    // Shared literals inside a run are additional anchors. A reorder invalidates the run.
    let right_names: HashSet<_> = right.iter().map(|&j| ja[j].name()).collect();
    let left_names: HashSet<_> = left.iter().map(|&i| en[i].name()).collect();
    if left.len() == right.len()
        && left.iter().zip(right).all(|(&i, &j)| {
            let (en, ja) = (&en[i], &ja[j]);
            en.same_shape(ja)
                && (!gear || poe2::same_variant(&en.base, &ja.base))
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
    (left, right): (&[usize], &[usize]),
    static_names: &NameMap<'_>,
    known_bases: &NameMap<'_>,
    gear: bool,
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
            align_run(en, ja, left, &right[start.1..end.1], gear, pairs);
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
