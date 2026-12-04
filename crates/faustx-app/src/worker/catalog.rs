use std::{
    fs, io,
    path::Path,
    sync::{Arc, Weak, mpsc},
    time::UNIX_EPOCH,
};

use faustx_core::{
    CoreService, GameVersion,
    http::UreqTransport,
    trade_client::{GggRateLimits, OfficialTradeData, TradeClient, TradeClientError},
};
use faustx_data::{CatalogSource, CatalogView, CompiledCatalog};
use futures::channel::mpsc::UnboundedSender;

use super::{Event, Job, JobError, now, storage::load_local_stores};
use crate::{diagnostics, settings::Settings};

pub(super) type CatalogFetch =
    Box<dyn FnMut(&TradeClient, GameVersion) -> Result<OfficialTradeData, TradeClientError> + Send>;

pub(super) fn create_service(directory: Option<&Path>, warnings: &mut Vec<String>) -> CoreService {
    let catalog = directory.and_then(|directory| {
        CompiledCatalog::load_or_build_with_source(directory)
            .map_err(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    log::warn!("catalog cache load failed: {}", error.kind());
                }
                warnings.push(format!("catalog.bin · {error}"));
            })
            .ok()
    });
    if matches!(catalog, Some((_, CatalogSource::Cache))) {
        diagnostics::catalog_loaded("cache", directory.and_then(catalog_file_modified_at));
    } else {
        diagnostics::catalog_loaded("bundled", None);
    }
    let transport =
        Arc::new(UreqTransport::default().with_system_proxy(crate::system_proxy_provider()));
    let exchange_cache = directory.map(|path| path.join("exchange-cache"));
    let mut service = match catalog {
        Some((catalog, _)) => {
            CoreService::with_compiled_catalog(catalog, transport, exchange_cache)
        }
        None => CoreService::with_transport(
            faustx_data::Catalog::builtin_seed(),
            transport,
            exchange_cache,
        ),
    }
    .with_ggg_rate_limits(GggRateLimits::process())
    .with_poe_ninja_cache_directory(directory.map(|path| path.join("poe-ninja-cache")));
    if let Some(directory) = directory {
        load_local_stores(&mut service, directory, warnings);
    }
    service
}

pub(super) fn catalog_file_modified_at(directory: &Path) -> Option<u64> {
    ["catalog.json", "catalog.bin"]
        .into_iter()
        .find_map(|file| {
            let modified = fs::metadata(directory.join(file)).ok()?.modified().ok()?;
            Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
        })
}

pub fn catalog_needs_sync(catalog: &dyn CatalogView, game: GameVersion) -> bool {
    // Both official tables contain hundreds of entries per game. The offline seed
    // has only a few dozen, including in legacy catalog files.
    const MIN_OFFICIAL_ENTRIES: usize = 100;
    catalog
        .items()
        .filter(|item| item.game == game)
        .take(MIN_OFFICIAL_ENTRIES)
        .count()
        < MIN_OFFICIAL_ENTRIES
        || catalog
            .stats()
            .filter(|stat| stat.game == game)
            .take(MIN_OFFICIAL_ENTRIES)
            .count()
            < MIN_OFFICIAL_ENTRIES
        || !catalog
            .currencies()
            .any(|entry| entry.game == game && entry.category.is_some())
}

pub(super) fn start_catalog_fetcher(
    service: &CoreService,
    initial_game: GameVersion,
    replies: Weak<mpsc::Sender<Job>>,
    mut fetch: CatalogFetch,
) -> io::Result<(mpsc::Sender<GameVersion>, Vec<GameVersion>)> {
    let (sender, requests) = mpsc::channel();
    let client = discovery_client();
    std::thread::Builder::new()
        .name("faustx-catalog".into())
        .spawn(move || {
            for game in requests {
                if replies.strong_count() == 0 {
                    break;
                }
                let result = fetch(&client, game);
                let Some(sender) = replies.upgrade() else {
                    break;
                };
                if sender.send(Job::CatalogFetched(game, result)).is_err() {
                    break;
                }
            }
        })?;
    let other = match initial_game {
        GameVersion::Poe1 => GameVersion::Poe2,
        GameVersion::Poe2 => GameVersion::Poe1,
    };
    let syncing = [initial_game, other]
        .into_iter()
        .filter(|&game| catalog_needs_sync(service.catalog(), game) && sender.send(game).is_ok())
        .collect();
    Ok((sender, syncing))
}

pub(super) fn finish_catalog_sync(
    service: &mut CoreService,
    directory: Option<&Path>,
    game: GameVersion,
    fetched: Result<OfficialTradeData, TradeClientError>,
) -> Event {
    let imported = fetched.and_then(|data| {
        let path =
            directory.map(|path| fs::create_dir_all(path).map(|()| path.join("catalog.json")));
        let (json, directory_error) = match path {
            Some(Ok(path)) => (Some(path), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let (report, warning) =
            service.merge_and_save_official_trade_data(data, json.as_deref())?;
        Ok((report, warning.or(directory_error)))
    });
    match imported {
        Ok((report, warning)) => {
            diagnostics::catalog_loaded(
                "synchronized",
                directory.and_then(catalog_file_modified_at),
            );
            if let Some(error) = &warning {
                log::warn!("dictionary cache save failed: {}", error.kind());
            }
            Event::CatalogSynced(
                game,
                service.dictionary(),
                report,
                warning.map(|error| error.to_string()),
            )
        }
        Err(error) => {
            log::warn!("dictionary sync failed game={game:?}");
            Event::CatalogSyncFailed(game, error.into())
        }
    }
}

fn discovery_client() -> TradeClient {
    // Discovery calls never consult the dictionary. Avoid keeping a stale
    // mapping alive through the fetch worker's lifetime.
    TradeClient::new(
        Arc::new(UreqTransport::default().with_system_proxy(crate::system_proxy_provider())),
        Arc::new(faustx_data::Catalog::default()),
    )
    .with_rate_limits(GggRateLimits::process())
}

pub(super) fn start_league_fetcher(
    events: UnboundedSender<Event>,
    settings: &Settings,
    mut fetch: impl FnMut(&TradeClient, GameVersion) -> Result<Vec<String>, TradeClientError>
    + Send
    + 'static,
    replies: Weak<mpsc::Sender<Job>>,
) {
    let now = now().ok();
    let games = [GameVersion::Poe1, GameVersion::Poe2]
        .into_iter()
        .filter(|&game| now.is_none_or(|now| settings.leagues_need_startup_sync(game, now)))
        .collect::<Vec<_>>();
    if games.is_empty() {
        return;
    }
    drop(
        std::thread::Builder::new()
            .name("faustx-leagues".into())
            .spawn(move || {
                // Discovery has its own response cache and shares the API limits.
                let client = discovery_client();
                for game in games {
                    if events.is_closed() {
                        break;
                    }
                    match fetch(&client, game) {
                        Ok(leagues) if !leagues.is_empty() => {
                            if events
                                .unbounded_send(Event::LeaguesSynced(game, leagues))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(error) => {
                            if let JobError::RateLimit(wait) = error.into() {
                                if let Some(sender) = replies.upgrade() {
                                    drop(sender.send(Job::TradeRateLimited(wait)));
                                }
                                break;
                            }
                        }
                        Ok(_) => {}
                    }
                }
            }),
    );
}

pub(super) fn fetch_leagues(
    client: &TradeClient,
    game: GameVersion,
) -> Result<Vec<String>, TradeClientError> {
    Ok(client
        .fetch_leagues(game)?
        .into_iter()
        .map(|league| league.id)
        .collect())
}
