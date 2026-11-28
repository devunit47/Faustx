use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use faustx_data::{Catalog, ImportReport, TradeData};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{HttpError, HttpTransport};
use crate::model::{GameVersion, Locale, TradeQuery};
use crate::query::encode_segment;
pub use crate::rate_limit::{RateLimitHeaders, RateLimitWindow, RateLimiter};
use crate::statistics::median;

const EN_HOST: &str = "https://www.pathofexile.com";
const JA_HOST: &str = "https://jp.pathofexile.com";
const CACHE_TTL: Duration = Duration::from_secs(300);
const CACHE_CAPACITY: usize = 64;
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SellerStatus {
    Online,
    Afk,
    Offline,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceListing {
    pub id: String,
    pub amount: f64,
    pub currency: String,
    pub account_name: Option<String>,
    pub indexed_at: Option<String>,
    pub item_name: String,
    #[serde(default)]
    pub item_level: Option<u32>,
    #[serde(default)]
    pub seller_status: SellerStatus,
    #[serde(default)]
    pub tab_wide_price: bool,
    #[serde(default)]
    pub instant_buyout: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct CurrencyPrices {
    pub count: usize,
    pub median: f64,
    pub minimum: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceSummary {
    pub count: usize,
    pub by_currency: BTreeMap<String, CurrencyPrices>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct PriceCheckResult {
    pub search_id: String,
    pub total: Option<u64>,
    pub listings: Vec<PriceListing>,
    pub summary: PriceSummary,
    pub official_trade_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remaining_ids: Vec<String>,
}

impl PriceCheckResult {
    pub fn append_listings(&mut self, listings: Vec<PriceListing>, consumed: usize) {
        let mut seen: HashSet<_> = self
            .listings
            .iter()
            .map(|listing| listing.id.clone())
            .collect();
        self.listings.extend(
            listings
                .into_iter()
                .filter(|listing| seen.insert(listing.id.clone())),
        );
        self.remaining_ids
            .drain(..consumed.min(self.remaining_ids.len()));
        self.summary = summarize_listings(self.listings.iter());
    }
}

/// Keeps the first result per named seller, preserving the Trade search's price order.
pub fn unique_seller_listings(listings: &[PriceListing]) -> impl Iterator<Item = &PriceListing> {
    let mut seen = HashSet::new();
    listings.iter().filter(move |listing| {
        listing
            .account_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .is_none_or(|name| seen.insert(name.to_lowercase()))
    })
}

#[derive(Debug)]
pub enum TradeClientError {
    Http(HttpError),
    Json(serde_json::Error),
    Api {
        status: u16,
        code: Option<i64>,
        message: Option<String>,
    },
    RateLimited {
        retry_after: Duration,
    },
    StateUnavailable,
}

impl fmt::Display for TradeClientError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => error.fmt(out),
            Self::Json(error) => write!(out, "invalid Trade data: {error}"),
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
            Self::StateUnavailable => out.write_str("Trade client state is unavailable"),
        }
    }
}

impl std::error::Error for TradeClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

/// Share a client across calls to share the rate limiter and in-memory cache.
pub struct TradeClient {
    transport: Arc<dyn HttpTransport>,
    catalog: Arc<Catalog>,
    started: Instant,
    state: Mutex<ClientState>,
}

impl fmt::Debug for TradeClient {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("TradeClient").finish_non_exhaustive()
    }
}

impl TradeClient {
    #[must_use]
    pub fn new(transport: Arc<dyn HttpTransport>, catalog: Arc<Catalog>) -> Self {
        Self {
            transport,
            catalog,
            started: Instant::now(),
            state: Mutex::new(ClientState::default()),
        }
    }

    pub(crate) fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        self.catalog = catalog;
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
                }) => match game {
                    GameVersion::Poe1 => self.get_json(
                        endpoint,
                        format!("{EN_HOST}/api/leagues?type=main&realm=pc"),
                    )?,
                    GameVersion::Poe2 => {
                        self.get_json::<Envelope<LeagueEntry>>(
                            endpoint,
                            format!("{EN_HOST}/api/trade2/data/leagues"),
                        )?
                        .result
                    }
                },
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
        self.search_prices_with_cache_policy(query, league, result_locale, max_fetch, false)
    }

    pub(crate) fn search_prices_with_cache_policy(
        &self,
        query: &TradeQuery,
        league: &str,
        result_locale: Locale,
        max_fetch: usize,
        bypass_cache: bool,
    ) -> Result<PriceCheckResult, TradeClientError> {
        let league_segment = encode_segment(league);
        let (search, search_policy) = match query.game {
            GameVersion::Poe1 => ("trade/search", "poe1/search"),
            GameVersion::Poe2 => ("trade2/search/poe2", "poe2/search"),
        };
        let search_host = locale_host(query.official_payload_locale());
        let url = format!("{search_host}/api/{search}/{league_segment}");
        let payload = query.to_official_payload(&self.catalog);
        let result: SearchResponse = self.request(
            search_policy,
            url,
            Some(&payload),
            bypass_cache,
            decode_json,
        )?;
        let fetched_id_count = result.result.len().min(max_fetch).min(LISTINGS_PER_FETCH);
        let listings = self.fetch_listings(
            query.game,
            search_host,
            &result.id,
            &result.result[..fetched_id_count],
            bypass_cache,
        )?;
        if result.result.len() > fetched_id_count {
            // Continue on the same host, including searches imported with Japanese selectors.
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
                &self.catalog,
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
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        let ids = &ids[..ids.len().min(LISTINGS_PER_FETCH)];
        let host = self
            .state
            .lock()
            .map_err(|_| TradeClientError::StateUnavailable)?
            .search_hosts
            .iter()
            .find(|(search_game, id, _)| *search_game == game && id == search_id)
            .map_or(EN_HOST, |(_, _, host)| *host);
        let mut listings = self.fetch_listings(game, host, search_id, ids, false)?;
        listings.retain(|listing| ids.contains(&listing.id));
        Ok(listings)
    }

    fn fetch_listings(
        &self,
        game: GameVersion,
        host: &str,
        search_id: &str,
        ids: &[String],
        bypass_cache: bool,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let (policy, realm) = match game {
            GameVersion::Poe1 => ("poe1/fetch", ""),
            GameVersion::Poe2 => ("poe2/fetch", "&realm=poe2"),
        };
        let api = trade_path(game);
        let query_id = encode_segment(search_id);
        let segments: Vec<_> = ids.iter().map(|id| encode_segment(id)).collect();
        let url = format!(
            "{host}/api/{api}/fetch/{}?query={query_id}{realm}",
            segments.join(",")
        );
        let fetched: Envelope<Option<FetchedListing>> =
            self.request(policy, url, None, bypass_cache, decode_json)?;
        let mut listings: Vec<_> = fetched
            .result
            .into_iter()
            .flatten()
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

    /// Builds the requested game's catalog on top of the bilingual offline seed.
    ///
    /// # Errors
    /// Returns an error if a data endpoint fails or its schema cannot be imported.
    pub fn fetch_official_catalog(
        &self,
        game: GameVersion,
    ) -> Result<(Catalog, ImportReport), TradeClientError> {
        let data = self.fetch_official_trade_data(game)?;
        let mut catalog = Catalog::builtin_seed();
        let report = data.merge(&mut catalog)?;
        Ok((catalog, report))
    }

    /// Fetches the English and Japanese snapshots for a game.
    ///
    /// # Errors
    /// Returns an error if an official data endpoint fails.
    pub fn fetch_official_trade_data(
        &self,
        game: GameVersion,
    ) -> Result<OfficialTradeData, TradeClientError> {
        Ok(OfficialTradeData {
            game,
            en: self.fetch_trade_data(game, Locale::En)?,
            ja: self.fetch_trade_data(game, Locale::Ja)?,
        })
    }

    fn fetch_trade_data(
        &self,
        game: GameVersion,
        locale: Locale,
    ) -> Result<OwnedTradeData, TradeClientError> {
        let host = locale_host(locale);
        let api = trade_path(game);
        let policy = match game {
            GameVersion::Poe1 => "poe1/data",
            GameVersion::Poe2 => "poe2/data",
        };
        let get = |name: &str| {
            self.request(
                policy,
                format!("{host}/api/{api}/data/{name}"),
                None,
                false,
                |body| {
                    let _: Envelope<serde::de::IgnoredAny> = decode_json(body)?;
                    Ok(Arc::clone(body))
                },
            )
        };
        Ok(OwnedTradeData {
            items: get("items")?,
            stats: get("stats")?,
            static_data: get("static")?,
        })
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &'static str,
        url: String,
    ) -> Result<T, TradeClientError> {
        self.request(endpoint, url, None, false, decode_json)
    }

    fn request<T>(
        &self,
        endpoint: &'static str,
        url: String,
        payload: Option<&Value>,
        bypass_cache: bool,
        decode: impl Fn(&Arc<str>) -> Result<T, TradeClientError>,
    ) -> Result<T, TradeClientError> {
        let key = CacheKey {
            url,
            payload: payload.map(Value::to_string),
        };
        // Serialize wait, send, and observation so concurrent callers cannot
        // spend the same remaining quota or duplicate an in-flight request.
        let mut state = self
            .state
            .lock()
            .map_err(|_| TradeClientError::StateUnavailable)?;
        let now = self.started.elapsed();
        if !bypass_cache && let Some(body) = state.cache.get(&key, now) {
            return decode(body);
        }
        let wait = state.limiter.wait_time(endpoint, now);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        let response = match payload {
            Some(body) => self.transport.post_json(&key.url, body),
            None => self.transport.get(&key.url),
        }
        .map_err(TradeClientError::Http)?;
        let now = self.started.elapsed();
        let retry_after = state.limiter.observe(
            endpoint,
            now,
            response.status,
            RateLimitHeaders::parse(&response.headers),
        );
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
        state.cache.insert(key, body, now);
        Ok(result)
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

fn decode_json<T: serde::de::DeserializeOwned>(body: &Arc<str>) -> Result<T, TradeClientError> {
    serde_json::from_str(body).map_err(TradeClientError::Json)
}

#[derive(Debug, Default)]
struct ClientState {
    limiter: RateLimiter,
    cache: ResponseCache,
    search_hosts: VecDeque<(GameVersion, String, &'static str)>,
}

#[derive(Debug, Eq, Hash, PartialEq)]
struct CacheKey {
    url: String,
    // Hash the serialized payload for lookup and retain equality checking to
    // keep hash collisions from returning a different query's results.
    payload: Option<String>,
}

#[derive(Debug, Default)]
struct ResponseCache {
    entries: HashMap<CacheKey, (Duration, Arc<str>)>,
}

impl ResponseCache {
    fn get(&mut self, key: &CacheKey, now: Duration) -> Option<&Arc<str>> {
        self.entries
            .retain(|_, (stored_at, _)| now.saturating_sub(*stored_at) < CACHE_TTL);
        self.entries.get(key).map(|(_, body)| body)
    }

    fn insert(&mut self, key: CacheKey, body: Arc<str>, now: Duration) {
        if self.entries.len() >= CACHE_CAPACITY
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (time, _))| time)
                .map(|(key, _)| key)
        {
            let oldest = CacheKey {
                url: oldest.url.clone(),
                payload: oldest.payload.clone(),
            };
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, (now, body));
    }
}

#[derive(Debug)]
pub struct OfficialTradeData {
    game: GameVersion,
    en: OwnedTradeData,
    ja: OwnedTradeData,
}

impl OfficialTradeData {
    pub(crate) fn merge(self, catalog: &mut Catalog) -> Result<ImportReport, TradeClientError> {
        catalog
            .merge_trade_data(self.game, self.en.borrowed(), self.ja.borrowed())
            .map_err(TradeClientError::Json)
    }
}

#[derive(Debug)]
struct OwnedTradeData {
    items: Arc<str>,
    stats: Arc<str>,
    static_data: Arc<str>,
}

impl OwnedTradeData {
    fn borrowed(&self) -> TradeData<'_> {
        TradeData {
            items: &self.items,
            stats: &self.stats,
            static_data: &self.static_data,
        }
    }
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

#[derive(Deserialize)]
struct FetchedListing {
    id: String,
    listing: ListingData,
    item: ItemData,
}

#[derive(Deserialize)]
struct ListingData {
    price: Option<PriceData>,
    indexed: Option<String>,
    account: Option<AccountData>,
    stash: Option<StashData>,
    fee: Option<Value>,
    hideout_token: Option<String>,
}

#[derive(Deserialize)]
struct StashData {
    name: Option<String>,
}

#[derive(Deserialize)]
struct PriceData {
    amount: f64,
    currency: String,
}

#[derive(Deserialize)]
struct AccountData {
    name: Option<String>,
    online: Option<OnlineData>,
}

#[derive(Deserialize)]
struct OnlineData {
    status: Option<String>,
}

impl AccountData {
    fn status(&self) -> SellerStatus {
        match &self.online {
            None => SellerStatus::Offline,
            Some(online)
                if online
                    .status
                    .as_deref()
                    .is_some_and(|status| status.eq_ignore_ascii_case("afk")) =>
            {
                SellerStatus::Afk
            }
            Some(_) => SellerStatus::Online,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemData {
    name: Option<String>,
    type_line: Option<String>,
    base_type: Option<String>,
    ilvl: Option<u32>,
    note: Option<String>,
}

impl FetchedListing {
    fn priced(self) -> Option<PriceListing> {
        let price = self.listing.price?;
        if !price.amount.is_finite() || price.amount <= 0.0 || price.currency.is_empty() {
            return None;
        }
        let item_name = [self.item.name, self.item.type_line, self.item.base_type]
            .into_iter()
            .flatten()
            .find(|name| !name.is_empty())
            .unwrap_or_default();
        let seller_status = self
            .listing
            .account
            .as_ref()
            .map_or(SellerStatus::Unknown, AccountData::status);
        let tab_wide_price = self
            .item
            .note
            .as_deref()
            .is_none_or(|note| note.trim().is_empty())
            && self
                .listing
                .stash
                .and_then(|stash| stash.name)
                .is_some_and(|name| name.starts_with("~price ") || name.starts_with("~b/o "));
        Some(PriceListing {
            id: self.id,
            amount: price.amount,
            currency: price.currency,
            account_name: self.listing.account.and_then(|account| account.name),
            indexed_at: self.listing.indexed,
            item_name,
            item_level: self.item.ilvl,
            seller_status,
            tab_wide_price,
            instant_buyout: self.listing.fee.is_some()
                || self
                    .listing
                    .hideout_token
                    .is_some_and(|token| !token.is_empty()),
        })
    }
}

pub fn summarize_listings<'a>(
    listings: impl IntoIterator<Item = &'a PriceListing>,
) -> PriceSummary {
    let mut amounts = BTreeMap::<&str, Vec<f64>>::new();
    let mut count = 0;
    for listing in listings {
        count += 1;
        amounts
            .entry(&listing.currency)
            .or_default()
            .push(listing.amount);
    }
    let by_currency = amounts
        .into_iter()
        .filter_map(|(currency, mut amounts)| {
            amounts.sort_by(f64::total_cmp);
            Some((
                currency.to_owned(),
                CurrencyPrices {
                    count: amounts.len(),
                    median: median(&amounts)?,
                    minimum: *amounts.first()?,
                },
            ))
        })
        .collect();
    PriceSummary { count, by_currency }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_instant_buyout_from_fee_or_hideout_token() {
        for (fee, token, expected) in [
            (serde_json::json!(16069), None, true),
            (Value::Null, Some("example-token"), true),
            (Value::Null, Some(""), false),
            (Value::Null, None, false),
        ] {
            let entry = serde_json::json!({
                "id": "listing",
                "listing": {
                    "method": "psapi",
                    "fee": fee,
                    "hideout_token": token,
                    "price": {"amount": 1, "currency": "chaos"},
                    "account": {"online": null}
                },
                "item": {}
            });
            let listing = serde_json::from_value::<FetchedListing>(entry)
                .unwrap()
                .priced()
                .unwrap();
            assert_eq!(listing.instant_buyout, expected);
            assert_eq!(listing.seller_status, SellerStatus::Offline);
        }
    }

    #[test]
    fn parses_seller_status_and_only_unpriced_items_in_priced_tabs() {
        for (account, stash, note, expected_status, expected_tab_price) in [
            (
                serde_json::json!({"online":{"status":"aFk"}}),
                "~price 15 chaos",
                None,
                SellerStatus::Afk,
                true,
            ),
            (
                serde_json::json!({"online":{}}),
                "~b/o 2 divine",
                Some(""),
                SellerStatus::Online,
                true,
            ),
            (
                serde_json::json!({"online":{"status":"dnd"}}),
                "~price 5 chaos",
                Some("~price 10 chaos"),
                SellerStatus::Online,
                false,
            ),
            (
                serde_json::json!({"online":null}),
                "Public",
                None,
                SellerStatus::Offline,
                false,
            ),
            (
                serde_json::json!({"name":"Seller"}),
                "~price",
                None,
                SellerStatus::Offline,
                false,
            ),
            (
                Value::Null,
                "~b/o 2 chaos",
                Some(" "),
                SellerStatus::Unknown,
                true,
            ),
        ] {
            let mut entry = serde_json::json!({
                "id":"listing","listing":{"price":{"amount":1.0,"currency":"chaos"},"stash":{"name":stash}},
                "item":{}
            });
            if !account.is_null() {
                entry["listing"]["account"] = account;
            }
            if let Some(note) = note {
                entry["item"]["note"] = serde_json::json!(note);
            }
            let priced = serde_json::from_value::<FetchedListing>(entry)
                .unwrap()
                .priced()
                .unwrap();
            assert_eq!(priced.seller_status, expected_status);
            assert_eq!(priced.tab_wide_price, expected_tab_price);
        }
        let legacy: PriceListing = serde_json::from_value(serde_json::json!({
            "id":"legacy", "amount":1, "currency":"chaos", "item_name":"Base"
        }))
        .unwrap();
        assert_eq!(legacy.seller_status, SellerStatus::Unknown);
        assert!(!legacy.tab_wide_price);
        assert!(!legacy.instant_buyout);
    }

    #[test]
    fn deduplicates_by_seller_and_recalculates_each_currency_summary() {
        let listings: Vec<_> = [
            (1, "chaos", Some("Seller#1234")),
            (2, "chaos", Some("SELLER#1234")),
            (2, "divine", Some("seller#1234")),
            (6, "chaos", None),
            (9, "chaos", Some("")),
            (12, "chaos", Some("")),
            (3, "divine", Some("Other#5678")),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (amount, currency, account_name))| PriceListing {
            id: id.to_string(),
            amount: f64::from(amount),
            currency: currency.to_owned(),
            account_name: account_name.map(str::to_owned),
            indexed_at: None,
            item_name: String::new(),
            item_level: None,
            seller_status: SellerStatus::Unknown,
            tab_wide_price: false,
            instant_buyout: false,
        })
        .collect();
        let unique: Vec<_> = unique_seller_listings(&listings).collect();
        assert_eq!(
            unique
                .iter()
                .map(|listing| listing.id.as_str())
                .collect::<Vec<_>>(),
            ["0", "3", "4", "5", "6"]
        );
        for (summary, count, chaos, divine) in [
            (
                summarize_listings(&listings),
                7,
                (5, 1.0, 6.0),
                (2, 2.0, 2.5),
            ),
            (summarize_listings(unique), 5, (4, 1.0, 7.5), (1, 3.0, 3.0)),
        ] {
            assert_eq!(summary.count, count);
            for (currency, (count, min, median)) in [("chaos", chaos), ("divine", divine)] {
                let prices = &summary.by_currency[currency];
                assert_eq!(prices.count, count);
                assert!((prices.minimum - min).abs() < f64::EPSILON);
                assert!((prices.median - median).abs() < f64::EPSILON);
            }
        }
    }

    fn cache_key(index: usize) -> CacheKey {
        CacheKey {
            url: format!("test/{index}"),
            payload: None,
        }
    }

    #[test]
    fn expires_entries_at_ttl_and_evicts_the_oldest_at_capacity() {
        let mut cache = ResponseCache::default();
        let body: Arc<str> = Arc::from("cached");
        cache.insert(cache_key(0), Arc::clone(&body), Duration::ZERO);
        assert!(
            cache
                .get(
                    &cache_key(0),
                    CACHE_TTL.saturating_sub(Duration::from_millis(1))
                )
                .is_some()
        );
        assert!(cache.get(&cache_key(0), CACHE_TTL).is_none());
        for index in 0..=CACHE_CAPACITY {
            let now = Duration::from_millis(u64::try_from(index).unwrap());
            cache.insert(cache_key(index), Arc::clone(&body), now);
        }
        assert_eq!(cache.entries.len(), CACHE_CAPACITY);
        assert!(cache.get(&cache_key(0), Duration::from_secs(1)).is_none());
        assert!(cache.get(&cache_key(1), Duration::from_secs(1)).is_some());
        assert!(
            cache
                .get(&cache_key(CACHE_CAPACITY), Duration::from_secs(1))
                .is_some()
        );
    }
}
