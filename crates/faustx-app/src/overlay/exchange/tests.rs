use faustx_core::{
    CoreService, ReferencePrice, ReferenceSource,
    exchange::{PricePoint, PriceTrend},
};
use faustx_data::{GameVersion, Locale};

use super::{
    rates::watched_rates_cooldown,
    registration::{currency_candidates, suggested_currencies},
    trend::{ninja_trend, official_trend},
};
use crate::{
    model::Model,
    overlay::{Overlay, freshness::freshness},
    settings::{MajorCurrency, WatchedCurrencyRate},
    worker::{Event, LocalData},
};

const LATEST: u64 = 100 * 3600;

#[test]
fn watched_rates_only_block_refresh_when_every_rate_is_fresh() {
    let at = |age| {
        freshness(
            LATEST,
            LATEST + 3600 + age,
            Locale::En,
            ReferenceSource::OfficialExchange,
        )
    };
    let fresh = at(3599);
    assert!(watched_rates_cooldown(false, false, Some(&fresh)).is_some());
    assert!(watched_rates_cooldown(false, true, Some(&fresh)).is_none());
    assert!(watched_rates_cooldown(false, false, None).is_none());
    assert!(watched_rates_cooldown(false, false, Some(&at(3600))).is_none());
    assert!(watched_rates_cooldown(false, false, Some(&at(4200))).is_none());
}

fn trend(samples: &[(u64, f64)]) -> PriceTrend {
    PriceTrend {
        currency_id: String::new(),
        quote_currency: "Chaos Orb".into(),
        points: samples
            .iter()
            .map(|&(hours_ago, price)| PricePoint {
                hour_unix_secs: LATEST - 3600 * hours_ago,
                price,
                volume: 1,
            })
            .collect(),
        min_price: 0.0,
        max_price: 0.0,
        latest_price: 0.0,
        change_percent: None,
    }
}

#[test]
fn currency_suggestions_follow_the_game_without_registering_any_pairs() {
    let mut model = Model::new(None, None);
    assert!(suggested_currencies(&model).is_empty());
    model.receive(Event::Ready {
        dictionary: CoreService::default().dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    for (game, other) in [(GameVersion::Poe1, "exalted"), (GameVersion::Poe2, "chaos")] {
        model.switch_game(game);
        let suggestions = suggested_currencies(&model);
        assert_eq!(
            suggestions.iter().map(|entry| entry.id).collect::<Vec<_>>(),
            ["divine", other, "alch", "regal"]
        );
        assert_eq!(model.watched_rates(), []);
    }
}

#[test]
fn empty_search_has_no_candidates_and_uses_localized_placeholder() {
    let mut model = Model::new(None, None);
    model.receive(Event::Ready {
        dictionary: CoreService::default().dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    for query in ["", " \t　"] {
        let (entries, count) = currency_candidates(&model, query);
        assert!(entries.is_empty());
        assert_eq!(count, 0);
    }
    assert!(
        currency_candidates(&model, " divine ")
            .0
            .iter()
            .any(|entry| entry.id == "divine")
    );
    assert_eq!(
        Overlay::watch_currency_placeholder(Locale::Ja),
        "通貨名を入力してください"
    );
    assert_eq!(
        Overlay::watch_currency_placeholder(Locale::En),
        "Enter a currency name"
    );
}

#[test]
fn exchange_items_are_searchable_and_can_be_registered() {
    use faustx_data::{Catalog, TradeData};
    use serde_json::json;

    let orbs = (1..=21)
        .map(|number| {
            json!({
                "id": format!("orb-{number}"),
                "text": format!("Test {number} Delirium Orb"),
            })
        })
        .collect::<Vec<_>>();
    let static_data = json!({"result": [
        {"id": "Cards", "entries": [{"id": "doctor", "text": "The Doctor"}]},
        {"id": "Fragments", "entries": [
            {"id": "thread", "text": "Crimson Thread"},
            {"id": "fragment", "text": "Fragment of the Hydra"}
        ]},
        {"id": "DeliriumOrbs", "entries": orbs},
    ]})
    .to_string();
    let data = TradeData {
        items: r#"{"result":[]}"#,
        stats: r#"{"result":[]}"#,
        static_data: &static_data,
    };
    let mut catalog = Catalog::builtin_seed();
    catalog
        .merge_trade_data(GameVersion::Poe1, data, data)
        .unwrap();
    let mut model = Model::new(None, None);
    model.receive(Event::Ready {
        dictionary: CoreService::new(catalog).dictionary(),
        catalog_file_modified_at: None,
        catalog_syncing: Vec::new(),
        local: LocalData::default(),
        warnings: Vec::new(),
    });
    let (entries, count) = currency_candidates(&model, "Delirium Orb");
    assert_eq!(entries.len(), 20);
    assert_eq!(count, 21);
    for (query, id) in [
        ("The Doctor", "doctor"),
        ("Fragment of the Hydra", "fragment"),
        ("Crimson Thread", "thread"),
        ("Test 21 Delirium Orb", "orb-21"),
    ] {
        let (entries, count) = currency_candidates(&model, query);
        assert_eq!(count, 1);
        assert_eq!(entries[0].id, id);
        let pair = WatchedCurrencyRate {
            from_id: id.into(),
            to: MajorCurrency::Base,
        };
        assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
        assert!(model.watched_rates().contains(&pair));
    }
}

#[test]
fn official_charts_align_hours_and_fall_back_to_base_when_divine_has_gaps() {
    let game = GameVersion::Poe1;
    let mut pair = WatchedCurrencyRate {
        from_id: "mirror".into(),
        to: MajorCurrency::Base,
    };
    let from = trend(&[(24, 2048.0), (23, 128.0), (2, 256.0), (0, 512.0)]);
    let divine = trend(&[(23, 64.0), (1, 32.0), (0, 128.0)]);
    let (base, unit) = official_trend(&pair, game, LATEST, Some(&from), Some(&divine)).unwrap();
    assert_eq!(unit, MajorCurrency::Base);
    let mut expected = vec![None; 24];
    expected[0] = Some(128.0);
    expected[21] = Some(256.0);
    expected[23] = Some(512.0);
    assert_eq!(base.points, expected);

    pair.to = MajorCurrency::Divine;
    let (chart, unit) = official_trend(&pair, game, LATEST, Some(&from), Some(&divine)).unwrap();
    assert_eq!(unit, MajorCurrency::Divine);
    let mut expected = vec![None; 24];
    expected[0] = Some(2.0);
    expected[23] = Some(4.0);
    assert_eq!(chart.points, expected);

    let sparse = trend(&[(1, 32.0), (0, 128.0)]);
    let (fallback, unit) = official_trend(&pair, game, LATEST, Some(&from), Some(&sparse)).unwrap();
    assert_eq!(unit, MajorCurrency::Base);
    assert_eq!(fallback.points, base.points);

    pair.from_id = MajorCurrency::Base.id(game).into();
    let (inverse, unit) = official_trend(&pair, game, LATEST, None, Some(&divine)).unwrap();
    assert_eq!(unit, MajorCurrency::Divine);
    let mut expected = vec![None; 24];
    expected[0] = Some(1.0 / 64.0);
    expected[22] = Some(1.0 / 32.0);
    expected[23] = Some(1.0 / 128.0);
    assert_eq!(inverse.points, expected);
    assert!(official_trend(&pair, game, LATEST, None, Some(&trend(&[(0, 128.0)]))).is_none());
}

#[test]
fn ninja_chart_keeps_the_last_seven_slots_and_requires_two_finite_points() {
    let mut price = ReferencePrice {
        fetched_at_unix_secs: None,
        name: "Mirror".into(),
        source: ReferenceSource::PoeNinja,
        base_amount: 512.0,
        base_currency: "Chaos Orb".into(),
        divine_amount: None,
        change_7d_percent: Some(-5.0),
        trend_currency: Some("Divine Orb".into()),
        listing_count: None,
        icon_url: None,
        sparkline_7d: vec![
            Some(99.0),
            None,
            Some(0.0),
            None,
            Some(f64::NAN),
            None,
            None,
            Some(-5.0),
        ],
        related: Vec::new(),
    };
    assert_eq!(
        ninja_trend(&price).unwrap().points,
        vec![None, Some(0.0), None, None, None, None, Some(-5.0)]
    );
    price.sparkline_7d[7] = None;
    assert!(ninja_trend(&price).is_none());
}
