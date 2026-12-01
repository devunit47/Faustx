use super::{Catalog, GameVersion, parse_item_text, supports_reference_price};
use crate::ItemRarity;
use faustx_data::LocalizedText;

#[test]
fn supports_only_items_with_reference_price_categories_or_candidates() {
    use GameVersion::{Poe1, Poe2};

    let catalog = Catalog::default();
    for (game, header, expected) in [
        (Poe1, "Unique\nHeadhunter\nLeather Belt", true),
        (Poe1, "Rare\nDoom Cord\nLeather Belt", false),
        (Poe1, "Magic\nStout Leather Belt", false),
        (Poe1, "Divination Card\nThe Doctor", true),
        (Poe1, "Gem\nFireball", true),
        (Poe1, "Normal\nFragment of the Phoenix", true),
        (Poe1, "Normal\nLeather Belt", false),
        (Poe1, "Currency\nChaos Orb", true),
        (Poe2, "Unique\nIngenuity\nUtility Belt", false),
        (Poe2, "Unique\nUtility Belt\n--------\nUnidentified", true),
        (Poe2, "Rare\nDoom Cord\nUtility Belt", false),
        (Poe2, "Gem\nFireball", true),
        (Poe2, "Normal\nIron Rune", true),
        (Poe2, "Currency\nExalted Orb", true),
    ] {
        let item = parse_item_text(&format!("Rarity: {header}"), &catalog, Some(game)).unwrap();
        assert_eq!(
            supports_reference_price(&item),
            expected,
            "{game:?} {header}"
        );
    }
}

#[test]
fn preferred_categories_use_the_english_name_with_a_fallback() {
    let mut item = parse_item_text(
        "Rarity: Normal\n不死鳥のフラグメント",
        &Catalog::default(),
        Some(GameVersion::Poe1),
    )
    .unwrap();
    item.rarity = ItemRarity::Unknown;
    assert!(!supports_reference_price(&item));
    item.localized_name = Some(LocalizedText::new(&item.name, "Fragment of the Phoenix"));
    assert!(supports_reference_price(&item));
    item.localized_name.as_mut().unwrap().en.clear();
    item.name = "Fragment of the Phoenix".into();
    assert!(supports_reference_price(&item));
}
