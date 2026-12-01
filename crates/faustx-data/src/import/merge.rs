use std::collections::HashMap;
use std::hash::Hash;

use crate::{CurrencyEntry, ItemEntry, LocalizedText, StatEntry};

pub(super) fn merge_entries<T, K: Eq + Hash>(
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

pub(super) fn merge_item(current: &mut ItemEntry, incoming: ItemEntry) {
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

pub(super) fn merge_stat(current: &mut StatEntry, incoming: StatEntry) {
    merge_localized(&mut current.template, incoming.template);
    current.kind = incoming.kind;
}

pub(super) fn merge_currency(current: &mut CurrencyEntry, incoming: CurrencyEntry) {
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
