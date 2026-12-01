use crate::GameVersion;

const POE1_CURRENCY_TYPES: &[&str] = &[
    "Currency",
    "Fragment",
    "ExchangeFragment",
    "Essence",
    "Oil",
    "Fossil",
    "Resonator",
    "DeliriumOrb",
    "Omen",
    "Tattoo",
    "Invitation",
    "DivinationCard",
    "Thread",
    "Astrolabe",
    "AllflameEmber",
    "Runegraft",
    "EnshroudingCrystal",
    "Artifact",
];
const POE2_TYPES: &[&str] = &[
    "Currency",
    "Fragments",
    "Runes",
    "SoulCores",
    "Essences",
    "Delirium",
    "Breach",
    "Ritual",
    "Expedition",
    "Abyss",
    "UncutGems",
    "Idols",
    "LineageSupportGems",
    "Verisium",
];
const UNIQUE_TYPES: &[&str] = &[
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
];
const POE1_TYPES: &[&str] = &[
    "Currency",
    "Fragment",
    "ExchangeFragment",
    "Essence",
    "Oil",
    "Fossil",
    "Resonator",
    "DeliriumOrb",
    "Omen",
    "Tattoo",
    "Invitation",
    "Thread",
    "Astrolabe",
    "AllflameEmber",
    "Runegraft",
    "EnshroudingCrystal",
    "Artifact",
    "UniqueWeapon",
    "UniqueArmour",
    "UniqueAccessory",
    "UniqueJewel",
    "UniqueFlask",
    "UniqueMap",
    "DivinationCard",
    "SkillGem",
];

pub(crate) fn currency_types(game: GameVersion) -> &'static [&'static str] {
    match game {
        GameVersion::Poe1 => POE1_CURRENCY_TYPES,
        GameVersion::Poe2 => POE2_TYPES,
    }
}

pub(crate) fn all_types(game: GameVersion) -> &'static [&'static str] {
    match game {
        GameVersion::Poe1 => POE1_TYPES,
        GameVersion::Poe2 => POE2_TYPES,
    }
}

type RelatedItem = (&'static str, &'static [&'static str]);

fn related_group(game: GameVersion, name: &str) -> Option<&'static [RelatedItem]> {
    const FRAGMENTS: &[&str] = &["Fragment", "ExchangeFragment"];
    const POE1: &[&[RelatedItem]] = &[
        &[
            ("Fragment of the Phoenix", FRAGMENTS),
            ("Fragment of the Hydra", FRAGMENTS),
            ("Fragment of the Minotaur", FRAGMENTS),
            ("Fragment of the Chimera", FRAGMENTS),
            ("Fragment of Shape", FRAGMENTS),
        ],
        &[
            ("The Maven's Writ", FRAGMENTS),
            ("Cortex", &["UniqueMap"]),
            ("Synthesising Fragment", FRAGMENTS),
        ],
        &[
            ("Screaming Invitation", &["Invitation"]),
            ("Incandescent Invitation", &["Invitation"]),
            ("Writhing Invitation", &["Invitation"]),
            ("Polaric Invitation", &["Invitation"]),
        ],
        &[
            ("Simulacrum", FRAGMENTS),
            ("Simulacrum Splinter", FRAGMENTS),
        ],
    ];
    const POE2: &[&[RelatedItem]] = &[
        &[
            ("An Audience with the King", &["Ritual"]),
            ("Head of the King", &["Ritual"]),
            ("Breachstone", &["Breach"]),
            ("Simulacrum", &["Fragments"]),
        ],
        &[
            ("Ancient Crisis Fragment", &["Fragments"]),
            ("Faded Crisis Fragment", &["Fragments"]),
            ("Weathered Crisis Fragment", &["Fragments"]),
        ],
    ];
    let groups = match game {
        GameVersion::Poe1 => POE1,
        GameVersion::Poe2 => POE2,
    };
    groups.iter().copied().find(|group| {
        group
            .iter()
            .any(|(member, _)| name.eq_ignore_ascii_case(member))
    })
}

pub(crate) fn related_items(game: GameVersion, name: &str) -> impl Iterator<Item = RelatedItem> {
    related_group(game, name)
        .into_iter()
        .flat_map(|group| group.iter().copied())
        .filter(move |(member, _)| !name.eq_ignore_ascii_case(member))
        .take(4)
}

pub(crate) fn preferred_types(game: GameVersion, name: &str) -> &'static [&'static str] {
    if let Some((_, categories)) = related_group(game, name)
        .into_iter()
        .flatten()
        .find(|(member, _)| name.eq_ignore_ascii_case(member))
    {
        return categories;
    }
    match game {
        GameVersion::Poe1 if name.contains("essence of ") => &["Essence"],
        GameVersion::Poe1 if name.ends_with(" oil") => &["Oil"],
        GameVersion::Poe1 if name.ends_with(" fossil") => &["Fossil"],
        GameVersion::Poe1 if name.ends_with(" resonator") => &["Resonator"],
        GameVersion::Poe1 if name.ends_with(" delirium orb") => &["DeliriumOrb"],
        GameVersion::Poe1 if name.starts_with("omen of ") => &["Omen"],
        GameVersion::Poe1 if name.starts_with("tattoo of ") => &["Tattoo"],
        GameVersion::Poe1 if name.ends_with(" thread") => &["Thread"],
        GameVersion::Poe1 if name.ends_with(" astrolabe") => &["Astrolabe"],
        GameVersion::Poe1 if name.starts_with("allflame ember ") => &["AllflameEmber"],
        GameVersion::Poe1 if name.starts_with("runegraft of ") => &["Runegraft"],
        GameVersion::Poe1 if name.ends_with(" enshrouding crystal") => &["EnshroudingCrystal"],
        GameVersion::Poe1
            if matches!(
                name,
                "astragali" | "exotic coinage" | "scrap metal" | "burial medallion"
            ) =>
        {
            &["Artifact"]
        }
        GameVersion::Poe2 if name.ends_with(" rune") || name.contains(" rune of ") => &["Runes"],
        GameVersion::Poe2 if name.starts_with("soul core of ") => &["SoulCores"],
        GameVersion::Poe2 if name.starts_with("uncut ") => &["UncutGems"],
        GameVersion::Poe2 if name.starts_with("omen of ") => &["Ritual"],
        GameVersion::Poe2 if name.ends_with(" idol") || name.starts_with("idol of ") => &["Idols"],
        _ => &[],
    }
}

pub(crate) fn static_group_types(
    game: GameVersion,
    group: &str,
    normalized_name: &str,
) -> Option<&'static [&'static str]> {
    Some(match (game, group) {
        (_, "Currency") | (GameVersion::Poe1, "Catalysts" | "Keepers") => &["Currency"],
        (GameVersion::Poe1, "Cards") => &["DivinationCard"],
        (GameVersion::Poe1, "DeliriumOrbs") => &["DeliriumOrb"],
        (GameVersion::Poe1, "Essences") => &["Essence"],
        (GameVersion::Poe1, "Oils") => &["Oil"],
        (GameVersion::Poe1, "Delve") if normalized_name.contains("resonator") => {
            &["Resonator", "Fossil"]
        }
        (GameVersion::Poe1, "Delve") => &["Fossil", "Resonator"],
        (GameVersion::Poe1, "Ancestor") if normalized_name.starts_with("omen of ") => {
            &["Omen", "Tattoo"]
        }
        (GameVersion::Poe1, "Ancestor") => &["Tattoo", "Omen"],
        (GameVersion::Poe1, "Runegrafts") => &["Runegraft"],
        (GameVersion::Poe1, "EnshroudingCrystals") => &["EnshroudingCrystal"],
        (GameVersion::Poe1, "Expedition") => &["Artifact"],
        (GameVersion::Poe1, "Fragments") => match preferred_types(game, normalized_name) {
            ["Thread"] => &["Thread", "ExchangeFragment", "Fragment"],
            ["Astrolabe"] => &["Astrolabe", "ExchangeFragment", "Fragment"],
            ["AllflameEmber"] => &["AllflameEmber", "ExchangeFragment", "Fragment"],
            ["Invitation"] => &["Invitation", "ExchangeFragment", "Fragment"],
            ["Fragment", "ExchangeFragment"] => &[
                "Fragment",
                "ExchangeFragment",
                "Thread",
                "Astrolabe",
                "AllflameEmber",
                "Invitation",
            ],
            _ if normalized_name.contains("invitation") => {
                &["Invitation", "ExchangeFragment", "Fragment"]
            }
            _ => &[
                "ExchangeFragment",
                "Fragment",
                "Thread",
                "Astrolabe",
                "AllflameEmber",
                "Invitation",
            ],
        },
        (GameVersion::Poe2, "Fragments") => &["Fragments"],
        (GameVersion::Poe2, "Verisium") => &["Verisium"],
        (GameVersion::Poe2, "Runes") => &["Runes", "SoulCores"],
        (GameVersion::Poe2, "Expedition") => &["Expedition", "Idols", "Runes"],
        (GameVersion::Poe2, "Vaal") => &["Currency", "SoulCores"],
        (GameVersion::Poe2, "Delirium") if normalized_name == "simulacrum" => {
            &["Fragments", "Delirium"]
        }
        (GameVersion::Poe2, "Delirium") => &["Delirium", "Fragments"],
        (GameVersion::Poe2, "Breach") => &["Breach"],
        (GameVersion::Poe2, "Ritual") => &["Ritual", "Fragments", "Idols", "SoulCores"],
        (GameVersion::Poe2, "Abyss") => &["Abyss"],
        (GameVersion::Poe2, "Essences") => &["Essences"],
        (GameVersion::Poe2, "UncutGems") => &["UncutGems"],
        (GameVersion::Poe2, "LineageSupportGems") => &["LineageSupportGems"],
        _ => return None,
    })
}

pub(crate) fn unique_types(category: &str) -> &'static [&'static str] {
    match category.split('.').next().unwrap_or_default() {
        "weapon" => &["UniqueWeapon"],
        "armour" => &["UniqueArmour"],
        "accessory" => &["UniqueAccessory"],
        "jewel" => &["UniqueJewel"],
        "flask" => &["UniqueFlask"],
        "map" => &["UniqueMap"],
        _ => UNIQUE_TYPES,
    }
}

pub(crate) fn poe2_unique_types(category: &str) -> &'static [&'static str] {
    match category.split('.').next().unwrap_or_default() {
        "weapon" => &["UniqueWeapons"],
        "armour" => &["UniqueArmours"],
        "accessory" => &["UniqueAccessories"],
        "flask" if category == "flask.charm" => &["UniqueCharms"],
        "flask" => &["UniqueFlasks"],
        "jewel" => &["UniqueJewels"],
        "sanctum" => &["UniqueSanctumRelics"],
        "map" if category == "map.tablet" => &["UniqueTablets"],
        _ => &[],
    }
}
