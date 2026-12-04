use std::time::{Duration, Instant};

use faustx_core::trade_client::TradeClientError;
use faustx_core::{GameVersion, Locale, MarketScope, SearchHistoryEntry};

use super::{ITEM, empty_result, ready_model};
use crate::{
    listing_sort::{ListingSort, ListingSortColumn, SortDirection},
    model::{ClipboardLoad, MinimumFilter, ModRow, Model},
    worker::{
        Event, Job, JobError, ListingMarket, Output, PricesOutput, TradeWait, TradeWaitReason,
    },
};

#[test]
fn listing_sort_toggles_resets_for_a_new_search_and_persists_on_append() {
    use ListingSortColumn::{Level, Listed, Price};
    use SortDirection::{Ascending, Descending};

    let (mut model, jobs) = ready_model();
    model.parse_clipboard(ITEM.into(), None, false);
    let mut prices = empty_result();
    prices.remaining_ids = vec!["next".into()];
    model.replace_prices(Some(prices));
    for (column, direction) in [
        (Level, Descending),
        (Level, Ascending),
        (Listed, Descending),
        (Listed, Ascending),
        (Price, Ascending),
        (Price, Descending),
    ] {
        model.listing_sort.select(column);
        assert_eq!(model.listing_sort, ListingSort { column, direction });
    }

    model.fetch_more_prices();
    let Job::FetchMorePrices {
        request_id,
        search_id,
        ..
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("expected load more");
    };
    model.listing_sort.select(Listed);
    model.receive(Event::TradeComplete(
        request_id,
        Ok(Output::MorePrices {
            search_id,
            listings: Vec::new(),
            consumed: 1,
        }),
    ));
    assert_eq!(
        model.prices.as_ref().unwrap().remaining_ids,
        [] as [String; 0]
    );
    assert_eq!(
        model.listing_sort,
        ListingSort {
            column: Listed,
            direction: Descending
        }
    );

    model.search_prices();
    let Job::Prices(search, _, request_id) = jobs.try_recv().unwrap() else {
        unreachable!("expected a new price search");
    };
    model.listing_sort.select(Level);
    model.receive(Event::TradeComplete(
        request_id,
        Ok(Output::Prices(Box::new(PricesOutput {
            search,
            prices: empty_result(),
            listing_market: ListingMarket::default(),
            history: Vec::new(),
            history_warning: None,
        }))),
    ));
    assert!(model.prices.is_some());
    assert_eq!(
        model.listing_sort,
        ListingSort {
            column: Price,
            direction: Ascending
        }
    );
}

#[test]
fn hover_search_is_armed_by_filter_edits_and_reset_when_search_starts() {
    let (mut model, jobs) = ready_model();
    assert!(!model.price_filters_dirty);
    let item_text = ITEM.replace("+80", "+80(60-100)");
    model.load_manual_clipboard(Ok(Some(item_text.clone())));
    assert!(!model.price_filters_dirty);
    assert!(!model.can_hover_search(false, false));

    model.search_prices();
    assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
    model.receive(Event::Complete(Err(JobError::Detail("test result".into()))));

    let mut check_edit = |edit: &dyn Fn(&mut Model)| {
        edit(&mut model);
        assert!(model.price_filters_dirty);
        assert!(model.can_hover_search(false, false));
        model.search_prices();
        assert!(matches!(jobs.try_recv(), Ok(Job::Prices(..))));
        assert!(!model.price_filters_dirty);
        model.receive(Event::Complete(Err(JobError::Detail("test result".into()))));
        assert!(!model.can_hover_search(false, false));
    };
    let row = ModRow::Modifier(0);
    check_edit(&|model| model.update_trade_filters(|item| item.margin = 20));
    check_edit(&|model| {
        assert!(model.edit_trade_filters(|item| item.edit_bounds(row, "70", "100")));
    });
    check_edit(&|model| {
        assert!(model.edit_trade_filters(|item| item.set_roll_bound(row, Some(0.5))));
    });
    check_edit(&|model| model.edit_price_minimum(MinimumFilter::ItemLevel, "80"));
    check_edit(&|model| assert!(model.edit_price_range("1", "5")));
    check_edit(&|model| {
        model.update_leagues(model.market.game, ["Current".into()]);
        model.select_league("Current".into());
    });
    check_edit(&|model| {
        model.select_locale(match model.locale {
            Locale::Ja => Locale::En,
            Locale::En => Locale::Ja,
        });
    });

    assert!(!model.edit_trade_filters(|item| item.set_roll_bound(row, Some(0.5))));
    assert!(!model.edit_price_range("1.0", "5"));
    model.select_league(model.market.league.clone());
    model.select_locale(model.locale);
    assert!(!model.price_filters_dirty);

    model.update_trade_filters(|item| item.margin = 30);
    model.load_manual_clipboard(Ok(Some(item_text.replace("Storm Coil", "Storm Eye"))));
    assert!(!model.price_filters_dirty);
    assert!(!model.can_hover_search(false, false));
}

#[test]
fn hover_search_waits_for_valid_inputs_and_trade_availability() {
    let (mut model, jobs) = ready_model();
    model.load_manual_clipboard(Ok(Some(ITEM.into())));
    model.update_trade_filters(|item| item.margin = 20);
    assert!(!model.can_hover_search(true, false));
    assert!(!model.can_hover_search(false, true));

    model.edit_price_minimum(MinimumFilter::ItemLevel, "未確定");
    assert!(!model.can_hover_search(false, false));
    model.edit_price_minimum(MinimumFilter::ItemLevel, "80");
    assert!(model.edit_price_range("5", "1"));
    assert!(!model.can_hover_search(false, false));
    assert!(model.edit_price_range("1", "5"));
    assert!(model.can_hover_search(false, false));

    model.busy = true;
    assert!(!model.can_hover_search(false, false));
    model.search_prices();
    assert!(model.price_filters_dirty);
    assert!(jobs.try_recv().is_err());
    model.receive(Event::Complete(Err(JobError::RateLimit(TradeWait::site(
        60,
    )))));
    assert!(!model.busy);
    assert!(!model.can_hover_search(false, false));
    assert!(model.price_filters_dirty);
}

#[test]
fn trade_retry_notice_distinguishes_site_limits_and_local_pacing_in_both_languages() {
    let retry_after = Duration::from_millis(59_500);
    for (error, japanese_label, english_label, status_ja, status_en) in [
        (
            TradeClientError::RateLimited { retry_after },
            "429",
            "429",
            "429",
            "429",
        ),
        (
            TradeClientError::LocalPace { retry_after },
            "制限予防待機",
            "Pacing",
            "制限を避けるため",
            "Trade pacing",
        ),
    ] {
        let (mut model, _) = ready_model();
        model.receive(Event::Complete(Err(error.into())));
        let notice = model.trade_retry_notice().unwrap();
        assert!(
            notice
                .text(Locale::Ja)
                .starts_with(&format!("{japanese_label} · "))
        );
        assert!(
            notice
                .text(Locale::En)
                .starts_with(&format!("{english_label} · retry in "))
        );
        assert!(model.status.text(Locale::Ja).contains(status_ja));
        assert!(model.status.text(Locale::En).contains(status_en));
    }
}

#[test]
fn official_trade_button_uses_results_then_current_filters_then_league() {
    let (mut model, _) = ready_model();
    model.locale = Locale::Ja;
    model.market = MarketScope {
        game: GameVersion::Poe1,
        league: "A/B League".into(),
    };
    let page = "https://jp.pathofexile.com/trade/search/A%2FB%20League";
    assert_eq!(model.price_browser_url(), page);
    assert_eq!(
        model.parse_clipboard(ITEM.to_owned(), Some(GameVersion::Poe1), false),
        ClipboardLoad::New,
    );
    model.item.as_mut().unwrap().options.min_item_level = Some(84);
    let url = model.price_browser_url();
    assert!(url.starts_with(&format!("{page}?q=")));
    assert!(url.contains("%22ilvl%22%3A%7B%22min%22%3A84%7D"));
    model.prices = Some(empty_result());
    assert_eq!(model.price_browser_url(), empty_result().official_trade_url);
}

#[test]
fn independent_modifier_toggles_and_margin_reach_the_price_request() {
    let (mut model, jobs) = ready_model();
    model.settings.auto_select_key_mods = false;
    model.settings.auto_search_rare_on_hotkey = false;
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, true),
        ClipboardLoad::Ignored
    );
    let item = model.item.as_mut().unwrap();
    assert_eq!(item.mods, [false, false]);
    item.set_row_selected(ModRow::Modifier(0), true);
    item.margin = 25;
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, true),
        ClipboardLoad::Ignored
    );
    model.search_prices();
    let Job::Prices(request, _, _) = jobs.try_recv().unwrap() else {
        unreachable!("search dispatched a different job");
    };
    assert_eq!(request.query.stats.len(), 1);
    assert!((request.query.stats[0].min.unwrap() - 60.0).abs() < f64::EPSILON);
}

#[test]
fn switching_games_discards_an_in_flight_price_result() {
    let (mut model, jobs) = ready_model();
    assert_ne!(
        model.parse_clipboard(ITEM.to_owned(), None, true),
        ClipboardLoad::Ignored
    );
    let Job::Prices(search, _, id) = jobs.try_recv().unwrap() else {
        unreachable!("search dispatched a different job");
    };
    model.switch_game(GameVersion::Poe2);
    let entry = SearchHistoryEntry {
        id: "mock".into(),
        title: search.title.clone(),
        game: search.query.game,
        league: search.league.clone(),
        query: search.query.clone(),
        pinned: false,
        appraisal: search.appraisal.clone(),
        searched_at_unix_secs: 0,
        total_matches: Some(0),
        summary_label: None,
        official_trade_url: None,
    };
    model.receive(Event::TradeComplete(
        id,
        Ok(Output::Prices(Box::new(PricesOutput {
            search,
            prices: empty_result(),
            history: vec![entry],
            listing_market: ListingMarket::default(),
            history_warning: None,
        }))),
    ));
    assert!(model.prices.is_none());
    assert_eq!(model.local.history[0].game, GameVersion::Poe1);
    assert!(!model.busy);
}

#[test]
fn obsolete_trade_errors_do_not_replace_current_status_or_finish_a_new_request() {
    let (mut model, jobs) = ready_model();
    model.parse_clipboard(ITEM.into(), None, true);
    let Job::Prices(_, _, old_id) = jobs.try_recv().unwrap() else {
        unreachable!("expected the original search");
    };
    model.switch_game(GameVersion::Poe2);
    let switched_status = model.status.clone();
    model.receive(Event::TradeComplete(
        old_id,
        Err(JobError::Detail("old failure".into())),
    ));
    assert!(model.status == switched_status);
    assert!(!model.busy);

    model.parse_clipboard(ITEM.into(), Some(GameVersion::Poe2), false);
    model.search_prices();
    let Job::Prices(_, _, current_id) = jobs.try_recv().unwrap() else {
        unreachable!("expected the current search");
    };
    assert_ne!(current_id, old_id);
    let searching_status = model.status.clone();
    model.receive(Event::TradeComplete(
        old_id,
        Err(JobError::Detail("old failure".into())),
    ));
    assert!(model.busy);
    assert!(model.status == searching_status);

    model.receive(Event::TradeComplete(
        current_id,
        Err(JobError::Detail("current failure".into())),
    ));
    assert!(!model.busy);
    assert!(model.status.text(Locale::En).contains("current failure"));
}

#[test]
fn more_prices_keeps_candidates_on_retry_and_ignores_a_replaced_search() {
    let (mut model, jobs) = ready_model();
    model.locale = Locale::Ja;
    let mut first = empty_result();
    first.remaining_ids = (0..15).map(|id| format!("r{id}")).collect();
    model.prices = Some(first.clone());

    model.fetch_more_prices();
    let Job::FetchMorePrices {
        request_id,
        game,
        search_id,
        ids,
        locale,
        ..
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("additional fetch job");
    };
    assert_eq!(game, model.market.game);
    assert_eq!(search_id, first.search_id);
    assert_eq!(ids, first.remaining_ids[..10]);
    assert_eq!(locale, Locale::Ja);
    model.fetch_more_prices();
    assert!(jobs.try_recv().is_err());

    model.receive(Event::TradeComplete(
        request_id,
        Err(JobError::RateLimit(TradeWait::site(30))),
    ));
    assert_eq!(model.prices.as_ref(), Some(&first));
    model.fetch_more_prices();
    assert!(jobs.try_recv().is_err());

    model.trade_retry = Some((Instant::now(), TradeWaitReason::Site));
    model.locale = Locale::En;
    model.fetch_more_prices();
    let Job::FetchMorePrices {
        request_id,
        locale: Locale::En,
        ..
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("additional fetch retry");
    };
    assert_ne!(
        model.parse_clipboard(ITEM.into(), None, false),
        ClipboardLoad::Ignored
    );
    assert!(model.prices.is_none());
    let mut replacement = empty_result();
    replacement.remaining_ids = vec!["other-listing".into()];
    model.replace_prices(Some(replacement.clone()));
    model.receive(Event::TradeComplete(
        request_id,
        Ok(Output::MorePrices {
            search_id,
            listings: Vec::new(),
            consumed: 10,
        }),
    ));
    assert_eq!(model.prices.as_ref(), Some(&replacement));

    model.fetch_more_prices();
    let Job::FetchMorePrices {
        request_id,
        search_id,
        ..
    } = jobs.try_recv().unwrap()
    else {
        unreachable!("additional fetch for replacement");
    };
    model.receive(Event::TradeComplete(
        request_id,
        Ok(Output::MorePrices {
            search_id,
            listings: Vec::new(),
            consumed: 1,
        }),
    ));
    assert_eq!(
        model.prices.as_ref().unwrap().remaining_ids,
        [] as [String; 0]
    );
}
