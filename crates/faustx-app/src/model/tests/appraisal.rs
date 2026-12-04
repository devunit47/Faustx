use faustx_core::{
    CoreService, GameVersion, ItemRarity, Locale, PseudoStat, RangeFilter, ReferenceError,
    ReferencePriceResult, StatKind, TradeRarity, VisceraGrade,
};
use faustx_data::Catalog;

use super::{ITEM, empty_result, ready_model};
use crate::{
    model::{ClipboardLoad, ModBounds, ModRow},
    worker::{Event, Job, JobError, Output, PricesOutput, TradeWait},
};

#[test]
fn viscera_hotkey_uses_exact_implicit_bounds_and_keeps_grade_for_more_results() {
    use faustx_data::{LocalizedText, StatEntry};

    const ID: &str = "implicit.stat_3374165039";
    let mut catalog = Catalog::builtin_seed();
    catalog.stats.push(StatEntry {
        game: GameVersion::Poe1,
        stat_id: ID.into(),
        template: LocalizedText::new(
            "トーテム設置スピードが#%増加する",
            "#% increased Totem Placement Speed",
        ),
        kind: StatKind::Implicit,
        local_categories: vec![],
    });
    let dictionary = CoreService::new(catalog).dictionary();
    for (text, locale, base, title, grade) in [
        (
            "アイテムクラス: 臓器\n彫刻された臀部 (低級)\n--------\n足\n--------\n\
             { 暗黙モッド }\nトーテム設置スピードが13(10-15)%増加する",
            Locale::Ja,
            "彫刻された臀部",
            "彫刻された臀部 (低級)",
            VisceraGrade::Lesser,
        ),
        (
            "Item Class: Viscera\nGreater Carved Haunch\n--------\nLower Limb\n--------\n\
             13(10-15)% increased Totem Placement Speed",
            Locale::En,
            "Carved Haunch",
            "Greater Carved Haunch",
            VisceraGrade::Greater,
        ),
    ] {
        let (mut model, jobs) = ready_model();
        model.dictionary = Some(dictionary.clone());
        model.locale = locale;
        model.settings.saved_mod_margin = 20;
        model.settings.auto_select_key_mods = false;
        assert_eq!(
            model.parse_clipboard(text.into(), None, true),
            ClipboardLoad::New
        );
        let item = model.item.as_ref().unwrap();
        assert_eq!(item.item.source_locale, locale);
        assert_eq!(item.margin, 0);
        assert_eq!(item.mods, [true]);
        assert_eq!(
            item.bounds(ModRow::Modifier(0)),
            ModBounds {
                min: Some(13.),
                max: Some(13.)
            },
        );
        let Job::Prices(search, _, id) = jobs.try_recv().unwrap() else {
            unreachable!("expected a Viscera price check");
        };
        assert_eq!(search.title, title);
        assert_eq!(search.query.category.as_deref(), Some("viscera.leg"));
        assert_eq!(search.query.base_type.as_deref(), Some(base));
        assert_eq!(search.query.viscera_grade, Some(grade));
        let [stat] = search.query.stats.as_slice() else {
            unreachable!("expected the exact Viscera implicit");
        };
        assert_eq!(stat.stat_id, ID);
        assert_eq!((stat.min, stat.max), (Some(13.), Some(13.)));

        let mut prices = empty_result();
        prices.remaining_ids = vec!["next".into()];
        model.receive(Event::TradeComplete(
            id,
            Ok(Output::Prices(Box::new(PricesOutput {
                search,
                prices,
                history: vec![],
                listing_market: crate::worker::ListingMarket::default(),
                history_warning: None,
            }))),
        ));
        model.fetch_more_prices();
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::FetchMorePrices { viscera_grade: Some(value), .. }) if value == grade
        ));
        model.update_trade_filters(|_| {});
        assert_eq!(model.settings.saved_mod_margin, 20);
    }
}

#[test]
fn reports_hotkey_copy_failure_and_recognized_item_parse_errors() {
    let (mut model, _) = ready_model();
    let game = Some(GameVersion::Poe1);
    assert_eq!(
        model.apply_hotkey_copy(Ok(None), game),
        ClipboardLoad::Ignored
    );
    assert!(model.status.text(Locale::En).contains("Manual Copy"));
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some("Rarity: Rare".into())), game),
        ClipboardLoad::Ignored
    );
    assert!(model.status.text(Locale::En).contains("missing item name"));
}

#[test]
fn hotkey_searches_confirmed_items_and_maps_once() {
    for (copy, game) in [
        (
            "Rarity: Unique\nHeadhunter\nLeather Belt\n--------\n+80 to maximum Life",
            GameVersion::Poe1,
        ),
        (
            "Item Class: Divination Cards\nRarity: Divination Card\nThe Doctor",
            GameVersion::Poe1,
        ),
        (
            "Item Class: Skill Gems\nRarity: Gem\nFireball",
            GameVersion::Poe1,
        ),
        (
            "Item Class: Maps\nRarity: Rare\nGrim Coast\nBeach Map\n--------\n+80 to maximum Life",
            GameVersion::Poe1,
        ),
        (
            "Item Class: Waystones\nRarity: Rare\nGrim Trail\nWaystone (Tier 12)\n--------\nWaystone Tier: 12\n--------\n+80 to maximum Life",
            GameVersion::Poe2,
        ),
    ] {
        let (mut model, jobs) = ready_model();
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(copy.into())), Some(game)),
            ClipboardLoad::New
        );
        let Job::Prices(search, _, id) = jobs.try_recv().unwrap() else {
            unreachable!("expected Trade before a reference lookup");
        };
        assert_eq!(search.query.game, game);
        let waystone = copy.starts_with("Item Class: Waystones");
        if waystone {
            assert_eq!(search.query.category.as_deref(), Some("map.waystone"));
            assert!(search.query.item_identity.is_none());
            assert!(search.query.base_type.is_none());
            assert_eq!(
                search.query.map_filters.tier,
                RangeFilter {
                    min: Some(12.0),
                    max: Some(12.0),
                }
            );
            assert_eq!(search.query.stats.len(), 1);
            assert_eq!(search.query.stats[0].stat_id, PseudoStat::MAP_AFFIX_COUNT);
        }
        let item = model.item.as_ref().unwrap();
        let expects_reference = item.item.rarity != ItemRarity::Rare;
        if copy.contains("maximum Life") {
            assert!(
                item.item
                    .modifiers
                    .iter()
                    .any(faustx_core::ParsedModifier::is_matched)
            );
        }
        assert_eq!(
            item.rows().filter(|&row| item.row_selected(row)).count(),
            usize::from(waystone)
        );
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(copy.replace('\n', "\r\n"))), Some(game)),
            ClipboardLoad::Same
        );
        assert!(jobs.try_recv().is_err());
        model.receive(Event::TradeComplete(
            id,
            Ok(Output::Prices(Box::new(PricesOutput {
                search,
                prices: empty_result(),
                history: vec![],
                listing_market: crate::worker::ListingMarket::default(),
                history_warning: None,
            }))),
        ));
        assert!(model.prices.is_some());
        if expects_reference {
            assert!(
                matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: false })
                    if market.game == game && item.raw_text == copy)
            );
            let trade_status = model.status.ja.clone();
            model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
                ReferenceError::Unavailable,
            )))));
            assert!(model.prices.is_some());
            assert!(model.reference_price.is_none());
            assert_eq!(model.status.ja, trade_status);
        }
        assert!(jobs.try_recv().is_err());
    }
}

#[test]
fn currency_reads_reference_price_and_allows_manual_trade_search() {
    let copy = "Rarity: Currency\nChaos Orb";
    for automatic in [true, false] {
        let (mut model, jobs) = ready_model();
        if automatic {
            model.defer_trade_searches(TradeWait::site(60));
            assert_eq!(
                model.apply_hotkey_copy(Ok(Some(copy.into())), None),
                ClipboardLoad::New
            );
        } else {
            model.settings.auto_search_on_hotkey = false;
            model.load_manual_clipboard(Ok(Some(copy.into())));
        }
        assert!(
            matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: false })
                if market == model.market && item.raw_text == copy)
        );
        assert!(jobs.try_recv().is_err());
        model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
            ReferenceError::Unavailable,
        )))));
        assert!(model.reference_price.is_none());
        model.trade_retry = None;
        model.search_prices();
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(search, _, _))
                if search.title == "カオスオーブ / Chaos Orb"));
    }
}

#[test]
fn normal_hotkey_searches_only_with_usable_filters() {
    use faustx_data::{ItemEntry, ItemKind, LocalizedText, StatEntry};
    let mut catalog = Catalog::builtin_seed();
    catalog.items.push(ItemEntry {
        game: GameVersion::Poe1,
        id: "Medium Cluster Jewel".into(),
        kind: ItemKind::BaseType,
        category: "jewel".into(),
        name: LocalizedText::new("ミディアムクラスタージュエル", "Medium Cluster Jewel"),
        base_type: None,
        aliases: vec![],
        discriminator: None,
        trade_type: None,
    });
    catalog.stats.push(StatEntry {
        game: GameVersion::Poe1,
        stat_id: "enchant.stat_3086156145".into(),
        template: LocalizedText::new("パッシブスキルを#個追加する", "Adds # Passive Skills"),
        kind: StatKind::Enchant,
        local_categories: vec![],
    });
    let dictionary = CoreService::new(catalog).dictionary();
    let text = "アイテムクラス: ジュエル\nレアリティ: ノーマル\nミディアムクラスタージュエル\n\n--------\nアイテムレベル: 72\n\n--------\nパッシブスキルを4個追加する (enchant)\n(追加されたパッシブスキルは他のジュエルの範囲内にあるとみなされることはない) (enchant)\n(追加されたパッシブスキルは別途明記されない限り通常パッシブである) (enchant)\nジュエルソケット1個がパッシブスキルに追加される (enchant)\n追加される通常パッシブスキルは付与: フラスコによるライフ回復量が10%増加する (enchant)\n追加される通常パッシブスキルは付与: フラスコによるマナ回復量が10%増加する (enchant)\n(特殊パッシブ、マスタリー、キーストーン、ジュエルソケット以外のパッシブスキルを通常パッシブという) (enchant)\n\n--------\nパッシブツリーで割り当てられたラージ、ミディアムジュエルソケットにはめる。追加されたパッシブは他の半径を持つジュエルと相互作用しない。右クリックしてソケットから取り外すことができる。";

    let (mut model, jobs) = ready_model();
    model.dictionary = Some(dictionary.clone());
    model.settings.auto_search_rare_on_hotkey = false;
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(text.into())), Some(GameVersion::Poe1)),
        ClipboardLoad::New
    );
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected prices");
    };
    assert_eq!(search.query.rarity, Some(TradeRarity::NonUnique));
    assert_eq!(
        search.query.item_identity.as_deref(),
        Some("Medium Cluster Jewel")
    );

    let (mut model, jobs) = ready_model();
    model.dictionary = Some(dictionary);
    model.settings.auto_search_on_hotkey = false;
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(text.into())), Some(GameVersion::Poe1)),
        ClipboardLoad::New
    );
    assert!(jobs.try_recv().is_err());

    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.apply_hotkey_copy(
            Ok(Some("Rarity: Normal\nUncatalogued Ring".into())),
            Some(GameVersion::Poe1),
        ),
        ClipboardLoad::New
    );
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Prices(search, _, _)) if search.query.base_type.as_deref() == Some("Uncatalogued Ring")
    ));

    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.apply_hotkey_copy(
            Ok(Some("レアリティ: ノーマル\n未知の指輪".into())),
            Some(GameVersion::Poe1),
        ),
        ClipboardLoad::New
    );
    assert!(jobs.try_recv().is_err());
}

#[test]
fn rare_hotkey_submits_the_default_pseudo_query_once() {
    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), Some(GameVersion::Poe1)),
        ClipboardLoad::New
    );
    let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("expected a price search");
    };
    assert_eq!(search.query.stats.len(), 1);
    assert_eq!(search.query.stats[0].stat_id, "pseudo.pseudo_total_life");
    assert_eq!(search.query.stats[0].min, Some(90.0));
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
        ClipboardLoad::Same
    );
    assert!(jobs.try_recv().is_err());
}

#[test]
fn manual_copy_disabled_auto_search_and_rate_limit_skip_the_worker() {
    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::New
    );
    assert!(
        model
            .item
            .as_ref()
            .unwrap()
            .pseudos
            .iter()
            .any(|&selected| selected)
    );
    model.settings.auto_search_rare_on_hotkey = false;
    model.apply_hotkey_copy(Ok(Some(ITEM.replace("Storm Coil", "Storm Loop"))), None);
    assert!(
        model
            .item
            .as_ref()
            .unwrap()
            .pseudos
            .iter()
            .any(|&selected| selected)
    );
    model.settings.auto_search_on_hotkey = false;
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some("Rarity: Currency\nDivine Orb".into())), None),
        ClipboardLoad::New
    );
    model.settings.auto_search_on_hotkey = true;
    model.settings.auto_search_rare_on_hotkey = true;
    model.defer_trade_searches(TradeWait::site(60));
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
        ClipboardLoad::New
    );
    assert!(jobs.try_recv().is_err());
}

#[test]
fn hotkey_with_selection_disabled_skips_unresolved_and_category_only_queries() {
    let (mut model, jobs) = ready_model();
    model.settings.auto_select_key_mods = false;
    let unknown = "アイテムクラス: ベルト\nレアリティ: マジック\n未知のベルト";
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(unknown.into())), None),
        ClipboardLoad::New
    );
    assert!(jobs.try_recv().is_err());
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
        ClipboardLoad::New
    );
    let selection = model.item.as_ref().unwrap();
    assert!(!selection.scope_base());
    assert_eq!(
        selection.query().category.as_deref(),
        Some("accessory.ring")
    );
    assert!(jobs.try_recv().is_err());
}

#[test]
fn magic_hotkey_can_search_an_unresolved_base_by_key_mods() {
    let (mut model, jobs) = ready_model();
    let text =
        "アイテムクラス: ベルト\nレアリティ: マジック\n未知のベルト\n--------\n最大ライフ +70";
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(text.into())), None),
        ClipboardLoad::New
    );
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(search, _, _)) if
            search.query.rarity == Some(TradeRarity::NonUnique) && search.query.item_identity.is_none()
            && search.query.stats.first().is_some_and(|stat| stat.stat_id == "pseudo.pseudo_total_life")));
}

#[test]
fn continuous_appraisal_keeps_only_the_latest_search_and_stops_on_rate_limit() {
    let (mut model, jobs) = ready_model();
    assert_eq!(
        model.apply_hotkey_copy(Ok(Some(ITEM.into())), None),
        ClipboardLoad::New
    );
    let Job::Prices(search, _, id) = jobs.try_recv().unwrap() else {
        unreachable!("hotkey dispatched a different job");
    };
    model.prices = Some(empty_result());
    model.external_search = Some(search.clone());
    model.reference_price = Some(Err(ReferenceError::Unavailable));
    for name in ["Divine Orb", "Exalted Orb"] {
        assert_eq!(
            model.apply_hotkey_copy(Ok(Some(format!("Rarity: Currency\n{name}"))), None),
            ClipboardLoad::New
        );
    }
    assert_eq!(model.item.as_ref().unwrap().item.name, "Exalted Orb");
    assert!(model.prices.is_none());
    assert!(model.external_search.is_none());
    assert!(model.reference_price.is_none());
    assert!(jobs.try_recv().is_err());
    model.receive(Event::TradeComplete(
        id,
        Ok(Output::Prices(Box::new(PricesOutput {
            search,
            prices: empty_result(),
            history: vec![],
            listing_market: crate::worker::ListingMarket::default(),
            history_warning: None,
        }))),
    ));
    assert!(model.prices.is_none());
    assert!(
        matches!(jobs.try_recv(), Ok(Job::ReferencePrice { item, force_refresh: false, .. }) if item.name == "Exalted Orb")
    );
    model.apply_hotkey_copy(Ok(Some(ITEM.into())), None);
    model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
        ReferenceError::Unavailable,
    )))));
    let Job::Prices(_, _, id) = jobs.try_recv().unwrap() else {
        unreachable!("expected a new price search");
    };
    model.apply_hotkey_copy(Ok(Some(ITEM.replace("Storm Coil", "Storm Ring"))), None);
    model.receive(Event::TradeComplete(
        id,
        Err(JobError::RateLimit(TradeWait::site(60))),
    ));
    model.apply_hotkey_copy(Ok(Some(ITEM.into())), None);
    assert!(jobs.try_recv().is_err());
    assert!(!model.appraisal_requests.trade);
}

#[test]
fn manual_copy_queues_reference_lookup_for_unidentified_unique() {
    let (mut model, jobs) = ready_model();
    let text = "Item Class: Belts\nRarity: Unique\nHeavy Belt\n--------\nUnidentified";
    model.load_manual_clipboard(Ok(Some(text.into())));
    let Job::ReferencePrice {
        market,
        item,
        force_refresh: false,
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("expected reference lookup");
    };
    assert_eq!(market, model.market);
    assert!(item.is_unidentified_unique());
    model.receive(Event::Complete(Ok(Output::ReferencePrice(Ok(
        ReferencePriceResult::Unidentified {
            unidentified_candidates: vec![faustx_core::UnidentifiedCandidate {
                name: faustx_core::LocalizedText::new("候補", "Candidate"),
                price: None,
            }],
        },
    )))));
    assert!(matches!(
        model.reference_price,
        Some(Ok(ReferencePriceResult::Unidentified { .. }))
    ));
}

#[test]
fn discards_reference_price_completion_for_a_previous_item() {
    let (mut model, jobs) = ready_model();
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, false),
        ClipboardLoad::Ignored
    );
    model.search_reference_price();
    let Job::ReferencePrice {
        market,
        item,
        force_refresh: false,
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("reference job");
    };
    assert_eq!(market, model.market);
    assert_eq!(item.raw_text, ITEM);
    assert_ne!(
        model.parse_clipboard(ITEM.replace("Storm Coil", "Storm Ring"), None, false),
        ClipboardLoad::Ignored
    );
    model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
        ReferenceError::Unavailable,
    )))));
    assert!(model.reference_price.is_none());
    model.search_reference_price();
    assert!(matches!(jobs.try_recv(), Ok(Job::ReferencePrice { .. })));
    model.receive(Event::Complete(Ok(Output::ReferencePrice(Err(
        ReferenceError::Unavailable,
    )))));
    assert_eq!(
        model.reference_price,
        Some(Err(ReferenceError::Unavailable))
    );
}

#[test]
fn refresh_reference_price_forces_revalidation_and_keeps_the_displayed_quote() {
    let (mut model, jobs) = ready_model();
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, false),
        ClipboardLoad::Ignored
    );
    let price = serde_json::from_value(serde_json::json!({
        "name": "Storm Coil", "source": "poe_ninja",
        "base_amount": 20.0, "base_currency": "Chaos Orb", "fetched_at_unix_secs": 1000,
    }))
    .unwrap();
    let result = Some(Ok(ReferencePriceResult::Quote(price)));
    model.reference_price.clone_from(&result);

    model.refresh_reference_price();
    assert!(
        matches!(jobs.try_recv(), Ok(Job::ReferencePrice { market, item, force_refresh: true })
            if market == model.market && item.raw_text == ITEM)
    );
    assert_eq!(model.reference_price, result);

    model.receive(Event::Complete(Ok(Output::ReferencePrice(
        result.clone().unwrap(),
    ))));
    model.search_reference_price();
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::ReferencePrice {
            force_refresh: true,
            ..
        })
    ));
    assert_eq!(model.reference_price, result);
}
