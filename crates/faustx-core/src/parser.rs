use std::collections::BTreeMap;
use std::fmt;

use faustx_data::{Catalog, ItemEntry, ItemKind, normalize};
use serde::{Deserialize, Serialize};

use crate::model::{GameVersion, Influence, ItemFlags, ItemRarity, Locale, ParsedItem, PseudoStat};
use crate::modifier::{parse_modifiers, stat_value};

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

/// Uses the rarity header so a Japanese item name alone cannot classify the copy.
#[must_use]
pub fn detect_locale(text: &str) -> Option<Locale> {
    text.lines()
        .filter_map(field)
        .find_map(|(label, _)| match label {
            "Rarity" => Some(Locale::En),
            "レアリティ" => Some(Locale::Ja),
            _ => None,
        })
}

/// Recognizes game-specific fields and influence markers. Shared formats are ambiguous.
#[must_use]
pub fn detect_game_version(text: &str) -> Option<GameVersion> {
    let poe2 = text.lines().any(|line| {
        field(line).is_some_and(|(label, _)| {
            matches!(
                label,
                "Spirit" | "スピリット" | "Rune Sockets" | "ルーンソケット"
            )
        }) || line.trim_end().ends_with(" (rune)")
            || line.trim_end().ends_with(" (ルーン)")
    });
    let poe1 = text.lines().any(|line| influence(line.trim()).is_some());
    match (poe1, poe2) {
        (true, false) => Some(GameVersion::Poe1),
        (false, true) => Some(GameVersion::Poe2),
        _ => None,
    }
}

/// Parses a normal or advanced clipboard copy. A hint takes priority over text inference.
///
/// # Errors
/// Returns an error for missing headers/name or when the game cannot be inferred.
pub fn parse_item_text(
    text: &str,
    catalog: &Catalog,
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
    let class_category = category_for_class(&item_class);
    let category = match entry {
        Some(item) if !item.category.is_empty() => class_category
            .filter(|class| {
                class
                    .strip_prefix(&item.category)
                    .is_some_and(|tail| tail.starts_with('.'))
            })
            .unwrap_or(&item.category),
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
        item_identity: entry.map(|item| item.id.clone()),
        localized_name: entry.map(|item| item.name.clone()),
        item_level: None,
        quality: None,
        sockets: None,
        properties: BTreeMap::new(),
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
    for section in sections {
        parse_section(section, &mut item, catalog);
    }
    item.pseudos = calculate_pseudos(&item, catalog);
    Ok(item)
}

fn parse_header(header: &[&str]) -> Result<(String, ItemRarity, String, String), ParseError> {
    let mut item_class = "";
    let mut rarity = None;
    let mut names = Vec::new();
    for &line in header {
        match field(line) {
            Some(("Item Class" | "アイテムクラス", value)) => item_class = value,
            Some(("Rarity" | "レアリティ", value)) => rarity = Some(value),
            _ if rarity.is_some() && !line.is_empty() && !line.starts_with('{') => names.push(line),
            _ => {}
        }
    }
    let rarity = parse_rarity(rarity.ok_or(ParseError::MissingRarity)?, item_class);
    let name = *names.first().ok_or(ParseError::MissingName)?;
    let base = names.get(1).copied().unwrap_or(name);
    Ok((
        item_class.to_owned(),
        rarity,
        name.to_owned(),
        base.to_owned(),
    ))
}

fn parse_rarity(text: &str, class: &str) -> ItemRarity {
    match text {
        "Magic" | "マジック" => ItemRarity::Magic,
        "Rare" | "レア" => ItemRarity::Rare,
        "Unique" | "ユニーク" => ItemRarity::Unique,
        "Currency" | "カレンシー" => ItemRarity::Currency,
        "Gem" | "ジェム" => ItemRarity::Gem,
        "Divination Card" | "占いカード" => ItemRarity::DivinationCard,
        "Quest" | "Quest Item" | "クエスト" | "クエストアイテム" => ItemRarity::Quest,
        _ => match normalize(class).as_str() {
            "stackable currency" | "currency" | "カレンシー" | "スタック可能カレンシー" => {
                ItemRarity::Currency
            }
            "skill gems"
            | "support gems"
            | "spirit gems"
            | "スキルジェム"
            | "サポートジェム"
            | "スピリットジェム" => ItemRarity::Gem,
            "divination cards" | "占いカード" => ItemRarity::DivinationCard,
            _ if matches!(text, "Normal" | "ノーマル") => ItemRarity::Normal,
            _ => ItemRarity::Unknown,
        },
    }
}

fn infer_game(
    catalog: &Catalog,
    locale: Locale,
    rarity: ItemRarity,
    name: &str,
    base: &str,
) -> Option<GameVersion> {
    let poe1 = find_item(catalog, GameVersion::Poe1, locale, rarity, name, base).is_some();
    let poe2 = find_item(catalog, GameVersion::Poe2, locale, rarity, name, base).is_some();
    match (poe1, poe2) {
        (true, false) => Some(GameVersion::Poe1),
        (false, true) => Some(GameVersion::Poe2),
        _ => None,
    }
}

fn find_item<'a>(
    catalog: &'a Catalog,
    game: GameVersion,
    locale: Locale,
    rarity: ItemRarity,
    name: &str,
    base: &str,
) -> Option<&'a ItemEntry> {
    let name = normalize(name);
    let base = normalize(base);
    catalog
        .items
        .iter()
        .filter(|entry| entry.game == game)
        .filter_map(|entry| {
            if (rarity == ItemRarity::Unique) != (entry.kind == ItemKind::Unique) {
                return None;
            }
            let label = normalize(entry.name.get(locale));
            if label.is_empty() {
                return None;
            }
            let score = if rarity == ItemRarity::Unique {
                if label != name {
                    return None;
                }
                let exact_base = entry
                    .base_type
                    .as_ref()
                    .is_some_and(|text| normalize(text.get(locale)) == base);
                if !exact_base && name != base {
                    return None;
                }
                label.len()
            } else if label == base
                || (rarity == ItemRarity::Magic && contains_base(&base, &label, locale))
            {
                label.len()
            } else {
                return None;
            };
            Some(((score, entry.discriminator.is_none()), entry))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, entry)| entry)
}

fn contains_base(text: &str, base: &str, locale: Locale) -> bool {
    text.match_indices(base).any(|(start, matched)| {
        locale == Locale::Ja
            || (text[..start]
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_alphanumeric())
                && text[start + matched.len()..]
                    .chars()
                    .next()
                    .is_none_or(|ch| !ch.is_alphanumeric()))
    })
}

fn category_for_class(class: &str) -> Option<&'static str> {
    let root = match normalize(class).as_str() {
        "belts" | "ベルト" => "accessory.belt",
        "rings" | "指輪" | "リング" => "accessory.ring",
        "amulets" | "アミュレット" => "accessory.amulet",
        "body armours" | "鎧" | "鎧装備" => "armour.chest",
        "helmets" | "兜" | "ヘルメット" => "armour.helmet",
        "gloves" | "手袋" | "グローブ" => "armour.gloves",
        "boots" | "ブーツ" | "靴" => "armour.boots",
        "shields" | "盾" => "armour.shield",
        "bows" | "弓" => "weapon.bow",
        "wands" | "ワンド" => "weapon.wand",
        "daggers" | "短剣" | "ダガー" => "weapon.dagger",
        "staves" | "スタッフ" => "weapon.staff",
        "one hand swords"
        | "one hand axes"
        | "one hand maces"
        | "two hand swords"
        | "two hand axes"
        | "two hand maces"
        | "claws"
        | "crossbows"
        | "sceptres"
        | "spears"
        | "quarterstaves"
        | "クロスボウ"
        | "セプター"
        | "槍"
        | "クォータースタッフ" => "weapon",
        "jewels" | "ジュエル" => "jewel",
        "maps" | "waystones" | "マップ" | "ウェイストーン" => "map",
        "stackable currency" | "currency" | "カレンシー" | "スタック可能カレンシー" => {
            "currency"
        }
        "skill gems"
        | "support gems"
        | "spirit gems"
        | "スキルジェム"
        | "サポートジェム"
        | "スピリットジェム" => "gem",
        "divination cards" | "占いカード" => "card",
        _ => return None,
    };
    Some(root)
}

fn parse_section(section: &[&str], item: &mut ParsedItem, catalog: &Catalog) {
    let mut mods = Vec::new();
    for &line in section {
        if line.is_empty() || record_flag(line, &mut item.flags) {
            continue;
        }
        if let Some((label, value)) = field(line)
            && let Some(key) = property_key(label)
        {
            record_property(key, value, item);
            continue;
        }
        if !matches!(
            item.rarity,
            ItemRarity::Currency | ItemRarity::DivinationCard | ItemRarity::Quest
        ) && !is_instruction(line)
        {
            mods.push(line);
        }
    }
    let parsed = parse_modifiers(&mods, item, catalog);
    item.flags.fractured |= parsed
        .iter()
        .any(|modifier| modifier.kind == faustx_data::StatKind::Fractured);
    item.modifiers.extend(parsed);
}

fn is_instruction(line: &str) -> bool {
    let line = normalize(line);
    line.starts_with("note:")
        || line.starts_with("メモ:")
        || line.starts_with('~')
        || line.starts_with("right click")
        || line.starts_with("右クリック")
        || matches!(line.as_str(), "requirements:" | "要求:" | "必要条件:")
}

fn field(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line
        .trim_start_matches('\u{feff}')
        .split_once([':', '：'])?;
    Some((key.trim(), value.trim()))
}

fn property_key(label: &str) -> Option<&'static str> {
    Some(match label {
        "Item Level" | "アイテムレベル" => "item_level",
        "Quality" | "品質" => "quality",
        "Sockets" | "ソケット" => "sockets",
        "Armour" | "アーマー" => "armour",
        "Evasion Rating" | "Evasion" | "回避力" => "evasion",
        "Energy Shield" | "エナジーシールド" => "energy_shield",
        "Physical Damage" | "物理ダメージ" => "physical_damage",
        "Elemental Damage" | "元素ダメージ" => "elemental_damage",
        "Chaos Damage" | "混沌ダメージ" => "chaos_damage",
        "Spirit" | "スピリット" => "spirit",
        "Rune Sockets" | "ルーンソケット" => "rune_sockets",
        "Critical Hit Chance"
        | "Critical Strike Chance"
        | "クリティカル率"
        | "クリティカルヒット率" => "critical_chance",
        "Attacks per Second" | "秒間アタック回数" | "秒間アタック数" => {
            "attacks_per_second"
        }
        "Weapon Range" | "武器範囲" => "weapon_range",
        "Chance to Block" | "ブロック率" => "block_chance",
        "Level" | "レベル" => "level",
        "Str" | "Strength" | "筋力" => "strength",
        "Dex" | "Dexterity" | "器用さ" => "dexterity",
        "Int" | "Intelligence" | "知性" => "intelligence",
        "Stack Size" | "スタック数" | "スタックサイズ" => "stack_size",
        "Map Tier" | "Waystone Tier" | "マップティア" | "ウェイストーンティア" => {
            "map_tier"
        }
        _ => return None,
    })
}

fn record_property(key: &str, value: &str, item: &mut ParsedItem) {
    let number = || {
        normalize(value)
            .trim_start_matches('+')
            .split(|ch: char| !ch.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse().ok())
    };
    match key {
        "item_level" => item.item_level = number(),
        "quality" => item.quality = number(),
        "sockets" => item.sockets = Some(value.to_owned()),
        _ => {}
    }
    item.properties.insert(key.to_owned(), value.to_owned());
}

fn record_flag(line: &str, flags: &mut ItemFlags) -> bool {
    match normalize(line).as_str() {
        "corrupted" | "コラプト済み" | "コラプト済" => flags.corrupted = true,
        "mirrored" | "ミラー済み" | "ミラー済" | "ミラー化" => flags.mirrored = true,
        "unidentified" | "未鑑定" => flags.unidentified = true,
        "fractured item" | "fractured" | "フラクチャーアイテム" => flags.fractured = true,
        "synthesised item" | "synthesized item" | "シンセシスアイテム" | "シンセサイズアイテム" =>
        {
            flags.synthesised = true;
        }
        "split" | "分割済み" | "分割済" | "分割" => flags.split = true,
        _ => {
            let Some(influence) = influence(line) else {
                return false;
            };
            if !flags.influences.contains(&influence) {
                flags.influences.push(influence);
            }
        }
    }
    true
}

fn influence(line: &str) -> Option<Influence> {
    Some(match line {
        "Shaper Item" | "シェイパーアイテム" => Influence::Shaper,
        "Elder Item" | "エルダーアイテム" => Influence::Elder,
        "Crusader Item" | "クルセイダーアイテム" => Influence::Crusader,
        "Redeemer Item" | "リディーマーアイテム" => Influence::Redeemer,
        "Hunter Item" | "ハンターアイテム" => Influence::Hunter,
        "Warlord Item" | "ウォーロードアイテム" => Influence::Warlord,
        _ => return None,
    })
}

fn calculate_pseudos(item: &ParsedItem, catalog: &Catalog) -> Vec<PseudoStat> {
    catalog
        .pseudo_rules
        .iter()
        .filter(|rule| rule.game == item.game)
        .filter_map(|rule| {
            let mut found = false;
            let mut value = 0.0;
            for component in &rule.components {
                for modifier in item.modifiers.iter().filter(|modifier| {
                    modifier.stat_id.as_deref() == Some(&component.stat_id) && !modifier.is_local
                }) {
                    if let Some(number) = stat_value(&modifier.values) {
                        found = true;
                        value += number * component.weight;
                    }
                }
            }
            (found && value.is_finite()).then(|| PseudoStat {
                stat_id: rule.pseudo_stat_id.clone(),
                label: rule.label.clone(),
                value,
            })
        })
        .collect()
}
