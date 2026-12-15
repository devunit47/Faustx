use std::collections::HashSet;

use super::pairing::{NameMap, bijective_names, unique_values};
use super::{GameVersion, TradeItem};

// Trade has no shared item IDs for these groups. Bound the gaps in the 1.0
// tables by names seen on both sides, never by row number. The normal run
// checks still apply between anchors, including when a later patch moves one.
pub(super) fn base_anchors(
    game: GameVersion,
    group: &str,
) -> &'static [(&'static str, &'static str)] {
    if game != GameVersion::Poe2 {
        return &[];
    }
    match group {
        "weapon" => &[
            ("Glass Shank", "ガラスの短剣"),
            ("Basket Trap", "籠のトラップ"),
            ("Urn Trap", "壺のトラップ"),
            ("Arced Blade", "アークドブレード"),
            ("Saw Blade", "ソーブレード"),
        ],
        "armour" => &[
            ("Splintered Tower Shield", "割れたタワーシールド"),
            ("Hardwood Targe", "堅木のタージ"),
            ("Blazon Crest Shield", "家紋のクレストシールド"),
            ("Deified Crest Shield", "神聖なクレストシールド"),
            (
                "Runeforged Stoic Crest Shield",
                "ルーンフォージの不動のクレストシールド",
            ),
            ("Runemastered Rogue Armour", "ルーンマスターの盗賊の鎧"),
            ("Runeforged Vagabond Armour", "ルーンフォージの放浪者の鎧"),
            (
                "Runemastered Embossed Boots",
                "ルーンマスターのエンボスのブーツ",
            ),
            ("Lizardscale Boots", "リザードスケールブーツ"),
            ("Stacked Sabatons", "多層サバトン"),
            (
                "Runeforged Stacked Sabatons",
                "ルーンフォージの多層サバトン",
            ),
            ("Runeforged Fine Bracers", "ルーンフォージの上質な弓籠手"),
            ("Engraved Bracers", "彫刻の弓籠手"),
            ("Runemastered Torn Gloves", "ルーンマスターの破れた手袋"),
            ("Runeforged Grim Gloves", "ルーンフォージの不気味な手袋"),
            ("Runemastered Lace Hood", "ルーンマスターのレースのフード"),
            ("Hunter Hood", "狩人のフード"),
            (
                "Runemastered Ornate Buckler",
                "ルーンマスターの装飾のバックラー",
            ),
            (
                "Runeforged Leather Buckler",
                "ルーンフォージの革のバックラー",
            ),
            ("Plated Buckler", "プレートバックラー"),
            (
                "Runeforged Ornate Buckler",
                "ルーンフォージの華美なバックラー",
            ),
        ],
        "accessory" => &[("Utility Belt", "実用的なベルト")],
        "gem" => &[
            ("Heavy Projectiles I", "重量投射物 I"),
            ("Deep Cuts I", "重出血 I"),
        ],
        _ => &[],
    }
}

pub(super) fn same_variant(en: &str, ja: &str) -> bool {
    en.starts_with("Runeforged ") == ja.starts_with("ルーンフォージの")
        && en.starts_with("Runemastered ") == ja.starts_with("ルーンマスターの")
}

// A base and discriminator can identify a unique even if the two languages
// list uniques in different orders. Never use the order of the uniques.
pub(super) fn pair_gear_uniques(
    group: &str,
    en: &[TradeItem],
    ja: &[TradeItem],
    static_names: &NameMap<'_>,
    pairs: &mut [Option<usize>],
) {
    let bases = bijective_names(en.iter().zip(&*pairs).filter_map(|(item, &j)| {
        let target = &ja[j?];
        (!item.is_unique() && item.disc.is_none())
            .then_some((item.base.as_str(), target.base.as_str()))
    }));
    let mut used: HashSet<_> = pairs.iter().flatten().copied().collect();
    let candidates = |pairs: &[Option<usize>], used: &HashSet<usize>| {
        let left = unique_values(unique_keys(en).filter(|&(_, i)| pairs[i].is_none()));
        let right = unique_values(unique_keys(ja).filter(|&(_, j)| !used.contains(&j)));
        left.into_iter()
            .filter_map(|((base, disc), i)| {
                let target = bases.get(base).copied().flatten()?;
                let j = right.get(&(target, disc)).copied().flatten()?;
                let i = i?;
                (en[i].id.is_none()
                    && ja[j].id.is_none()
                    && !static_names.contains_key(en[i].name()))
                .then_some((i, j))
            })
            .collect::<Vec<_>>()
    };
    // Learn reversible names from singletons. A second variant of that name
    // can share a different base with another unique (including legacy items).
    let evidence: Vec<_> = candidates(pairs, &used)
        .into_iter()
        .map(|(i, j)| (en[i].name(), ja[j].name()))
        .chain(en.iter().zip(&*pairs).filter_map(|(item, &j)| {
            let target = &ja[j?];
            item.is_unique().then_some((item.name(), target.name()))
        }))
        .collect();
    let names = bijective_names(evidence.iter().copied());
    let targets = unique_values(unique_keys(ja).map(|(key, j)| ((key, ja[j].name()), j)));
    let sources = unique_values(unique_keys(en).map(|(key, i)| ((key, en[i].name()), i)));
    for (&((base, disc), name), &i) in &sources {
        if let Some(i) = i
            && pairs[i].is_none()
            && en[i].id.is_none()
            && !static_names.contains_key(name)
            && let Some(&Some(target)) = bases.get(base)
            && let Some(&Some(translated)) = names.get(name)
            && let Some(&Some(j)) = targets.get(&((target, disc), translated))
            && ja[j].id.is_none()
            && used.insert(j)
        {
            pairs[i] = Some(j);
        }
    }
    // Only a single unmatched item per side may remain on the same base.
    let remaining = candidates(pairs, &used);
    let remaining_names = bijective_names(
        evidence
            .into_iter()
            .chain(remaining.iter().map(|&(i, j)| (en[i].name(), ja[j].name()))),
    );
    for (i, j) in remaining {
        if !names.contains_key(en[i].name())
            && remaining_names.get(en[i].name()) == Some(&Some(ja[j].name()))
        {
            pairs[i] = Some(j);
            used.insert(j);
        }
    }
    // Apply verified Trade rows last. In particular, the Japanese bases of
    // Irongrasp and Thunderstep cannot be used to translate ordinary gear.
    for (((base, disc), name), i) in sources {
        if let Some(i) = i
            && pairs[i].is_none()
            && en[i].id.is_none()
            && !static_names.contains_key(name)
            && let Some((target, translated)) = verified_unique(group, base, disc, name)
            && bases.get(base).is_none_or(|b| *b == Some(target))
            && remaining_names
                .get(name)
                .is_none_or(|n| *n == Some(translated))
            && let Some(&Some(j)) = targets.get(&((target, disc), translated))
            && ja[j].id.is_none()
            && used.insert(j)
        {
            pairs[i] = Some(j);
        }
    }
}

fn verified_unique(
    group: &str,
    base: &str,
    disc: Option<&str>,
    name: &str,
) -> Option<(&'static str, &'static str)> {
    match (group, base, disc, name) {
        ("accessory", "Plate Belt", None, "Molten Tenet") => {
            Some(("プレートベルト", "モルテンテネット"))
        }
        ("armour", "Rusted Greathelm", None, "Horns of Brynden") => {
            Some(("錆びたグレートヘルム", "ブリンデンの角笛"))
        }
        ("armour", "Runemastered Rusted Greathelm", None, "Horns of Brynden") => {
            Some(("ルーンマスターの錆びたグレートヘルム", "ブリンデンの角笛"))
        }
        ("armour", "Vagabond Armour", Some("legacy"), "Irongrasp") => {
            Some(("放浪者の鎧", "アイアングラスプ"))
        }
        ("armour", "Studded Boots", None, "Thunderstep") => {
            Some(("スタッドブーツ", "サンダーステップ"))
        }
        _ => None,
    }
}

fn unique_keys(items: &[TradeItem]) -> impl Iterator<Item = ((&str, Option<&str>), usize)> {
    items.iter().enumerate().filter_map(|(i, item)| {
        item.is_unique()
            .then_some(((item.base.as_str(), item.disc.as_deref()), i))
    })
}
