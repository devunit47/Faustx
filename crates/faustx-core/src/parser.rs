use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fmt;

use faustx_data::{CatalogView, ItemKind, ItemRef, normalize};
use serde::{Deserialize, Serialize};

use crate::equipment::EquipmentMetrics;
use crate::model::{GameVersion, Influence, ItemFlags, ItemRarity, Locale, ParsedItem, PseudoStat};
use crate::modifier::{
    ModifierMatcher, annotation_text, has_modifier_marker, is_augment_marker, parse_modifiers,
    take_decimal,
};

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
                "Spirit"
                    | "スピリット"
                    | "Rune Sockets"
                    | "Augment Sockets"
                    | "ルーンソケット"
                    | "Waystone Tier"
                    | "ウェイストーンティア"
                    | "ウェイストーンのティア"
            )
        }) || field(line).is_some_and(|(label, value)| {
            matches!(label, "Item Class" | "アイテムクラス") && poe2_class(value)
        }) || is_augment_marker(line)
            || is_augment_heading(line)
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
        "Gem" | "ジェム" | "Skill Gem" | "スキルジェム" => ItemRarity::Gem,
        "Divination Card" | "占いカード" => ItemRarity::DivinationCard,
        "Quest" | "Quest Item" | "クエスト" | "クエストアイテム" => ItemRarity::Quest,
        // Currency, gem and card classifications are shared by both games.
        _ => match category_for_class(GameVersion::Poe1, class) {
            Some("currency") => ItemRarity::Currency,
            Some("gem") => ItemRarity::Gem,
            Some("card") => ItemRarity::DivinationCard,
            _ if matches!(text, "Normal" | "ノーマル") => ItemRarity::Normal,
            _ => ItemRarity::Unknown,
        },
    }
}

fn infer_game(
    catalog: &dyn CatalogView,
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
    catalog: &'a dyn CatalogView,
    game: GameVersion,
    locale: Locale,
    rarity: ItemRarity,
    name: &str,
    base: &str,
) -> Option<ItemRef<'a>> {
    let name = normalize(name);
    let base = normalize(base);
    catalog
        .items()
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

fn category_for_class(game: GameVersion, class: &str) -> Option<&'static str> {
    let root = match normalize(class).as_str() {
        "belts" | "ベルト" => "accessory.belt",
        "rings" | "指輪" | "リング" => "accessory.ring",
        "amulets" | "アミュレット" => "accessory.amulet",
        "body armours" | "body armour" | "鎧" | "鎧装備" | "胴防具" => "armour.chest",
        "helmets" | "兜" | "ヘルメット" => "armour.helmet",
        "gloves" | "手袋" | "グローブ" => "armour.gloves",
        "boots" | "ブーツ" | "靴" => "armour.boots",
        "shields" | "盾" => "armour.shield",
        "foci" | "focuses" | "focus" | "フォーカス" => "armour.focus",
        "bucklers" | "バックラー" => "armour.buckler",
        "quivers" | "矢筒" => "armour.quiver",
        "bows" | "弓" => "weapon.bow",
        "wands" | "ワンド" => "weapon.wand",
        "daggers" | "短剣" | "ダガー" => "weapon.dagger",
        "staves" | "スタッフ" => "weapon.staff",
        "warstaves"
        | "ウォースタッフ"
        | "quarterstaves"
        | "クォータースタッフ"
        | "クオータースタッフ" => "weapon.warstaff",
        "rune daggers" | "ルーンダガー" => "weapon.runedagger",
        "one hand swords" | "one-handed swords" | "片手剣" | "片手ソード" => {
            "weapon.onesword"
        }
        "one hand axes" | "one-handed axes" | "片手斧" | "片手アックス" => "weapon.oneaxe",
        "one hand maces" | "one-handed maces" | "片手メイス" => "weapon.onemace",
        "two hand swords" | "two-handed swords" | "両手剣" | "両手ソード" => {
            "weapon.twosword"
        }
        "two hand axes" | "two-handed axes" | "両手斧" | "両手アックス" => "weapon.twoaxe",
        "two hand maces" | "two-handed maces" | "両手メイス" => "weapon.twomace",
        "claws" | "鉤爪" | "クロー" => "weapon.claw",
        "crossbows" | "クロスボウ" => "weapon.crossbow",
        "sceptres" | "セプター" => "weapon.sceptre",
        "spears" | "槍" | "スピア" => "weapon.spear",
        "flails" | "フレイル" => "weapon",
        "jewels" | "ジュエル" | "cluster jewels" | "クラスタージュエル" => "jewel",
        "abyss jewels" | "abyss jewel" | "アビスジュエル" => "jewel.abyss",
        "maps" | "waystones" | "マップ" | "ウェイストーン" => "map",
        "life flasks" | "ライフフラスコ" if game == GameVersion::Poe2 => "flask.life",
        "mana flasks" | "マナフラスコ" if game == GameVersion::Poe2 => "flask.mana",
        "charms" | "チャーム" if game == GameVersion::Poe2 => "flask.charm",
        "life flasks"
        | "mana flasks"
        | "utility flasks"
        | "hybrid flasks"
        | "flasks"
        | "ライフフラスコ"
        | "マナフラスコ"
        | "ユーティリティフラスコ"
        | "複合フラスコ"
        | "フラスコ"
        | "charms"
        | "チャーム" => "flask",
        "tinctures" | "チンキ" => "tincture",
        "runes"
        | "ルーン"
        | "soul cores"
        | "ソウルコア"
        | "socketables"
        | "augment items"
        | "装着可能アイテム"
        | "stackable currency"
        | "currency"
        | "カレンシー"
        | "スタック可能カレンシー" => "currency",
        "skill gems"
        | "support gems"
        | "spirit gems"
        | "スキルジェム"
        | "サポートジェム"
        | "スピリットジェム"
        | "uncut skill gems"
        | "uncut support gems"
        | "uncut spirit gems"
        | "未加工のスキルジェム"
        | "未加工のサポートジェム"
        | "未加工のスピリットジェム" => "gem",
        "divination cards" | "占いカード" => "card",
        _ => return None,
    };
    Some(root)
}

fn poe2_class(class: &str) -> bool {
    matches!(
        normalize(class).as_str(),
        "waystones"
            | "ウェイストーン"
            | "crossbows"
            | "クロスボウ"
            | "quarterstaves"
            | "クォータースタッフ"
            | "クオータースタッフ"
            | "spears"
            | "槍"
            | "スピア"
            | "flails"
            | "フレイル"
            | "foci"
            | "focuses"
            | "focus"
            | "フォーカス"
            | "bucklers"
            | "バックラー"
            | "runes"
            | "ルーン"
            | "soul cores"
            | "ソウルコア"
            | "socketables"
            | "augment items"
            | "装着可能アイテム"
            | "charms"
            | "チャーム"
            | "spirit gems"
            | "スピリットジェム"
            | "uncut spirit gems"
            | "未加工のスピリットジェム"
    )
}

fn parse_section<'a>(
    section: &[&str],
    item: &mut ParsedItem,
    catalog: &'a dyn CatalogView,
    matcher: &OnceCell<ModifierMatcher<'a>>,
    detailed: bool,
) {
    let mut mods = Vec::new();
    let mut requirements = false;
    let mut augment = false;
    let has_flask_properties = item.category.as_deref().is_some_and(|category| {
        matches!(
            category.split('.').next(),
            Some("flask" | "tincture" | "charm")
        )
    });
    for &line in section {
        if line.is_empty() || record_flag(line, &mut item.flags) {
            continue;
        }
        if line == "アビス" || line.eq_ignore_ascii_case("Abyss") {
            record_property("abyss", line, item);
            continue;
        }
        if let Some((label, value)) = field(line) {
            if matches!(
                label,
                "Requirements" | "要求" | "必要条件" | "要求値" | "装備要求" | "装備条件"
            ) {
                requirements = true;
                continue;
            }
            if let Some(key) = property_key(label) {
                if requirements && key == "level" {
                    record_property("required_level", value, item);
                } else {
                    record_property(key, value, item);
                }
                continue;
            }
        }
        if is_augment_heading(line) {
            augment = true;
            continue;
        }
        if has_flask_properties && let Some(key) = flask_property_key(line, item.source_locale) {
            record_property(key, line, item);
            continue;
        }
        if !matches!(
            item.rarity,
            ItemRarity::Currency | ItemRarity::DivinationCard | ItemRarity::Quest | ItemRarity::Gem
        ) && !requirements
            && !is_instruction(line)
        {
            mods.push(line);
        }
    }
    let default_kind = if augment {
        faustx_data::StatKind::Rune
    } else {
        faustx_data::StatKind::Explicit
    };
    let parsed = if mods.is_empty() {
        Vec::new()
    } else {
        parse_modifiers(
            &mods,
            item,
            matcher.get_or_init(|| ModifierMatcher::new(item, catalog)),
            default_kind,
        )
    };
    let unique_tail = item.rarity == ItemRarity::Unique && !item.modifiers.is_empty() && !augment;
    if (detailed || unique_tail)
        && !parsed.iter().any(crate::ParsedModifier::is_matched)
        && !mods.iter().any(|line| has_modifier_marker(line))
    {
        return;
    }
    if item.game == GameVersion::Poe2
        && (augment
            || parsed
                .iter()
                .any(|modifier| modifier.kind == faustx_data::StatKind::Rune))
    {
        item.augment_sections += 1;
    }
    item.flags.fractured |= parsed
        .iter()
        .any(|modifier| modifier.kind == faustx_data::StatKind::Fractured);
    item.modifiers.extend(parsed);
}

fn flask_property_key(line: &str, locale: Locale) -> Option<&'static str> {
    let line = normalize(line);
    match locale {
        Locale::Ja => {
            if let Some(rest) = line
                .strip_prefix("使用時に")
                .and_then(after_property_number)
            {
                let rest = rest
                    .strip_prefix('中')
                    .map_or(Some(rest), after_property_number)?;
                return (rest == "チャージを消費").then_some("charge_cost");
            }
            if let Some(rest) = line.strip_prefix("現在").and_then(after_property_number) {
                return (rest == "チャージ").then_some("current_charges");
            }
            let rest = after_property_number(&line)?;
            if rest == "秒間持続する" {
                return Some("duration");
            }
            let rest = after_property_number(rest.strip_prefix("秒間で")?)?;
            matches!(
                rest,
                "ライフ回復" | "マナ回復" | "ライフとマナ回復" | "回復"
            )
            .then_some("recovers")
        }
        Locale::En => {
            let seconds = |text| {
                after_property_number(text).is_some_and(|rest| matches!(rest, "second" | "seconds"))
            };
            if let Some(rest) = line.strip_prefix("lasts ") {
                return seconds(rest).then_some("duration");
            }
            if let Some(rest) = line
                .strip_prefix("consumes ")
                .and_then(after_property_number)
            {
                let rest = rest
                    .strip_prefix("of ")
                    .map_or(Some(rest), after_property_number)?;
                return matches!(rest, "charge on use" | "charges on use").then_some("charge_cost");
            }
            if let Some(rest) = line
                .strip_prefix("currently has ")
                .and_then(after_property_number)
            {
                return matches!(rest, "charge" | "charges").then_some("current_charges");
            }
            let rest = after_property_number(line.strip_prefix("recovers ")?)?;
            let (resource, duration) = rest
                .split_once(" over ")
                .map_or((rest, None), |(resource, duration)| {
                    (resource, Some(duration))
                });
            (matches!(
                resource,
                "" | "life" | "mana" | "life and mana" | "mana and life"
            ) && duration.is_none_or(seconds))
            .then_some("recovers")
        }
    }
}

fn after_property_number(text: &str) -> Option<&str> {
    let (_, rest) = take_decimal(text.trim_start())?;
    let rest = rest.trim_start();
    Some(
        rest.strip_prefix("(augmented)")
            .or_else(|| rest.strip_prefix("(増加済み)"))
            .unwrap_or(rest)
            .trim_start(),
    )
}

fn is_augment_heading(line: &str) -> bool {
    matches!(
        normalize(line).trim_end_matches(':').trim_end(),
        "augment" | "augments" | "socketed augments" | "装着アイテム" | "ルーン" | "ルーン効果"
    )
}

fn is_instruction(line: &str) -> bool {
    let line = normalize(line);
    line.starts_with("note:")
        || line.starts_with("メモ:")
        || line.starts_with('~')
        || line.starts_with("right click")
        || line.starts_with("右クリック")
        || line.contains("右クリックして")
        || line.contains("ソケットにはめる")
        || line.contains("パッシブツリーで割り当てられた")
        || line.starts_with("place into an ")
        || line.starts_with("place into a ")
        || line.contains("right click to")
        || line.starts_with("travel to this map")
        || line.starts_with("use this item in a personal map device")
        || line.starts_with("このマップに移動するには")
        || line.starts_with("このアイテムをマップデバイス")
        || line.starts_with("can only hold charges while in belt")
        || line.starts_with("can be refilled at wells")
        || line.starts_with("you cannot use this item")
        || line.starts_with("このアイテムを使用できません")
        || (line.starts_with('(') && line.ends_with(')'))
        || matches!(
            line.as_str(),
            "requirements:" | "要求:" | "必要条件:" | "装備要求:" | "装備条件:"
        )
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
        "Memory Strands" | "メモリーストランド" | "メモリーの糸" | "記憶の糸" => {
            "memory_strands"
        }
        "Quality" | "品質" => "quality",
        label
            if label.starts_with("Quality (")
                || label.starts_with("品質(")
                || label.starts_with("品質 (")
                || label.starts_with("品質（") =>
        {
            "quality"
        }
        "Sockets" | "ソケット" => "sockets",
        "Armour" | "アーマー" => "armour",
        "Evasion Rating" | "Evasion" | "回避力" => "evasion",
        "Energy Shield" | "エナジーシールド" => "energy_shield",
        "Physical Damage" | "物理ダメージ" => "physical_damage",
        "Elemental Damage" | "元素ダメージ" => "elemental_damage",
        "Chaos Damage" | "混沌ダメージ" => "chaos_damage",
        "Spirit" | "スピリット" => "spirit",
        "Rune Sockets" | "ルーンソケット" | "Augment Sockets" => "rune_sockets",
        "Ward" | "Runic Ward" | "ウォード" | "ワード" | "ルーンワード" => "ward",
        "Critical Hit Chance"
        | "Critical Strike Chance"
        | "クリティカル率"
        | "クリティカルヒット率" => "critical_chance",
        "Attacks per Second" | "秒間アタック回数" | "秒間アタック数" => {
            "attacks_per_second"
        }
        "Weapon Range" | "武器範囲" => "weapon_range",
        "Radius" | "範囲" => "jewel_radius",
        "Limited to" | "制限" | "リミテッド" => "jewel_limit",
        "Chance to Block" | "ブロック率" => "block_chance",
        "Level" | "レベル" => "level",
        "Tier" | "ティア" => "tier",
        "Mana Cost" | "マナコスト" => "mana_cost",
        "Cast Time" | "キャストタイム" => "cast_time",
        "Cooldown Time" | "クールダウン時間" => "cooldown_time",
        "Str" | "Strength" | "筋力" => "strength",
        "Recovers" | "回復量" => "recovers",
        "Charges" | "チャージ" => "charges",
        "Dex" | "Dexterity" | "器用さ" => "dexterity",
        "Int" | "Intelligence" | "知性" => "intelligence",
        "Stack Size" | "スタック数" | "スタックサイズ" => "stack_size",
        "Map Tier"
        | "Waystone Tier"
        | "マップティア"
        | "ウェイストーンティア"
        | "マップのティア"
        | "ウェイストーンのティア" => "map_tier",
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
        "memory_strands" => item.memory_strands = number(),
        "quality" => item.quality = number(),
        "sockets" => item.sockets = Some(value.to_owned()),
        _ => {}
    }
    item.properties.insert(key.to_owned(), value.to_owned());
}

fn record_flag(line: &str, flags: &mut ItemFlags) -> bool {
    match normalize(line).as_str() {
        "corrupted"
        | "コラプト済み"
        | "コラプト済"
        | "コラプト状態"
        | "ダブルコラプト状態"
        | "コラプト" => flags.corrupted = true,
        "mirrored" | "ミラー済み" | "ミラー済" | "ミラー化" | "ミラー品" | "ミラー状態" =>
        {
            flags.mirrored = true;
        }
        "unidentified" | "未鑑定" => flags.unidentified = true,
        "fractured item" | "fractured" | "フラクチャーアイテム" => flags.fractured = true,
        "synthesised item"
        | "synthesized item"
        | "シンセシスアイテム"
        | "シンセサイズアイテム"
        | "シンセサイズ済みアイテム" => {
            flags.synthesised = true;
        }
        "split" | "分割済み" | "分割済" | "分割" | "スプリット" => flags.split = true,
        "searing exarch item"
        | "シアリング・エグザークアイテム"
        | "シアリング・エグザークのアイテム" => {
            flags.searing_exarch = true;
        }
        "eater of worlds item"
        | "イーター・オブ・ワールズアイテム"
        | "イーター・オブ・ワールズのアイテム" => {
            flags.eater_of_worlds = true;
        }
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
        "Shaper Item" | "シェイパーアイテム" | "シェイパーのアイテム" => {
            Influence::Shaper
        }
        "Elder Item" | "エルダーアイテム" | "エルダーのアイテム" => {
            Influence::Elder
        }
        "Crusader Item" | "クルセイダーアイテム" | "クルセイダーのアイテム" => {
            Influence::Crusader
        }
        "Redeemer Item" | "リディーマーアイテム" | "リディーマーのアイテム" => {
            Influence::Redeemer
        }
        "Hunter Item" | "ハンターアイテム" | "ハンターのアイテム" => {
            Influence::Hunter
        }
        "Warlord Item" | "ウォーロードアイテム" | "ウォーロードのアイテム" => {
            Influence::Warlord
        }
        _ => return None,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{QueryOptions, StatFilter, StatKind, build_trade_query};
    use faustx_data::{Catalog, LocalizedText, StatEntry};

    const JA_FLASK: &str = include_str!("../tests/fixtures/divine_life_flask_ja.txt");
    const EN_FLASK: &str = include_str!("../tests/fixtures/divine_life_flask_en.txt");
    const RATE: &str = "explicit.stat_173226756";

    fn flask_catalog() -> Catalog {
        Catalog::read_json(&include_bytes!("../tests/fixtures/divine_life_flask_catalog.json")[..])
            .unwrap()
    }

    #[test]
    fn keeps_eldritch_implicits_and_parses_item_markers_and_memory_strands_separately() {
        let catalog = Catalog::default();
        for (text, implicit, crafted) in [
            (
                "レアリティ: レア\n嵐の兜\n兜\n--------\n\
                 { 暗黙モッド — シアリング・エグザーク }\n火ダメージが10%増加する\n\
                 { クラフトモッド }\n最大ライフ +20\n\
                 シアリング・エグザークアイテム\nイーター・オブ・ワールズアイテム\nメモリーストランド: 56",
                "火ダメージが10%増加する",
                "最大ライフ +20",
            ),
            (
                "Rarity: Rare\nStorm Helm\nHelmet\n--------\n\
                 10% increased Fire Damage (implicit)\n+20 to maximum Life (crafted)\n\
                 SEARING EXARCH ITEM\nEater of Worlds Item\nMemory Strands: 56",
                "10% increased Fire Damage (implicit)",
                "+20 to maximum Life (crafted)",
            ),
        ] {
            let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
            assert!(item.flags.searing_exarch && item.flags.eater_of_worlds);
            assert_eq!(item.memory_strands, Some(56));
            assert_eq!(item.modifiers.len(), 2);
            assert_eq!(item.modifiers[0].kind, StatKind::Implicit);
            assert_eq!(item.modifiers[0].raw_text, implicit);
            assert_eq!(item.modifiers[1].kind, StatKind::Crafted);
            assert_eq!(item.modifiers[1].raw_text, crafted);

            let mut options = QueryOptions::default();
            let memory_level = |query: &crate::TradeQuery| {
                query.to_official_payload(&catalog)["query"]["filters"]["misc_filters"]["filters"]
                    ["memory_level"]
                    .clone()
            };
            assert!(memory_level(&build_trade_query(&item, &options)).is_null());
            options.min_memory_strands = item.memory_strands;
            let mut query = build_trade_query(&item, &options);
            assert_eq!(memory_level(&query), serde_json::json!({ "min": 56 }));
            query.game = GameVersion::Poe2;
            assert!(memory_level(&query).is_null());
        }
    }

    #[test]
    fn parses_divine_life_flask_properties_and_signed_recovery_rate() {
        let catalog = flask_catalog();
        for (text, base, rate_text) in [
            (
                JA_FLASK,
                "神々しいライフフラスコ",
                "回復レートが33%減少する",
            ),
            (EN_FLASK, "Divine Life Flask", "33% reduced Recovery rate"),
        ] {
            let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
            assert_eq!(item.base_type, base);
            assert_eq!(item.category.as_deref(), Some("flask"));
            for key in ["recovers", "charge_cost", "current_charges"] {
                assert!(item.properties.contains_key(key), "{key}");
            }
            assert_eq!(item.modifiers.len(), 3);
            for (modifier, (id, negated)) in item.modifiers.iter().zip([
                ("explicit.stat_700317374", false),
                (RATE, true),
                ("explicit.stat_182714578", false),
            ]) {
                assert_eq!(modifier.stat_id.as_deref(), Some(id));
                assert_eq!(modifier.negated, negated);
            }
            assert_eq!(item.modifiers[0].roll_ranges, [Some((53.0, 58.0))]);
            assert_eq!(item.modifiers[1].raw_text, rate_text);
            assert_eq!(item.modifiers[1].values, [33.0]);
            assert_eq!(item.modifiers[2].raw_text.lines().count(), 2);
            assert!(
                build_trade_query(&item, &QueryOptions::default())
                    .stats
                    .contains(&StatFilter {
                        stat_id: RATE.into(),
                        alternate_stat_ids: Vec::new(),
                        min: None,
                        max: Some(-29.7),
                    })
            );
        }
    }

    #[test]
    fn rows_sharing_a_stat_id_are_aggregated_in_api_direction() {
        let catalog = flask_catalog();
        let text = format!("{EN_FLASK}\n--------\n50% increased Recovery rate");
        let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert!(
            build_trade_query(&item, &QueryOptions::default())
                .stats
                .contains(&StatFilter {
                    stat_id: RATE.into(),
                    alternate_stat_ids: Vec::new(),
                    min: Some(12.0),
                    max: Some(20.3),
                })
        );
    }

    #[test]
    fn direct_matches_win_and_tied_directional_matches_keep_all_ids() {
        let mut catalog = flask_catalog();
        let extra = |stat_id: &str, ja: &str| StatEntry {
            game: GameVersion::Poe1,
            stat_id: stat_id.into(),
            template: LocalizedText::new(ja, ""),
            kind: StatKind::Explicit,
            local_categories: Vec::new(),
        };
        catalog
            .stats
            .push(extra("explicit.test_rise", "回復レートが#%上昇する"));
        let text = JA_FLASK.replace("33%減少する", "33%低下する");
        let parse =
            |catalog: &Catalog| parse_item_text(&text, catalog, Some(GameVersion::Poe1)).unwrap();
        let ambiguous = parse(&catalog);
        assert_eq!(ambiguous.modifiers[1].stat_id, None);
        assert!(ambiguous.modifiers[1].negated);
        assert_eq!(
            ambiguous.modifiers[1].matched_stat_ids(),
            [RATE, "explicit.test_rise"]
        );

        catalog.stats[3].local_categories.push("flask".into());
        let local = parse(&catalog);
        assert_eq!(
            local.modifiers[1].stat_id.as_deref(),
            Some("explicit.test_rise")
        );
        assert!(local.modifiers[1].negated);

        catalog
            .stats
            .push(extra("explicit.test_direct", "回復レートが#%低下する"));
        let direct = parse(&catalog);
        assert_eq!(
            direct.modifiers[1].stat_id.as_deref(),
            Some("explicit.test_direct")
        );
        assert!(!direct.modifiers[1].negated);
        let mut legacy = serde_json::to_value(&direct.modifiers[1]).unwrap();
        assert!(legacy.as_object_mut().unwrap().remove("negated").is_some());
        assert_eq!(
            serde_json::from_value::<crate::ParsedModifier>(legacy).unwrap(),
            direct.modifiers[1],
        );
    }

    #[test]
    fn limits_inverse_matching_to_whole_words_and_one_template_value() {
        let mut catalog = flask_catalog();
        catalog.stats.push(StatEntry {
            game: GameVersion::Poe1,
            stat_id: "explicit.test_multi".into(),
            template: LocalizedText::new("", "#% faster Recovery for # seconds"),
            kind: StatKind::Explicit,
            local_categories: Vec::new(),
        });
        let text = "Item Class: Life Flasks\nRarity: Magic\nDivine Life Flask\n--------\n33% slower Recovery for 5 seconds\n33% increasedly Recovery rate";
        catalog.stats.push(StatEntry {
            stat_id: "explicit.test_substring".into(),
            template: LocalizedText::new("", "#% reducedly Recovery rate"),
            ..catalog.stats[0].clone()
        });
        let item = parse_item_text(text, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.modifiers.len(), 2);
        assert!(
            item.modifiers
                .iter()
                .all(|modifier| modifier.stat_id.is_none())
        );
    }

    #[test]
    fn parses_poe2_flask_categories_and_properties_in_both_locales() {
        for (class_en, class_ja, category) in [
            ("Life Flasks", "ライフフラスコ", "flask.life"),
            ("Mana Flasks", "マナフラスコ", "flask.mana"),
            ("Charms", "チャーム", "flask.charm"),
            ("Flasks", "フラスコ", "flask"),
        ] {
            for (header, charge_cost) in [
                (
                    format!("Item Class: {class_en}\nRarity: Normal\nTest Base"),
                    "Consumes 10 Charges on use",
                ),
                (
                    format!("アイテムクラス: {class_ja}\nレアリティ: ノーマル\nテストベース"),
                    "使用時に10チャージを消費",
                ),
            ] {
                let item = parse_item_text(
                    &format!("{header}\n--------\n{charge_cost}"),
                    &Catalog::default(),
                    Some(GameVersion::Poe2),
                )
                .unwrap();
                assert_eq!(item.rarity, ItemRarity::Normal);
                assert_eq!(item.category.as_deref(), Some(category));
                assert_eq!(item.properties["charge_cost"], charge_cost);
                assert!(item.modifiers.is_empty());
                assert_eq!(
                    build_trade_query(&item, &QueryOptions::default())
                        .category
                        .as_deref(),
                    Some(category)
                );
            }
        }
    }

    #[test]
    fn separates_flask_style_properties_from_non_flask_mods() {
        for (header, lines, first_key, game) in [
            (
                "Item Class: Charms\nRarity: Normal\nStone Charm",
                "Lasts 2.50 Seconds\nConsumes 10 Charges on use",
                "duration",
                GameVersion::Poe2,
            ),
            (
                "アイテムクラス: チンキ\nレアリティ: ノーマル\n鉄木のチンキ",
                "6秒間持続する\n使用時に12チャージを消費",
                "duration",
                GameVersion::Poe1,
            ),
            (
                "アイテムクラス: マナフラスコ\nレアリティ: ノーマル\nマナフラスコ",
                "4秒間で110マナ回復\n使用時に10チャージを消費",
                "recovers",
                GameVersion::Poe2,
            ),
        ] {
            let item = parse_item_text(
                &format!("{header}\n--------\n{lines}"),
                &Catalog::default(),
                Some(game),
            )
            .unwrap();
            assert!(item.modifiers.is_empty());
            assert_eq!(item.properties[first_key], lines.lines().next().unwrap());
            assert_eq!(
                item.properties["charge_cost"],
                lines.lines().nth(1).unwrap()
            );
        }
        let text = "Item Class: Rings\nRarity: Magic\nRing\n--------\nRecovers 20 Life over 4 Seconds\nLasts 2 Seconds";
        let item = parse_item_text(text, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
        assert_eq!(item.modifiers.len(), 2);
        assert!(item.properties.is_empty());
    }
}
