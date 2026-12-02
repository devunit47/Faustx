use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::{
    CoreService, GameVersion, HistoryFilter, LEGACY_SAVED_TRADES_FILE, MarketCurrency, MarketScope,
    ReferencePrice, SavedTradeBookmark, SavedTradeError, SavedTradeStore, SearchHistoryEntry,
    SyncExchangeRequest, live_search::BookmarkKey, service::LookupHit,
    trade_client::PriceCheckResult,
};
use faustx_data::Locale;

use crate::settings::MajorCurrency;

use super::{
    HistoryAction, JobError, Output, SavedAction, SavedImportSummary, Search, TREND_HOURS,
    WatchedRatesOutput, detail, now,
};

pub const HISTORY_FILE: &str = "search-history.json";

pub(super) fn load_local_stores(
    service: &mut CoreService,
    directory: &Path,
    warnings: &mut Vec<String>,
) {
    if let Err(error) = service.load_game_saved_trades(directory) {
        log::warn!("saved trade store load failed");
        warnings.push(format!("{LEGACY_SAVED_TRADES_FILE} · {error}"));
    }
    load_local(directory, HISTORY_FILE, warnings, |path| {
        service.load_search_history(path)
    });
}

fn load_local<E: std::fmt::Display>(
    directory: &Path,
    file: &str,
    warnings: &mut Vec<String>,
    load: impl FnOnce(PathBuf) -> Result<(), E>,
) {
    let path = directory.join(file);
    let error = match path.try_exists() {
        Ok(false) => None,
        Ok(true) => load(path).err().map(|error| error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = error {
        log::warn!("local store load failed file={file}");
        warnings.push(format!("{file} · {error}"));
    }
}

pub(super) fn lookup_search(
    service: &CoreService,
    hit: &LookupHit,
    league: String,
    locale: Locale,
) -> Result<Search, JobError> {
    let query = service
        .query_from_lookup_hit(hit)
        .ok_or_else(|| JobError::Detail("Lookup entry has no Trade selector".into()))?;
    let title = hit.text.get(locale);
    let title = if title.trim().is_empty() {
        &hit.text.en
    } else {
        title
    };
    Ok(Search {
        query,
        league,
        title: crate::model::bilingual_name(Some(&hit.text), title, locale),
        appraisal: None,
    })
}

pub(super) fn record_search(
    service: &mut CoreService,
    directory: &Path,
    search: &Search,
    prices: &PriceCheckResult,
) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let path = directory.join(HISTORY_FILE);
    let searched_at_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let currencies = prices
        .summary
        .by_currency
        .iter()
        .map(|(currency, stats)| {
            format!(
                "{currency} × {} (min {} / med {})",
                stats.count, stats.minimum, stats.median
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let entry = SearchHistoryEntry {
        id: String::new(),
        title: search.title.clone(),
        game: search.query.game,
        league: search.league.clone(),
        query: search.query.clone(),
        pinned: false,
        appraisal: search.appraisal.clone(),
        searched_at_unix_secs,
        total_matches: prices
            .total
            .or_else(|| u64::try_from(prices.summary.count).ok()),
        summary_label: Some(if currencies.is_empty() {
            "0".to_owned()
        } else {
            format!("{} · {currencies}", prices.summary.count)
        }),
        official_trade_url: Some(prices.official_trade_url.clone()),
    };
    service
        .edit_search_history(path, |service| service.record_search(entry).map(|_| ()))
        .map_err(|error| error.to_string())
}

pub(super) fn history(service: &CoreService) -> Vec<SearchHistoryEntry> {
    service
        .list_history(&HistoryFilter::default())
        .into_iter()
        .cloned()
        .collect()
}

pub(super) fn edit_history(
    service: &mut CoreService,
    directory: Option<&Path>,
    action: HistoryAction,
) -> Result<Output, JobError> {
    let path = data_path(directory, HISTORY_FILE)?;
    service
        .edit_search_history(path, |service| match action {
            HistoryAction::Pin(id) => service.toggle_history_pin(&id).map(|_| ()),
            HistoryAction::Delete(id) => service.remove_history_entry(&id).map(|_| ()),
            HistoryAction::ClearUnpinned => {
                service.clear_unpinned_history();
                Ok(())
            }
        })
        .map_err(|error| detail(&error))?;
    Ok(Output::History(history(service)))
}

fn data_path(directory: Option<&Path>, file: &str) -> Result<PathBuf, JobError> {
    let directory = directory.ok_or_else(|| JobError::Detail("No data directory".into()))?;
    fs::create_dir_all(directory).map_err(|error| detail(&error))?;
    Ok(directory.join(file))
}

pub(super) fn saved(
    service: &mut CoreService,
    directory: Option<&Path>,
    action: SavedAction,
) -> Result<Output, JobError> {
    if let SavedAction::Export(game, folder) = action {
        if let Some(directory) = directory {
            service
                .reload_game_saved_trades(directory)
                .map_err(|error| detail(&error))?;
        }
        let store = service.saved_trades_for(game);
        let json = match folder {
            Some(folder) => store.export_folder_json(&folder),
            None => store.export_all_json(),
        }
        .map_err(|error| detail(&error))?;
        return Ok(Output::Export(
            faustx_win32::write_clipboard_text(&json).map_err(|error| error.to_string()),
        ));
    }
    let directory = directory.ok_or_else(|| JobError::Detail("No data directory".into()))?;
    let result = match action {
        SavedAction::Import(game, json) => {
            let (poe1, poe2) = SavedTradeStore::import_json(&json)
                .map_err(|error| detail(&error))?
                .split_for_import(game);
            service.edit_all_game_saved_trades(directory, |stores| {
                Ok(SavedEdit {
                    imported: Some(SavedImportSummary {
                        poe1: stores.poe1.merge_store(poe1)?,
                        poe2: stores.poe2.merge_store(poe2)?,
                    }),
                    ..SavedEdit::default()
                })
            })
        }
        action => {
            let game = match &action {
                SavedAction::CreateFolder(game, _)
                | SavedAction::RenameFolder(game, ..)
                | SavedAction::DeleteFolder(game, _)
                | SavedAction::Edit(game, ..)
                | SavedAction::Delete(game, _) => *game,
                SavedAction::Add(search, _) | SavedAction::ImportOfficial(search, _) => {
                    search.query.game
                }
                SavedAction::Import(..) | SavedAction::Export(..) => unreachable!(),
            };
            service.edit_game_saved_trades(directory, game, |store| edit_saved(store, action))
        }
    }
    .map_err(|error| detail(&error))?;
    Ok(Output::Saved {
        saved: service.game_saved_trades().clone(),
        imported: result.imported,
        edited: result.edited,
        saved_game: result.saved_game,
    })
}

#[derive(Default)]
struct SavedEdit {
    imported: Option<SavedImportSummary>,
    edited: Option<BookmarkKey>,
    saved_game: Option<GameVersion>,
}

fn edit_saved(
    store: &mut SavedTradeStore,
    action: SavedAction,
) -> Result<SavedEdit, SavedTradeError> {
    let mut result = SavedEdit::default();
    match action {
        SavedAction::CreateFolder(_, title) => {
            drop(store.create_folder(title)?);
        }
        SavedAction::RenameFolder(_, id, title) => {
            store.rename_folder(&id, title)?;
        }
        SavedAction::DeleteFolder(_, id) => {
            drop(store.delete_folder(&id)?);
        }
        SavedAction::Add(search, folder) => {
            let folder = match folder {
                Some(folder) => folder,
                None => default_folder(store)?,
            };
            result.saved_game = Some(search.query.game);
            drop(store.add_bookmark(&folder, new_bookmark(search))?);
        }
        SavedAction::ImportOfficial(search, folder) => {
            result.saved_game = Some(search.query.game);
            drop(store.add_to_folder(
                folder.as_deref(),
                faustx_core::trade_import::IMPORTED_FOLDER_TITLE,
                new_bookmark(search),
            )?);
        }
        SavedAction::Edit(game, id, patch) => {
            store.update_bookmark(&id, patch)?;
            result.edited = Some((game, id));
        }
        SavedAction::Delete(_, id) => {
            drop(store.delete_bookmark(&id)?);
        }
        SavedAction::Import(..) | SavedAction::Export(..) => unreachable!(),
    }
    Ok(result)
}

fn new_bookmark(search: Search) -> SavedTradeBookmark {
    SavedTradeBookmark {
        id: String::new(),
        title: search.title,
        game: search.query.game,
        league: search.league,
        query: search.query,
        appraisal: search.appraisal,
        tags: Vec::new(),
        note: String::new(),
        target_price_note: String::new(),
        follow_active_league: false,
        target_price: None,
        alert_only_under_target: false,
    }
}

fn default_folder(store: &mut SavedTradeStore) -> Result<String, SavedTradeError> {
    const TITLE: &str = "Faustx Price Check";
    if let Some(folder) = store
        .folders
        .iter()
        .find(|folder| folder.id == "faustx-price-check" || folder.title == TITLE)
    {
        Ok(folder.id.clone())
    } else {
        store.create_folder(TITLE)
    }
}

fn ensure_exchange_snapshot(
    service: &mut CoreService,
    market: &MarketScope,
    force_sync: bool,
) -> Result<(), JobError> {
    let request = SyncExchangeRequest {
        market: market.clone(),
        now_unix_secs: now()?,
        hours: TREND_HOURS,
    };
    if (force_sync || service.exchange_snapshot(market).is_none())
        && service.sync_exchange(&request).is_err()
        && service.exchange_snapshot(market).is_none()
    {
        drop(service.load_cached_exchange(&request));
    }
    Ok(())
}

pub(super) fn major_rate(
    service: &mut CoreService,
    market: &MarketScope,
) -> Result<(Option<ReferencePrice>, BTreeSet<String>), JobError> {
    ensure_exchange_snapshot(service, market, false)?;
    let observed_leagues = service
        .exchange_snapshot(market)
        .map_or_else(BTreeSet::new, |snapshot| snapshot.observed_leagues.clone());
    let divine = MajorCurrency::Divine.id(market.game);
    let price = service
        .resolve_watched_currency_references(market, [divine.into()], false)
        .remove(divine);
    Ok((price, observed_leagues))
}

pub(super) fn watched_rates(
    service: &mut CoreService,
    market: MarketScope,
    mut currency_ids: BTreeSet<String>,
    force_sync: bool,
) -> Result<WatchedRatesOutput, JobError> {
    ensure_exchange_snapshot(service, &market, force_sync)?;
    let snapshot = service.exchange_snapshot(&market);
    let observed_leagues = snapshot.map_or_else(BTreeSet::new, |s| s.observed_leagues.clone());
    let latest_hour = snapshot.map(|s| s.latest_hour);
    let divine = MajorCurrency::Divine.id(market.game);
    let added_divine = currency_ids.insert(divine.into());
    let trends = currency_ids
        .iter()
        .filter_map(|id| {
            let trend = service.price_trend(&MarketCurrency {
                market: market.clone(),
                currency_id: id.clone(),
            })?;
            Some((id.clone(), trend))
        })
        .collect();
    let mut prices = service.resolve_watched_currency_references(&market, currency_ids, force_sync);
    let major_rate = if added_divine {
        prices.remove(divine)
    } else {
        prices.get(divine).cloned()
    };
    Ok(WatchedRatesOutput {
        market,
        major_rate,
        prices,
        trends,
        latest_hour,
        observed_leagues,
    })
}
