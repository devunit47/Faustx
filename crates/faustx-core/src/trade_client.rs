use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use faustx_data::{Catalog, CompiledCatalog, ImportReport, TradeData};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::http::{HttpError, HttpTransport};
use crate::model::{GameVersion, Locale, TradeQuery};
use crate::query::encode_segment;
use crate::rate_limit::GggHost;
pub use crate::rate_limit::{GggRateLimits, RateLimitHeaders, RateLimitWindow, RateLimiter};
use crate::statistics::median;

const EN_HOST: &str = "https://www.pathofexile.com";
const JA_HOST: &str = "https://jp.pathofexile.com";
const CACHE_TTL: Duration = Duration::from_secs(300);
const CACHE_CAPACITY: usize = 64;
const CACHE_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_details: Option<ListingItemDetails>,
}

impl PriceListing {
    #[must_use]
    pub fn purchase_whisper(&self) -> Option<&str> {
        self.whisper
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent item flags in Trade JSON"
)]
pub struct ListingItemDetails {
    #[serde(
        default,
        alias = "frameType",
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub frame_type: Option<u8>,
    #[serde(
        default,
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<String>,
    #[serde(
        default,
        alias = "typeLine",
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub type_line: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_nonempty_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_properties",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub properties: Vec<ListingProperty>,
    #[serde(
        default,
        deserialize_with = "deserialize_properties",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub requirements: Vec<ListingProperty>,
    #[serde(
        default,
        deserialize_with = "deserialize_extended",
        skip_serializing_if = "Option::is_none"
    )]
    pub extended: Option<ListingExtended>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub corrupted: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub mirrored: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub fractured: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub synthesised: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub split: bool,
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub unidentified: bool,
    #[serde(
        default,
        alias = "enchantMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub enchant_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "implicitMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub implicit_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "fracturedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub fractured_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "runeMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub rune_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "explicitMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub explicit_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "craftedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub crafted_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "veiledMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub veiled_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "utilityMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub utility_mods: Vec<ListingMod>,
    #[serde(
        default,
        alias = "desecratedMods",
        deserialize_with = "deserialize_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub desecrated_mods: Vec<ListingMod>,
}

impl ListingItemDetails {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ListingProperty {
    #[serde(default, deserialize_with = "from_json_or_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_property_values")]
    pub values: Vec<(String, u8)>,
    #[serde(
        default,
        alias = "displayMode",
        deserialize_with = "from_json_or_default"
    )]
    pub display_mode: u8,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ListingExtended {
    #[serde(
        default,
        alias = "baseDefencePercentile",
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub base_defence_percentile: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub dps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub pdps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub edps: Option<f64>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ar: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ev: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub es: Option<u32>,
    #[serde(
        default,
        deserialize_with = "from_json_or_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub ward: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingModStyle {
    #[default]
    Normal,
    Fractured,
    Crafted,
    Desecrated,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingMod {
    pub text: String,
    pub tier: Option<String>,
    pub style: ListingModStyle,
}

impl Serialize for ListingMod {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct StructuredMod<'a> {
            text: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            tier: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            style: Option<ListingModStyle>,
        }

        if self.tier.is_none() && self.style == ListingModStyle::Normal {
            serializer.serialize_str(&self.text)
        } else {
            StructuredMod {
                text: &self.text,
                tier: self.tier.as_deref(),
                style: (self.style != ListingModStyle::Normal).then_some(self.style),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for ListingMod {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entry = Value::deserialize(deserializer)?;
        let text = entry.as_str().or_else(|| {
            ["description", "text"]
                .into_iter()
                .find_map(|key| entry.get(key)?.as_str())
        });
        let text = text.map_or_else(String::new, strip_trade_mod_markup);
        if text.is_empty() {
            return Err(serde::de::Error::custom("missing listing mod text"));
        }
        let tier = entry
            .get("tier")
            .and_then(Value::as_str)
            .or_else(|| {
                entry.get("mods")?.as_array()?.iter().find_map(|mod_info| {
                    mod_info
                        .get("tier")?
                        .as_str()
                        .filter(|tier| !tier.trim().is_empty())
                })
            })
            .map(str::trim)
            .filter(|tier| !tier.is_empty())
            .map(str::to_owned);
        let style = parse_mod_style(&entry);
        Ok(Self { text, tier, style })
    }
}

fn parse_mod_style(entry: &Value) -> ListingModStyle {
    let flag = |key| {
        entry
            .get("flags")
            .and_then(|flags| flags.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let tag = entry
        .get("style")
        .or_else(|| entry.get("domain"))
        .and_then(Value::as_str);
    if flag("fractured") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("fractured")) {
        ListingModStyle::Fractured
    } else if flag("crafted") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("crafted")) {
        ListingModStyle::Crafted
    } else if flag("desecrated") || tag.is_some_and(|tag| tag.eq_ignore_ascii_case("desecrated")) {
        ListingModStyle::Desecrated
    } else {
        ListingModStyle::Normal
    }
}

fn from_json_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

fn deserialize_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let entries: Vec<Value> = from_json_or_default(deserializer)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

fn deserialize_nonempty_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text: Option<String> = from_json_or_default(deserializer)?;
    Ok(text.filter(|text| !text.trim().is_empty()))
}

fn deserialize_property_values<'de, D>(deserializer: D) -> Result<Vec<(String, u8)>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let entries: Vec<Value> = from_json_or_default(deserializer)?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            // Preserve the index for displayMode 3 placeholders.
            let value = entry.get(0).and_then(Value::as_str).unwrap_or_default();
            let kind = entry
                .get(1)
                .and_then(Value::as_u64)
                .and_then(|kind| u8::try_from(kind).ok())
                .unwrap_or_default();
            (strip_trade_mod_markup(value), kind)
        })
        .collect())
}

fn deserialize_properties<'de, D>(deserializer: D) -> Result<Vec<ListingProperty>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut properties: Vec<ListingProperty> = deserialize_list(deserializer)?;
    properties.retain_mut(|property| {
        property.name = strip_trade_mod_markup(&property.name);
        property.values.iter().any(|(value, _)| !value.is_empty())
    });
    Ok(properties)
}

fn deserialize_extended<'de, D>(deserializer: D) -> Result<Option<ListingExtended>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let extended: Option<ListingExtended> = from_json_or_default(deserializer)?;
    Ok(extended.filter(|extended| *extended != ListingExtended::default()))
}

fn strip_trade_mod_markup(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        output.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            output.push('[');
            rest = after_open;
            continue;
        };
        let inner = &after_open[..close];
        let label = inner.rsplit_once('|').map_or(inner, |(_, label)| label);
        output.push_str(label);
        rest = &after_open[close + 1..];
    }
    output.push_str(rest);
    output.trim().to_owned()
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

// The legacy constructors accept programmatically built catalogs and are infallible.
// File loading and official imports use the fallible compiled constructor.
#[allow(clippy::panic)]
pub(crate) fn compile_catalog(catalog: &Catalog) -> CompiledCatalog {
    CompiledCatalog::from_catalog(catalog)
        .unwrap_or_else(|error| panic!("cannot compile catalog: {error}"))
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
            },
        )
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
        let (search, search_policy) = match query.game {
            GameVersion::Poe1 => ("trade/search", "poe1/search"),
            GameVersion::Poe2 => ("trade2/search/poe2", "poe2/search"),
        };
        let search_host = locale_host(query.official_payload_locale());
        let fetch_host = locale_host(result_locale);
        let url = format!("{search_host}/api/{search}/{league_segment}");
        let payload = query.to_official_payload(self.catalog.as_ref());
        let result: SearchResponse =
            self.request(search_policy, url, Some(&payload), options, decode_json)?;
        let fetched_id_count = result.result.len().min(max_fetch).min(LISTINGS_PER_FETCH);
        let listings = self.fetch_listings_with_fallback(
            query.game,
            fetch_host,
            search_host,
            &result.id,
            &result.result[..fetched_id_count],
            options,
        )?;
        if result.result.len() > fetched_id_count {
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
            locale_host(result_locale),
            search_host,
            search_id,
            ids,
            RequestOptions::default(),
        )?;
        listings.retain(|listing| ids.contains(&listing.id));
        Ok(listings)
    }

    fn fetch_listings_with_fallback(
        &self,
        game: GameVersion,
        fetch_host: &str,
        search_host: &str,
        search_id: &str,
        ids: &[String],
        options: RequestOptions<'_>,
    ) -> Result<Vec<PriceListing>, TradeClientError> {
        match self.fetch_listings(game, fetch_host, search_id, ids, options) {
            Err(TradeClientError::Api {
                status: 400 | 404, ..
            }) if fetch_host != search_host => {
                self.fetch_listings(game, search_host, search_id, ids, options)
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
            self.request(policy, url, None, options, decode_json)?;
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
        let get = |name| {
            let endpoint = match (game, name) {
                (GameVersion::Poe1, "items") => "poe1/items",
                (GameVersion::Poe1, "stats") => "poe1/stats",
                (GameVersion::Poe1, _) => "poe1/static",
                (GameVersion::Poe2, "items") => "poe2/items",
                (GameVersion::Poe2, "stats") => "poe2/stats",
                (GameVersion::Poe2, _) => "poe2/static",
            };
            self.request(
                endpoint,
                format!("{host}/api/{api}/data/{name}"),
                None,
                RequestOptions::default(),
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
        let mut state = self
            .state
            .lock()
            .map_err(|_| TradeClientError::StateUnavailable)?;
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

#[derive(Debug, Default)]
struct ClientState {
    cache: ResponseCache,
    search_hosts: VecDeque<(GameVersion, String, &'static str)>,
}

#[derive(Debug, Eq, PartialEq)]
struct CacheKey {
    url: String,
    // Compare the entire serialized payload so different queries stay separate.
    payload: Option<String>,
}

#[derive(Debug, Default)]
struct ResponseCache {
    entries: VecDeque<(CacheKey, Duration, Arc<str>)>,
}

impl ResponseCache {
    fn get(&mut self, key: &CacheKey, now: Duration) -> Option<&Arc<str>> {
        self.remove_expired(now);
        self.entries
            .iter()
            .find(|(stored_key, _, _)| stored_key == key)
            .map(|(_, _, body)| body)
    }

    fn insert(&mut self, key: CacheKey, body: Arc<str>, now: Duration) {
        self.remove_expired(now);
        self.entries.retain(|(stored_key, _, _)| *stored_key != key);
        if body.len() > CACHE_MAX_BODY_BYTES {
            return;
        }
        let mut bytes = self
            .entries
            .iter()
            .map(|(_, _, body)| body.len())
            .sum::<usize>();
        while self.entries.len() >= CACHE_CAPACITY || bytes + body.len() > CACHE_MAX_BODY_BYTES {
            let Some((_, _, oldest)) = self.entries.pop_front() else {
                break;
            };
            bytes -= oldest.len();
        }
        self.entries.push_back((key, now, body));
    }

    fn remove_expired(&mut self, now: Duration) {
        self.entries
            .retain(|(_, stored_at, _)| now.saturating_sub(*stored_at) < CACHE_TTL);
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
    #[serde(default, deserialize_with = "from_json_or_default")]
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
    #[serde(default, deserialize_with = "from_json_or_default")]
    whisper: Option<String>,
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
    #[serde(default, deserialize_with = "from_json_or_default")]
    online: Option<OnlineField>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OnlineField {
    Bool(bool),
    Object(OnlineData),
}

#[derive(Deserialize)]
struct OnlineData {
    #[serde(default, deserialize_with = "from_json_or_default")]
    status: Option<String>,
}

impl AccountData {
    fn status(&self) -> SellerStatus {
        match &self.online {
            None | Some(OnlineField::Bool(false)) => SellerStatus::Offline,
            Some(OnlineField::Object(online))
                if online
                    .status
                    .as_deref()
                    .is_some_and(|status| status.eq_ignore_ascii_case("afk")) =>
            {
                SellerStatus::Afk
            }
            Some(OnlineField::Bool(true) | OnlineField::Object(_)) => SellerStatus::Online,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemData {
    #[serde(default, deserialize_with = "deserialize_nonempty_text")]
    base_type: Option<String>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    ilvl: Option<u32>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    identified: Option<bool>,
    #[serde(default, deserialize_with = "from_json_or_default")]
    duplicated: bool,
    #[serde(flatten)]
    details: ListingItemDetails,
}

impl FetchedListing {
    fn priced(self) -> Option<PriceListing> {
        let price = self.listing.price?;
        if !price.amount.is_finite() || price.amount <= 0.0 || price.currency.is_empty() {
            return None;
        }
        let mut details = self.item.details;
        let item_name = [
            details.name.as_ref(),
            details.type_line.as_ref(),
            self.item.base_type.as_ref(),
        ]
        .into_iter()
        .flatten()
        .next()
        .cloned()
        .unwrap_or_default();
        let seller_status = self
            .listing
            .account
            .as_ref()
            .map_or(SellerStatus::Unknown, AccountData::status);
        let tab_wide_price = details.note.is_none()
            && self
                .listing
                .stash
                .and_then(|stash| stash.name)
                .is_some_and(|name| name.starts_with("~price ") || name.starts_with("~b/o "));
        details.unidentified |= self.item.identified == Some(false);
        details.mirrored |= self.item.duplicated;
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
            whisper: self.listing.whisper.filter(|text| !text.trim().is_empty()),
            item_details: (!details.is_empty()).then_some(details),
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
    fn cancelling_a_request_queued_behind_the_host_lock_never_sends_it() {
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        };

        struct NoSend;
        impl HttpTransport for NoSend {
            fn get(&self, _: &str) -> Result<crate::http::HttpResponse, HttpError> {
                unreachable!("a cancelled request must not send");
            }

            fn post_json(
                &self,
                _: &str,
                _: &Value,
            ) -> Result<crate::http::HttpResponse, HttpError> {
                unreachable!("a cancelled request must not send");
            }
        }

        let client = TradeClient::new(Arc::new(NoSend), Arc::new(Catalog::builtin_seed()));
        let held = client.rate_limits.lock(GggHost::TradeEn).unwrap();
        let cancellation = AtomicBool::new(false);
        let (waiting, ready) = mpsc::channel();
        let (finished, completion) = mpsc::channel();
        std::thread::scope(|scope| {
            let cancel = &cancellation;
            let client = &client;
            scope.spawn(move || {
                let checks = AtomicUsize::new(0);
                let cancelled = || {
                    if checks.fetch_add(1, Ordering::Relaxed) == 1 {
                        waiting.send(()).unwrap();
                    }
                    cancel.load(Ordering::Relaxed)
                };
                let result = client.request::<Value>(
                    "poe1/fetch",
                    format!("{EN_HOST}/api/trade/fetch/listing"),
                    None,
                    RequestOptions {
                        bypass_cache: true,
                        cancelled: Some(&cancelled),
                    },
                    decode_json,
                );
                finished.send(result).unwrap();
            });
            let timeout = Duration::from_secs(5);
            let started = ready.recv_timeout(timeout);
            cancellation.store(true, Ordering::Relaxed);
            let exited_before_release = completion.recv_timeout(timeout);
            drop(held);
            started.unwrap();
            assert!(matches!(
                exited_before_release.unwrap(),
                Err(TradeClientError::Cancelled)
            ));
        });
    }

    fn modifier(text: &str, tier: Option<&str>) -> ListingMod {
        ListingMod {
            text: text.into(),
            tier: tier.map(str::to_owned),
            style: ListingModStyle::Normal,
        }
    }

    #[test]
    fn fetch_preserves_inline_fractured_and_crafted_mod_styles() {
        let listing = fetched_item(&serde_json::json!({
            "name": "Fractured Test",
            "fractured": true,
            "explicitMods": [
                {
                    "description": "命中力 +18",
                    "flags": {"fractured": true},
                    "domain": "fractured",
                    "mods": [{"tier": "S0"}]
                },
                {
                    "description": "+42 to maximum Life",
                    "domain": "explicit",
                    "mods": [{"tier": "P1"}]
                },
                {
                    "description": "+18% to Cold Resistance",
                    "flags": {"crafted": true},
                    "domain": "crafted"
                }
            ]
        }));
        let details = listing.item_details.as_ref().unwrap();
        assert_eq!(
            details.explicit_mods,
            vec![
                ListingMod {
                    text: "命中力 +18".into(),
                    tier: Some("S0".into()),
                    style: ListingModStyle::Fractured,
                },
                ListingMod {
                    text: "+42 to maximum Life".into(),
                    tier: Some("P1".into()),
                    style: ListingModStyle::Normal,
                },
                ListingMod {
                    text: "+18% to Cold Resistance".into(),
                    tier: None,
                    style: ListingModStyle::Crafted,
                },
            ]
        );
        let round_trip: PriceListing =
            serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
        assert_eq!(round_trip, listing);
    }

    fn fetched_item(item: &Value) -> PriceListing {
        let response = serde_json::json!({
            "result": [{
                "id": "listing",
                "listing": {
                    "price": {"amount": 1, "currency": "chaos"},
                    "account": {"online": false}
                },
                "item": item
            }]
        });
        let mut response: Envelope<Option<FetchedListing>> =
            serde_json::from_value(response).unwrap();
        response.result.pop().unwrap().unwrap().priced().unwrap()
    }

    #[test]
    fn fetch_extracts_item_flags_and_all_mod_groups() {
        let listing = fetched_item(&serde_json::json!({
            "name": "Test Item", "ilvl": 84,
            "corrupted": true, "mirrored": true, "fractured": true,
            "synthesised": true, "split": true, "unidentified": true,
            "enchantMods": ["enchant"],
            "implicitMods": ["implicit"],
            "fracturedMods": ["fractured"],
            "runeMods": ["rune"],
            "explicitMods": ["+42 to maximum Life", "+19% to Fire Resistance"],
            "craftedMods": ["crafted"],
            "veiledMods": ["veiled"],
            "utilityMods": ["utility"],
            "desecratedMods": ["desecrated"]
        }));
        assert_eq!(listing.item_name, "Test Item");
        assert_eq!(listing.item_level, Some(84));
        let expected = ListingItemDetails {
            name: Some("Test Item".into()),
            corrupted: true,
            mirrored: true,
            fractured: true,
            synthesised: true,
            split: true,
            unidentified: true,
            enchant_mods: vec![modifier("enchant", None)],
            implicit_mods: vec![modifier("implicit", None)],
            fractured_mods: vec![modifier("fractured", None)],
            rune_mods: vec![modifier("rune", None)],
            explicit_mods: vec![
                modifier("+42 to maximum Life", None),
                modifier("+19% to Fire Resistance", None),
            ],
            crafted_mods: vec![modifier("crafted", None)],
            veiled_mods: vec![modifier("veiled", None)],
            utility_mods: vec![modifier("utility", None)],
            desecrated_mods: vec![modifier("desecrated", None)],
            ..ListingItemDetails::default()
        };
        assert!(!expected.is_empty());
        assert_eq!(listing.item_details.as_ref(), Some(&expected));
        let restored: PriceListing =
            serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
        assert_eq!(restored, listing);
    }

    #[test]
    fn fetch_omits_empty_details_and_handles_null_fields() {
        assert!(ListingItemDetails::default().is_empty());
        for item in [
            serde_json::json!({}),
            serde_json::json!({
                "identified": true,
                "corrupted": null, "mirrored": null, "fractured": null,
                "synthesised": null, "split": null, "unidentified": null,
                "implicitMods": null, "explicitMods": []
            }),
        ] {
            let listing = fetched_item(&item);
            assert_eq!(listing.item_details, None);
            assert!(
                serde_json::to_value(listing)
                    .unwrap()
                    .get("item_details")
                    .is_none()
            );
        }
    }

    #[test]
    fn fetch_supports_identified_and_duplicated_item_flags() {
        let listing = fetched_item(&serde_json::json!({"identified": false, "duplicated": true}));
        assert_eq!(
            listing.item_details,
            Some(ListingItemDetails {
                unidentified: true,
                mirrored: true,
                ..ListingItemDetails::default()
            })
        );
    }

    #[test]
    fn fetch_parses_item_card_fields_from_structured_trade_response() {
        let listing = fetched_item(&serde_json::json!({
            "frameType": 2,
            "name": "Doom Grip",
            "typeLine": "Wrapped Mitts",
            "note": "~b/o 1 chaos",
            "ilvl": 73,
            "properties": [
                {"name": "[EnergyShield|Energy Shield]", "values": [["7", 1]], "displayMode": 0},
                {"name": "Quality: {0}", "values": [["+20%", 1]], "displayMode": 3},
                {"name": "Armour", "values": [], "displayMode": 0}
            ],
            "requirements": [{"name": "Level", "values": [["16", 0]], "displayMode": 0}],
            "enchantMods": [
                {"description": "Trigger [EnchantmentOfFlamesOnHit::1|Word of Flames] on Hit", "domain": "enchant"}
            ],
            "implicitMods": [
                {"description": "Gain 2 Life per Enemy Hit with [Attack|Attacks]", "domain": "implicit"},
                {"description": "16% increased [Melee] [Strike] Range with this weapon", "domain": "implicit"}
            ],
            "explicitMods": [
                {"description": "31% increased [Physical] Damage", "domain": "explicit", "mods": [{"tier": "P4"}]},
                {"description": "+19% to [Resistances|Fire Resistance]", "mods": [null, {"tier": "S1"}]},
                "+42 to maximum Life",
                {"unexpected": 123}
            ],
            "extended": {"base_defence_percentile": 6, "ar": 15, "ev": 37, "es": 8, "dps": 24.5}
        }));
        assert_eq!(listing.seller_status, SellerStatus::Offline);
        let details = listing
            .item_details
            .as_ref()
            .expect("structured mods parsed");
        assert_eq!(details.frame_type, Some(2));
        assert_eq!(details.name.as_deref(), Some("Doom Grip"));
        assert_eq!(details.type_line.as_deref(), Some("Wrapped Mitts"));
        assert_eq!(details.note.as_deref(), Some("~b/o 1 chaos"));
        assert_eq!(listing.item_level, Some(73));
        assert_eq!(
            details.properties,
            [
                ListingProperty {
                    name: "Energy Shield".into(),
                    values: vec![("7".into(), 1)],
                    display_mode: 0,
                },
                ListingProperty {
                    name: "Quality: {0}".into(),
                    values: vec![("+20%".into(), 1)],
                    display_mode: 3,
                },
            ]
        );
        assert_eq!(
            details.requirements,
            [ListingProperty {
                name: "Level".into(),
                values: vec![("16".into(), 0)],
                display_mode: 0,
            }]
        );
        assert_eq!(
            details.extended,
            Some(ListingExtended {
                base_defence_percentile: Some(6),
                ar: Some(15),
                ev: Some(37),
                es: Some(8),
                dps: Some(24.5),
                ..ListingExtended::default()
            })
        );
        assert_eq!(
            details.enchant_mods,
            vec![modifier("Trigger Word of Flames on Hit", None)]
        );
        assert_eq!(
            details.implicit_mods,
            vec![
                modifier("Gain 2 Life per Enemy Hit with Attacks", None),
                modifier("16% increased Melee Strike Range with this weapon", None),
            ]
        );
        assert_eq!(
            details.explicit_mods,
            vec![
                modifier("31% increased Physical Damage", Some("P4")),
                modifier("+19% to Fire Resistance", Some("S1")),
                modifier("+42 to maximum Life", None),
            ]
        );
        let restored: PriceListing =
            serde_json::from_value(serde_json::to_value(&listing).unwrap()).unwrap();
        assert_eq!(restored, listing);
    }

    #[test]
    fn fetch_strips_japanese_poe2_markup_from_card_properties_and_mods() {
        let listing = fetched_item(&serde_json::json!({
            "typeLine": "クロスボウ",
            "properties": [
                {"name": "", "values": [["[Crossbow|クロスボウ]", 0]], "displayMode": 0},
                {"name": "[Physical|物理]ダメージ", "values": [["20-30", 1]], "displayMode": 0}
            ],
            "explicitMods": [
                {"description": "[Physical|物理]ダメージが193%増加する", "mods": [{"tier": "P1"}]}
            ]
        }));
        let details = listing.item_details.unwrap();
        assert_eq!(details.properties[0].values, [("クロスボウ".into(), 0)]);
        assert_eq!(details.properties[1].name, "物理ダメージ");
        assert_eq!(
            details.explicit_mods,
            [modifier("物理ダメージが193%増加する", Some("P1"))]
        );
    }

    #[test]
    fn saved_v1_listing_details_accept_and_preserve_plain_mod_strings() {
        let old = serde_json::json!({
            "id": "old", "amount": 1, "currency": "chaos", "item_name": "Test Item",
            "item_details": {"explicit_mods": ["+42 to maximum Life"]}
        });
        let listing: PriceListing = serde_json::from_value(old).unwrap();
        assert_eq!(
            listing.item_details,
            Some(ListingItemDetails {
                explicit_mods: vec![modifier("+42 to maximum Life", None)],
                ..ListingItemDetails::default()
            })
        );
        let saved = serde_json::to_value(listing).unwrap();
        assert_eq!(
            saved["item_details"]["explicit_mods"],
            serde_json::json!(["+42 to maximum Life"])
        );
        assert!(saved["item_details"].get("properties").is_none());
        assert!(saved["item_details"].get("frame_type").is_none());
        assert!(saved["item_details"].get("extended").is_none());
    }

    #[test]
    fn malformed_item_card_fields_do_not_discard_valid_fields_or_break_fetch() {
        let listing = fetched_item(&serde_json::json!({
            "frameType": "rare",
            "name": false,
            "typeLine": "Wrapped Mitts",
            "note": [],
            "ilvl": "",
            "identified": "yes",
            "corrupted": 1,
            "properties": [
                null,
                {"name": "Armour", "values": 1},
                {"name": "{0} and {1}", "values": [false, ["37", "bad"]], "displayMode": 3}
            ],
            "requirements": {},
            "implicitMods": false,
            "explicitMods": [null, 9, {"description": "Useful", "mods": "bad"}],
            "extended": {"ar": "bad", "ev": 37, "es": null}
        }));
        assert_eq!(listing.item_name, "Wrapped Mitts");
        assert!(listing.item_level.is_none());
        let details = listing.item_details.unwrap();
        assert!(details.frame_type.is_none());
        assert!(details.note.is_none());
        assert!(!details.corrupted);
        assert!(details.requirements.is_empty());
        assert!(details.implicit_mods.is_empty());
        assert_eq!(details.explicit_mods, [modifier("Useful", None)]);
        assert_eq!(
            details.properties,
            [ListingProperty {
                name: "{0} and {1}".into(),
                values: vec![(String::new(), 0), ("37".into(), 0)],
                display_mode: 3,
            }]
        );
        assert_eq!(
            details.extended,
            Some(ListingExtended {
                ev: Some(37),
                ..ListingExtended::default()
            })
        );
        for extended in [
            Value::Null,
            serde_json::json!(false),
            serde_json::json!({"dps": "bad"}),
        ] {
            assert!(
                fetched_item(&serde_json::json!({"extended": extended}))
                    .item_details
                    .is_none()
            );
        }
    }

    #[test]
    fn fetch_keeps_localized_purchase_whispers_verbatim() {
        for whisper in [
            "@Seller Hi, I would like to buy your item.",
            "@出品者 アイテムを購入したいです。",
        ] {
            let response = serde_json::json!({
                "id": "listing",
                "listing": {"price": {"amount": 1, "currency": "chaos"}, "whisper": whisper}
            });
            let listing = serde_json::from_value::<FetchedListing>(response)
                .unwrap()
                .priced()
                .unwrap();
            assert_eq!(listing.purchase_whisper(), Some(whisper));
        }
        for whisper in [Value::Null, Value::Bool(false), Value::String(" ".into())] {
            let response = serde_json::json!({
                "id": "listing",
                "listing": {"price": {"amount": 1, "currency": "chaos"}, "whisper": whisper}
            });
            let listing = serde_json::from_value::<FetchedListing>(response)
                .unwrap()
                .priced()
                .unwrap();
            assert!(listing.purchase_whisper().is_none());
        }
    }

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
        assert_eq!(legacy.item_details, None);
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
            whisper: None,
            item_details: None,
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

    #[test]
    fn evicts_oldest_responses_until_the_body_budget_fits() {
        let mut cache = ResponseCache::default();
        let small: Arc<str> = "x".repeat(CACHE_MAX_BODY_BYTES / 4).into();
        for index in 0..4 {
            cache.insert(cache_key(index), Arc::clone(&small), Duration::ZERO);
        }
        let larger: Arc<str> = "x".repeat(CACHE_MAX_BODY_BYTES / 2).into();
        cache.insert(cache_key(4), Arc::clone(&larger), Duration::ZERO);
        for index in 0..2 {
            assert!(cache.get(&cache_key(index), Duration::ZERO).is_none());
        }
        for index in 2..5 {
            assert!(cache.get(&cache_key(index), Duration::ZERO).is_some());
        }

        cache.insert(cache_key(4), larger, Duration::ZERO);
        assert_eq!(cache.entries.len(), 3);
    }

    #[test]
    fn reclaims_expired_responses_on_insertion_and_skips_oversized_responses() {
        let mut cache = ResponseCache::default();
        cache.insert(cache_key(0), "expired".into(), Duration::ZERO);
        cache.insert(cache_key(1), "fresh".into(), Duration::from_secs(1));
        cache.insert(
            cache_key(2),
            "x".repeat(CACHE_MAX_BODY_BYTES + 1).into(),
            CACHE_TTL,
        );
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.get(&cache_key(1), CACHE_TTL).is_some());
    }
}
