use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use faustx_data::{Catalog, CrossLocaleIndex, CurrencyEntry, LookupKind, LookupRequest, normalize};
use serde::{Deserialize, Serialize};

use crate::http::{HttpError, HttpTransport};
use crate::model::GameVersion;
use crate::statistics::median;

const HOUR: u64 = 3600;
const MAX_HOURS: u8 = 24;
const MAX_BOOK_SPREAD: f64 = 1.5;
const MAX_TRADE_BOOK_DEVIATION: f64 = 1.25;
const MAX_MEDIAN_DEVIATION: f64 = 1.5;

pub const DIVINE_METADATA: &str = "Metadata/Items/Currency/CurrencyModValues";

#[must_use]
pub fn base_metadata(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "Metadata/Items/Currency/CurrencyRerollRare",
        GameVersion::Poe2 => "Metadata/Items/Currency/CurrencyAddModToRare",
    }
}

/// Returns the start of the previous UTC hour, or zero at the Unix epoch.
#[must_use]
pub fn latest_completed_hour(now_unix_secs: u64) -> u64 {
    (now_unix_secs / HOUR * HOUR).saturating_sub(HOUR)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ExchangeSnapshot {
    pub game: GameVersion,
    pub league: String,
    pub latest_hour: u64,
    pub hours_requested: u8,
    pub hours_available: u8,
    /// League names observed in the same public digests as the quotes.
    #[serde(default)]
    pub observed_leagues: BTreeSet<String>,
    /// Keyed by currency metadata ID.
    pub quotes: BTreeMap<String, CurrencyQuote>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CurrencyQuote {
    pub rate_in_base: Option<f64>,
    pub route: RouteDecision,
    pub direct: RouteEstimate,
    pub via_divine: RouteEstimate,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteDecision {
    Base,
    Direct,
    ViaDivine,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct RouteEstimate {
    pub rate_in_base: Option<f64>,
    /// For a bridge route, the minimum supported hours across its two legs.
    pub samples: usize,
    pub rejected_order_book: usize,
    pub rejected_outliers: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CurrencyConversion {
    pub from_metadata_id: String,
    pub to_metadata_id: String,
    pub rate: f64,
    pub amount: f64,
}

#[derive(Debug)]
pub enum ExchangeError {
    Http(HttpError),
    Status(u16),
    Json(serde_json::Error),
    Cache(io::Error),
    NotSynchronized,
    UnknownCurrency(String),
    MissingQuote(String),
    InvalidAmount,
}

impl fmt::Display for ExchangeError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => error.fmt(out),
            Self::Status(status) => write!(out, "exchange HTTP status {status}"),
            Self::Json(error) => write!(out, "invalid exchange snapshot: {error}"),
            Self::Cache(error) => write!(out, "exchange cache: {error}"),
            Self::NotSynchronized => out.write_str("exchange market has not been synchronized"),
            Self::UnknownCurrency(text) => write!(out, "unknown or ambiguous currency: {text:?}"),
            Self::MissingQuote(id) => write!(out, "no exchange rate for {id:?}"),
            Self::InvalidAmount => {
                out.write_str("conversion amount and result must be finite and nonnegative")
            }
        }
    }
}

impl std::error::Error for ExchangeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Cache(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExchangeDiskCache {
    directory: PathBuf,
}

impl ExchangeDiskCache {
    #[must_use]
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn path(&self, game: GameVersion, hour: u64) -> PathBuf {
        let realm = match game {
            GameVersion::Poe1 => "poe1",
            GameVersion::Poe2 => "poe2",
        };
        self.directory.join(format!("{realm}-{hour}.json"))
    }

    fn load(&self, game: GameVersion, hour: u64) -> Result<Option<HourPayload>, ExchangeError> {
        match fs::read_to_string(self.path(game, hour)) {
            Ok(body) => match serde_json::from_str::<HourPayload>(&body) {
                Ok(payload) if payload.is_complete(hour) => Ok(Some(payload)),
                _ => Ok(None),
            },
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.kind() == io::ErrorKind::InvalidData =>
            {
                Ok(None)
            }
            Err(error) => Err(ExchangeError::Cache(error)),
        }
    }

    fn save(&self, game: GameVersion, hour: u64, body: &str) -> Result<(), ExchangeError> {
        fs::create_dir_all(&self.directory).map_err(ExchangeError::Cache)?;
        crate::atomic_file::write(&self.path(game, hour), body.as_bytes())
            .map_err(ExchangeError::Cache)
    }
}

pub struct ExchangeEngine {
    transport: Arc<dyn HttpTransport>,
    cache: Option<ExchangeDiskCache>,
}

impl fmt::Debug for ExchangeEngine {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ExchangeEngine")
            .field("cache", &self.cache)
            .finish_non_exhaustive()
    }
}

impl ExchangeEngine {
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>, cache_directory: Option<PathBuf>) -> Self {
        Self {
            transport,
            cache: cache_directory.map(ExchangeDiskCache::new),
        }
    }

    /// Loads up to 24 completed hourly digests. A missing or unpublished hour
    /// contributes no observations and is left uncached.
    ///
    /// # Errors
    /// Returns an HTTP, JSON, or filesystem error if a digest cannot be loaded.
    pub fn sync(
        &self,
        game: GameVersion,
        league: &str,
        now_unix_secs: u64,
        hours: u8,
    ) -> Result<ExchangeSnapshot, ExchangeError> {
        let latest_hour = latest_completed_hour(now_unix_secs);
        let hours_requested = hours.min(MAX_HOURS);
        let completed = now_unix_secs / HOUR;
        let mut hours_available = 0;
        let mut observed_leagues = BTreeSet::new();
        let mut legs = BTreeMap::<(String, &str), Samples>::new();
        for offset in 0..hours_requested {
            if u64::from(offset) >= completed {
                break;
            }
            let hour = latest_hour - u64::from(offset) * HOUR;
            if let Some(payload) = self.load_hour(game, hour)? {
                hours_available += 1;
                observed_leagues.extend(payload.markets.iter().filter_map(|market| {
                    market
                        .get("league")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                }));
                collect_markets(&mut legs, payload.markets, league, base_metadata(game));
            }
        }
        Ok(ExchangeSnapshot {
            game,
            league: league.to_owned(),
            latest_hour,
            hours_requested,
            hours_available,
            observed_leagues,
            quotes: build_quotes(legs, base_metadata(game)),
        })
    }

    fn load_hour(
        &self,
        game: GameVersion,
        hour: u64,
    ) -> Result<Option<HourPayload>, ExchangeError> {
        if let Some(cache) = &self.cache
            && let Some(payload) = cache.load(game, hour)?
        {
            return Ok(Some(payload));
        }
        let realm = match game {
            GameVersion::Poe1 => "",
            GameVersion::Poe2 => "poe2/",
        };
        let response = self
            .transport
            .get(&format!(
                "https://web.poecdn.com/api/currency-exchange/{realm}{hour}"
            ))
            .map_err(ExchangeError::Http)?;
        if response.status == 404 {
            return Ok(None);
        }
        if !response.is_success() {
            return Err(ExchangeError::Status(response.status));
        }
        let payload: HourPayload =
            serde_json::from_str(&response.body).map_err(ExchangeError::Json)?;
        if !payload.is_complete(hour) {
            return Ok(None);
        }
        if let Some(cache) = &self.cache {
            cache.save(game, hour, &response.body)?;
        }
        Ok(Some(payload))
    }
}

impl ExchangeSnapshot {
    /// Resolves exact names or IDs within this snapshot's game. Alias matches
    /// must also be exact and unambiguous.
    ///
    /// # Errors
    /// Returns an error for unknown currencies, unavailable rates, or invalid amounts.
    pub fn convert_amount(
        &self,
        catalog: &Catalog,
        index: &CrossLocaleIndex,
        from: &str,
        to: &str,
        amount: f64,
    ) -> Result<CurrencyConversion, ExchangeError> {
        if !amount.is_finite() || amount < 0.0 {
            return Err(ExchangeError::InvalidAmount);
        }
        let from = self.resolve(catalog, index, from)?;
        let to = self.resolve(catalog, index, to)?;
        let rate = if from == to {
            1.0
        } else {
            self.rate(from)? / self.rate(to)?
        };
        let amount = rate * amount;
        if !positive(rate) || !amount.is_finite() {
            return Err(ExchangeError::InvalidAmount);
        }
        Ok(CurrencyConversion {
            from_metadata_id: from.to_owned(),
            to_metadata_id: to.to_owned(),
            rate,
            amount,
        })
    }

    fn rate(&self, id: &str) -> Result<f64, ExchangeError> {
        self.quotes
            .get(id)
            .and_then(|quote| quote.rate_in_base)
            .ok_or_else(|| ExchangeError::MissingQuote(id.to_owned()))
    }

    fn resolve<'a>(
        &'a self,
        catalog: &'a Catalog,
        index: &CrossLocaleIndex,
        text: &str,
    ) -> Result<&'a str, ExchangeError> {
        let normalized = normalize(text);
        let currencies = catalog
            .currencies
            .iter()
            .filter(|entry| entry.game == self.game);
        if normalized.is_empty() {
            return Err(ExchangeError::UnknownCurrency(text.to_owned()));
        }
        if let Some(entry) = currencies.clone().find(|entry| {
            normalize(&entry.id) == normalized || normalize(&entry.metadata_id) == normalized
        }) {
            return self
                .metadata_for(catalog, entry)
                .ok_or_else(|| ExchangeError::MissingQuote(entry.id.clone()));
        }
        if let Some(id) = self.quotes.keys().find(|id| normalize(id) == normalized) {
            return Ok(id);
        }
        let hits = index.lookup(&LookupRequest {
            query: text.to_owned(),
            game: Some(self.game),
            kind: Some(LookupKind::Currency),
            limit: Some(usize::MAX),
        });
        let exact_ids: BTreeSet<_> = hits
            .iter()
            .filter(|hit| hit.score == 100)
            .map(|hit| hit.id.as_str())
            .collect();
        if exact_ids.len() == 1
            && let Some(entry) = currencies
                .clone()
                .find(|entry| exact_ids.contains(entry.id.as_str()))
        {
            return self
                .metadata_for(catalog, entry)
                .ok_or_else(|| ExchangeError::MissingQuote(entry.id.clone()));
        }
        Err(ExchangeError::UnknownCurrency(text.to_owned()))
    }

    fn metadata_for<'a>(&'a self, catalog: &Catalog, entry: &'a CurrencyEntry) -> Option<&'a str> {
        if !entry.metadata_id.is_empty() {
            return Some(&entry.metadata_id);
        }
        let stem = entry.exchange_icon_stem.as_deref()?;
        let mut candidates = self
            .quotes
            .keys()
            .filter(|id| id.rsplit('/').next() == Some(stem));
        let id = candidates.next()?;
        let shared = catalog.currencies.iter().any(|other| {
            other.game == self.game
                && other.id != entry.id
                && (other.exchange_icon_stem.as_deref() == Some(stem) || &other.metadata_id == id)
        });
        (candidates.next().is_none() && !shared).then_some(id)
    }
}

#[derive(Deserialize)]
struct HourPayload {
    next_change_id: Option<u64>,
    markets: Vec<serde_json::Value>,
}

impl HourPayload {
    fn is_complete(&self, hour: u64) -> bool {
        self.next_change_id.is_none_or(|next| next > hour)
    }
}

type Quantities = BTreeMap<String, f64>;

#[derive(Deserialize)]
struct Market {
    league: String,
    #[serde(rename = "market_pair")]
    pair: [String; 2],
    volume_traded: Quantities,
    lowest_ratio: Quantities,
    highest_ratio: Quantities,
    lowest_stock: Quantities,
    highest_stock: Quantities,
}

fn positive(number: f64) -> bool {
    number.is_finite() && number > 0.0
}

impl Market {
    fn supported_rate(&self, currency: &str, reference: &str) -> Option<f64> {
        let ratio = |values: &Quantities| {
            let from = *values.get(currency)?;
            let to = *values.get(reference)?;
            let rate = to / from;
            (positive(from) && positive(to) && positive(rate)).then_some(rate)
        };
        for stock in [&self.lowest_stock, &self.highest_stock] {
            if ![currency, reference]
                .into_iter()
                .all(|key| stock.get(key).is_some_and(|value| positive(*value)))
            {
                return None;
            }
        }
        let a = ratio(&self.lowest_ratio)?;
        let b = ratio(&self.highest_ratio)?;
        let (low, high) = (a.min(b), a.max(b));
        let traded = ratio(&self.volume_traded)?;
        (high / low <= MAX_BOOK_SPREAD
            && low / traded <= MAX_TRADE_BOOK_DEVIATION
            && traded / high <= MAX_TRADE_BOOK_DEVIATION)
            .then_some(traded)
    }
}

#[derive(Default)]
struct Samples {
    rates: Vec<f64>,
    rejected_order_book: usize,
}

impl Samples {
    fn estimate(mut self) -> RouteEstimate {
        self.rates.sort_by(f64::total_cmp);
        let initial_median = median(&self.rates);
        let count = self.rates.len();
        if let Some(center) = initial_median {
            self.rates.retain(|rate| {
                rate / center <= MAX_MEDIAN_DEVIATION && center / rate <= MAX_MEDIAN_DEVIATION
            });
        }
        RouteEstimate {
            rate_in_base: median(&self.rates),
            samples: self.rates.len(),
            rejected_order_book: self.rejected_order_book,
            rejected_outliers: count - self.rates.len(),
        }
    }
}

fn collect_markets<'a>(
    legs: &mut BTreeMap<(String, &'a str), Samples>,
    rows: Vec<serde_json::Value>,
    league: &str,
    base: &'a str,
) {
    let mut hourly = BTreeMap::new();
    for row in rows {
        let Ok(market) = serde_json::from_value::<Market>(row) else {
            continue;
        };
        if market.league != league {
            continue;
        }
        let [a, b] = market.pair.each_ref().map(String::as_str);
        let (currency, reference) = match (a, b) {
            (a, b) if b == base => (a, base),
            (a, b) if a == base => (b, base),
            (a, DIVINE_METADATA) => (a, DIVINE_METADATA),
            (DIVINE_METADATA, b) => (b, DIVINE_METADATA),
            _ => continue,
        };
        if currency.is_empty() || currency == reference {
            continue;
        }
        let rate = market.supported_rate(currency, reference);
        hourly
            .entry((currency.to_owned(), reference))
            .and_modify(|previous: &mut Option<f64>| *previous = previous.or(rate))
            .or_insert(rate);
    }
    for (key, rate) in hourly {
        let samples = legs.entry(key).or_default();
        if let Some(rate) = rate {
            samples.rates.push(rate);
        } else {
            samples.rejected_order_book += 1;
        }
    }
}

fn build_quotes<'a>(
    mut legs: BTreeMap<(String, &'a str), Samples>,
    base: &'a str,
) -> BTreeMap<String, CurrencyQuote> {
    let mut estimates: BTreeMap<String, (RouteEstimate, RouteEstimate)> = BTreeMap::new();
    let divine = legs
        .remove(&(DIVINE_METADATA.to_owned(), base))
        .map_or_else(RouteEstimate::default, Samples::estimate);
    estimates.entry(DIVINE_METADATA.to_owned()).or_default().0 = divine;
    for ((currency, reference), samples) in legs {
        let entry = estimates.entry(currency).or_default();
        if reference == base {
            entry.0 = samples.estimate();
        } else {
            entry.1 = bridge_estimate(samples.estimate(), divine);
        }
    }
    let mut quotes: BTreeMap<_, _> = estimates
        .into_iter()
        .map(|(currency, (direct, via_divine))| {
            let (route, rate_in_base) = match (direct.rate_in_base, via_divine.rate_in_base) {
                (_, Some(rate)) if via_divine.samples > direct.samples => {
                    (RouteDecision::ViaDivine, Some(rate))
                }
                (Some(rate), _) => (RouteDecision::Direct, Some(rate)),
                (_, Some(rate)) => (RouteDecision::ViaDivine, Some(rate)),
                _ => (RouteDecision::Unavailable, None),
            };
            (
                currency,
                CurrencyQuote {
                    rate_in_base,
                    route,
                    direct,
                    via_divine,
                },
            )
        })
        .collect();
    quotes.insert(
        base.to_owned(),
        CurrencyQuote {
            rate_in_base: Some(1.0),
            route: RouteDecision::Base,
            direct: RouteEstimate::default(),
            via_divine: RouteEstimate::default(),
        },
    );
    quotes
}

fn bridge_estimate(first: RouteEstimate, second: RouteEstimate) -> RouteEstimate {
    RouteEstimate {
        rate_in_base: first
            .rate_in_base
            .zip(second.rate_in_base)
            .map(|(a, b)| a * b)
            .filter(|rate| positive(*rate)),
        samples: first.samples.min(second.samples),
        rejected_order_book: first.rejected_order_book + second.rejected_order_book,
        rejected_outliers: first.rejected_outliers + second.rejected_outliers,
    }
}
