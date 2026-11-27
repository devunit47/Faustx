use crate::import::item_id;
use crate::{
    Catalog, CurrencyEntry, GameVersion, ItemEntry, ItemKind, LocalizedText, PseudoComponent,
    PseudoRule, StatEntry, StatKind,
};

const CURRENCIES: [(&str, &str, &str, &str, &str); 6] = [
    (
        "chaos",
        "CurrencyRerollRare",
        "カオスオーブ",
        "Chaos Orb",
        "c",
    ),
    (
        "divine",
        "CurrencyModValues",
        "神のオーブ",
        "Divine Orb",
        "div",
    ),
    (
        "exalted",
        "CurrencyAddModToRare",
        "高貴なオーブ",
        "Exalted Orb",
        "ex",
    ),
    (
        "mirror",
        "CurrencyDuplicate",
        "カランドラの鏡",
        "Mirror of Kalandra",
        "mirror",
    ),
    (
        "regal",
        "CurrencyUpgradeMagicToRare",
        "王者のオーブ",
        "Regal Orb",
        "regal",
    ),
    (
        "alch",
        "CurrencyUpgradeToRare",
        "錬金術のオーブ",
        "Orb of Alchemy",
        "alchemy",
    ),
];

const LIFE: &str = "3299347043";
const FIRE: &str = "3372524247";
const COLD: &str = "4220027924";
const LIGHTNING: &str = "1671376347";
const CHAOS: &str = "2923486259";
const ALL_ELEMENTAL: &str = "2901986750";
const GLOBAL_ATTACK_SPEED: &str = "681332047";
const LOCAL_ATTACK_SPEED: &str = "210067635";
const PHYSICAL_DAMAGE: &str = "1509134228";

const STATS: [(&str, &str, &str); 9] = [
    (LIFE, "最大ライフ +#", "+# to maximum Life"),
    (FIRE, "火耐性 +#%", "+#% to Fire Resistance"),
    (COLD, "冷気耐性 +#%", "+#% to Cold Resistance"),
    (LIGHTNING, "雷耐性 +#%", "+#% to Lightning Resistance"),
    (CHAOS, "混沌耐性 +#%", "+#% to Chaos Resistance"),
    (
        ALL_ELEMENTAL,
        "全ての元素耐性 +#%",
        "+#% to all Elemental Resistances",
    ),
    (
        GLOBAL_ATTACK_SPEED,
        "アタックスピードが#%増加する",
        "#% increased Attack Speed",
    ),
    (
        LOCAL_ATTACK_SPEED,
        "アタックスピードが#%増加する (ローカル)",
        "#% increased Attack Speed (Local)",
    ),
    (
        PHYSICAL_DAMAGE,
        "物理ダメージが#%増加する",
        "#% increased Physical Damage",
    ),
];

const MOD_KINDS: [(&str, StatKind); 6] = [
    ("explicit", StatKind::Explicit),
    ("implicit", StatKind::Implicit),
    ("crafted", StatKind::Crafted),
    ("fractured", StatKind::Fractured),
    ("enchant", StatKind::Enchant),
    ("rune", StatKind::Rune),
];

impl Catalog {
    /// Returns a small offline catalog for both games.
    #[must_use]
    pub fn builtin_seed() -> Self {
        let mut catalog = Self::default();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            seed_items(&mut catalog, game);
            seed_stats(&mut catalog, game);
        }
        catalog
    }
}

fn seed_items(catalog: &mut Catalog, game: GameVersion) {
    for (id, metadata, ja, en, alias) in CURRENCIES {
        let name = LocalizedText::new(ja, en);
        catalog.currencies.push(CurrencyEntry {
            game,
            id: id.to_owned(),
            metadata_id: format!("Metadata/Items/Currency/{metadata}"),
            exchange_icon_stem: None,
            name: name.clone(),
            aliases: vec![alias.to_owned()],
        });
        catalog
            .items
            .push(item(game, ItemKind::Currency, "currency", name, None));
    }

    let leather = LocalizedText::new("革のベルト", "Leather Belt");
    let heavy = LocalizedText::new("ヘビーベルト", "Heavy Belt");
    let utility = LocalizedText::new("実用的なベルト", "Utility Belt");
    let uniques = match game {
        GameVersion::Poe1 => vec![
            ("ヘッドハンター", "Headhunter", leather.clone()),
            ("メイジブラッド", "Mageblood", heavy.clone()),
        ],
        GameVersion::Poe2 => vec![
            ("ヘッドハンター", "Headhunter", heavy.clone()),
            ("メイジブラッド", "Mageblood", utility.clone()),
            ("創造力", "Ingenuity", utility.clone()),
        ],
    };
    for (ja, en, base) in uniques {
        catalog.items.push(item(
            game,
            ItemKind::Unique,
            "accessory.belt",
            LocalizedText::new(ja, en),
            Some(base),
        ));
    }

    let (belt, ring, dagger) = match game {
        GameVersion::Poe1 => (leather, "二つ石の指輪", "柄付きのガラス"),
        GameVersion::Poe2 => (utility, "ツーストーンリング", "ガラスの短剣"),
    };
    for (category, name) in [
        ("accessory.belt", heavy),
        ("accessory.belt", belt),
        ("accessory.ring", LocalizedText::new(ring, "Two-Stone Ring")),
        (
            "accessory.ring",
            LocalizedText::new("ルビーの指輪", "Ruby Ring"),
        ),
        ("weapon.dagger", LocalizedText::new(dagger, "Glass Shank")),
    ] {
        catalog
            .items
            .push(item(game, ItemKind::BaseType, category, name, None));
    }
}

fn item(
    game: GameVersion,
    kind: ItemKind,
    category: &str,
    name: LocalizedText,
    base_type: Option<LocalizedText>,
) -> ItemEntry {
    let root = category.split('.').next().unwrap_or(category);
    ItemEntry {
        game,
        id: item_id(
            root,
            &name.en,
            base_type.as_ref().map(|base| base.en.as_str()),
            None,
        ),
        kind,
        category: category.to_owned(),
        name,
        base_type,
        aliases: Vec::new(),
        discriminator: None,
    }
}

fn seed_stats(catalog: &mut Catalog, game: GameVersion) {
    for (id, ja, en) in STATS {
        for (prefix, kind) in MOD_KINDS {
            if !has_seed_variant(game, kind, id) {
                continue;
            }
            let template = if game == GameVersion::Poe2 {
                LocalizedText::new(ja.replace("+#", "#"), en.replace("+#", "#"))
            } else {
                LocalizedText::new(ja, en)
            };
            catalog.stats.push(StatEntry {
                game,
                stat_id: format!("{prefix}.stat_{id}"),
                template,
                kind,
                local_categories: if matches!(id, LOCAL_ATTACK_SPEED | PHYSICAL_DAMAGE) {
                    vec!["weapon".to_owned()]
                } else {
                    Vec::new()
                },
            });
        }
    }
    for (id, ja, en, components) in [
        (
            "pseudo_total_life",
            "最大ライフ合計 +#",
            "+# total maximum Life",
            &[(LIFE, 1.0)][..],
        ),
        (
            "pseudo_total_elemental_resistance",
            "元素耐性合計 +#%",
            "+#% total Elemental Resistance",
            &[
                (FIRE, 1.0),
                (COLD, 1.0),
                (LIGHTNING, 1.0),
                (ALL_ELEMENTAL, 3.0),
            ][..],
        ),
    ] {
        let stat_id = format!("pseudo.{id}");
        let label = LocalizedText::new(ja, en);
        catalog.stats.push(StatEntry {
            game,
            stat_id: stat_id.clone(),
            template: label.clone(),
            kind: StatKind::Pseudo,
            local_categories: Vec::new(),
        });
        catalog.pseudo_rules.push(PseudoRule {
            game,
            pseudo_stat_id: stat_id,
            label,
            components: components
                .iter()
                .flat_map(|(stat_id, weight)| {
                    MOD_KINDS
                        .iter()
                        .filter(|&&(_, kind)| has_seed_variant(game, kind, stat_id))
                        .map(move |(prefix, _)| PseudoComponent {
                            stat_id: format!("{prefix}.stat_{stat_id}"),
                            weight: *weight,
                        })
                })
                .collect(),
        });
    }
}

fn has_seed_variant(game: GameVersion, kind: StatKind, id: &str) -> bool {
    match (game, kind) {
        (GameVersion::Poe1, StatKind::Enchant) => {
            matches!(id, LOCAL_ATTACK_SPEED | PHYSICAL_DAMAGE)
        }
        (GameVersion::Poe1, StatKind::Rune) => false,
        (GameVersion::Poe2, StatKind::Enchant) => id != GLOBAL_ATTACK_SPEED,
        (GameVersion::Poe2, StatKind::Implicit) => {
            !matches!(id, LOCAL_ATTACK_SPEED | PHYSICAL_DAMAGE)
        }
        _ => true,
    }
}
