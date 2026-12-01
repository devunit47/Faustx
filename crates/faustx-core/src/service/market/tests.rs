use super::{CoreService, ExchangeSnapshot, GameVersion, MarketScope};
use proptest::prelude::*;

proptest! {
    // ca08c75: arbitrary league churn cannot evict the selected league or grow either game beyond four.
    #[test]
    fn prop_exchange_cache_keeps_selected_leagues(operations in prop::collection::vec((any::<bool>(), 0_u8..30), 1..100)) {
        let mut service = CoreService::default();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            service.set_selected_exchange_league(game, "Selected");
            insert(&mut service, &market(game, "Selected"));
        }
        for (poe2, league) in operations {
            let game = if poe2 { GameVersion::Poe2 } else { GameVersion::Poe1 };
            let other = if poe2 { GameVersion::Poe1 } else { GameVersion::Poe2 };
            let before: std::collections::HashSet<_> = service.snapshots.entries.keys().filter(|key| key.game == other).cloned().collect();
            let current = market(game, &format!("League {league}"));
            insert(&mut service, &current);
            prop_assert!(service.exchange_snapshot(&current).is_some());
            let after = service.snapshots.entries.keys().filter(|key| key.game == other).cloned().collect();
            prop_assert_eq!(&before, &after);
            for game in [GameVersion::Poe1, GameVersion::Poe2] {
                prop_assert!(service.snapshots.entries.contains_key(&market(game, "Selected")));
                prop_assert!(service.snapshots.entries.keys().filter(|key| key.game == game).count() <= 4);
            }
        }
    }
}

fn market(game: GameVersion, league: &str) -> MarketScope {
    MarketScope {
        game,
        league: league.into(),
    }
}

fn insert(service: &mut CoreService, market: &MarketScope) {
    service.snapshots.insert(
        market,
        ExchangeSnapshot {
            game: market.game,
            league: market.league.clone(),
            latest_hour: 0,
            hours_requested: 1,
            hours_available: 1,
            observed_leagues: BTreeSet::default(),
            quotes: BTreeMap::default(),
            hourly_prices: BTreeMap::default(),
        },
    );
}

#[test]
fn exchange_snapshots_evict_least_recently_used_unselected_league_per_game() {
    let mut service = CoreService::default();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        service.set_selected_exchange_league(game, "Selected");
        for league in ["Selected", "Read again", "Old", "Recent"] {
            insert(&mut service, &market(game, league));
        }
    }
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert!(
            service
                .exchange_snapshot(&market(game, "Read again"))
                .is_some()
        );
        insert(&mut service, &market(game, "Newest"));
    }
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert!(service.exchange_snapshot(&market(game, "Old")).is_none());
        for league in ["Selected", "Read again", "Recent", "Newest"] {
            assert!(service.exchange_snapshot(&market(game, league)).is_some());
        }
    }
    assert_eq!(service.snapshots.entries.len(), 8);
    service.set_selected_exchange_league(GameVersion::Poe1, "Recent");
    insert(&mut service, &market(GameVersion::Poe1, "Another"));
    assert!(
        service
            .exchange_snapshot(&market(GameVersion::Poe1, "Selected"))
            .is_none()
    );
}
use std::collections::{BTreeMap, BTreeSet};
