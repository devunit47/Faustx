use faustx_core::{GameVersion, Locale};
use proptest::prelude::*;

use super::{ITEM, empty_result, ready_model};
use crate::worker::{Event, Job, JobError, Output, PricesOutput, Search};

fn reply(search: &Search, success: bool) -> Result<Output, JobError> {
    if success {
        Ok(Output::Prices(Box::new(PricesOutput {
            search: search.clone(),
            prices: empty_result(),
            history: vec![],
            listing_market: crate::worker::ListingMarket::default(),
            history_warning: None,
        })))
    } else {
        Err(JobError::Detail("stale failure".into()))
    }
}

proptest! {
    // 5974b02: completion order and content cannot make old requests replace a new search.
    #[test]
    fn prop_stale_completions_leave_current_request_untouched(
        requests in 2_usize..12, replies in prop::collection::vec((any::<usize>(), any::<bool>()), 1..30),
    ) {
        let (mut model, jobs) = ready_model();
        let mut pending: Vec<(Search, u64)> = Vec::new();
        for index in 0..requests {
            let game = if index % 2 == 0 { GameVersion::Poe1 } else { GameVersion::Poe2 };
            model.switch_game(game);
            // Only one job can run at a time. Retire it before starting the next one,
            // then replay its delayed/duplicate replies while the newest job is active.
            if let Some((search, id)) = pending.last() {
                // A changed game invalidates the result even while its ID still
                // matches the in-flight request. Check this before duplicate IDs.
                let switched_status = model.status.clone();
                model.receive(Event::TradeComplete(*id, reply(search, replies[index % replies.len()].1)));
                prop_assert!(!model.busy);
                prop_assert!(model.prices.is_none());
                prop_assert!(model.status == switched_status);
            }
            model.parse_clipboard(ITEM.into(), Some(game), false);
            model.search_prices();
            let Job::Prices(search, _, id) = jobs.try_recv().unwrap() else { unreachable!("price request") };
            pending.push((search, id));
        }
        let current = pending.pop().unwrap().1;
        let status = model.status.clone();
        for (index, success) in replies {
            let (search, id) = &pending[index % pending.len()];
            model.receive(Event::TradeComplete(*id, reply(search, success)));
            prop_assert!(model.busy);
            prop_assert!(model.prices.is_none());
            prop_assert!(model.status == status);
            prop_assert!(jobs.try_recv().is_err());
        }
        model.receive(Event::TradeComplete(current, Err(JobError::Detail("current failure".into()))));
        prop_assert!(!model.busy);
        prop_assert!(model.status.text(Locale::En).contains("current failure"));
    }

    // c967542: ordinary items with a usable base selector auto-search through the hotkey path.
    #[test]
    fn prop_normal_hotkey_uses_base_selector(level in 1_u32..101, poe2 in any::<bool>()) {
        let (mut model, jobs) = ready_model();
        let game = if poe2 { GameVersion::Poe2 } else { GameVersion::Poe1 };
        model.switch_game(game);
        model.apply_hotkey_copy(Ok(Some(format!("Item Class: Bows\nRarity: Normal\nUnknown Bow\n--------\nItem Level: {level}"))), Some(game));
        let Job::Prices(search, _, _) = jobs.try_recv().unwrap() else { unreachable!("price request") };
        prop_assert_eq!(search.query.game, game);
        prop_assert_eq!(search.query.base_type.as_deref(), Some("Unknown Bow"));
        prop_assert!(search.query.stats.is_empty());
    }
}
