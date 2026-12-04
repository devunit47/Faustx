use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use faustx_core::{GameVersion, Locale, ReferencePrice, ReferenceSource};

use super::ready_model;
use crate::{
    model::{PendingResult, WatchPairError},
    settings::{MajorCurrency, Settings, WatchedCurrencyRate, game_key},
    worker::{Event, Job, Output, WatchedRatesOutput},
};

#[test]
fn watched_currency_pairs_save_immediately_and_stay_separate_per_game() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, jobs) = ready_model();
    model.data_dir = Some(directory.0.clone());
    let pair = WatchedCurrencyRate {
        from_id: "divine".into(),
        to: MajorCurrency::Base,
    };
    assert_eq!(
        model.add_watched_rate(WatchedCurrencyRate {
            from_id: "chaos".into(),
            to: MajorCurrency::Base
        }),
        Err(WatchPairError::SameCurrency)
    );
    assert_eq!(
        model.add_watched_rate(WatchedCurrencyRate {
            from_id: "divine".into(),
            to: MajorCurrency::Divine
        }),
        Err(WatchPairError::SameCurrency)
    );
    assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
    assert_eq!(
        model.add_watched_rate(pair.clone()),
        Err(WatchPairError::Duplicate)
    );
    assert!(
        matches!(jobs.try_recv(), Ok(Job::WatchedRates { market, currency_ids, force_sync: false })
            if market.game == GameVersion::Poe1 && currency_ids == ["divine".into()].into())
    );
    assert_eq!(
        Settings::load(Some(&directory.0)).0.watched_currency_rates["poe1"].as_slice(),
        std::slice::from_ref(&pair)
    );

    let poe1 = model.market.clone();
    model.switch_game(GameVersion::Poe2);
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::Catalog(GameVersion::Poe2))
    ));
    assert_eq!(model.watched_rates(), []);
    assert_eq!(
        model.add_watched_rate(WatchedCurrencyRate {
            from_id: "exalted".into(),
            to: MajorCurrency::Base
        }),
        Err(WatchPairError::SameCurrency)
    );
    assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
    model.receive(Event::Complete(Ok(Output::WatchedRates(Box::new(
        WatchedRatesOutput {
            market: poe1,
            major_rate: None,
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: BTreeSet::new(),
        },
    )))));
    assert!(
        matches!(jobs.try_recv(), Ok(Job::WatchedRates { market, .. }) if market.game == GameVersion::Poe2)
    );
    model.remove_watched_rate(&pair);
    assert_eq!(model.watched_rates(), []);
    let (saved, warning) = Settings::load(Some(&directory.0));
    assert_eq!(warning, None);
    assert_eq!(saved.watched_currency_rates.len(), 1);
    assert_eq!(
        saved.watched_currency_rates["poe1"].as_slice(),
        std::slice::from_ref(&pair)
    );
    model.switch_game(GameVersion::Poe1);
    assert_eq!(model.watched_rates(), &[pair]);
    Ok(())
}

#[test]
fn market_changes_clear_watched_rates_and_ignore_an_old_result_on_return() {
    use faustx_core::exchange::DIVINE_METADATA;

    let (mut model, jobs) = ready_model();
    let market = model.market.clone();
    model.update_leagues(market.game, ["Current".into()]);
    let price = ReferencePrice {
        name: "Divine Orb".into(),
        source: ReferenceSource::OfficialExchange,
        fetched_at_unix_secs: Some(3_600),
        base_amount: 120.0,
        base_currency: "Chaos Orb".into(),
        divine_amount: Some(1.0),
        change_7d_percent: None,
        listing_count: None,
        icon_url: None,
        trend_currency: None,
        sparkline_7d: Vec::new(),
        related: Vec::new(),
    };
    let trend = faustx_core::exchange::PriceTrend {
        currency_id: DIVINE_METADATA.into(),
        quote_currency: MajorCurrency::Base.metadata_id(market.game).into(),
        points: Vec::new(),
        min_price: 120.0,
        max_price: 120.0,
        latest_price: 120.0,
        change_percent: None,
    };
    let output = || {
        Event::Complete(Ok(Output::WatchedRates(Box::new(WatchedRatesOutput {
            market: market.clone(),
            major_rate: None,
            prices: HashMap::from([("divine".into(), price.clone())]),
            trends: HashMap::from([("divine".into(), trend.clone())]),
            latest_hour: Some(3600),
            observed_leagues: BTreeSet::new(),
        }))))
    };
    model.set_currency_rates_visible(true);
    model
        .add_watched_rate(WatchedCurrencyRate {
            from_id: "divine".into(),
            to: MajorCurrency::Base,
        })
        .unwrap();
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::WatchedRates {
            force_sync: false,
            ..
        })
    ));
    model.receive(output());
    assert_eq!(model.watched_rate_price("divine"), Some(&price));
    assert_eq!(model.watched_rate_trend("divine"), Some(&trend));
    assert_eq!(model.watched_rates_latest_hour(), Some(3600));

    model.refresh_watched_rates();
    assert!(matches!(
        jobs.try_recv(),
        Ok(Job::WatchedRates {
            force_sync: true,
            ..
        })
    ));
    model.select_league("Current".into());
    assert!(model.watched_rate_price("divine").is_none());
    assert!(model.watched_rate_trend("divine").is_none());
    assert_eq!(model.watched_rates_latest_hour(), None);
    model.select_league(market.league.clone());
    model.receive(output());
    assert!(model.watched_rate_price("divine").is_none());
    assert!(model.watched_rate_trend("divine").is_none());
    assert!(
        matches!(jobs.try_recv(), Ok(Job::WatchedRates { market: requested, force_sync: false, .. })
            if requested == market)
    );
    model.receive(output());
    assert_eq!(model.watched_rate_price("divine"), Some(&price));
    assert_eq!(model.watched_rate_trend("divine"), Some(&trend));
    model.switch_game(GameVersion::Poe2);
    assert!(model.watched_rate_trend("divine").is_none());
    assert_eq!(model.watched_rates_latest_hour(), None);
}

#[test]
fn watched_trends_survive_one_pair_removal_and_clear_after_the_last_pair() {
    use faustx_core::exchange::PriceTrend;

    let (mut model, _) = ready_model();
    let pair = WatchedCurrencyRate {
        from_id: "mirror".into(),
        to: MajorCurrency::Base,
    };
    let mirror_divine = WatchedCurrencyRate {
        to: MajorCurrency::Divine,
        ..pair.clone()
    };
    let chaos_divine = WatchedCurrencyRate {
        from_id: "chaos".into(),
        to: MajorCurrency::Divine,
    };
    let market = model.market.clone();
    model.settings.watched_currency_rates.insert(
        game_key(market.game).into(),
        vec![pair.clone(), mirror_divine.clone(), chaos_divine.clone()],
    );
    let output = || WatchedRatesOutput {
        market: market.clone(),
        major_rate: None,
        prices: HashMap::new(),
        trends: ["mirror", "divine"]
            .into_iter()
            .map(|id| {
                (
                    id.into(),
                    PriceTrend {
                        currency_id: id.into(),
                        quote_currency: "Chaos Orb".into(),
                        points: Vec::new(),
                        min_price: 1.0,
                        max_price: 1.0,
                        latest_price: 1.0,
                        change_percent: None,
                    },
                )
            })
            .collect(),
        latest_hour: Some(3600),
        observed_leagues: BTreeSet::new(),
    };
    model.pending_result = Some(PendingResult::WatchedRates);
    model.apply_watched_rates(output());
    model.remove_watched_rate(&pair);
    assert!(model.watched_rate_trend("mirror").is_some());
    model.remove_watched_rate(&mirror_divine);
    assert!(model.watched_rate_trend("mirror").is_none());
    assert!(model.watched_rate_trend("divine").is_some());
    model.pending_result = Some(PendingResult::WatchedRates);
    model.apply_watched_rates(output());
    assert!(model.watched_rate_trend("mirror").is_none());
    model.pending_result = Some(PendingResult::WatchedRates);
    model.remove_watched_rate(&chaos_divine);
    model.apply_watched_rates(output());
    assert!(model.watched_rate_trend("divine").is_none());
    assert_eq!(model.watched_rates_latest_hour(), None);
}

fn divine_quote(base_amount: f64) -> ReferencePrice {
    ReferencePrice {
        name: "Divine Orb".into(),
        source: ReferenceSource::PoeNinja,
        base_amount,
        base_currency: "chaos".into(),
        divine_amount: Some(1.),
        change_7d_percent: None,
        trend_currency: None,
        listing_count: None,
        icon_url: None,
        fetched_at_unix_secs: None,
        sparkline_7d: Vec::new(),
        related: Vec::new(),
    }
}

#[test]
fn major_rate_retries_after_four_minutes_and_keeps_success() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, jobs) = ready_model();
    let original = model.market.clone();
    assert_eq!(model.watched_rates(), []);
    model.ensure_major_currency_rate();
    assert!(jobs.try_recv().is_err());

    model.data_dir = Some(directory.0.clone());
    model.busy = true;
    let status = model.status.text(Locale::En).to_owned();
    let now = Instant::now();
    model.ensure_major_currency_rate_at(now);
    model.ensure_major_currency_rate_at(now);
    let (market, request_id) = take_major_rate_job(&jobs);
    assert_eq!(market, original);
    assert!(jobs.try_recv().is_err());
    model.apply_major_rate(
        &market,
        request_id,
        None,
        ["Current".to_owned(), "Other (PL88398)".to_owned()].into(),
        now,
    );
    assert!(model.available_leagues().contains(&"Current".into()));
    assert!(
        !model
            .available_leagues()
            .iter()
            .any(|league| league.contains("PL88398"))
    );
    assert!(model.major_currency_rate().is_none());
    model.ensure_major_currency_rate_at(now + Duration::from_secs(239));
    assert!(jobs.try_recv().is_err());
    let retry_at = now + Duration::from_secs(240);
    model.ensure_major_currency_rate_at(retry_at);
    let (market, retry_id) = take_major_rate_job(&jobs);
    assert_eq!(market, original);
    assert_ne!(retry_id, request_id);
    let quote = divine_quote(120.);
    model.receive(Event::MajorRate {
        market,
        request_id: retry_id,
        price: Some(quote.clone()),
        observed_leagues: BTreeSet::new(),
    });
    assert_eq!(model.major_currency_rate(), Some(&quote));
    assert!(model.busy);
    assert_eq!(model.status.text(Locale::En), status);
    model.ensure_major_currency_rate_at(retry_at + Duration::from_secs(240));
    assert!(jobs.try_recv().is_err());
    Ok(())
}

#[test]
fn changing_market_resets_major_rate_and_rejects_previous_requests() -> std::io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let (mut model, jobs) = ready_model();
    model.data_dir = Some(directory.0.clone());
    let original = model.market.clone();
    model.update_leagues(original.game, ["Current".into()]);
    let now = Instant::now();
    model.ensure_major_currency_rate_at(now);
    let (_, failed_id) = take_major_rate_job(&jobs);
    model.apply_major_rate(&original, failed_id, None, BTreeSet::new(), now);

    model.select_league("Current".into());
    model.ensure_major_currency_rate_at(now);
    let (market, old_id) = take_major_rate_job(&jobs);
    assert_eq!(market, model.market);
    assert_ne!(market, original);
    model.select_league(original.league.clone());
    model.select_league(market.league.clone());
    model.ensure_major_currency_rate_at(now);
    let (_, current_id) = take_major_rate_job(&jobs);

    let quote = divine_quote(120.);
    model.receive(Event::MajorRate {
        market: market.clone(),
        request_id: old_id,
        price: Some(quote.clone()),
        observed_leagues: ["Outdated".into()].into(),
    });
    assert!(model.major_currency_rate().is_none());
    assert!(!model.available_leagues().contains(&"Outdated".into()));
    model.receive(Event::MajorRate {
        market,
        request_id: current_id,
        price: Some(quote.clone()),
        observed_leagues: BTreeSet::new(),
    });
    assert_eq!(model.major_currency_rate(), Some(&quote));
    Ok(())
}

fn take_major_rate_job(jobs: &std::sync::mpsc::Receiver<Job>) -> (faustx_core::MarketScope, u64) {
    let Ok(Job::MajorRate(market, request_id)) = jobs.try_recv() else {
        unreachable!("expected a major rate request");
    };
    (market, request_id)
}

#[test]
fn watched_refresh_updates_major_rate_without_watching_divine() {
    let (mut model, jobs) = ready_model();
    let pair = WatchedCurrencyRate {
        from_id: "mirror".into(),
        to: MajorCurrency::Base,
    };
    model.add_watched_rate(pair.clone()).unwrap();
    assert!(
        matches!(jobs.try_recv(), Ok(Job::WatchedRates { currency_ids, .. })
        if currency_ids == ["mirror".into()].into())
    );
    let market = model.market.clone();
    let initial_quote = divine_quote(120.);
    model.set_major_rate(Some(initial_quote));
    let refreshed_quote = divine_quote(130.);
    model.receive(Event::Complete(Ok(Output::WatchedRates(Box::new(
        WatchedRatesOutput {
            market,
            major_rate: Some(refreshed_quote.clone()),
            prices: HashMap::new(),
            trends: HashMap::new(),
            latest_hour: None,
            observed_leagues: BTreeSet::new(),
        },
    )))));
    model.remove_watched_rate(&pair);
    assert_eq!(model.major_currency_rate(), Some(&refreshed_quote));
    assert!(model.watched_rate_price("divine").is_none());
    assert!(jobs.try_recv().is_err());
}
