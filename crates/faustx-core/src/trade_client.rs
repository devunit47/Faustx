use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use faustx_data::{Catalog, CompiledCatalog};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::http::{HttpError, HttpTransport};
use crate::model::{GameVersion, Locale, TradeQuery, VisceraGrade};
use crate::query::encode_segment;
use crate::rate_limit::GggHost;

mod cache;
mod catalog;
mod listing;
mod prices;
#[cfg(test)]
mod tests;

pub use crate::rate_limit::{
    GggRateLimits, RateLimitHeaders, RateLimitWindow, RateLimiter, TradePace,
};
pub use catalog::OfficialTradeData;
pub(crate) use catalog::compile_catalog;
pub use listing::{
    ListingExtended, ListingItemDetails, ListingMod, ListingModStyle, ListingProperty,
    PriceListing, SellerStatus,
};
pub(crate) use prices::base_trade_currency;
pub use prices::{
    CurrencyPrices, ExtraMajorSearchStatus, ListingPriceRates, PriceCheckResult, PriceSummary,
    summarize_listings, unique_seller_listings,
};

use cache::{CACHE_CAPACITY, CacheKey, ClientState};
use listing::FetchedListing;

const EN_HOST: &str = "https://www.pathofexile.com";
const JA_HOST: &str = "https://jp.pathofexile.com";
pub const LISTINGS_PER_FETCH: usize = 10;
const MAX_SEARCH_IDS: usize = 100;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TradeLeague {
    pub id: String,
    #[serde(default, alias = "text")]
    pub name: Option<String>,
    pub realm: Option<String>,
}

#[derive(Deserialize)]
struct LeagueEntry {
    #[serde(flatten)]
    league: TradeLeague,
    #[serde(default)]
    rules: Vec<LeagueRule>,
}

#[derive(Deserialize)]
struct LeagueRule {
    id: String,
}

#[must_use]
pub fn is_trade_league_name(name: &str) -> bool {
    let mut tokens = name
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty());
    let Some(first) = tokens.next() else {
        return false;
    };
    let mut previous = ("", "");
    for token in std::iter::once(first).chain(tokens) {
        if token.eq_ignore_ascii_case("ssf")
            || (previous.0.eq_ignore_ascii_case("solo")
                && previous.1.eq_ignore_ascii_case("self")
                && token.eq_ignore_ascii_case("found"))
        {
            return false;
        }
        previous = (previous.1, token);
    }
    true
}

#[derive(Debug)]
pub enum TradeClientError {
    Http(HttpError),
    Json(serde_json::Error),
    Catalog(std::io::Error),
    InvalidQuery,
    Cancelled,
    Api {
        status: u16,
        code: Option<i64>,
        message: Option<String>,
    },
    RateLimited {
        retry_after: Duration,
    },
    LocalPace {
        retry_after: Duration,
    },
    StateUnavailable,
}

impl fmt::Display for TradeClientError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => error.fmt(out),
            Self::Json(error) => write!(out, "invalid Trade data: {error}"),
            Self::Catalog(error) => write!(out, "invalid catalog: {error}"),
            Self::InvalidQuery => out.write_str("invalid official Trade query"),
            Self::Cancelled => out.write_str("Trade request cancelled"),
            Self::Api {
                status,
                code,
                message,
            } => {
                write!(out, "Trade HTTP status {status}")?;
                if let Some(code) = code {
                    write!(out, " (API error {code})")?;
                }
                if let Some(message) = message {
                    write!(out, ": {message}")?;
                }
                Ok(())
            }
            Self::RateLimited { retry_after } => write!(
                out,
                "Trade rate limited; retry in {} seconds",
                retry_after.as_secs()
            ),
            Self::LocalPace { retry_after } => write!(
                out,
                "Trade pacing active; retry in {} seconds",
                retry_after
                    .as_secs()
                    .saturating_add(u64::from(retry_after.subsec_nanos() != 0))
            ),
            Self::StateUnavailable => out.write_str("Trade client state is unavailable"),
        }
    }
}

impl std::error::Error for TradeClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Catalog(error) => Some(error),
            _ => None,
        }
    }
}

/// Reuse a client for its response cache. Inject shared limits for clients using the same API.
#[derive(Clone)]
pub struct TradeClient {
    transport: Arc<dyn HttpTransport>,
    catalog: Arc<CompiledCatalog>,
    started: Instant,
    state: Arc<Mutex<ClientState>>,
    rate_limits: GggRateLimits,
}

#[derive(Clone, Copy, Default)]
struct RequestOptions<'a> {
    bypass_cache: bool,
    cancelled: Option<&'a dyn Fn() -> bool>,
    optional: bool,
}

impl RequestOptions<'_> {
    fn check_cancelled(self) -> Result<(), TradeClientError> {
        if self.cancelled.is_some_and(|cancelled| cancelled()) {
            return Err(TradeClientError::Cancelled);
        }
        Ok(())
    }
}

impl fmt::Debug for TradeClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("TradeClient").finish_non_exhaustive()
    }
}

impl TradeClient {
    /// # Panics
    /// Panics if the supplied catalog cannot be represented in the compiled format.
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>, catalog: Arc<Catalog>) -> Self {
        let compiled = compile_catalog(&catalog);
        drop(catalog);
        Self::with_compiled_catalog(transport, Arc::new(compiled))
    }

    #[must_use]
    pub fn with_compiled_catalog(
        transport: Arc<dyn HttpTransport>,
        catalog: Arc<CompiledCatalog>,
    ) -> Self {
        Self {
            transport,
            catalog,
            started: Instant::now(),
            state: Arc::default(),
            rate_limits: GggRateLimits::default(),
        }
    }

    #[must_use]
    pub fn with_rate_limits(mut self, rate_limits: GggRateLimits) -> Self {
        self.set_rate_limits(rate_limits);
        self
    }

    pub(crate) fn set_rate_limits(&mut self, rate_limits: GggRateLimits) {
        self.rate_limits = rate_limits;
    }

    pub(crate) fn set_catalog(&mut self, catalog: Arc<CompiledCatalog>) {
        self.catalog = catalog;
    }

    pub(crate) fn independent_cache(&self) -> Self {
        Self {
            state: Arc::default(),
            ..self.clone()
        }
    }

    /// Checks both public endpoint windows and leaves two local tokens for a later check.
    /// This is a nonblocking snapshot. The normal request path checks the limits again.
    #[must_use]
    pub fn can_run_optional_trade_search(&self, query: &TradeQuery, result_locale: Locale) -> bool {
        self.rate_limits.can_run_optional_trade_search(
            (
                trade_host(query.official_payload_locale()),
                search_route(query.game).1,
            ),
            (trade_host(result_locale), fetch_route(query.game).0),
        )
    }

    /// # Errors
    /// Returns an error if the league endpoint is unavailable or sends invalid data.
    pub fn fetch_leagues(&self, game: GameVersion) -> Result<Vec<TradeLeague>, TradeClientError> {
        let (realm, endpoint, path) = match game {
            GameVersion::Poe1 => ("pc", "poe1/leagues", "/api/trade/data/leagues"),
            GameVersion::Poe2 => (
                "poe2",
                "poe2/leagues",
                "/api/trade2/data/leagues?realm=poe2",
            ),
        };
        let entries =
            match self.get_json::<Envelope<LeagueEntry>>(endpoint, format!("{EN_HOST}{path}")) {
                Err(TradeClientError::Api {
                    status: 400 | 403 | 404,
                    ..
                }) => {
                    log::info!("HTTP retry endpoint={endpoint} reason=league_endpoint_fallback");
                    match game {
                        GameVersion::Poe1 => self.get_json(
                            "poe1/leagues-fallback",
                            format!("{EN_HOST}/api/leagues?type=main&realm=pc"),
                        )?,
                        GameVersion::Poe2 => {
                            self.get_json::<Envelope<LeagueEntry>>(
                                "poe2/leagues-fallback",
                                format!("{EN_HOST}/api/trade2/data/leagues"),
                            )?
                            .result
                        }
                    }
                }
                result => result?.result,
            };
        Ok(entries
            .into_iter()
            .filter(|entry| {
                let league = &entry.league;
                league.realm.as_deref().is_none_or(|value| value == realm)
                    && is_trade_league_name(&league.id)
                    && league.name.as_deref().is_none_or(is_trade_league_name)
                    && !entry.rules.iter().any(|rule| {
                        rule.id.eq_ignore_ascii_case("NoParties")
                            || rule.id.eq_ignore_ascii_case("Solo")
                    })
            })
            .map(|entry| entry.league)
            .collect())
    }

    /// # Errors
    /// Returns an error if the search or listing request fails or sends invalid data.
    pub fn search_prices(
        &self,
        query: &TradeQuery,
        league: &str,
        result_locale: Locale,
        max_fetch: usize,
    ) -> Result<PriceCheckResult, TradeClientError> {
        self.search(
            query,
            league,
            result_locale,
            max_fetch,
            RequestOptions::default(),
        )
    }

    /// # Errors
    /// Returns an error if search or listing retrieval fails or is cancelled.
    pub fn search_request(
        &self,
        request: &crate::PriceCheckRequest,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<PriceCheckResult, TradeClientError> {
        self.search(
            &request.query,
            &request.league,
            request.result_locale,
            request.max_fetch,
            RequestOptions {
                bypass_cache: request.bypass_cache,
                cancelled,
                ..RequestOptions::default()
            },
        )
    }

    /// Checks the first page and optionally supplements it with a major-currency search.
    ///
    /// # Errors
    /// Returns an error if the original price check fails.
    pub fn search_with_major_currency(
        &self,
        request: &crate::PriceCheckRequest,
        rates: &ListingPriceRates,
    ) -> Result<(PriceCheckResult, ExtraMajorSearchStatus), TradeClientError> {
        let mut result = self.search_request(request, None)?;
        let status = self.add_major_currency_listings(request, rates, &mut result);
        Ok((result, status))
    }

    fn add_major_currency_listings(
        &self,
        request: &crate::PriceCheckRequest,
        rates: &ListingPriceRates,
        result: &mut PriceCheckResult,
    ) -> ExtraMajorSearchStatus {
        use ExtraMajorSearchStatus::{Merged, None, SkippedForRateLimit, Unavailable};

        if !prices::needs_major_search(&request.query, &result.listings, rates) {
            return None;
        }
        let mut query = request.query.clone();
        query.price_currency = Some(match query.game {
            GameVersion::Poe1 => "chaos_divine".into(),
            GameVersion::Poe2 => "exalted_divine".into(),
        });
        if !self.can_run_optional_trade_search(&query, request.result_locale) {
            return SkippedForRateLimit;
        }
        let extra = self.search(
            &query,
            &request.league,
            request.result_locale,
            LISTINGS_PER_FETCH,
            RequestOptions {
                bypass_cache: request.bypass_cache,
                optional: true,
                ..RequestOptions::default()
            },
        );
        match extra {
            Ok(extra) => {
                let before = result.listings.len();
                result.append_listings(extra.listings, 0);
                Merged(result.listings.len() - before)
            }
            Err(TradeClientError::RateLimited { .. } | TradeClientError::LocalPace { .. }) => {
                SkippedForRateLimit
            }
            Err(_) => Unavailable,
        }
    }

    fn search(
        &self,
        query: &TradeQuery,
        league: &str,
        result_locale: Locale,
        max_fetch: usize,
        options: RequestOptions<'_>,
    ) -> Result<PriceCheckResult, TradeClientError> {
        options.check_cancelled()?;
        if !query.has_valid_raw_official_payload() {
            return Err(TradeClientError::InvalidQuery);
        }
        let league_segment = encode_segment(league);
        let (search, search_policy) = search_route(query.game);
        let search_host = locale_host(query.official_payload_locale());
        let fetch_host = locale_host(result_locale);
        let url = format!("{search_host}/api/{search}/{league_segment}");
        let payload = query.to_official_payload(self.catalog.as_ref());
        let result: SearchResponse =
            self.request(search_policy, url, Some(&payload), options, decode_json)?;
        let fetched_id_count = result.result.len().min(max_fetch).min(LISTINGS_PER_FETCH);
        let ids = &result.result[..fetched_id_count];
        let mut listings = self.fetch_listings_with_fallback(
            query.game,
            (fetch_host, search_host),
            &result.id,
            ids,
            options,
            query.viscera_grade,
        )?;
        if options.optional {
            listings.retain(|listing| ids.contains(&listing.id));
        }
        if !options.optional && result.result.len() > fetched_id_count {
            // Keep the search host as the fallback for later pages.
            let mut state = self
                .state
                .lock()
                .map_err(|_| TradeClientError::StateUnavailable)?;
            state
                .search_hosts
                .retain(|(game, id, _)| *game != query.game || id != &result.id);
            if state.search_hosts.len() == CACHE_CAPACITY {
                state.search_hosts.pop_front();
            }
            state
                .search_hosts
                .push_back((query.game, result.id.clone(), search_host));
        }
        let summary = summarize_listings(listings.iter());
        Ok(PriceCheckResult {
            official_trade_url: query.official_browser_url(
                self.catalog.as_ref(),
                result_locale,
                league,
                (search_host == EN_HOST).then_some(result.id.as_str()),
            ),
            search_id: result.id,
            total: result.total,
            listings,
            summary,
            remaining_ids: result
                .result
                .into_iter()
                .take(MAX_SEARCH_IDS)
                .skip(fetched_id_count)
                .collect(),
        })
    }

    /// # Errors
    /// Returns an error if listing retrieval fails or sends invalid data.
    pub fn fetch_more_listings(
        &self,
        game: GameVersion,
        search_id: &str,
        ids: &[String],
        result_locale: Locale,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        self.fetch_more_listings_with_grade(game, search_id, ids, result_locale, None)
    }

    /// Fetches another page using the same client-side Viscera grade as the search.
    ///
    /// # Errors
    /// Returns an error if listing retrieval fails or sends invalid data.
    pub fn fetch_more_listings_with_grade(
        &self,
        game: GameVersion,
        search_id: &str,
        ids: &[String],
        result_locale: Locale,
        grade: Option<VisceraGrade>,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        let ids = &ids[..ids.len().min(LISTINGS_PER_FETCH)];
        let search_host = self
            .state
            .lock()
            .map_err(|_| TradeClientError::StateUnavailable)?
            .search_hosts
            .iter()
            .find(|(search_game, id, _)| *search_game == game && id == search_id)
            .map_or(EN_HOST, |(_, _, host)| *host);
        let mut listings = self.fetch_listings_with_fallback(
            game,
            (locale_host(result_locale), search_host),
            search_id,
            ids,
            RequestOptions::default(),
            grade,
        )?;
        listings.retain(|listing| ids.contains(&listing.id));
        Ok(listings)
    }

    fn fetch_listings_with_fallback(
        &self,
        game: GameVersion,
        (fetch_host, search_host): (&str, &str),
        search_id: &str,
        ids: &[String],
        options: RequestOptions<'_>,
        grade: Option<VisceraGrade>,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        match self.fetch_listings(game, fetch_host, search_id, ids, options, grade) {
            Err(TradeClientError::Api {
                status: 400 | 404, ..
            }) if !options.optional && fetch_host != search_host => {
                self.fetch_listings(game, search_host, search_id, ids, options, grade)
            }
            result => result,
        }
    }

    fn fetch_listings(
        &self,
        game: GameVersion,
        host: &str,
        search_id: &str,
        ids: &[String],
        options: RequestOptions<'_>,
        grade: Option<VisceraGrade>,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let (policy, realm) = fetch_route(game);
        let api = trade_path(game);
        let query_id = encode_segment(search_id);
        let segments: Vec<_> = ids.iter().map(|id| encode_segment(id)).collect();
        let url = format!(
            "{host}/api/{api}/fetch/{}?query={query_id}{realm}",
            segments.join(",")
        );
        let fetched: Envelope<Option<FetchedListing>> =
            self.request(policy, url, None, options, decode_json)?;
        let mut listings: Vec<_> = fetched
            .result
            .into_iter()
            .flatten()
            .filter(|listing| grade.is_none_or(|grade| listing.viscera_grade() == Some(grade)))
            .filter_map(FetchedListing::priced)
            .collect();
        // Fetch returns item details. Search supplies their ranked order.
        listings.sort_by_key(|listing| {
            ids.iter()
                .position(|id| id == &listing.id)
                .unwrap_or(usize::MAX)
        });
        Ok(listings)
    }

    fn get_json<T: DeserializeOwned>(
        &self,
        endpoint: &'static str,
        url: String,
    ) -> Result<T, TradeClientError> {
        self.request(endpoint, url, None, RequestOptions::default(), decode_json)
    }

    fn request<T>(
        &self,
        endpoint: &'static str,
        url: String,
        payload: Option<&Value>,
        options: RequestOptions<'_>,
        decode: impl Fn(&Arc<str>) -> Result<T, TradeClientError>,
    ) -> Result<T, TradeClientError> {
        let key = CacheKey {
            url,
            payload: payload.map(Value::to_string),
        };
        // Keep the per-client cache locked to deduplicate in-flight requests.
        let mut state = if options.optional {
            self.state.try_lock().map_err(|_| ())
        } else {
            self.state.lock().map_err(|_| ())
        }
        .map_err(|()| TradeClientError::StateUnavailable)?;
        let now = self.started.elapsed();
        if !options.bypass_cache
            && let Some(body) = state.cache.get(&key, now)
        {
            return decode(body);
        }
        let host = if key.url.starts_with(JA_HOST) {
            GggHost::TradeJa
        } else {
            GggHost::TradeEn
        };
        let mut limiter = match options.cancelled {
            Some(cancelled) => self.rate_limits.lock_cancellable(host, cancelled),
            None if options.optional => self.rate_limits.try_lock(host).map(Some).map_err(|_| ()),
            None => self.rate_limits.lock(host).map(Some).map_err(|_| ()),
        }
        .map_err(|()| TradeClientError::StateUnavailable)?
        .ok_or(TradeClientError::Cancelled)?;
        options.check_cancelled()?;
        let retry_after = limiter.wait_time(endpoint, self.rate_limits.elapsed());
        if !retry_after.is_zero() {
            log::debug!(
                "HTTP deferred endpoint={endpoint} retry_after_s={}",
                retry_after.as_secs()
            );
            return Err(TradeClientError::RateLimited { retry_after });
        }
        options.check_cancelled()?;
        self.rate_limits
            .take_trade_request(endpoint, options.optional)
            .map_err(|retry_after| TradeClientError::LocalPace { retry_after })?;
        let response = match payload {
            Some(body) => self.transport.post_json(&key.url, body),
            None => self.transport.get(&key.url),
        }
        .map_err(TradeClientError::Http)?;
        let retry_after = limiter.observe(
            endpoint,
            self.rate_limits.elapsed(),
            response.status,
            RateLimitHeaders::parse(&response.headers),
        );
        drop(limiter);
        options.check_cancelled()?;
        if response.status == 429 {
            return Err(TradeClientError::RateLimited { retry_after });
        }
        if !response.is_success() {
            let error = serde_json::from_str::<Value>(&response.body).ok();
            let error = error.as_ref().and_then(|value| value.get("error"));
            return Err(TradeClientError::Api {
                status: response.status,
                code: error.and_then(|value| value["code"].as_i64()),
                message: error
                    .and_then(|value| value["message"].as_str())
                    .map(str::to_owned),
            });
        }
        let body = Arc::from(response.body);
        let result = decode(&body)?;
        state.cache.insert(key, body, self.started.elapsed());
        Ok(result)
    }
}

fn search_route(game: GameVersion) -> (&'static str, &'static str) {
    match game {
        GameVersion::Poe1 => ("trade/search", "poe1/search"),
        GameVersion::Poe2 => ("trade2/search/poe2", "poe2/search"),
    }
}

fn fetch_route(game: GameVersion) -> (&'static str, &'static str) {
    match game {
        GameVersion::Poe1 => ("poe1/fetch", ""),
        GameVersion::Poe2 => ("poe2/fetch", "&realm=poe2"),
    }
}

fn trade_host(locale: Locale) -> GggHost {
    match locale {
        Locale::En => GggHost::TradeEn,
        Locale::Ja => GggHost::TradeJa,
    }
}

fn locale_host(locale: Locale) -> &'static str {
    match locale {
        Locale::En => EN_HOST,
        Locale::Ja => JA_HOST,
    }
}

fn trade_path(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "trade",
        GameVersion::Poe2 => "trade2",
    }
}

fn decode_json<T: DeserializeOwned>(body: &Arc<str>) -> Result<T, TradeClientError> {
    serde_json::from_str(body).map_err(TradeClientError::Json)
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: Vec<T>,
}

#[derive(Deserialize)]
struct SearchResponse {
    id: String,
    result: Vec<String>,
    total: Option<u64>,
}
