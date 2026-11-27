use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::{
    ConvertCurrencyRequest, CoreService, GameVersion, MarketScope, PriceCheckRequest,
    SavedTradeBookmark, SavedTradeFolder, SavedTradeStore, SyncExchangeRequest, TradeQuery,
    exchange::{CurrencyConversion, ExchangeSnapshot},
    http::UreqTransport,
    trade_client::{PriceCheckResult, TradeClientError},
};
use faustx_data::{Catalog, CrossLocaleIndex, ImportReport};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

pub type Dictionary = (Arc<Catalog>, Arc<CrossLocaleIndex>);

pub enum Job {
    Leagues(GameVersion),
    Prices(PriceCheckRequest),
    Catalog(GameVersion),
    Exchange(MarketScope),
    Convert(ConvertCurrencyRequest),
    Save {
        query: TradeQuery,
        league: String,
        title: String,
    },
}

pub enum Event {
    Ready {
        dictionary: Dictionary,
        saved_count: usize,
        warnings: Vec<String>,
    },
    Complete(Result<Output, JobError>),
}

pub enum Output {
    Leagues(GameVersion, Vec<String>),
    Prices(PriceCheckResult),
    Catalog(Dictionary, ImportReport, Option<String>),
    Exchange(MarketScope, ExchangeSnapshot),
    Convert(CurrencyConversion),
    Saved(usize),
}

pub enum JobError {
    RateLimit(u64),
    Detail(String),
}

impl From<TradeClientError> for JobError {
    fn from(error: TradeClientError) -> Self {
        match error {
            TradeClientError::RateLimited { retry_after } => {
                Self::RateLimit(retry_after.as_secs() + u64::from(retry_after.subsec_nanos() != 0))
            }
            error => Self::Detail(error.to_string()),
        }
    }
}

pub fn start(
    directory: Option<PathBuf>,
) -> io::Result<(mpsc::Sender<Job>, UnboundedReceiver<Event>)> {
    let (sender, jobs) = mpsc::channel();
    let (receiver_events, events) = unbounded();
    std::thread::Builder::new()
        .name("faustx-core".into())
        .spawn(move || run(directory.as_deref(), &jobs, &receiver_events))?;
    Ok((sender, events))
}

fn run(directory: Option<&Path>, jobs: &mpsc::Receiver<Job>, events: &UnboundedSender<Event>) {
    let mut warnings = Vec::new();
    let catalog = directory
        .and_then(|directory| load_catalog(directory, &mut warnings))
        .unwrap_or_else(Catalog::builtin_seed);
    let mut service = CoreService::with_transport(
        catalog,
        Arc::new(UreqTransport::default()),
        directory.map(|path| path.join("exchange-cache")),
    );
    if let Some(directory) = directory {
        let path = directory.join("saved-trades.json");
        let result = path
            .try_exists()
            .map_err(|error| error.to_string())
            .and_then(|exists| {
                if exists {
                    service
                        .load_saved_trades(path)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                } else {
                    Ok(())
                }
            });
        if let Err(error) = result {
            warnings.push(format!("saved-trades.json · {error}"));
        }
    }
    if events
        .unbounded_send(Event::Ready {
            dictionary: service.dictionary(),
            saved_count: count_saved(service.saved_trades()),
            warnings,
        })
        .is_err()
    {
        return;
    }
    for job in jobs {
        if events
            .unbounded_send(Event::Complete(execute(job, directory, &mut service)))
            .is_err()
        {
            break;
        }
    }
}

fn load_catalog(directory: &Path, warnings: &mut Vec<String>) -> Option<Catalog> {
    let result = match File::open(directory.join("catalog.json")) {
        Ok(file) => Catalog::read_json(io::BufReader::new(file)).map_err(io::Error::from),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => Err(error),
    };
    result
        .map_err(|error| warnings.push(format!("catalog.json · {error}")))
        .ok()
}

fn execute(
    job: Job,
    directory: Option<&Path>,
    service: &mut CoreService,
) -> Result<Output, JobError> {
    match job {
        Job::Leagues(game) => Ok(Output::Leagues(
            game,
            service
                .fetch_leagues(game)?
                .into_iter()
                .map(|league| league.id)
                .collect(),
        )),
        Job::Prices(request) => Ok(Output::Prices(service.search_prices(&request)?)),
        Job::Catalog(game) => {
            let report = service.sync_official_catalog(game)?;
            let warning = directory.and_then(|path| {
                fs::create_dir_all(path)
                    .and_then(|()| service.save_catalog(&path.join("catalog.json")))
                    .err()
                    .map(|error| error.to_string())
            });
            Ok(Output::Catalog(service.dictionary(), report, warning))
        }
        Job::Exchange(market) => Ok(Output::Exchange(
            market.clone(),
            exchange_snapshot(service, market)?,
        )),
        Job::Convert(request) => service
            .convert_currency(&request)
            .map(Output::Convert)
            .map_err(|error| JobError::Detail(error.to_string())),
        Job::Save {
            query,
            league,
            title,
        } => {
            let directory =
                directory.ok_or_else(|| JobError::Detail("No data directory".into()))?;
            fs::create_dir_all(directory).map_err(|error| JobError::Detail(error.to_string()))?;
            let mut store = service.saved_trades().clone();
            add_bookmark(&mut store, query, league, title);
            let count = count_saved(&store);
            service
                .save_saved_trades(directory.join("saved-trades.json"), store)
                .map_err(|error| JobError::Detail(error.to_string()))?;
            Ok(Output::Saved(count))
        }
    }
}

fn exchange_snapshot(
    service: &mut CoreService,
    market: MarketScope,
) -> Result<ExchangeSnapshot, JobError> {
    // One completed hour keeps a first sync to a single hourly download.
    let request = SyncExchangeRequest {
        market,
        now_unix_secs: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| JobError::Detail(error.to_string()))?
            .as_secs(),
        hours: 1,
    };
    service
        .sync_exchange(&request)
        .cloned()
        .map_err(|error| JobError::Detail(error.to_string()))
}

fn count_saved(store: &SavedTradeStore) -> usize {
    store
        .folders
        .iter()
        .map(|folder| folder.bookmarks.len())
        .sum()
}

fn add_bookmark(store: &mut SavedTradeStore, query: TradeQuery, league: String, title: String) {
    const FOLDER: &str = "faustx-price-check";
    let mut number = count_saved(store) + 1;
    let id = loop {
        let candidate = format!("{FOLDER}-{number}");
        if !store
            .folders
            .iter()
            .flat_map(|folder| &folder.bookmarks)
            .any(|entry| entry.id == candidate)
        {
            break candidate;
        }
        number += 1;
    };
    if !store.folders.iter().any(|folder| folder.id == FOLDER) {
        store.folders.push(SavedTradeFolder {
            id: FOLDER.into(),
            title: "Faustx Price Check".into(),
            bookmarks: Vec::new(),
        });
    }
    if let Some(folder) = store.folders.iter_mut().find(|folder| folder.id == FOLDER) {
        folder.bookmarks.push(SavedTradeBookmark {
            id,
            title,
            game: query.game,
            league,
            query,
            tags: Vec::new(),
            note: String::new(),
            target_price_note: String::new(),
        });
    }
}
