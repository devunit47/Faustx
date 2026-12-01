use super::{CoreService, ExchangeSnapshot, GameVersion, MarketScope};

#[test]
fn exchange_snapshots_evict_least_recently_used_unselected_league_per_game() {
    use std::collections::{BTreeMap, BTreeSet};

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
                observed_leagues: BTreeSet::new(),
                quotes: BTreeMap::new(),
                hourly_prices: BTreeMap::new(),
            },
        );
    }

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
