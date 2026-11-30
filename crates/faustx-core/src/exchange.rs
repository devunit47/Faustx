use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use faustx_data::{CatalogView, CurrencyRef, LookupIndex, LookupKind, LookupRequest, normalize};
use serde::{Deserialize, Serialize};
use serde_json::Number;

use crate::custom_rates::CustomRateStore;
use crate::http::{HttpError, HttpTransport};
use crate::model::GameVersion;
use crate::rate_limit::{GggHost, GggRateLimits, RateLimitHeaders};
use crate::statistics::median;

const HOUR: u64 = 3600;
const MAX_HOURS: u8 = 24;
const RETENTION_HOURS: u64 = 48;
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
    /// Chronological, base-denominated observations keyed by currency metadata ID.
    #[serde(default)]
    pub hourly_prices: BTreeMap<String, Vec<PricePoint>>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct PricePoint {
    pub hour_unix_secs: u64,
    pub price: f64,
    /// Number of units traded for this currency on the observed market leg.
    pub volume: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceTrend {
    pub currency_id: String,
    pub quote_currency: String,
    pub points: Vec<PricePoint>,
    pub min_price: f64,
    pub max_price: f64,
    pub latest_price: f64,
    pub change_percent: Option<f64>,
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
    #[serde(default)]
    pub used_custom_rate: bool,
}

#[derive(Debug)]
pub enum ExchangeError {
    Http(HttpError),
    Status(u16),
    RateLimited { retry_after: Duration },
    StateUnavailable,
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
            Self::RateLimited { retry_after } => {
                write!(
                    out,
                    "exchange rate limited; retry in {} seconds",
                    retry_after.as_secs()
                )
            }
            Self::StateUnavailable => out.write_str("exchange request state is unavailable"),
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

    fn prune(&self, now_unix_secs: u64) {
        let cutoff = (now_unix_secs / HOUR * HOUR).saturating_sub(RETENTION_HOURS * HOUR);
        let Ok(entries) = fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some((realm, hour_text)) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|name| name.split_once('-'))
            else {
                continue;
            };
            if matches!(realm, "poe1" | "poe2")
                && let Ok(hour) = hour_text.parse::<u64>()
                && hour < cutoff
                && hour.is_multiple_of(HOUR)
                && hour.to_string() == hour_text
                && entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                drop(fs::remove_file(entry.path()));
            }
        }
    }
}

pub struct ExchangeEngine {
    transport: Arc<dyn HttpTransport>,
    cache: Option<ExchangeDiskCache>,
    unpublished_until: Mutex<HashMap<(GameVersion, u64), u64>>,
    rate_limits: GggRateLimits,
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
            unpublished_until: Mutex::default(),
            rate_limits: GggRateLimits::default(),
        }
    }

    pub(crate) fn set_rate_limits(&mut self, rate_limits: GggRateLimits) {
        self.rate_limits = rate_limits;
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
        if let Some(cache) = &self.cache {
            cache.prune(now_unix_secs);
        }
        let started = Instant::now();
        Self::collect_window(game, league, now_unix_secs, hours, |hour| {
            self.load_hour(game, hour, || {
                now_unix_secs.saturating_add(started.elapsed().as_secs())
            })
        })
    }

    pub(crate) fn sync_cached(
        &self,
        game: GameVersion,
        league: &str,
        now_unix_secs: u64,
        hours: u8,
    ) -> Result<ExchangeSnapshot, ExchangeError> {
        Self::collect_window(game, league, now_unix_secs, hours, |hour| {
            self.cache
                .as_ref()
                .map_or(Ok(None), |cache| cache.load(game, hour))
        })
    }

    fn collect_window(
        game: GameVersion,
        league: &str,
        now_unix_secs: u64,
        hours: u8,
        load_hour: impl Fn(u64) -> Result<Option<HourPayload>, ExchangeError>,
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
            if let Some(payload) = load_hour(hour)? {
                hours_available += 1;
                observed_leagues.extend(payload.markets.iter().filter_map(|market| {
                    market
                        .get("league")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                }));
                collect_markets(
                    &mut legs,
                    payload.markets,
                    league,
                    base_metadata(game),
                    hour,
                );
            }
        }
        let (quotes, hourly_prices) = build_quotes(legs, base_metadata(game));
        Ok(ExchangeSnapshot {
            game,
            league: league.to_owned(),
            latest_hour,
            hours_requested,
            hours_available,
            observed_leagues,
            quotes,
            hourly_prices,
        })
    }

    fn load_hour(
        &self,
        game: GameVersion,
        hour: u64,
        now_unix_secs: impl Fn() -> u64,
    ) -> Result<Option<HourPayload>, ExchangeError> {
        let mut unpublished_until = self
            .unpublished_until
            .lock()
            .map_err(|_| ExchangeError::StateUnavailable)?;
        if let Some(cache) = &self.cache
            && let Some(payload) = cache.load(game, hour)?
        {
            return Ok(Some(payload));
        }
        let now = now_unix_secs();
        unpublished_until.retain(|_, until| *until > now);
        if unpublished_until.contains_key(&(game, hour)) {
            return Ok(None);
        }
        let (realm, endpoint) = match game {
            GameVersion::Poe1 => ("", "poe1/currency-exchange"),
            GameVersion::Poe2 => ("poe2/", "poe2/currency-exchange"),
        };
        let mut limiter = self
            .rate_limits
            .lock(GggHost::Exchange)
            .map_err(|_| ExchangeError::StateUnavailable)?;
        let retry_after = limiter.wait_time(endpoint, self.rate_limits.elapsed());
        if !retry_after.is_zero() {
            return Err(ExchangeError::RateLimited { retry_after });
        }
        let response = self
            .transport
            .get(&format!(
                "https://web.poecdn.com/api/currency-exchange/{realm}{hour}"
            ))
            .map_err(ExchangeError::Http)?;
        let retry_after = limiter.observe(
            endpoint,
            self.rate_limits.elapsed(),
            response.status,
            RateLimitHeaders::parse(&response.headers),
        );
        drop(limiter);
        if response.status == 429 {
            return Err(ExchangeError::RateLimited { retry_after });
        }
        if response.status == 404 {
            return Ok(None);
        }
        if !response.is_success() {
            return Err(ExchangeError::Status(response.status));
        }
        let payload: HourPayload =
            serde_json::from_str(&response.body).map_err(ExchangeError::Json)?;
        if !payload.is_complete(hour) {
            let next_hour = (now_unix_secs() / HOUR)
                .saturating_add(1)
                .saturating_mul(HOUR);
            unpublished_until.insert((game, hour), next_hour);
            return Ok(None);
        }
        if let Some(cache) = &self.cache {
            cache.save(game, hour, &response.body)?;
        }
        Ok(Some(payload))
    }
}

impl ExchangeSnapshot {
    /// Returns chronological observations in the last 24 completed hours of
    /// the snapshot. Hours without supported rates are omitted.
    #[must_use]
    pub fn price_trend(&self, currency_id: &str) -> Option<PriceTrend> {
        let window_start = self
            .latest_hour
            .saturating_sub(u64::from(MAX_HOURS - 1) * HOUR);
        let mut points: Vec<_> = self
            .hourly_prices
            .get(currency_id)?
            .iter()
            .copied()
            .filter(|point| {
                (window_start..=self.latest_hour).contains(&point.hour_unix_secs)
                    && positive(point.price)
            })
            .collect();
        points.sort_by_key(|point| point.hour_unix_secs);
        points.dedup_by_key(|point| point.hour_unix_secs);
        let first = points.first()?.price;
        let latest_price = points.last()?.price;
        let (min_price, max_price) = points.iter().fold((first, first), |(min, max), point| {
            (min.min(point.price), max.max(point.price))
        });
        let change = (latest_price / first - 1.0) * 100.0;
        Some(PriceTrend {
            currency_id: currency_id.to_owned(),
            quote_currency: base_metadata(self.game).to_owned(),
            min_price,
            max_price,
            latest_price,
            change_percent: (points.len() > 1 && change.is_finite()).then_some(change),
            points,
        })
    }

    /// Resolves exact names or IDs within this snapshot's game. Alias matches
    /// must also be exact and unambiguous.
    ///
    /// # Errors
    /// Returns an error for unknown currencies, unavailable rates, or invalid amounts.
    pub fn convert_amount(
        &self,
        catalog: &dyn CatalogView,
        index: &dyn LookupIndex,
        from: &str,
        to: &str,
        amount: f64,
    ) -> Result<CurrencyConversion, ExchangeError> {
        ConversionRates {
            game: self.game,
            league: &self.league,
            snapshot: Some(self),
            custom: None,
        }
        .convert(catalog, index, from, to, amount)
    }
}

pub(crate) struct ConversionRates<'a> {
    pub game: GameVersion,
    pub league: &'a str,
    pub snapshot: Option<&'a ExchangeSnapshot>,
    pub custom: Option<&'a CustomRateStore>,
}

impl ConversionRates<'_> {
    pub(crate) fn valuation_quote<'a>(
        &'a self,
        catalog: &'a dyn CatalogView,
        index: &dyn LookupIndex,
        query: &str,
    ) -> Result<(&'a str, Option<CurrencyRef<'a>>, f64, bool), ExchangeError> {
        let (id, entry) = self.resolve(catalog, index, query)?;
        let custom = self.custom_rate_for(id, entry);
        let rate = self.rate(id, custom)?;
        if !positive(rate) {
            return Err(ExchangeError::MissingQuote(id.to_owned()));
        }
        Ok((id, entry, rate, custom.is_some()))
    }

    pub(crate) fn convert(
        &self,
        catalog: &dyn CatalogView,
        index: &dyn LookupIndex,
        from: &str,
        to: &str,
        amount: f64,
    ) -> Result<CurrencyConversion, ExchangeError> {
        if self.snapshot.is_none()
            && self
                .custom
                .is_none_or(|rates| rates.market_rates(self.game, self.league).next().is_none())
        {
            return Err(ExchangeError::NotSynchronized);
        }
        if !amount.is_finite() || amount < 0.0 {
            return Err(ExchangeError::InvalidAmount);
        }
        let (from, from_entry) = self.resolve(catalog, index, from)?;
        let (to, to_entry) = self.resolve(catalog, index, to)?;
        let from_custom = self.custom_rate_for(from, from_entry);
        let to_custom = self.custom_rate_for(to, to_entry);
        let used_custom_rate = from != to && (from_custom.is_some() || to_custom.is_some());
        if self.snapshot.is_none() && !used_custom_rate {
            return Err(ExchangeError::NotSynchronized);
        }
        let rate = if from == to {
            1.0
        } else {
            self.rate(from, from_custom)? / self.rate(to, to_custom)?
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
            used_custom_rate,
        })
    }

    fn rate(&self, id: &str, custom: Option<f64>) -> Result<f64, ExchangeError> {
        if self.snapshot.is_none() && id == base_metadata(self.game) {
            return Ok(1.0);
        }
        custom
            .or_else(|| {
                self.snapshot
                    .and_then(|snapshot| snapshot.quotes.get(id))
                    .and_then(|quote| quote.rate_in_base)
            })
            .ok_or_else(|| ExchangeError::MissingQuote(id.to_owned()))
    }

    fn custom_rate_for(&self, id: &str, entry: Option<CurrencyRef<'_>>) -> Option<f64> {
        if id == base_metadata(self.game) {
            return None;
        }
        self.custom_rate(id)
            .or_else(|| entry.and_then(|entry| self.custom_rate(entry.id)))
    }

    fn custom_rate(&self, id: &str) -> Option<f64> {
        self.custom?
            .get_rate(self.game, self.league, id)
            .map(|entry| entry.base_amount)
    }

    pub(crate) fn resolve<'a>(
        &'a self,
        catalog: &'a dyn CatalogView,
        index: &dyn LookupIndex,
        text: &str,
    ) -> Result<(&'a str, Option<CurrencyRef<'a>>), ExchangeError> {
        let normalized = normalize(text);
        let currencies = || catalog.currencies().filter(|entry| entry.game == self.game);
        if normalized.is_empty() {
            return Err(ExchangeError::UnknownCurrency(text.to_owned()));
        }
        if let Some(entry) = currencies().find(|entry| {
            normalize(entry.id) == normalized || normalize(entry.metadata_id) == normalized
        }) {
            return self.resolve_entry(catalog, entry);
        }
        if let Some(id) = self.snapshot.and_then(|snapshot| {
            snapshot
                .quotes
                .keys()
                .find(|id| normalize(id) == normalized)
        }) {
            let entry = currencies().find(|entry| {
                entry.exchange_icon_stem == id.rsplit('/').next()
                    && self.metadata_for(catalog, *entry) == Some(id.as_str())
            });
            return Ok((id, entry));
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
            && let Some(entry) = currencies().find(|entry| exact_ids.contains(entry.id))
        {
            return self.resolve_entry(catalog, entry);
        }
        if let Some(rates) = self.custom
            && let Some(entry) = rates
                .market_rates(self.game, self.league)
                .find(|entry| normalize(&entry.currency_id) == normalized)
        {
            return Ok((&entry.currency_id, None));
        }
        if self.snapshot.is_none() && normalize(base_metadata(self.game)) == normalized {
            return Ok((base_metadata(self.game), None));
        }
        Err(ExchangeError::UnknownCurrency(text.to_owned()))
    }

    fn resolve_entry<'a>(
        &'a self,
        catalog: &dyn CatalogView,
        entry: CurrencyRef<'a>,
    ) -> Result<(&'a str, Option<CurrencyRef<'a>>), ExchangeError> {
        self.metadata_for(catalog, entry)
            .or_else(|| self.custom_rate(entry.id).map(|_| entry.id))
            .map(|id| (id, Some(entry)))
            .ok_or_else(|| ExchangeError::MissingQuote(entry.id.to_owned()))
    }

    fn metadata_for<'a>(
        &'a self,
        catalog: &dyn CatalogView,
        entry: CurrencyRef<'a>,
    ) -> Option<&'a str> {
        if !entry.metadata_id.is_empty() {
            return Some(entry.metadata_id);
        }
        let stem = entry.exchange_icon_stem?;
        let mut candidates = self
            .snapshot?
            .quotes
            .keys()
            .filter(|id| id.rsplit('/').next() == Some(stem));
        let id = candidates.next()?;
        let shared = catalog.currencies().any(|other| {
            other.game == self.game
                && other.id != entry.id
                && (other.exchange_icon_stem == Some(stem) || other.metadata_id == id)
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
    volume_traded: BTreeMap<String, Number>,
    lowest_ratio: Quantities,
    highest_ratio: Quantities,
    lowest_stock: Quantities,
    highest_stock: Quantities,
}

fn positive(number: f64) -> bool {
    number.is_finite() && number > 0.0
}

impl Market {
    fn supported_point(&self, currency: &str, reference: &str, hour: u64) -> Option<PricePoint> {
        let ratio = |from: f64, to: f64| {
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
        let a = ratio(
            *self.lowest_ratio.get(currency)?,
            *self.lowest_ratio.get(reference)?,
        )?;
        let b = ratio(
            *self.highest_ratio.get(currency)?,
            *self.highest_ratio.get(reference)?,
        )?;
        let (low, high) = (a.min(b), a.max(b));
        let units = self.volume_traded.get(currency)?;
        let traded = ratio(
            units.as_f64()?,
            self.volume_traded.get(reference)?.as_f64()?,
        )?;
        (high / low <= MAX_BOOK_SPREAD
            && low / traded <= MAX_TRADE_BOOK_DEVIATION
            && traded / high <= MAX_TRADE_BOOK_DEVIATION)
            .then(|| PricePoint {
                hour_unix_secs: hour,
                price: traded,
                volume: units.as_u64().unwrap_or_default(),
            })
    }
}

#[derive(Default)]
struct Samples {
    points: Vec<PricePoint>,
    rejected_order_book: usize,
}

#[derive(Default)]
struct EstimatedLeg {
    estimate: RouteEstimate,
    points: Vec<PricePoint>,
}

impl Samples {
    fn estimate(mut self) -> EstimatedLeg {
        self.points.sort_by(|a, b| a.price.total_cmp(&b.price));
        let mut rates: Vec<_> = self.points.iter().map(|point| point.price).collect();
        let count = rates.len();
        if let Some(center) = median(&rates) {
            self.points.retain(|point| {
                point.price / center <= MAX_MEDIAN_DEVIATION
                    && center / point.price <= MAX_MEDIAN_DEVIATION
            });
            rates.clear();
            rates.extend(self.points.iter().map(|point| point.price));
        }
        let estimate = RouteEstimate {
            rate_in_base: median(&rates),
            samples: self.points.len(),
            rejected_order_book: self.rejected_order_book,
            rejected_outliers: count - self.points.len(),
        };
        EstimatedLeg {
            estimate,
            points: self.points,
        }
    }
}

fn collect_markets<'a>(
    legs: &mut BTreeMap<(String, &'a str), Samples>,
    rows: Vec<serde_json::Value>,
    league: &str,
    base: &'a str,
    hour: u64,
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
        let point = market.supported_point(currency, reference, hour);
        hourly
            .entry((currency.to_owned(), reference))
            .and_modify(|previous: &mut Option<PricePoint>| *previous = previous.or(point))
            .or_insert(point);
    }
    for (key, point) in hourly {
        let samples = legs.entry(key).or_default();
        if let Some(point) = point {
            samples.points.push(point);
        } else {
            samples.rejected_order_book += 1;
        }
    }
}

type HourlyPrices = BTreeMap<String, Vec<PricePoint>>;

fn build_quotes<'a>(
    mut legs: BTreeMap<(String, &'a str), Samples>,
    base: &'a str,
) -> (BTreeMap<String, CurrencyQuote>, HourlyPrices) {
    let mut estimates = BTreeMap::<String, (EstimatedLeg, Option<EstimatedLeg>)>::new();
    let divine = legs
        .remove(&(DIVINE_METADATA.to_owned(), base))
        .map_or_else(EstimatedLeg::default, Samples::estimate);
    for ((currency, reference), samples) in legs {
        let entry = estimates.entry(currency).or_default();
        if reference == base {
            entry.0 = samples.estimate();
        } else {
            entry.1 = Some(samples.estimate());
        }
    }
    let mut quotes = BTreeMap::new();
    let mut hourly_prices = BTreeMap::new();
    for (currency, (direct, via_divine)) in estimates {
        let via_divine =
            via_divine.map_or_else(EstimatedLeg::default, |leg| bridge_leg(leg, &divine));
        let quote = make_quote(direct.estimate, via_divine.estimate);
        let mut bridged: BTreeMap<_, _> = via_divine
            .points
            .into_iter()
            .map(|point| (point.hour_unix_secs, point))
            .collect();
        let mut points: BTreeMap<_, _> = direct
            .points
            .into_iter()
            .map(|point| (point.hour_unix_secs, point))
            .collect();
        if quote.route == RouteDecision::ViaDivine {
            points.append(&mut bridged);
        } else {
            for (hour, point) in bridged {
                points.entry(hour).or_insert(point);
            }
        }
        if !points.is_empty() {
            hourly_prices.insert(currency.clone(), points.into_values().collect());
        }
        quotes.insert(currency, quote);
    }
    if !divine.points.is_empty() {
        let mut points = divine.points;
        points.sort_by_key(|point| point.hour_unix_secs);
        hourly_prices.insert(DIVINE_METADATA.to_owned(), points);
    }
    quotes.insert(
        DIVINE_METADATA.to_owned(),
        make_quote(divine.estimate, RouteEstimate::default()),
    );
    quotes.insert(
        base.to_owned(),
        CurrencyQuote {
            rate_in_base: Some(1.0),
            route: RouteDecision::Base,
            direct: RouteEstimate::default(),
            via_divine: RouteEstimate::default(),
        },
    );
    (quotes, hourly_prices)
}

fn make_quote(direct: RouteEstimate, via_divine: RouteEstimate) -> CurrencyQuote {
    let (route, rate_in_base) = match (direct.rate_in_base, via_divine.rate_in_base) {
        (_, Some(rate)) if via_divine.samples > direct.samples => {
            (RouteDecision::ViaDivine, Some(rate))
        }
        (Some(rate), _) => (RouteDecision::Direct, Some(rate)),
        (_, Some(rate)) => (RouteDecision::ViaDivine, Some(rate)),
        _ => (RouteDecision::Unavailable, None),
    };
    CurrencyQuote {
        rate_in_base,
        route,
        direct,
        via_divine,
    }
}

fn bridge_leg(leg: EstimatedLeg, divine: &EstimatedLeg) -> EstimatedLeg {
    let points = leg
        .points
        .into_iter()
        .filter_map(|point| {
            let reference = divine
                .points
                .iter()
                .find(|reference| reference.hour_unix_secs == point.hour_unix_secs)?;
            let price = point.price * reference.price;
            positive(price).then_some(PricePoint { price, ..point })
        })
        .collect();
    let mut bridge = Samples {
        points,
        rejected_order_book: leg.estimate.rejected_order_book + divine.estimate.rejected_order_book,
    }
    .estimate();
    bridge.estimate.rejected_outliers +=
        leg.estimate.rejected_outliers + divine.estimate.rejected_outliers;
    bridge
}
