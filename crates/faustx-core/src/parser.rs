use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fmt;

use faustx_data::CatalogView;
use serde::{Deserialize, Serialize};

use crate::equipment::EquipmentMetrics;
use crate::model::{GameVersion, ItemFlags, ItemRarity, ParsedItem, PseudoStat};
use crate::modifier::annotation_text;

mod header;
mod sections;
#[cfg(test)]
mod tests;

pub use header::{detect_game_version, detect_locale};

use header::{category_for_class, find_item, infer_game, parse_header};
use sections::parse_section;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseError {
    MissingRarity,
    MissingName,
    AmbiguousGame,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingRarity => "missing item rarity header",
            Self::MissingName => "missing item name",
            Self::AmbiguousGame => "item text does not identify a game; provide a game hint",
        })
    }
}

impl std::error::Error for ParseError {}

/// Parses a normal or advanced clipboard copy. A hint takes priority over text inference.
///
/// # Errors
/// Returns an error for missing headers/name or when the game cannot be inferred.
pub fn parse_item_text(
    text: &str,
    catalog: &dyn CatalogView,
    game_hint: Option<GameVersion>,
) -> Result<ParsedItem, ParseError> {
    let sections = text
        .lines()
        .map(|line| line.trim().trim_start_matches('\u{feff}'))
        .collect::<Vec<_>>();
    let mut sections = sections.split(|line| line.len() >= 8 && line.bytes().all(|ch| ch == b'-'));
    let header = sections.next().unwrap_or_default();
    let locale = detect_locale(&header.join("\n")).ok_or(ParseError::MissingRarity)?;
    let (item_class, rarity, name, base_type) = parse_header(header)?;
    let game = game_hint
        .or_else(|| detect_game_version(text))
        .or_else(|| infer_game(catalog, locale, rarity, &name, &base_type))
        .ok_or(ParseError::AmbiguousGame)?;
    let entry = find_item(catalog, game, locale, rarity, &name, &base_type);
    let class_category = category_for_class(game, &item_class);
    let category = match entry {
        Some(item) if !item.category.is_empty() => class_category
            .filter(|class| {
                class
                    .strip_prefix(item.category)
                    .is_some_and(|tail| tail.starts_with('.'))
            })
            .unwrap_or(item.category),
        _ => class_category.unwrap_or_default(),
    };

    let mut item = ParsedItem {
        game,
        source_locale: locale,
        item_class,
        category: (!category.is_empty()).then(|| category.to_owned()),
        rarity,
        name,
        base_type,
        item_identity: entry.map(|item| item.id.to_owned()),
        localized_name: entry.map(|item| item.name.to_owned()),
        localized_base_type: entry
            .and_then(|item| item.base_type.map(faustx_data::TextRef::to_owned)),
        item_level: None,
        memory_strands: None,
        quality: None,
        sockets: None,
        properties: BTreeMap::new(),
        metrics: None,
        augment_sections: 0,
        modifiers: Vec::new(),
        pseudos: Vec::new(),
        flags: ItemFlags::default(),
        raw_text: text.to_owned(),
    };
    if rarity == ItemRarity::Magic
        && let Some(entry) = entry
    {
        entry.name.get(locale).clone_into(&mut item.base_type);
    }
    let detailed = sections
        .clone()
        .flatten()
        .any(|line| annotation_text(line).is_some());
    let matcher = OnceCell::new();
    for section in sections {
        parse_section(section, &mut item, catalog, &matcher, detailed);
    }
    item.metrics = EquipmentMetrics::from_item(&item);
    item.pseudos = calculate_pseudos(&item, catalog);
    if log::log_enabled!(log::Level::Info) {
        let class = class_category.map_or("unknown", |_| item.item_class.as_str());
        let unmatched = item
            .modifiers
            .iter()
            .filter(|modifier| modifier.stat_id.is_none())
            .count();
        log::info!(
            "item parsed game={game:?} rarity={rarity:?} class={class} unmatched_mods={unmatched}"
        );
    }
    if log::log_enabled!(log::Level::Debug) {
        log::debug!("item text: {}", item_text_for_log(text));
    }
    Ok(item)
}

fn item_text_for_log(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let line = line
                .trim_start()
                .trim_start_matches('\u{feff}')
                .to_ascii_lowercase();
            !line.contains('@')
                && ![
                    "note:",
                    "ノート:",
                    "メモ:",
                    "注記:",
                    "crafted by",
                    "created by",
                    "inscribed by",
                    "mirrored by",
                    "owned by",
                    "作成者",
                    "銘刻者",
                    "所有者",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn calculate_pseudos(item: &ParsedItem, catalog: &dyn CatalogView) -> Vec<PseudoStat> {
    catalog
        .pseudo_rules()
        .filter(|rule| rule.game == item.game)
        .filter_map(|rule| {
            let mut contributions = item
                .modifiers
                .iter()
                .filter_map(|modifier| modifier.pseudo_contribution_with(|id| rule.weight_for(id)));
            let value = contributions.next()? + contributions.sum::<f64>();
            value.is_finite().then(|| PseudoStat {
                stat_id: rule.pseudo_stat_id.to_owned(),
                label: rule.label.to_owned(),
                value,
            })
        })
        .collect()
}

pub(super) fn count_socket_tokens(value: &str, valid_tokens: &[&str]) -> u32 {
    value
        .split(|ch: char| ch == '-' || ch.is_whitespace())
        .filter(|token| valid_tokens.contains(token))
        .fold(0u32, |count, _| count.saturating_add(1))
}
