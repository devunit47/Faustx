use faustx_data::normalize;
use serde::{Deserialize, Serialize};

use crate::{
    GameVersion, ParsedItem, ParsedModifier,
    modifier::{after_number, modifier_text},
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DangerMod {
    pub label: String,
    stat_ids: Vec<String>,
    normalized_text: String,
    #[serde(default)]
    negated: bool,
}

impl DangerMod {
    #[must_use]
    pub fn from_modifier(modifier: &ParsedModifier) -> Self {
        let text = modifier
            .raw_text
            .lines()
            .map(|line| modifier_text(line, modifier.kind).0)
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            label: text.clone(),
            stat_ids: modifier
                .matched_stat_ids()
                .into_iter()
                .map(str::to_owned)
                .collect(),
            normalized_text: without_rolls(&text),
            negated: modifier.negated,
        }
    }

    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        if !self.stat_ids.is_empty() && !other.stat_ids.is_empty() {
            return self.negated == other.negated
                && self.stat_ids.iter().any(|id| other.stat_ids.contains(id));
        }
        !self.normalized_text.is_empty() && self.normalized_text == other.normalized_text
    }
}

#[must_use]
pub fn supports_danger_mods(item: &ParsedItem) -> bool {
    matches!(
        (item.game, item.category.as_deref()),
        (GameVersion::Poe1, Some("map")) | (GameVersion::Poe2, Some("map.waystone"))
    )
}

fn without_rolls(text: &str) -> String {
    let normalized = normalize(text);
    let mut tail = normalized.as_str();
    let mut result = String::new();
    while let Some(ch) = tail.chars().next() {
        if let Some(rest) = after_number(tail) {
            tail = rest;
        } else {
            result.push(ch);
            tail = &tail[ch.len_utf8()..];
        }
    }
    normalize(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalizedText, StatKind, parse_item_text};
    use faustx_data::{Catalog, StatEntry};

    fn modifier(text: &str) -> ParsedModifier {
        let item =
            format!("Item Class: Maps\nRarity: Rare\nStorm Expanse\nDunes Map\n--------\n{text}");
        let mut item =
            parse_item_text(&item, &Catalog::default(), Some(GameVersion::Poe1)).unwrap();
        let modifier = item.modifiers.remove(0);
        assert_eq!(modifier.kind, StatKind::Explicit);
        modifier
    }

    #[test]
    fn clipboard_copies_share_a_bilingual_catalog_identity() {
        let catalog = Catalog {
            stats: vec![StatEntry {
                game: GameVersion::Poe1,
                stat_id: "explicit.stat_1".into(),
                template: LocalizedText::new(
                    "モンスターのダメージが#%増加する",
                    "Monsters deal #% increased Damage",
                ),
                kind: StatKind::Explicit,
                local_categories: Vec::new(),
            }],
            ..Catalog::default()
        };
        let en = parse_item_text(
            "Item Class: Maps\nRarity: Rare\nStorm Expanse\nDunes Map\n--------\nMonsters deal 30% increased Damage",
            &catalog,
            Some(GameVersion::Poe1),
        ).unwrap();
        let ja = parse_item_text(
            "アイテムクラス: マップ\nレアリティ: レア\n嵐の領域\n砂丘のマップ\n--------\nモンスターのダメージが45%増加する",
            &catalog,
            Some(GameVersion::Poe1),
        ).unwrap();
        assert!(supports_danger_mods(&en));
        assert!(supports_danger_mods(&ja));
        assert_eq!(en.modifiers[0].stat_id.as_deref(), Some("explicit.stat_1"));
        assert_eq!(ja.modifiers[0].stat_id.as_deref(), Some("explicit.stat_1"));
        assert!(
            DangerMod::from_modifier(&en.modifiers[0])
                .matches(&DangerMod::from_modifier(&ja.modifiers[0]))
        );
    }

    #[test]
    fn matches_shared_ids_across_languages_and_handles_ambiguous_ids() {
        let mut english = modifier("Monsters deal 30% increased Damage");
        english.stat_id = Some("explicit.stat_1".into());
        let mut japanese = modifier("モンスターのダメージが45%増加する");
        japanese.ambiguous_stat_ids = vec!["explicit.stat_1".into(), "explicit.stat_2".into()];
        let registered = DangerMod::from_modifier(&english);
        assert!(registered.matches(&DangerMod::from_modifier(&japanese)));
        japanese.negated = true;
        assert!(!registered.matches(&DangerMod::from_modifier(&japanese)));
        english.stat_id = Some("explicit.stat_3".into());
        assert!(!registered.matches(&DangerMod::from_modifier(&english)));
    }

    #[test]
    fn falls_back_to_normalized_text_without_roll_values() {
        let registered =
            DangerMod::from_modifier(&modifier("Monsters deal 30(20-35)% increased Damage"));
        let changed = |text| DangerMod::from_modifier(&modifier(text));
        assert!(registered.matches(&changed("MONSTERS DEAL ４０.５% increased Damage")));
        assert!(!registered.matches(&changed("Monsters deal 30% reduced Damage")));
        let ja = changed("モンスターのダメージが30%増加する");
        assert!(ja.matches(&changed("モンスターのダメージが50%増加する")));
        assert!(!ja.matches(&registered));
    }
}
