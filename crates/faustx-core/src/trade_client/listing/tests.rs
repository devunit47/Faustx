use super::*;
use crate::trade_client::{Envelope, summarize_listings, unique_seller_listings};

fn modifier(text: &str, tier: Option<&str>) -> ListingMod {
    ListingMod {
        text: text.into(),
        tier: tier.map(str::to_owned),
        style: ListingModStyle::Normal,
    }
}

#[test]
fn fetch_preserves_inline_fractured_and_crafted_mod_styles() {
    let listing = fetched_item(&serde_json::json!({
        "name": "Fractured Test",
        "fractured": true,
        "explicitMods": [
            {
                "description": "命中力 +18",
                "flags": {"fractured": true},
                "domain": "fractured",
                "mods": [{"tier": "S0"}]
            },
            {
                "description": "+42 to maximum Life",
                "domain": "explicit",
                "mods": [{"tier": "P1"}]
            },
            {
                "description": "+18% to Cold Resistance",
                "flags": {"crafted": true},
                "domain": "crafted"
            }
        ]
    }));
    let details = listing.item_details.as_ref().unwrap();
    assert_eq!(
        details.explicit_mods,
        vec![
            ListingMod {
                text: "命中力 +18".into(),
                tier: Some("S0".into()),
                style: ListingModStyle::Fractured,
            },
            ListingMod {
                text: "+42 to maximum Life".into(),
                tier: Some("P1".into()),
                style: ListingModStyle::Normal,
            },
            ListingMod {
                text: "+18% to Cold Resistance".into(),
                tier: None,
                style: ListingModStyle::Crafted,
            },
        ]
    );
    let round_trip: PriceListing =
        serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
    assert_eq!(round_trip, listing);
}

fn fetched_item(item: &Value) -> PriceListing {
    let response = serde_json::json!({
        "result": [{
            "id": "listing",
            "listing": {
                "price": {"amount": 1, "currency": "chaos"},
                "account": {"online": false}
            },
            "item": item
        }]
    });
    let mut response: Envelope<Option<FetchedListing>> = serde_json::from_value(response).unwrap();
    response.result.pop().unwrap().unwrap().priced().unwrap()
}

#[test]
fn fetch_extracts_item_flags_and_all_mod_groups() {
    let listing = fetched_item(&serde_json::json!({
        "name": "Test Item", "ilvl": 84,
        "corrupted": true, "mirrored": true, "fractured": true,
        "synthesised": true, "split": true, "unidentified": true,
        "enchantMods": ["enchant"],
        "implicitMods": ["implicit"],
        "fracturedMods": ["fractured"],
        "runeMods": ["rune"],
        "explicitMods": ["+42 to maximum Life", "+19% to Fire Resistance"],
        "craftedMods": ["crafted"],
        "veiledMods": ["veiled"],
        "utilityMods": ["utility"],
        "desecratedMods": ["desecrated"]
    }));
    assert_eq!(listing.item_name, "Test Item");
    assert_eq!(listing.item_level, Some(84));
    let expected = ListingItemDetails {
        name: Some("Test Item".into()),
        corrupted: true,
        mirrored: true,
        fractured: true,
        synthesised: true,
        split: true,
        unidentified: true,
        enchant_mods: vec![modifier("enchant", None)],
        implicit_mods: vec![modifier("implicit", None)],
        fractured_mods: vec![modifier("fractured", None)],
        rune_mods: vec![modifier("rune", None)],
        explicit_mods: vec![
            modifier("+42 to maximum Life", None),
            modifier("+19% to Fire Resistance", None),
        ],
        crafted_mods: vec![modifier("crafted", None)],
        veiled_mods: vec![modifier("veiled", None)],
        utility_mods: vec![modifier("utility", None)],
        desecrated_mods: vec![modifier("desecrated", None)],
        ..ListingItemDetails::default()
    };
    assert!(!expected.is_empty());
    assert_eq!(listing.item_details.as_ref(), Some(&expected));
    let restored: PriceListing =
        serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
    assert_eq!(restored, listing);
}

#[test]
fn fetch_omits_empty_details_and_handles_null_fields() {
    assert!(ListingItemDetails::default().is_empty());
    for item in [
        serde_json::json!({}),
        serde_json::json!({
            "identified": true,
            "corrupted": null, "mirrored": null, "fractured": null,
            "synthesised": null, "split": null, "unidentified": null,
            "implicitMods": null, "explicitMods": []
        }),
    ] {
        let listing = fetched_item(&item);
        assert_eq!(listing.item_details, None);
        assert!(
            serde_json::to_value(listing)
                .unwrap()
                .get("item_details")
                .is_none()
        );
    }
}

#[test]
fn fetch_supports_identified_and_duplicated_item_flags() {
    let listing = fetched_item(&serde_json::json!({"identified": false, "duplicated": true}));
    assert_eq!(
        listing.item_details,
        Some(ListingItemDetails {
            unidentified: true,
            mirrored: true,
            ..ListingItemDetails::default()
        })
    );
}

#[test]
fn fetch_reads_experience_from_property_type_31() {
    for (name, value) in [
        ("Stored Experience", "4,123,456,789"),
        ("蓄積経験値", "4 123 456 789"),
        ("", "4.123.456.789"),
    ] {
        let listing = fetched_item(&serde_json::json!({
            "typeLine": "Facetor's Lens",
            "properties": [
                {"type": 6, "name": "Stored Experience", "values": [["999", 0]]},
                {"type": 31, "name": name, "values": [[value, 0]]}
            ]
        }));
        assert_eq!(
            listing.item_details.unwrap().stored_experience(),
            Some(4_123_456_789)
        );
    }
    let listing = fetched_item(&serde_json::json!({
        "properties": [{"type": 31, "values": [["18446744073709551616", 0]]}]
    }));
    assert_eq!(listing.item_details.unwrap().stored_experience(), None);
}

#[test]
fn fetch_parses_item_card_fields_from_structured_trade_response() {
    let listing = fetched_item(&serde_json::json!({
        "frameType": 2,
        "name": "Doom Grip",
        "typeLine": "Wrapped Mitts",
        "note": "~b/o 1 chaos",
        "ilvl": 73,
        "properties": [
            {"name": "[EnergyShield|Energy Shield]", "values": [["7", 1]], "displayMode": 0},
            {"name": "Quality: {0}", "values": [["+20%", 1]], "displayMode": 3},
            {"name": "Armour", "values": [], "displayMode": 0}
        ],
        "requirements": [{"name": "Level", "values": [["16", 0]], "displayMode": 0}],
        "enchantMods": [
            {"description": "Trigger [EnchantmentOfFlamesOnHit::1|Word of Flames] on Hit", "domain": "enchant"}
        ],
        "implicitMods": [
            {"description": "Gain 2 Life per Enemy Hit with [Attack|Attacks]", "domain": "implicit"},
            {"description": "16% increased [Melee] [Strike] Range with this weapon", "domain": "implicit"}
        ],
        "explicitMods": [
            {"description": "31% increased [Physical] Damage", "domain": "explicit", "mods": [{"tier": "P4"}]},
            {"description": "+19% to [Resistances|Fire Resistance]", "mods": [null, {"tier": "S1"}]},
            "+42 to maximum Life",
            {"unexpected": 123}
        ],
        "extended": {"base_defence_percentile": 6, "ar": 15, "ev": 37, "es": 8, "dps": 24.5}
    }));
    assert_eq!(listing.seller_status, SellerStatus::Offline);
    let details = listing
        .item_details
        .as_ref()
        .expect("structured mods parsed");
    assert_eq!(details.frame_type, Some(2));
    assert_eq!(details.name.as_deref(), Some("Doom Grip"));
    assert_eq!(details.type_line.as_deref(), Some("Wrapped Mitts"));
    assert_eq!(details.note.as_deref(), Some("~b/o 1 chaos"));
    assert_eq!(listing.item_level, Some(73));
    assert_eq!(
        details.properties,
        [
            ListingProperty {
                name: "Energy Shield".into(),
                values: vec![("7".into(), 1)],
                display_mode: 0,
                type_id: None,
            },
            ListingProperty {
                name: "Quality: {0}".into(),
                values: vec![("+20%".into(), 1)],
                display_mode: 3,
                type_id: None,
            },
        ]
    );
    assert_eq!(
        details.requirements,
        [ListingProperty {
            name: "Level".into(),
            values: vec![("16".into(), 0)],
            display_mode: 0,
            type_id: None,
        }]
    );
    assert_eq!(
        details.extended,
        Some(ListingExtended {
            base_defence_percentile: Some(6),
            ar: Some(15),
            ev: Some(37),
            es: Some(8),
            dps: Some(24.5),
            ..ListingExtended::default()
        })
    );
    assert_eq!(
        details.enchant_mods,
        vec![modifier("Trigger Word of Flames on Hit", None)]
    );
    assert_eq!(
        details.implicit_mods,
        vec![
            modifier("Gain 2 Life per Enemy Hit with Attacks", None),
            modifier("16% increased Melee Strike Range with this weapon", None),
        ]
    );
    assert_eq!(
        details.explicit_mods,
        vec![
            modifier("31% increased Physical Damage", Some("P4")),
            modifier("+19% to Fire Resistance", Some("S1")),
            modifier("+42 to maximum Life", None),
        ]
    );
    let restored: PriceListing =
        serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
    assert_eq!(restored, listing);
}

#[test]
fn fetch_strips_japanese_poe2_markup_from_card_properties_and_mods() {
    let listing = fetched_item(&serde_json::json!({
        "typeLine": "クロスボウ",
        "properties": [
            {"name": "", "values": [["[Crossbow|クロスボウ]", 0]], "displayMode": 0},
            {"name": "[Physical|物理]ダメージ", "values": [["20-30", 1]], "displayMode": 0}
        ],
        "explicitMods": [
            {"description": "[Physical|物理]ダメージが193%増加する", "mods": [{"tier": "P1"}]}
        ]
    }));
    let details = listing.item_details.unwrap();
    assert_eq!(details.properties[0].values, [("クロスボウ".into(), 0)]);
    assert_eq!(details.properties[1].name, "物理ダメージ");
    assert_eq!(
        details.explicit_mods,
        [modifier("物理ダメージが193%増加する", Some("P1"))]
    );
}

#[test]
fn saved_v1_listing_details_accept_and_preserve_plain_mod_strings() {
    let old = serde_json::json!({
        "id": "old", "amount": 1, "currency": "chaos", "item_name": "Test Item",
        "item_details": {"explicit_mods": ["+42 to maximum Life"]}
    });
    let listing: PriceListing = serde_json::from_value(old).unwrap();
    assert_eq!(
        listing.item_details,
        Some(ListingItemDetails {
            explicit_mods: vec![modifier("+42 to maximum Life", None)],
            ..ListingItemDetails::default()
        })
    );
    let saved = serde_json::to_value(listing).unwrap();
    assert_eq!(
        saved["item_details"]["explicit_mods"],
        serde_json::json!(["+42 to maximum Life"])
    );
    assert!(saved["item_details"].get("properties").is_none());
    assert!(saved["item_details"].get("frame_type").is_none());
    assert!(saved["item_details"].get("extended").is_none());
}

#[test]
fn malformed_item_card_fields_do_not_discard_valid_fields_or_break_fetch() {
    let listing = fetched_item(&serde_json::json!({
        "frameType": "rare",
        "name": false,
        "typeLine": "Wrapped Mitts",
        "note": [],
        "ilvl": "",
        "identified": "yes",
        "corrupted": 1,
        "properties": [
            null,
            {"name": "Armour", "values": 1},
            {"name": "{0} and {1}", "values": [false, ["37", "bad"]], "displayMode": 3}
        ],
        "requirements": {},
        "implicitMods": false,
        "explicitMods": [null, 9, {"description": "Useful", "mods": "bad"}],
        "extended": {"ar": "bad", "ev": 37, "es": null}
    }));
    assert_eq!(listing.item_name, "Wrapped Mitts");
    assert!(listing.item_level.is_none());
    let details = listing.item_details.unwrap();
    assert!(details.frame_type.is_none());
    assert!(details.note.is_none());
    assert!(!details.corrupted);
    assert_eq!(details.requirements, []);
    assert_eq!(details.implicit_mods, []);
    assert_eq!(details.explicit_mods, [modifier("Useful", None)]);
    assert_eq!(
        details.properties,
        [ListingProperty {
            name: "{0} and {1}".into(),
            values: vec![(String::new(), 0), ("37".into(), 0)],
            display_mode: 3,
            type_id: None,
        }]
    );
    assert_eq!(
        details.extended,
        Some(ListingExtended {
            ev: Some(37),
            ..ListingExtended::default()
        })
    );
    for extended in [
        Value::Null,
        serde_json::json!(false),
        serde_json::json!({"dps": "bad"}),
    ] {
        assert!(
            fetched_item(&serde_json::json!({"extended": extended}))
                .item_details
                .is_none()
        );
    }
}

#[test]
fn fetch_keeps_localized_purchase_whispers_verbatim() {
    for whisper in [
        "@Seller Hi, I would like to buy your item.",
        "@出品者 アイテムを購入したいです。",
    ] {
        let response = serde_json::json!({
            "id": "listing",
            "listing": {"price": {"amount": 1, "currency": "chaos"}, "whisper": whisper}
        });
        let listing = serde_json::from_value::<FetchedListing>(response)
            .unwrap()
            .priced()
            .unwrap();
        assert_eq!(listing.purchase_whisper(), Some(whisper));
    }
    for whisper in [Value::Null, Value::Bool(false), Value::String(" ".into())] {
        let response = serde_json::json!({
            "id": "listing",
            "listing": {"price": {"amount": 1, "currency": "chaos"}, "whisper": whisper}
        });
        let listing = serde_json::from_value::<FetchedListing>(response)
            .unwrap()
            .priced()
            .unwrap();
        assert!(listing.purchase_whisper().is_none());
    }
}

#[test]
fn detects_instant_buyout_from_fee_or_hideout_token() {
    for (fee, token, expected) in [
        (serde_json::json!(16069), None, true),
        (Value::Null, Some("example-token"), true),
        (Value::Null, Some(""), false),
        (Value::Null, None, false),
    ] {
        let entry = serde_json::json!({
            "id": "listing",
            "listing": {
                "method": "psapi",
                "fee": fee,
                "hideout_token": token,
                "price": {"amount": 1, "currency": "chaos"},
                "account": {"online": null}
            },
            "item": {}
        });
        let listing = serde_json::from_value::<FetchedListing>(entry)
            .unwrap()
            .priced()
            .unwrap();
        assert_eq!(listing.instant_buyout, expected);
        assert_eq!(listing.seller_status, SellerStatus::Offline);
    }
}

#[test]
fn parses_seller_status_and_only_unpriced_items_in_priced_tabs() {
    for (account, stash, note, expected_status, expected_tab_price) in [
        (
            serde_json::json!({"online":{"status":"aFk"}}),
            "~price 15 chaos",
            None,
            SellerStatus::Afk,
            true,
        ),
        (
            serde_json::json!({"online":{}}),
            "~b/o 2 divine",
            Some(""),
            SellerStatus::Online,
            true,
        ),
        (
            serde_json::json!({"online":{"status":"dnd"}}),
            "~price 5 chaos",
            Some("~price 10 chaos"),
            SellerStatus::Online,
            false,
        ),
        (
            serde_json::json!({"online":null}),
            "Public",
            None,
            SellerStatus::Offline,
            false,
        ),
        (
            serde_json::json!({"name":"Seller"}),
            "~price",
            None,
            SellerStatus::Offline,
            false,
        ),
        (
            Value::Null,
            "~b/o 2 chaos",
            Some(" "),
            SellerStatus::Unknown,
            true,
        ),
    ] {
        let mut entry = serde_json::json!({
            "id":"listing","listing":{"price":{"amount":1.0,"currency":"chaos"},"stash":{"name":stash}},
            "item":{}
        });
        if !account.is_null() {
            entry["listing"]["account"] = account;
        }
        if let Some(note) = note {
            entry["item"]["note"] = serde_json::json!(note);
        }
        let priced = serde_json::from_value::<FetchedListing>(entry)
            .unwrap()
            .priced()
            .unwrap();
        assert_eq!(priced.seller_status, expected_status);
        assert_eq!(priced.tab_wide_price, expected_tab_price);
    }
    let legacy: PriceListing = serde_json::from_value(serde_json::json!({
        "id":"legacy", "amount":1, "currency":"chaos", "item_name":"Base"
    }))
    .unwrap();
    assert_eq!(legacy.seller_status, SellerStatus::Unknown);
    assert!(!legacy.tab_wide_price);
    assert!(!legacy.instant_buyout);
    assert_eq!(legacy.item_details, None);
}

#[test]
fn deduplicates_by_seller_and_recalculates_each_currency_summary() {
    let listings: Vec<_> = [
        (1, "chaos", Some("Seller#1234")),
        (2, "chaos", Some("SELLER#1234")),
        (2, "divine", Some("seller#1234")),
        (6, "chaos", None),
        (9, "chaos", Some("")),
        (12, "chaos", Some("")),
        (3, "divine", Some("Other#5678")),
    ]
    .into_iter()
    .enumerate()
    .map(|(id, (amount, currency, account_name))| PriceListing {
        id: id.to_string(),
        amount: f64::from(amount),
        currency: currency.to_owned(),
        account_name: account_name.map(str::to_owned),
        indexed_at: None,
        item_name: String::new(),
        item_level: None,
        seller_status: SellerStatus::Unknown,
        tab_wide_price: false,
        instant_buyout: false,
        whisper: None,
        item_details: None,
    })
    .collect();
    let unique: Vec<_> = unique_seller_listings(&listings).collect();
    assert_eq!(
        unique
            .iter()
            .map(|listing| listing.id.as_str())
            .collect::<Vec<_>>(),
        ["0", "3", "4", "5", "6"]
    );
    for (summary, count, chaos, divine) in [
        (
            summarize_listings(&listings),
            7,
            (5, 1.0, 6.0),
            (2, 2.0, 2.5),
        ),
        (summarize_listings(unique), 5, (4, 1.0, 7.5), (1, 3.0, 3.0)),
    ] {
        assert_eq!(summary.count, count);
        for (currency, (count, min, median)) in [("chaos", chaos), ("divine", divine)] {
            let prices = &summary.by_currency[currency];
            assert_eq!(prices.count, count);
            assert!((prices.minimum - min).abs() < f64::EPSILON);
            assert!((prices.median - median).abs() < f64::EPSILON);
        }
    }
}
