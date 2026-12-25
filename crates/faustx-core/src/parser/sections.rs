use std::cell::OnceCell;

use faustx_data::{CatalogView, normalize};

use crate::model::{GameVersion, Influence, ItemRarity, Locale, ParsedItem, VisceraSlot};
use crate::modifier::{ModifierMatcher, has_modifier_marker, parse_modifiers, take_decimal};

use super::{ClipboardLine, atzoatl};

pub(super) fn parse_section<'a>(
    section: &[ClipboardLine<'_>],
    item: &mut ParsedItem,
    catalog: &'a dyn CatalogView,
    matcher: &OnceCell<ModifierMatcher<'a>>,
    detailed: bool,
) -> u32 {
    let section = atzoatl::parse_room_section(section, item, catalog);
    let mut mods = Vec::new();
    let mut requirements = false;
    let mut augment = false;
    let poe1_map = item.is_poe1_map();
    let viscera = item.is_viscera();
    let has_flask_properties = item.category.as_deref().is_some_and(|category| {
        matches!(
            category.split('.').next(),
            Some("flask" | "tincture" | "charm")
        )
    });
    for clipboard_line in section {
        let line = clipboard_line.clean;
        if line.is_empty() || record_flag(line, item) {
            continue;
        }
        if viscera && let Some(slot) = VisceraSlot::from_line(line) {
            let (category, key) = slot.names();
            item.category = Some(category.into());
            record_property("viscera_slot", key, item);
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
            && !is_instruction(line, poe1_map, viscera)
        {
            mods.push(clipboard_line);
        }
    }
    let default_kind = if augment {
        faustx_data::StatKind::Rune
    } else if viscera {
        faustx_data::StatKind::Implicit
    } else {
        faustx_data::StatKind::Explicit
    };
    let (parsed, affix_count) = if mods.is_empty() {
        (Vec::new(), 0)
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
        && !mods.iter().any(|line| has_modifier_marker(line.clean))
    {
        return 0;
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
    affix_count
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

pub(super) fn is_augment_heading(line: &str) -> bool {
    matches!(
        normalize(line).trim_end_matches(':').trim_end(),
        "augment" | "augments" | "socketed augments" | "装着アイテム" | "ルーン" | "ルーン効果"
    )
}

fn is_instruction(line: &str, poe1_map: bool, viscera: bool) -> bool {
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
        || (poe1_map && line.starts_with("自身のマップデバイスで使用することで"))
        || (viscera
            && (line.starts_with("take this to the wickerman") || line.contains("ウィッカーマン")))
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

pub(super) fn field(line: &str) -> Option<(&str, &str)> {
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
        "Fire Damage" | "火ダメージ" => "fire_damage",
        "Cold Damage" | "冷気ダメージ" => "cold_damage",
        "Lightning Damage" | "雷ダメージ" => "lightning_damage",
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
        "Map Area" | "マップエリア" => "map_area",
        "Area Level" | "エリアレベル" => "area_level",
        "Number of Trials" | "試練の数" => "number_of_trials",
        "Stored Experience" | "蓄積経験値" | "貯蔵経験値" | "保存経験値" => {
            "stored_experience"
        }
        "Item Quantity" | "アイテム数量" => "map_quantity",
        "Atlas Drops" | "アトラスドロップ" => "map_atlas_drops",
        "Item Rarity" | "アイテムレアリティ" => "map_rarity",
        "Monster Pack Size" | "モンスターパックサイズ" => "map_pack_size",
        "Waystone Drop Chance"
        | "ウェイストーンドロップ確率"
        | "ウェイストーンのドロップ確率"
        | "ウェイストーン獲得率" => "map_waystone_drop_chance",
        "Monster Effectiveness" | "モンスターの効力" | "モンスター効力" | "モンスター効果" => {
            "map_monster_effectiveness"
        }
        "Magic Monsters" | "マジックモンスター" => "map_magic_monsters",
        "Monster Rarity" | "モンスターレアリティ" | "モンスターのレアリティ" => {
            "map_monster_rarity"
        }
        "Rare Monsters" | "レアモンスター" => "map_rare_monsters",
        "Monster Level" | "モンスターレベル" => "monster_level",
        "More Maps" | "追加マップ" | "マップ量が上昇" => "map_more_maps",
        "More Scarabs" | "追加スカラベ" | "スカラベ量が上昇" => "map_more_scarabs",
        "More Threads" | "スレッド量が上昇" => "map_more_threads",
        "More Currency" | "追加カレンシー" | "カレンシー量が上昇" => {
            "map_more_currency"
        }
        "More Divination Cards" | "追加占いカード" | "占いカード増加" => {
            "map_more_divination_cards"
        }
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
        "stored_experience" => {
            item.stored_experience = crate::model::parse_stored_experience(value);
            return;
        }
        "quality" => item.quality = number(),
        "sockets" => item.sockets = Some(value.to_owned()),
        _ => {}
    }
    item.properties.insert(key.to_owned(), value.to_owned());
}

fn record_flag(line: &str, item: &mut ParsedItem) -> bool {
    let flags = &mut item.flags;
    let normalized = normalize(line);
    if is_sanctified_flag(&normalized) {
        flags.sanctified = true;
        return true;
    }
    if let Some((state, tier)) = normalized.split_once('(')
        && matches!(state.trim_end(), "unidentified" | "未鑑定")
        && let Some(tier) = tier.strip_suffix(')')
        && let Some(digits) = tier
            .trim_start()
            .strip_prefix("tier")
            .or_else(|| tier.trim_start().strip_prefix("ティア"))
        && (digits.starts_with(':')
            || digits.starts_with(' ')
            || digits.starts_with(|c: char| c.is_ascii_digit()))
    {
        flags.unidentified = true;
        let digits = digits.trim_start().trim_start_matches(':').trim();
        if let Ok(tier) = digits.parse::<u32>()
            && tier > 0
            && digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            item.unidentified_tier = Some(tier);
        }
        return true;
    }
    match normalized.as_str() {
        "corrupted" | "コラプト済み" | "コラプト済" | "コラプト状態" | "コラプト" =>
        {
            flags.corrupted = true;
        }
        "twice corrupted" | "二重コラプト" | "ダブルコラプト状態" => {
            flags.corrupted = true;
            flags.twice_corrupted = true;
        }
        "unmodifiable" | "変更不可" => {
            flags.corrupted = true;
            flags.unmodifiable = true;
        }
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

pub(super) fn is_sanctified_flag(normalized: &str) -> bool {
    matches!(
        normalized,
        "sanctified" | "聖別済み" | "聖別済" | "聖別状態" | "聖別"
    )
}

pub(super) fn influence(line: &str) -> Option<Influence> {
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
