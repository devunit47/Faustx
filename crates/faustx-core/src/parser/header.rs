use faustx_data::{CatalogView, ItemKind, ItemRef, normalize};

use crate::model::{GameVersion, ItemRarity, Locale};
use crate::modifier::is_augment_marker;

use super::ParseError;
use super::sections::{field, influence, is_augment_heading};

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

pub(super) fn parse_header(
    header: &[&str],
) -> Result<(String, ItemRarity, String, String), ParseError> {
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
