use std::{
    fs, io,
    sync::{Arc, mpsc},
    time::Duration,
};

use faustx_core::{
    GameVersion,
    trade_client::{TradeClient, TradeClientError},
};
use faustx_data::{Catalog, CatalogView, CompiledCatalog};
use futures::{StreamExt, executor::block_on};

use super::CatalogFixture;
use crate::{
    settings::Settings,
    worker::{Event, Job, Output, SavedAction, catalog_needs_sync, now, start_with_fetchers},
};

#[test]
fn self_test_worker_never_fetches_catalog_or_leagues() -> io::Result<()> {
    let (calls, observed) = mpsc::channel();
    let catalogs = calls.clone();
    let (jobs, mut events) = start_with_fetchers(
        None,
        GameVersion::Poe1,
        move |_, game| {
            calls
                .send(game)
                .map_err(|_| TradeClientError::StateUnavailable)?;
            Ok(Vec::new())
        },
        Box::new(move |_, game| {
            catalogs
                .send(game)
                .map_err(|_| TradeClientError::StateUnavailable)?;
            Err(TradeClientError::StateUnavailable)
        }),
    )?;
    jobs.send(Job::Catalog(GameVersion::Poe1))
        .map_err(io::Error::other)?;
    assert!(matches!(
        block_on(events.next()),
        Some(Event::Ready { catalog_syncing, .. }) if catalog_syncing.is_empty()
    ));
    assert!(matches!(
        block_on(events.next()),
        Some(Event::CatalogSyncFailed(GameVersion::Poe1, _))
    ));
    drop(jobs);
    assert!(block_on(events.next()).is_none());
    assert_eq!(
        observed.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    Ok(())
}

#[test]
fn startup_leagues_fetch_only_missing_or_expired_games() -> io::Result<()> {
    use crate::settings::{SECONDS_PER_DAY, game_key};

    let current = now().map_err(|error| io::Error::other(format!("{error:?}")))?;
    for (cached_poe2, expected) in [
        (None, vec![GameVersion::Poe2]),
        (Some(current - SECONDS_PER_DAY), vec![GameVersion::Poe2]),
        (Some(current), Vec::new()),
    ] {
        let directory = crate::settings::tests::TestDirectory::new()?;
        let mut settings = Settings::default();
        settings
            .league_lists
            .insert("poe1".into(), vec!["Standard".into()]);
        settings.leagues_synced_at.insert("poe1".into(), current);
        if let Some(synced_at) = cached_poe2 {
            let key = game_key(GameVersion::Poe2);
            settings
                .league_lists
                .insert(key.into(), vec!["Standard".into()]);
            settings.leagues_synced_at.insert(key.into(), synced_at);
        }
        settings.save(&directory.0)?;
        let (calls, observed) = mpsc::channel();
        let (jobs, mut events) = start_with_fetchers(
            Some(directory.0.clone()),
            GameVersion::Poe1,
            move |_, game| {
                calls
                    .send(game)
                    .map_err(|_| TradeClientError::StateUnavailable)?;
                Ok(Vec::new())
            },
            Box::new(|_, _| Err(TradeClientError::StateUnavailable)),
        )?;
        assert!(matches!(block_on(events.next()), Some(Event::Ready { .. })));
        drop(jobs);
        for game in expected {
            assert_eq!(observed.recv_timeout(Duration::from_secs(5)), Ok(game));
        }
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
    Ok(())
}

#[test]
fn legacy_catalog_needs_sync_until_currency_categories_are_imported() {
    let mut catalog = Catalog::builtin_seed();
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let item = catalog
            .items
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        let stat = catalog
            .stats
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        catalog.items.extend(vec![item; 100]);
        catalog.stats.extend(vec![stat; 100]);
    }
    assert!(catalog_needs_sync(&catalog, GameVersion::Poe1));
    assert!(catalog_needs_sync(&catalog, GameVersion::Poe2));
    let data = faustx_data::TradeData {
        items: r#"{"result":[]}"#,
        stats: r#"{"result":[]}"#,
        static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"divine","text":"Divine Orb"}]}]}"#,
    };
    catalog
        .merge_trade_data(GameVersion::Poe1, data, data)
        .unwrap();
    assert!(!catalog_needs_sync(&catalog, GameVersion::Poe1));
    assert!(catalog_needs_sync(&catalog, GameVersion::Poe2));
    catalog
        .merge_trade_data(GameVersion::Poe2, data, data)
        .unwrap();
    assert!(!catalog_needs_sync(&catalog, GameVersion::Poe2));
}

#[test]
fn startup_catalog_merges_both_games_without_blocking_foreground_jobs() -> io::Result<()> {
    let directory = crate::settings::tests::TestDirectory::new()?;
    let json = directory.0.join("catalog.json");
    fs::write(json, r#"{"schema_version":1}"#)?;
    let (started, fetching) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (release_leagues, wait_leagues) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    let fixture = TradeClient::new(Arc::new(CatalogFixture), Arc::new(Catalog::builtin_seed()));
    let (jobs, mut events) = start_with_fetchers(
        Some(directory.0.clone()),
        GameVersion::Poe2,
        move |_, game| {
            if game == GameVersion::Poe1 {
                wait_leagues
                    .recv()
                    .map_err(|_| TradeClientError::StateUnavailable)?;
                return Ok(Vec::new());
            }
            Ok(vec!["Dawn".into()])
        },
        Box::new(move |_, game| {
            started
                .send(game)
                .map_err(|_| TradeClientError::StateUnavailable)?;
            if game == GameVersion::Poe2 {
                wait.recv()
                    .map_err(|_| TradeClientError::StateUnavailable)?;
            }
            fixture.fetch_official_trade_data(game)
        }),
    )?;
    let (relay, updates) = mpsc::channel();
    let _relay_thread = std::thread::spawn(move || {
        block_on(async {
            while let Some(event) = events.next().await {
                if relay.send(event).is_err() {
                    break;
                }
            }
        });
    });
    assert!(matches!(
        updates.recv_timeout(timeout),
        Ok(Event::Ready { dictionary, catalog_syncing, .. })
            if catalog_syncing == [GameVersion::Poe2, GameVersion::Poe1]
                && dictionary.to_catalog() == Catalog::builtin_seed()
    ));
    assert_eq!(
        fetching.recv_timeout(timeout).map_err(io::Error::other)?,
        GameVersion::Poe2
    );
    jobs.send(Job::Catalog(GameVersion::Poe2))
        .map_err(io::Error::other)?;
    jobs.send(Job::Saved(SavedAction::CreateFolder(
        GameVersion::Poe1,
        "Independent".into(),
    )))
    .map_err(io::Error::other)?;
    assert!(matches!(
        updates.recv_timeout(timeout),
        Ok(Event::Complete(Ok(Output::Saved { .. })))
    ));
    release.send(()).map_err(io::Error::other)?;
    assert!(matches!(
        updates.recv_timeout(timeout),
        Ok(Event::CatalogSynced(GameVersion::Poe2, _, _, None))
    ));
    assert_eq!(
        fetching.recv_timeout(timeout).map_err(io::Error::other)?,
        GameVersion::Poe1
    );
    let Ok(Event::CatalogSynced(GameVersion::Poe1, catalog, _, None)) =
        updates.recv_timeout(timeout)
    else {
        return Err(io::Error::other("Missing PoE1 catalog result"));
    };
    for (game, name) in [
        (GameVersion::Poe1, "Poe1 Test Garb"),
        (GameVersion::Poe2, "Poe2 Test Garb"),
    ] {
        assert!(
            catalog
                .items()
                .any(|item| item.game == game && item.name.en == name)
        );
    }
    let reloaded = CompiledCatalog::load_or_build(&directory.0)?;
    assert_eq!(catalog.to_catalog(), reloaded.to_catalog());
    release_leagues.send(()).map_err(io::Error::other)?;
    assert!(matches!(
        updates.recv_timeout(timeout),
        Ok(Event::LeaguesSynced(GameVersion::Poe2, leagues)) if leagues == ["Dawn"]
    ));
    drop(jobs);
    assert_eq!(
        fetching.recv_timeout(timeout),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    Ok(())
}
