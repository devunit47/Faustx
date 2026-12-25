use faustx_data::{CatalogView, ItemKind, ItemRef, normalize};

use crate::model::{
    GameVersion, ItemRarity, Locale, VisceraGrade, is_logbook_class, poe2_trial_class,
    poe2_trial_name_category,
};
use crate::modifier::{is_augment_marker, is_mutated_modifier};

use super::sections::{field, influence, is_augment_heading, is_sanctified_flag};
use super::{ParseError, without_zero_width_spaces};

/// Uses the rarity header or the dedicated Viscera item class.
#[must_use]
pub fn detect_locale(text: &str) -> Option<Locale> {
    locale_from_lines(without_zero_width_spaces(text).lines())
}

pub(super) fn locale_from_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Locale> {
    let mut viscera = None;
    for (label, value) in lines.filter_map(field) {
        match label {
            "Rarity" => return Some(Locale::En),
            "レアリティ" => return Some(Locale::Ja),
            _ => viscera = viscera.or_else(|| viscera_class_locale(label, value)),
        }
    }
    viscera
}

fn viscera_class_locale(label: &str, class: &str) -> Option<Locale> {
    match label {
        "Item Class" if class.eq_ignore_ascii_case("Viscera") => Some(Locale::En),
        "アイテムクラス" if class == "臓器" => Some(Locale::Ja),
        _ => None,
    }
}

/// Recognizes game-specific fields and influence markers. Shared formats are ambiguous.
#[must_use]
pub fn detect_game_version(text: &str) -> Option<GameVersion> {
    detect_game_version_clean(&without_zero_width_spaces(text))
}

pub(super) fn detect_game_version_clean(text: &str) -> Option<GameVersion> {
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
            || is_sanctified_flag(&normalize(line))
            || is_mutated_modifier(line)
    });
    let poe1 = text.lines().any(|line| {
        influence(line.trim()).is_some()
            || field(line)
                .is_some_and(|(label, value)| viscera_class_locale(label, value).is_some())
    });
    match (poe1, poe2) {
        (true, false) => Some(GameVersion::Poe1),
        (false, true) => Some(GameVersion::Poe2),
        _ => None,
    }
}

pub(super) struct ItemHeader<'a> {
    pub(super) item_class: &'a str,
    pub(super) rarity: ItemRarity,
    pub(super) name: &'a str,
    pub(super) base_type: &'a str,
    pub(super) viscera_grade: Option<VisceraGrade>,
}

pub(super) fn parse_header<'a>(
    header: impl Iterator<Item = &'a str>,
) -> Result<ItemHeader<'a>, ParseError> {
    let mut item_class = "";
    let mut rarity = None;
    let mut names = Vec::new();
    for line in header {
        match field(line) {
            Some(("Item Class" | "アイテムクラス", value)) => item_class = value,
            Some(("Rarity" | "レアリティ", value)) => rarity = Some(value),
            _ if (rarity.is_some() || is_viscera_class(item_class))
                && !line.is_empty()
                && !line.starts_with('{') =>
            {
                names.push(line);
            }
            _ => {}
        }
    }
    let rarity = if let Some(rarity) = rarity {
        parse_rarity(rarity, item_class)
    } else if is_viscera_class(item_class) {
        ItemRarity::Unknown
    } else {
        return Err(ParseError::MissingRarity);
    };
    let name_line = *names.first().ok_or(ParseError::MissingName)?;
    let base_line = names.get(1).copied().unwrap_or(name_line);
    let (name, base_type, viscera_grade) = if is_viscera_class(item_class) {
        let (name, name_grade) = VisceraGrade::split_from(name_line);
        let (base, base_grade) = VisceraGrade::split_from(base_line);
        (name, base, base_grade.or(name_grade))
    } else {
        (name_line, base_line, None)
    };
    Ok(ItemHeader {
        item_class,
        rarity,
        name,
        base_type,
        viscera_grade,
    })
}

pub(super) fn is_viscera_class(class: &str) -> bool {
    class == "臓器" || class.eq_ignore_ascii_case("Viscera")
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

pub(super) fn infer_game(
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

pub(super) fn find_item<'a>(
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

pub(super) fn equipment_base<'a>(
    game: GameVersion,
    rarity: ItemRarity,
    category: Option<&str>,
    base: &'a str,
) -> &'a str {
    if game == GameVersion::Poe2
        && matches!(
            rarity,
            ItemRarity::Normal | ItemRarity::Rare | ItemRarity::Magic
        )
        && matches!(
            category.and_then(|c| c.split('.').next()),
            Some("weapon" | "armour")
        )
    {
        base.strip_prefix("Exceptional ").unwrap_or(base)
    } else {
        base
    }
}

const SHARED_LONGSWORD: &str = "装飾のロングソード";

pub(super) fn resolve_base_name<'a>(
    item: &mut crate::model::ParsedItem,
    catalog: &dyn CatalogView,
    lines: impl Iterator<Item = &'a str>,
) {
    if item.game == GameVersion::Poe2
        && item.rarity != ItemRarity::Unique
        && (item.base_type == SHARED_LONGSWORD
            || (item.rarity == ItemRarity::Magic && item.base_type.contains(SHARED_LONGSWORD)))
    {
        let base = longsword_base(lines);
        item.item_identity = base.and_then(|en| {
            catalog
                .items()
                .find(|entry| {
                    entry.game == item.game
                        && entry.kind == ItemKind::BaseType
                        && entry.name.en == en
                })
                .map(|entry| entry.id.to_owned())
        });
        item.localized_name = base.map(|en| faustx_data::LocalizedText::new(SHARED_LONGSWORD, en));
        SHARED_LONGSWORD.clone_into(&mut item.base_type);
    } else if item.rarity == ItemRarity::Magic
        && let Some(name) = &item.localized_name
    {
        name.get(item.source_locale).clone_into(&mut item.base_type);
    }
}

// Both bases have one Japanese Trade label. Never use dictionary order to
// decide between them, even when only one has a translated entry.
fn longsword_base<'a>(lines: impl Iterator<Item = &'a str>) -> Option<&'static str> {
    let mut parry = false;
    let mut bejewelled = false;
    for line in lines {
        let line = line.strip_suffix(" (implicit)").unwrap_or(line);
        parry |= field(line) == Some(("スキルを付与", "パリィ"));
        bejewelled |= line == "ジュエルで着飾った";
    }
    match (parry, bejewelled) {
        (true, false) => Some("Flourished Longsword"),
        (false, true) => Some("Ornate Longsword"),
        _ => None,
    }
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

pub(super) fn category_for_class(game: GameVersion, class: &str) -> Option<&'static str> {
    let class = normalize(class);
    if game == GameVersion::Poe2 {
        if let Some(category) = poe2_equipment_class(&class) {
            return Some(category);
        }
        if let Some(category) = poe2_trial_class(&class) {
            return Some(category);
        }
        if is_logbook_class(&class) {
            return Some("map.logbook");
        }
    }
    let root = match class.as_str() {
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
        "waystones" | "ウェイストーン" if game == GameVersion::Poe2 => "map.waystone",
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
        "viscera" | "臓器" => "viscera",
        _ => return None,
    };
    Some(root)
}

pub(super) fn category_for_item(
    game: GameVersion,
    class: &str,
    base_type: &str,
    name: &str,
) -> Option<&'static str> {
    let category = category_for_class(game, class);
    if game == GameVersion::Poe2 && matches!(category, None | Some("currency")) {
        return poe2_trial_name_category(base_type)
            .or_else(|| poe2_trial_name_category(name))
            .or(category);
    }
    category
}

fn poe2_equipment_class(class: &str) -> Option<&'static str> {
    match class {
        "traps" | "trap" | "トラップ" => Some("weapon.trap"),
        "tower shields"
        | "tower shield"
        | "タワーシールド"
        | "targes"
        | "targe"
        | "タージ"
        | "crest shields"
        | "crest shield"
        | "クレストシールド" => Some("armour.shield"),
        _ => None,
    }
}

fn poe2_class(class: &str) -> bool {
    let class = normalize(class);
    matches!(
        class.as_str(),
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
    ) || poe2_equipment_class(&class).is_some()
        || poe2_trial_class(&class).is_some()
}
