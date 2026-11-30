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

// The paths are from each game's official Trade data/static response.
#[must_use]
pub fn builtin_currency_icon(game: GameVersion, id: &str) -> Option<&'static str> {
    Some(match (game, id) {
        (GameVersion::Poe1, "chaos") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lSZXJvbGxSYXJlIiwic2NhbGUiOjF9XQ/46a2347805/CurrencyRerollRare.png"
        }
        (GameVersion::Poe1, "exalted") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lBZGRNb2RUb1JhcmUiLCJzY2FsZSI6MX1d/33f2656aea/CurrencyAddModToRare.png"
        }
        (GameVersion::Poe1, "divine") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lNb2RWYWx1ZXMiLCJzY2FsZSI6MX1d/ec48896769/CurrencyModValues.png"
        }
        (GameVersion::Poe2, "chaos") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lSZXJvbGxSYXJlIiwic2NhbGUiOjEsInJlYWxtIjoicG9lMiJ9XQ/c0ca392a78/CurrencyRerollRare.png"
        }
        (GameVersion::Poe2, "exalted") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lBZGRNb2RUb1JhcmUiLCJzY2FsZSI6MSwicmVhbG0iOiJwb2UyIn1d/ad7c366789/CurrencyAddModToRare.png"
        }
        (GameVersion::Poe2, "divine") => {
            "/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lNb2RWYWx1ZXMiLCJzY2FsZSI6MSwicmVhbG0iOiJwb2UyIn1d/2986e220b3/CurrencyModValues.png"
        }
        _ => return None,
    })
}

const LIFE: &str = "3299347043";
const FIRE: &str = "3372524247";
const COLD: &str = "4220027924";
const LIGHTNING: &str = "1671376347";
const CHAOS: &str = "2923486259";
const ALL_ELEMENTAL: &str = "2901986750";
const GLOBAL_ATTACK_SPEED: &str = "681332047";
const LOCAL_ATTACK_SPEED: &str = "210067635";
const PHYSICAL_DAMAGE: &str = "1509134228";
const FIRE_COLD: &str = "2915988346";
const FIRE_LIGHTNING: &str = "3441501978";
const COLD_LIGHTNING: &str = "4277795662";
const FIRE_CHAOS: &str = "378817135";
const COLD_CHAOS: &str = "3393628375";
const LIGHTNING_CHAOS: &str = "3465022881";
const STRENGTH: &str = "4080418644";
const STRENGTH_DEXTERITY: &str = "538848803";
const STRENGTH_INTELLIGENCE: &str = "1535626285";
const STRENGTH_INTELLIGENCE_ALT: &str = "2543977012";
const ALL_ATTRIBUTES: &str = "1379411836";

const STATS: [(&str, &str, &str); 20] = [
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
    (
        FIRE_COLD,
        "火および冷気耐性 +#%",
        "+#% to Fire and Cold Resistances",
    ),
    (
        FIRE_LIGHTNING,
        "火および雷耐性 +#%",
        "+#% to Fire and Lightning Resistances",
    ),
    (
        COLD_LIGHTNING,
        "冷気および雷耐性 +#%",
        "+#% to Cold and Lightning Resistances",
    ),
    (
        FIRE_CHAOS,
        "火および混沌耐性 +#%",
        "+#% to Fire and Chaos Resistances",
    ),
    (
        COLD_CHAOS,
        "冷気と混沌耐性 +#%",
        "+#% to Cold and Chaos Resistances",
    ),
    (
        LIGHTNING_CHAOS,
        "雷および混沌耐性 +#%",
        "+#% to Lightning and Chaos Resistances",
    ),
    (STRENGTH, "筋力 +#", "+# to Strength"),
    (
        STRENGTH_DEXTERITY,
        "筋力および器用さ +#",
        "+# to Strength and Dexterity",
    ),
    (
        STRENGTH_INTELLIGENCE,
        "筋力および知性 +#",
        "+# to Strength and Intelligence",
    ),
    (
        STRENGTH_INTELLIGENCE_ALT,
        "筋力および知性 +#",
        "+# to Strength and Intelligence",
    ),
    (ALL_ATTRIBUTES, "全ての能力値 +#", "+# to all Attributes"),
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
        catalog.refresh_builtin_pseudos();
        catalog
    }

    /// Refreshes built-in definitions when opening a catalog saved by an older version.
    pub fn refresh_builtin_pseudos(&mut self) {
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            seed_pseudos(self, game);
        }
    }
}

fn seed_items(catalog: &mut Catalog, game: GameVersion) {
    for (id, metadata, ja, en, alias) in CURRENCIES {
        let name = LocalizedText::new(ja, en);
        catalog.currencies.push(CurrencyEntry {
            game,
            id: id.to_owned(),
            category: None,
            metadata_id: format!("Metadata/Items/Currency/{metadata}"),
            exchange_icon_stem: None,
            icon_path: builtin_currency_icon(game, id).map(str::to_owned),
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
        trade_type: None,
    }
}

fn seed_stats(catalog: &mut Catalog, game: GameVersion) {
    for (id, ja, en) in STATS {
        for (prefix, kind) in MOD_KINDS {
            if !has_seed_variant(game, kind, id) {
                continue;
            }
            let template = if game == GameVersion::Poe2 {
                let ja = match id {
                    STRENGTH_DEXTERITY => "筋力と器用さ +#",
                    STRENGTH_INTELLIGENCE => "筋力と知性 +#",
                    _ => ja,
                };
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
}

fn seed_pseudos(catalog: &mut Catalog, game: GameVersion) {
    let strength = match game {
        GameVersion::Poe1 => 0.5,
        GameVersion::Poe2 => 2.0,
    };
    for (id, ja, en, components) in [
        (
            "pseudo_total_life",
            "最大ライフ合計 +#",
            "+# total maximum Life",
            &[
                (LIFE, 1.0),
                (STRENGTH, strength),
                (STRENGTH_DEXTERITY, strength),
                (STRENGTH_INTELLIGENCE, strength),
                (STRENGTH_INTELLIGENCE_ALT, strength),
                (ALL_ATTRIBUTES, strength),
            ][..],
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
                (FIRE_COLD, 2.0),
                (FIRE_LIGHTNING, 2.0),
                (COLD_LIGHTNING, 2.0),
                (FIRE_CHAOS, 1.0),
                (COLD_CHAOS, 1.0),
                (LIGHTNING_CHAOS, 1.0),
            ][..],
        ),
        (
            "pseudo_total_chaos_resistance",
            "混沌耐性合計 +#%",
            "+#% total to Chaos Resistance",
            &[
                (CHAOS, 1.0),
                (FIRE_CHAOS, 1.0),
                (COLD_CHAOS, 1.0),
                (LIGHTNING_CHAOS, 1.0),
            ][..],
        ),
    ] {
        let stat_id = format!("pseudo.{id}");
        let label = LocalizedText::new(ja, en);
        if !catalog
            .stats
            .iter()
            .any(|stat| stat.game == game && stat.stat_id == stat_id)
        {
            catalog.stats.push(StatEntry {
                game,
                stat_id: stat_id.clone(),
                template: label.clone(),
                kind: StatKind::Pseudo,
                local_categories: Vec::new(),
            });
        }
        let existing = catalog
            .pseudo_rules
            .iter()
            .position(|rule| rule.game == game && rule.pseudo_stat_id == stat_id);
        let rule = PseudoRule {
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
        };
        if let Some(index) = existing {
            catalog.pseudo_rules[index] = rule;
        } else {
            catalog.pseudo_rules.push(rule);
        }
    }
}

fn has_seed_variant(game: GameVersion, kind: StatKind, id: &str) -> bool {
    match id {
        FIRE_COLD | FIRE_LIGHTNING | COLD_LIGHTNING => {
            return matches!(kind, StatKind::Explicit | StatKind::Implicit)
                || game == GameVersion::Poe1
                    && matches!(kind, StatKind::Crafted | StatKind::Fractured);
        }
        FIRE_CHAOS | COLD_CHAOS | LIGHTNING_CHAOS => {
            return matches!(kind, StatKind::Explicit | StatKind::Fractured)
                || game == GameVersion::Poe1 && kind == StatKind::Crafted;
        }
        STRENGTH_DEXTERITY | STRENGTH_INTELLIGENCE => {
            return kind == StatKind::Explicit
                || game == GameVersion::Poe1
                    && matches!(
                        kind,
                        StatKind::Crafted | StatKind::Fractured | StatKind::Implicit
                    );
        }
        STRENGTH_INTELLIGENCE_ALT => {
            return game == GameVersion::Poe1 && kind == StatKind::Explicit;
        }
        ALL_ATTRIBUTES => {
            return matches!(
                kind,
                StatKind::Explicit | StatKind::Implicit | StatKind::Fractured
            ) || matches!(
                (game, kind),
                (GameVersion::Poe1, StatKind::Crafted) | (GameVersion::Poe2, StatKind::Rune)
            );
        }
        STRENGTH => {
            return matches!(
                kind,
                StatKind::Explicit | StatKind::Implicit | StatKind::Fractured | StatKind::Crafted
            ) || game == GameVersion::Poe2
                && matches!(kind, StatKind::Enchant | StatKind::Rune);
        }
        _ => {}
    }
    match (game, kind) {
        (GameVersion::Poe1, StatKind::Crafted) if id == CHAOS => false,
        (GameVersion::Poe2, StatKind::Crafted) if id == ALL_ELEMENTAL => false,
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
