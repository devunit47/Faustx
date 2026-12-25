use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fmt;

use faustx_data::CatalogView;
use serde::{Deserialize, Serialize};

use crate::equipment::EquipmentMetrics;
use crate::model::{GameVersion, ItemFlags, ItemRarity, ParsedItem, PseudoStat};
use crate::modifier::{annotation_text, is_mutated_modifier};

pub(crate) mod atzoatl;
mod header;
pub(crate) mod maps;
mod sections;
#[cfg(test)]
mod tests;

pub use header::{detect_game_version, detect_locale};

use header::{
    ItemHeader, category_for_class, category_for_item, detect_game_version_clean, find_item,
    infer_game, is_viscera_class, locale_from_lines, parse_header,
};
use sections::parse_section;

pub(super) struct ClipboardLine<'a> {
    pub(super) clean: &'a str,
    pub(super) original: &'a str,
}

fn clipboard_lines<'a>(clean: &'a str, original: &'a str) -> Vec<ClipboardLine<'a>> {
    clean
        .lines()
        .zip(original.lines())
        .map(|(line, original)| ClipboardLine {
            clean: trim_line(line),
            original: trim_line(original),
        })
        .collect()
}

fn without_zero_width_spaces(text: &str) -> Cow<'_, str> {
    if text.contains('\u{200b}') {
        Cow::Owned(text.replace('\u{200b}', ""))
    } else {
        Cow::Borrowed(text)
    }
}

fn trim_line(line: &str) -> &str {
    line.trim().trim_start_matches('\u{feff}')
}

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

/// Parses a normal or advanced clipboard copy. A hint takes priority over text inference,
/// except for the dedicated `PoE1` Viscera class and supported `PoE1` special item names.
///
/// # Errors
/// Returns an error for missing headers/name or when the game cannot be inferred.
pub fn parse_item_text(
    text: &str,
    catalog: &dyn CatalogView,
    game_hint: Option<GameVersion>,
) -> Result<ParsedItem, ParseError> {
    let clean = without_zero_width_spaces(text);
    let sections = clipboard_lines(&clean, text);
    let mut sections =
        sections.split(|line| line.clean.len() >= 8 && line.clean.bytes().all(|ch| ch == b'-'));
    let header = sections.next().unwrap_or_default();
    let header = header.iter().map(|line| line.clean);
    let locale = locale_from_lines(header.clone()).ok_or(ParseError::MissingRarity)?;
    let ItemHeader {
        item_class,
        rarity,
        name,
        base_type,
        viscera_grade,
    } = parse_header(header)?;
    let viscera = is_viscera_class(item_class);
    let special_name = poe1_special_name(name).or_else(|| poe1_special_name(base_type));
    let poe1_map_class = category_for_class(GameVersion::Poe1, item_class) == Some("map")
        && category_for_class(GameVersion::Poe2, item_class) != Some("map.waystone");
    let game = (viscera || special_name.is_some())
        .then_some(GameVersion::Poe1)
        .or(game_hint)
        .or_else(|| detect_game_version_clean(&clean))
        .or_else(|| poe1_map_class.then_some(GameVersion::Poe1))
        .or_else(|| infer_game(catalog, locale, rarity, name, base_type))
        .ok_or(ParseError::AmbiguousGame)?;
    let class_category = category_for_item(game, item_class, base_type, name);
    let base_type = header::equipment_base(game, rarity, class_category, base_type);
    let map_blight = (game == GameVersion::Poe1 && poe1_map_class && special_name.is_none())
        .then(|| maps::blight_state(name, base_type, sections.clone().flatten()))
        .flatten();
    let area = map_blight.and_then(|_| maps::map_area(name, base_type, sections.clone().flatten()));
    let entry = if let Some(blight) = map_blight {
        maps::find_blighted_item(catalog, locale, blight, area.as_deref())
    } else if let Some((english, _)) = special_name {
        catalog
            .items()
            .find(|item| item.game == game && item.name.en == english)
    } else {
        find_item(catalog, game, locale, rarity, name, base_type)
            .filter(|item| !viscera || item.category.split('.').next() == Some("viscera"))
    };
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
        item_class: item_class.to_owned(),
        category: (!category.is_empty()).then(|| category.to_owned()),
        rarity,
        name: name.to_owned(),
        base_type: base_type.to_owned(),
        item_identity: entry.map(|item| item.id.to_owned()),
        localized_name: entry.map(|item| item.name.to_owned()),
        localized_base_type: entry
            .and_then(|item| item.base_type.map(faustx_data::TextRef::to_owned))
            .or_else(|| special_name.map(|(en, ja)| faustx_data::LocalizedText::new(ja, en))),
        item_level: None,
        memory_strands: None,
        stored_experience: None,
        quality: None,
        sockets: None,
        properties: BTreeMap::new(),
        metrics: None,
        augment_sections: 0,
        modifiers: Vec::new(),
        pseudos: Vec::new(),
        flags: ItemFlags::default(),
        unidentified_tier: None,
        map_blight,
        viscera_grade,
        raw_text: text.to_owned(),
    };
    header::resolve_base_name(
        &mut item,
        catalog,
        sections.clone().flatten().map(|line| line.clean),
    );
    let affix_count = parse_item_sections(sections, &mut item, catalog);
    if let Some(area) = area {
        item.properties.insert("map_area".into(), area);
    }
    finish_item(&mut item, catalog, affix_count);
    log_parsed_item(&item, class_category, &clean);
    Ok(item)
}

fn parse_item_sections<'a>(
    sections: impl Iterator<Item = &'a [ClipboardLine<'a>]> + Clone,
    item: &mut ParsedItem,
    catalog: &dyn CatalogView,
) -> u32 {
    let mut headers = sections
        .clone()
        .flatten()
        .map(|line| line.clean)
        .filter(|line| annotation_text(line).is_some());
    let detailed = headers.clone().next().is_some();
    let matcher = OnceCell::new();
    let affix_count = sections
        .map(|section| parse_section(section, item, catalog, &matcher, detailed))
        .sum();
    if item.game == GameVersion::Poe2
        && item.rarity == ItemRarity::Unique
        && !item.flags.unidentified
    {
        let mutated = headers.any(is_mutated_modifier)
            || item
                .modifiers
                .iter()
                .flat_map(|modifier| modifier.raw_text.lines())
                .any(is_mutated_modifier);
        item.flags.mutated = (mutated || detailed).then_some(mutated);
    }
    affix_count
}

pub(crate) fn poe1_special_name(name: &str) -> Option<(&'static str, &'static str)> {
    if atzoatl::chronicle_name(name) {
        Some(("Chronicle of Atzoatl", "アッツォアトルの歴史書"))
    } else if name.eq_ignore_ascii_case("Facetor's Lens") || name == "ファセターのレンズ" {
        Some(("Facetor's Lens", "ファセターのレンズ"))
    } else {
        None
    }
}

fn finish_item(item: &mut ParsedItem, catalog: &dyn CatalogView, affix_count: u32) {
    if item.is_unidentified_unique() {
        item.localized_base_type = find_item(
            catalog,
            item.game,
            item.source_locale,
            ItemRarity::Normal,
            &item.base_type,
            &item.base_type,
        )
        .map(|base| base.name.to_owned())
        .or_else(|| {
            crate::unidentified_unique_candidates(catalog, item)
                .first()
                .and_then(|entry| entry.base_type)
                .map(faustx_data::TextRef::to_owned)
        });
    }
    item.metrics = EquipmentMetrics::from_item(item);
    item.pseudos = calculate_pseudos(item, catalog);
    maps::add_map_pseudos(item, affix_count);
}

fn log_parsed_item(item: &ParsedItem, class_category: Option<&str>, clean: &str) {
    if log::log_enabled!(log::Level::Info) {
        let class = class_category.map_or("unknown", |_| item.item_class.as_str());
        let unmatched = item
            .modifiers
            .iter()
            .filter(|modifier| modifier.stat_id.is_none())
            .count();
        log::info!(
            "item parsed game={:?} rarity={:?} class={class} unmatched_mods={unmatched}",
            item.game,
            item.rarity,
        );
    }
    if log::log_enabled!(log::Level::Debug) {
        log::debug!("item text: {}", item_text_for_log(clean));
    }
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
