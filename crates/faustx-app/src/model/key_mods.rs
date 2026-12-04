use faustx_core::{AutoBoundMode, ItemRarity, ParsedModifier, PseudoStat, StatKind};
#[cfg(test)]
use faustx_data::Catalog;
use faustx_data::CatalogView;

use super::{ItemSelection, ModBounds, ModRow};

impl ItemSelection {
    pub(super) fn select_key_mods(&mut self, catalog: Option<&dyn CatalogView>) {
        if self.item.is_viscera() || self.item.is_atzoatl_chronicle() {
            return;
        }
        let category = self.item.category.as_deref().unwrap_or_default();
        if matches!(category, "map" | "map.waystone") {
            if self.item.is_poe1_map() || self.item.is_poe2_waystone() {
                self.select_map_key_mods();
            }
            return;
        }
        for index in 0..self.item.modifiers.len() {
            let modifier = &self.item.modifiers[index];
            if self.mod_hidden[index].is_none()
                && modifier.is_matched()
                && modifier.auto_bound_mode() == AutoBoundMode::ExactMax
            {
                self.assign_row_selected(ModRow::Modifier(index), true);
            }
        }
        let category = self.item.category.as_deref().unwrap_or_default();
        let limit = match self.item.rarity {
            ItemRarity::Rare => 3,
            ItemRarity::Magic => 2,
            _ => return,
        };
        let family = category.split('.').next().unwrap_or_default();
        let mut candidates = [None; 3];
        let top = &mut candidates[..limit];

        for (index, row) in self.equipment.iter().enumerate() {
            if row.hidden.is_none()
                && ((row.weapon && family == "weapon") || (!row.weapon && family == "armour"))
            {
                rank(top, row.key_mod_score, ModRow::Equipment(index));
                if row.key_mod_score >= 139 {
                    // The first visible DPS row represents the weapon.
                    break;
                }
            }
        }
        for (index, pseudo) in self.item.pseudos.iter().enumerate() {
            let score = match pseudo.stat_id.as_str() {
                "pseudo.pseudo_total_life" if pseudo.value >= 40.0 => 134,
                "pseudo.pseudo_total_elemental_resistance" if pseudo.value >= 30.0 => 133,
                "pseudo.pseudo_total_chaos_resistance" if pseudo.value >= 15.0 => 132,
                _ => continue,
            };
            rank(top, score, ModRow::Pseudo(index));
        }
        // Qualifying pseudos outrank individual mods, so their places are already final.
        let rules = std::array::from_fn::<_, 3, _>(|index| {
            let Some((_, ModRow::Pseudo(pseudo))) = top.get(index).copied().flatten() else {
                return None;
            };
            catalog?.pseudo_rules().find(|rule| {
                rule.game == self.item.game
                    && rule.pseudo_stat_id == self.item.pseudos[pseudo].stat_id
            })
        });
        for (index, modifier) in self.item.modifiers.iter().enumerate() {
            if self.mod_hidden[index].is_some()
                || !modifier.is_matched()
                || modifier.auto_bound_mode() == AutoBoundMode::ExactMax
                || rules.iter().flatten().any(|rule| {
                    modifier
                        .pseudo_contribution_with(|id| rule.weight_for(id))
                        .is_some()
                })
            {
                continue;
            }
            let ordinary_implicit = modifier.kind == StatKind::Implicit
                && !self.item.flags.corrupted
                && !self.item.flags.synthesised;
            let score = modifier_score(modifier, matches!(family, "weapon" | "jewel"))
                .saturating_sub(if ordinary_implicit { 30 } else { 0 });
            if score >= 24 {
                rank(top, score, ModRow::Modifier(index));
            }
        }
        for (_, row) in candidates.into_iter().flatten() {
            self.assign_row_selected(row, true);
        }
    }

    pub(super) fn select_viscera_implicits(&mut self) {
        for (index, modifier) in self.item.modifiers.iter().enumerate() {
            if modifier.kind == StatKind::Implicit && modifier.is_matched() {
                let value = modifier.trade_value();
                self.mods[index] = true;
                self.mod_bounds[index] = ModBounds {
                    min: value,
                    max: value,
                };
            }
        }
    }

    fn select_map_key_mods(&mut self) {
        let poe1_map = self.item.is_poe1_map();
        for (index, modifier) in self.item.modifiers.iter().enumerate() {
            if poe1_map
                && self.mod_hidden[index].is_none()
                && modifier.is_matched()
                && (modifier.rare_only || is_guardian_implicit(modifier))
            {
                self.mods[index] = true;
            }
        }
        for (selected, pseudo) in self.pseudos.iter_mut().zip(&self.item.pseudos) {
            if pseudo.stat_id == PseudoStat::MAP_AFFIX_COUNT
                || (poe1_map && pseudo.stat_id == PseudoStat::MAP_MORE_SCARABS)
            {
                *selected = true;
            }
        }
    }
}

fn is_guardian_implicit(modifier: &ParsedModifier) -> bool {
    modifier.kind == StatKind::Implicit
        && modifier.matched_stat_ids().into_iter().any(|id| {
            matches!(
                id.split('|').next().unwrap_or(id),
                "implicit.stat_1792283443"
                    | "implicit.stat_3624393862"
                    | "implicit.stat_2563183002"
            )
        })
}

fn rank(top: &mut [Option<(u8, ModRow)>], score: u8, row: ModRow) {
    if score > 0
        && let Some(index) = top
            .iter()
            .position(|entry| entry.is_none_or(|(old, _)| score > old))
    {
        top[index..].rotate_right(1);
        top[index] = Some((score, row));
    }
}

fn modifier_score(modifier: &ParsedModifier, flat_damage_matters: bool) -> u8 {
    let tier = match modifier.tier {
        Some(1) => 36,
        Some(2) => 24,
        Some(3) => 12,
        _ => 0,
    };
    let fractured = if modifier.kind == StatKind::Fractured {
        45
    } else {
        0
    };
    tier + fractured + template_score(modifier, flat_damage_matters)
}

fn template_score(modifier: &ParsedModifier, flat_damage_matters: bool) -> u8 {
    let Some(template) = &modifier.matched_template else {
        return 0;
    };
    // The dictionary provides canonical templates. Compare ASCII without allocating a folded copy.
    let en = |pattern: &str| {
        template
            .en
            .as_bytes()
            .windows(pattern.len())
            .any(|part| part.eq_ignore_ascii_case(pattern.as_bytes()))
    };
    let ja = |pattern| template.ja.contains(pattern);
    if (en(" to level of") && (en("skill") || en("gem")))
        || (ja("レベル")
            && (ja("スキル") || ja("ジェム"))
            && (template.ja.contains('+') || template.ja.contains('＋')))
    {
        return 40;
    }
    if en("movement speed") || ja("移動スピード") || en(" to spirit") || ja("スピリット +")
    {
        return 36;
    }
    if flat_damage_matters && ((en("adds ") && en("damage")) || (ja("追加") && ja("ダメージ")))
    {
        return 32;
    }
    if [
        "critical strike chance",
        "critical strike multiplier",
        "critical damage bonus",
        "attack speed",
        "cast speed",
        "damage over time multiplier",
    ]
    .into_iter()
    .any(en)
        || [
            "クリティカル率",
            "クリティカル倍率",
            "クリティカルダメージボーナス",
            "アタックスピード",
            "キャストスピード",
            "継続ダメージ倍率",
        ]
        .into_iter()
        .any(ja)
    {
        return 30;
    }
    if [
        "maximum life",
        "maximum energy shield",
        "resistance",
        "rarity of items",
        "item rarity",
    ]
    .into_iter()
    .any(en)
        || [
            "最大ライフ",
            "最大エナジーシールド",
            "耐性",
            "アイテムのレアリティ",
            "アイテムレアリティ",
        ]
        .into_iter()
        .any(ja)
    {
        return 24;
    }
    0
}

#[cfg(test)]
mod tests {
    use faustx_core::{GameVersion, parse_item_text};

    use super::*;
    use crate::model::HiddenModReason;

    const ABYSS: &str = include_str!("../../../faustx-core/tests/fixtures/abyss_jewel_ja.txt");

    fn abyss_catalog() -> Catalog {
        Catalog::read_json(
            &include_bytes!("../../../faustx-core/tests/fixtures/duplicate_mod_catalog.json")[..],
        )
        .unwrap()
    }

    fn select(text: &str, catalog: &Catalog) -> ItemSelection {
        let item = parse_item_text(text, catalog, Some(GameVersion::Poe1)).unwrap();
        let mut selection = ItemSelection::new(item, Some(catalog));
        selection.select_key_mods(Some(catalog));
        selection
    }

    const GUARDIAN_IDS: [&str; 3] = [
        "implicit.stat_1792283443",
        "implicit.stat_3624393862|4",
        "implicit.stat_2563183002|1",
    ];

    fn map_catalog() -> Catalog {
        use faustx_data::{LocalizedText, StatEntry};

        Catalog {
            stats: [
                (
                    GUARDIAN_IDS[0],
                    StatKind::Implicit,
                    "エリアはシェイパーの影響下にある",
                    "Area is influenced by The Shaper",
                ),
                (
                    GUARDIAN_IDS[1],
                    StatKind::Implicit,
                    "浄化者がマップを占拠している",
                    "Map is occupied by The Purifier",
                ),
                (
                    GUARDIAN_IDS[2],
                    StatKind::Implicit,
                    "マップにバランの城塞が含まれる",
                    "Map contains Baran's Citadel",
                ),
                (
                    "explicit.map_rare",
                    StatKind::Explicit,
                    "希少効果 +#",
                    "Rare effect +#",
                ),
                (
                    "explicit.map_roll",
                    StatKind::Explicit,
                    "通常効果 +#",
                    "Regular effect +#",
                ),
                (
                    "fractured.map_roll",
                    StatKind::Fractured,
                    "固定効果 +#",
                    "Fixed effect +#",
                ),
            ]
            .into_iter()
            .map(|(stat_id, kind, ja, en)| StatEntry {
                game: GameVersion::Poe1,
                stat_id: stat_id.into(),
                template: LocalizedText::new(ja, en),
                kind,
                local_categories: Vec::new(),
            })
            .collect(),
            ..Catalog::default()
        }
    }

    #[test]
    fn poe1_maps_select_guardians_rare_only_and_key_pseudos() {
        let catalog = map_catalog();
        for (header, implicits, rare, fractured, common, count) in [
            (
                "Item Class: Maps\nRarity: Rare\nTest\nStrand Map\n--------\nMore Threads: +112%\nMore Currency: +50%",
                "{ Implicit Modifier }\nArea (...) is influenced by The Shaper\nMap is occupied by The Purifier (...)\nMap contains Baran's Citadel",
                "{ Rare-only Suffix Modifier }\nRare effect +12",
                "{ Fractured Prefix Modifier }\nFixed effect +10",
                "{ Prefix Modifier }\nRegular effect +8\n",
                8,
            ),
            (
                "アイテムクラス: マップ\nレアリティ: レア\n試験\n浜辺マップ\n--------\nスレッド量が上昇：+112%\n追加カレンシー：+50%",
                "{ 暗黙モッド }\nエリアは（…）シェイパーの影響下にある\n浄化者がマップを占拠している（...）\nマップにバランの城塞が含まれる",
                "{ レアのみ プレフィックスモッド }\n希少効果 +12",
                "{ フラクチャー サフィックスモッド }\n固定効果 +10",
                "{ サフィックスモッド }\n通常効果 +8\n",
                9,
            ),
        ] {
            let text = format!(
                "{header}\n--------\n{implicits}\n--------\n{rare}\n{fractured}\n{}",
                common.repeat(count - 2)
            );
            let selection = select(&text, &catalog);
            assert_eq!(&selection.mods[..5], [true, true, true, true, false]);
            assert!(selection.mods[5..].iter().all(|enabled| !enabled));
            assert_eq!(selection.hidden_reason(ModRow::Modifier(3)), None);
            assert_eq!(
                selection.hidden_reason(ModRow::Modifier(5)),
                Some(HiddenModReason::MapRoll)
            );
            assert_eq!(selection.pseudos, [true, false, true]);
            let query = selection.query();
            assert_eq!(query.stats.len(), 6);
            for id in GUARDIAN_IDS
                .into_iter()
                .chain(["explicit.map_rare", PseudoStat::MAP_MORE_SCARABS])
            {
                assert!(query.stats.iter().any(|stat| stat.stat_id == id), "{id}");
            }
            let count = f64::from(u32::try_from(count).unwrap());
            let affixes = query
                .stats
                .iter()
                .find(|stat| stat.stat_id == PseudoStat::MAP_AFFIX_COUNT)
                .unwrap();
            assert_eq!(affixes.min, Some(count));
        }
    }

    #[test]
    fn poe2_waystones_keep_explicit_rolls_hidden_and_unselected() {
        use faustx_data::{LocalizedText, StatEntry};

        let catalog = Catalog {
            stats: vec![StatEntry {
                game: GameVersion::Poe2,
                stat_id: "explicit.test_waystone".into(),
                template: LocalizedText::new("通常効果 +#", "Regular effect +#"),
                kind: StatKind::Explicit,
                local_categories: Vec::new(),
            }],
            ..Catalog::default()
        };
        let item = parse_item_text(
            "Item Class: Waystones\nRarity: Rare\nTest\nWaystone\n--------\n{ Rare-only }\nRegular effect +7",
            &catalog,
            Some(GameVersion::Poe2),
        )
        .unwrap();
        let mut selection = ItemSelection::new(item, Some(&catalog));
        selection.select_key_mods(Some(&catalog));
        assert_eq!(selection.mods, [false]);
        assert_eq!(
            selection.hidden_reason(ModRow::Modifier(0)),
            Some(HiddenModReason::MapRoll)
        );
        let query = selection.query();
        assert_eq!(query.stats.len(), 1);
        assert_eq!(query.stats[0].stat_id, PseudoStat::MAP_AFFIX_COUNT);
    }

    #[test]
    fn cluster_passive_counts_are_selected_and_survive_refresh() {
        use faustx_data::{LocalizedText, StatEntry};
        let mut catalog = Catalog::builtin_seed();
        for (kind, id, template) in [
            (
                StatKind::Enchant,
                "enchant.stat_3086156145",
                "Adds # Passive Skills",
            ),
            (
                StatKind::Explicit,
                "explicit.stat_1085446536",
                "Adds # Small Passive Skills which grant nothing",
            ),
            (
                StatKind::Explicit,
                "explicit.test_cast",
                "#% increased Cast Speed",
            ),
            (
                StatKind::Explicit,
                "explicit.test_crit",
                "#% increased Critical Strike Chance",
            ),
        ] {
            catalog.stats.push(StatEntry {
                game: GameVersion::Poe1,
                stat_id: id.into(),
                template: LocalizedText::new("", template),
                kind,
                local_categories: Vec::new(),
            });
        }
        for (rarity, line, id, max) in [
            (
                "Normal",
                "Adds 8 Passive Skills (enchant)",
                "enchant.stat_3086156145",
                8.0,
            ),
            (
                "Unique",
                "{ Explicit Modifier }\nAdds 3 Small Passive Skills which grant nothing",
                "explicit.stat_1085446536",
                3.0,
            ),
        ] {
            let text = format!(
                "Item Class: Cluster Jewels\nRarity: {rarity}\nVoices\nLarge Cluster Jewel\n--------\n{line}"
            );
            let mut selection = select(&text, &catalog);
            assert_eq!(selection.hidden_reason(ModRow::Modifier(0)), None);
            assert!(selection.mods[0]);
            let query = selection.query();
            let stat = query.stats.iter().find(|stat| stat.stat_id == id).unwrap();
            assert_eq!(stat.min, None);
            assert_eq!(stat.max, Some(max));
            selection.set_all_filters(false);
            let item = parse_item_text(&text, &catalog, Some(GameVersion::Poe1)).unwrap();
            selection.refresh_item(item, Some(&catalog), true);
            assert!(!selection.mods[0]);
        }
        let rare = select(
            "Item Class: Cluster Jewels\nRarity: Rare\nTest\nLarge Cluster Jewel\n--------\nAdds 8 Passive Skills (enchant)\n{ Prefix Modifier \"One\" (Tier: 1) }\n12% increased Attack Speed\n{ Prefix Modifier \"Two\" (Tier: 1) }\n12% increased Cast Speed\n{ Suffix Modifier \"Three\" (Tier: 1) }\n30% increased Critical Strike Chance",
            &catalog,
        );
        assert_eq!(rare.mods.iter().filter(|selected| **selected).count(), 4);
    }

    #[test]
    fn abyss_jewel_tier_one_mods_rank_above_lower_tiers() {
        let selection = select(ABYSS, &abyss_catalog());
        assert_eq!(selection.mods, [false, true, true, true]);
        assert_eq!(selection.query().stats.len(), 3);
    }

    #[test]
    fn dictionary_refresh_reselects_defaults_and_preserves_manual_deselection() {
        let catalog = abyss_catalog();
        let mut initial = catalog.clone();
        initial
            .stats
            .retain(|stat| !stat.template.ja.contains("クリティカル"));
        let mut selection = select(ABYSS, &initial);
        assert_eq!(selection.mods, [true, true, true, false]);
        let refreshed = parse_item_text(ABYSS, &catalog, Some(GameVersion::Poe1)).unwrap();
        assert!(selection.refresh_item(refreshed.clone(), Some(&catalog), true));
        assert_eq!(selection.mods, [false, true, true, true]);

        let mut selection = select(ABYSS, &initial);
        selection.set_all_filters(false);
        assert!(selection.refresh_item(refreshed, Some(&catalog), true));
        assert_eq!(selection.mods, [false; 4]);
    }

    #[test]
    fn armour_combines_defence_and_pseudos_without_individual_contributors() {
        let selection = select(
            "Item Class: Body Armours\nRarity: Rare\nStorm Shell\nGlorious Plate\n--------\n\
             Armour: 1000\n--------\n+83 to maximum Life\n+38% to Fire Resistance\n\
             +27% to Cold Resistance\n+5% to Chaos Resistance",
            &Catalog::builtin_seed(),
        );
        let query = selection.query();
        assert_eq!(query.equipment.armour.min, Some(900.0));
        assert_eq!(query.stats.len(), 2);
        assert!(
            query
                .stats
                .iter()
                .any(|stat| stat.stat_id == "pseudo.pseudo_total_life")
        );
        assert!(
            query
                .stats
                .iter()
                .any(|stat| stat.stat_id == "pseudo.pseudo_total_elemental_resistance")
        );
        assert_eq!(selection.mods, [false; 4]);
        assert_eq!(
            selection.hidden_reason(ModRow::Modifier(1)),
            Some(HiddenModReason::AggregatedByPseudo)
        );
    }

    #[test]
    fn magic_prioritizes_qualified_pseudos_then_fractured_mods_within_two_slots() {
        let selection = select(
            "Item Class: Rings\nRarity: Magic\nVivid Two-Stone Ring\n--------\n\
             { Prefix Modifier \"Healthy\" (Tier: 1) }\n+80 to maximum Life\n\
             { Fractured Suffix Modifier \"Quick\" (Tier: 5) }\n12% increased Attack Speed\n\
             { Suffix Modifier \"Warding\" (Tier: 3) }\n+18% to Cold Resistance",
            &Catalog::builtin_seed(),
        );
        assert_eq!(selection.item.modifiers[1].kind, StatKind::Fractured);
        assert_eq!(selection.mods, [false, true, false]);
        let query = selection.query();
        assert_eq!(query.stats.len(), 2);
        assert!(
            query
                .stats
                .iter()
                .any(|stat| stat.stat_id.starts_with("fractured."))
        );
    }

    #[test]
    fn ordinary_base_implicit_loses_priority_to_corrupted_or_synthesised_implicit() {
        let base_copy = "Item Class: Rings\nRarity: Rare\nStorm Coil\nTwo-Stone Ring\n--------\n\
                         { Implicit Modifier }\n+12% to Fire Resistance";
        let catalog = Catalog::builtin_seed();
        let ordinary = select(base_copy, &catalog);
        assert_eq!(ordinary.mods, [false]);
        for flag in ["Corrupted", "Synthesised Item"] {
            let special = select(&format!("{base_copy}\n--------\n{flag}"), &catalog);
            assert_eq!(special.mods, [true], "{flag}");
        }
    }
}
