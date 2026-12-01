use std::collections::HashMap;
use std::time::Instant;

use faustx_data::normalize;
use serde::Deserialize;

use crate::{GameVersion, MarketScope, ParsedItem};

use super::{
    LookupMode, PoeNinjaClient, ReferenceError, ReferencePrice, ReferenceSource, positive,
    preferred_types,
};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
pub(super) struct Overview {
    pub(super) lines: Vec<OverviewRow>,
    #[serde(default, rename = "currencyDetails")]
    currency_details: Vec<StashCurrencyDetails>,
    #[serde(skip)]
    primary_rates: Option<(f64, Option<f64>)>,
}

#[derive(Deserialize)]
struct StashCurrencyDetails {
    name: String,
    icon: Option<String>,
    image: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OverviewRow {
    #[serde(alias = "currencyTypeName")]
    pub(super) name: String,
    #[serde(
        rename = "chaosValue",
        alias = "chaosEquivalent",
        alias = "primaryValue"
    )]
    pub(super) base_value: f64,
    divine_value: Option<f64>,
    icon: Option<String>,
    image: Option<String>,
    listing_count: Option<u64>,
    #[serde(alias = "spark_line")]
    spark_line: Option<SparkLine>,
    #[serde(alias = "receive_spark_line")]
    receive_spark_line: Option<SparkLine>,
    #[serde(alias = "pay_spark_line")]
    pay_spark_line: Option<SparkLine>,
    #[serde(skip)]
    trend_in_base: Option<bool>,
    #[serde(skip)]
    trend_currency: Option<String>,
    receive: Option<CurrencySide>,
    pay: Option<CurrencySide>,
    base_type: Option<String>,
    gem_level: Option<u32>,
    gem_quality: Option<u32>,
    corrupted: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparkLine {
    #[serde(alias = "total_change")]
    total_change: Option<f64>,
    data: Vec<Option<f64>>,
}

impl SparkLine {
    fn has_points(&self) -> bool {
        self.data
            .iter()
            .flatten()
            .filter(|value| value.is_finite())
            .nth(1)
            .is_some()
    }
}

#[derive(Deserialize)]
struct CurrencySide {
    listing_count: Option<u64>,
}

#[derive(Deserialize)]
struct ExchangeOverview {
    core: ExchangeCurrencies,
    items: Vec<ExchangeItem>,
    lines: Vec<ExchangeTrade>,
}

#[derive(Deserialize)]
struct ExchangeCurrencies {
    primary: String,
    rates: HashMap<String, f64>,
    #[serde(default)]
    items: Vec<ExchangeItem>,
}

#[derive(Deserialize)]
struct ExchangeItem {
    id: String,
    name: String,
    icon: Option<String>,
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeTrade {
    id: String,
    primary_value: f64,
    max_volume_currency: Option<String>,
    sparkline: Option<SparkLine>,
}

impl ExchangeCurrencies {
    fn units_per_primary(&self, currency: &str) -> Option<f64> {
        if self.primary == currency {
            return Some(1.0);
        }
        self.rates
            .get(currency)
            .copied()
            .filter(|value| positive(*value))
    }
}

impl ExchangeOverview {
    fn into_overview(self, game: GameVersion, category: &str) -> Overview {
        let base = match game {
            GameVersion::Poe1 => "chaos",
            GameVersion::Poe2 => "exalted",
        };
        let base_rate = self.core.units_per_primary(base);
        let divine_rate = self.core.units_per_primary("divine");
        let items: HashMap<_, _> = self
            .core
            .items
            .into_iter()
            .chain(self.items)
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut overview = Overview {
            primary_rates: base_rate.map(|rate| (rate, divine_rate)),
            currency_details: Vec::new(),
            lines: self
                .lines
                .into_iter()
                .filter_map(|trade| {
                    let primary_value = match trade.id.as_str() {
                        id if id == base => 1.0 / base_rate?,
                        "divine" => divine_rate.map_or(trade.primary_value, |rate| 1.0 / rate),
                        _ => trade.primary_value,
                    };
                    let item = items.get(&trade.id)?;
                    let trend_currency =
                        trade
                            .max_volume_currency
                            .as_deref()
                            .and_then(|id| match id {
                                "chaos" => Some("Chaos Orb".into()),
                                "exalted" => Some("Exalted Orb".into()),
                                "divine" => Some("Divine Orb".into()),
                                _ => items.get(id).map(|item| item.name.clone()),
                            });
                    Some(OverviewRow {
                        name: item.name.clone(),
                        icon: icon_url(item.icon.as_deref(), item.image.as_deref()),
                        base_value: if trade.id == base {
                            1.0
                        } else {
                            primary_value * base_rate?
                        },
                        divine_value: if trade.id == "divine" {
                            Some(1.0)
                        } else {
                            divine_rate.map(|rate| primary_value * rate)
                        },
                        // A PoE1 percentage has historically described the Chaos pair.
                        trend_in_base: (game == GameVersion::Poe1)
                            .then(|| trade.max_volume_currency.as_deref() == Some(base)),
                        trend_currency,
                        spark_line: trade.sparkline,
                        ..OverviewRow::default()
                    })
                })
                .collect(),
        };
        for (id, name, value) in [
            (base, base_currency(game), base_rate.map(|_| 1.0)),
            (
                "divine",
                "Divine Orb",
                base_rate
                    .zip(divine_rate)
                    .map(|(base, divine)| base / divine),
            ),
        ] {
            if category == "Currency"
                && let Some(base_value) = value
                && !overview.lines.iter().any(|row| row.name == name)
            {
                overview.lines.push(OverviewRow {
                    name: name.into(),
                    base_value,
                    divine_value: if id == base {
                        base_rate
                            .zip(divine_rate)
                            .map(|(base, divine)| divine / base)
                    } else {
                        Some(1.0)
                    },
                    icon: items
                        .get(id)
                        .and_then(|item| icon_url(item.icon.as_deref(), item.image.as_deref())),
                    ..OverviewRow::default()
                });
            }
        }
        overview
    }
}

fn icon_url(icon: Option<&str>, image: Option<&str>) -> Option<String> {
    icon.and_then(crate::icon_cache::official_icon_url)
        .or_else(|| image.and_then(crate::icon_cache::official_icon_url))
}

impl Overview {
    fn icon(&self, line: &OverviewRow) -> Option<String> {
        icon_url(line.icon.as_deref(), line.image.as_deref()).or_else(|| {
            let details = self
                .currency_details
                .iter()
                .find(|details| details.name == line.name)?;
            icon_url(details.icon.as_deref(), details.image.as_deref())
        })
    }
}

pub(crate) const fn base_currency(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "Chaos Orb",
        GameVersion::Poe2 => "Exalted Orb",
    }
}

impl OverviewRow {
    fn divine_amount(&self, divine_in_base: Option<f64>) -> Option<f64> {
        self.divine_value
            .filter(|value| positive(*value))
            .or_else(|| {
                divine_in_base
                    .map(|rate| self.base_value / rate)
                    .filter(|value| positive(*value))
            })
    }

    fn listing_count(&self) -> Option<u64> {
        self.listing_count.or_else(|| {
            self.receive
                .iter()
                .chain(&self.pay)
                .find_map(|side| side.listing_count)
        })
    }

    fn trend(&self) -> Option<&SparkLine> {
        let trends = [
            &self.spark_line,
            &self.receive_spark_line,
            &self.pay_spark_line,
        ];
        trends
            .into_iter()
            .flatten()
            .find(|trend| trend.has_points())
            .or_else(|| trends.into_iter().flatten().next())
    }

    fn trend_currency(&self, game: GameVersion) -> Option<String> {
        self.trend_currency.clone().or_else(|| {
            (game == GameVersion::Poe1 && self.trend_in_base.is_none())
                .then(|| base_currency(game).into())
        })
    }
}

impl PoeNinjaClient {
    pub(crate) fn lookup(
        &mut self,
        market: &MarketScope,
        name: &str,
        categories: &[&str],
        base_type: Option<&str>,
        item: Option<&ParsedItem>,
        mode: LookupMode,
    ) -> Result<ReferencePrice, ReferenceError> {
        let name = normalize(name);
        let base_type = base_type.map(normalize);
        let mut divine_rate = self.cached_currency_rate(market, "Divine Orb");
        let preferred = preferred_types(market.game, &name);
        let categories = preferred
            .iter()
            .filter(|category| categories.contains(category))
            .chain(
                categories
                    .iter()
                    .filter(|category| !preferred.contains(category)),
            );
        for &category in categories {
            let Some(entry) = self.overview(market, category, mode, Instant::now())? else {
                continue;
            };
            let overview = &entry.overview;
            if category == "Currency" {
                divine_rate = overview
                    .lines
                    .iter()
                    .find(|row| normalize(&row.name) == "divine orb" && positive(row.base_value))
                    .map(|row| row.base_value)
                    .or(divine_rate);
            }
            // The PoE1 stash overview omits the Chaos row, although its prices use Chaos.
            let implied_base = (category == "Currency"
                && market.game == GameVersion::Poe1
                && name == "chaos orb"
                && divine_rate.is_some())
            .then(|| OverviewRow {
                name: "Chaos Orb".into(),
                base_value: 1.0,
                ..OverviewRow::default()
            });
            if let Some(line) = overview
                .lines
                .iter()
                .filter(|line| {
                    normalize(&line.name) == name
                        && positive(line.base_value)
                        && base_type.as_ref().is_none_or(|base| {
                            line.base_type
                                .as_deref()
                                .is_none_or(|value| normalize(value) == *base)
                        })
                        && (category != "SkillGem"
                            || item.is_none_or(|item| gem_matches(line, item)))
                })
                .max_by_key(|line| line.listing_count().unwrap_or_default())
                .or(implied_base.as_ref())
            {
                let trend = line.trend();
                let mut price = ReferencePrice {
                    name: line.name.clone(),
                    source: ReferenceSource::PoeNinja,
                    fetched_at_unix_secs: Some(entry.fetched_at_unix_secs),
                    base_amount: line.base_value,
                    base_currency: base_currency(market.game).into(),
                    divine_amount: line.divine_amount(divine_rate),
                    change_7d_percent: trend
                        .filter(|trend| line.trend_in_base != Some(false) && trend.has_points())
                        .and_then(|trend| trend.total_change)
                        .filter(|change| change.is_finite()),
                    trend_currency: trend.and_then(|_| line.trend_currency(market.game)),
                    listing_count: line.listing_count(),
                    icon_url: overview.icon(line),
                    sparkline_7d: trend.map_or_else(Vec::new, |trend| {
                        trend
                            .data
                            .iter()
                            .map(|point| point.filter(|point| point.is_finite()))
                            .collect()
                    }),
                    related: Vec::new(),
                };
                if market.game == GameVersion::Poe2 && category.starts_with("Unique") {
                    let (base_rate, divine_rate) = self
                        .overview(market, "Currency", mode, Instant::now())?
                        .and_then(|entry| entry.overview.primary_rates)
                        .ok_or(ReferenceError::Unavailable)?;
                    price.divine_amount = divine_rate
                        .map(|rate| price.base_amount * rate)
                        .filter(|value| positive(*value));
                    price.base_amount *= base_rate;
                    if !positive(price.base_amount) {
                        return Err(ReferenceError::Unavailable);
                    }
                }
                return Ok(price);
            }
        }
        Err(ReferenceError::Unavailable)
    }
}

pub(super) fn decode_overview(
    body: &str,
    game: GameVersion,
    category: &str,
    exchange: bool,
) -> serde_json::Result<Overview> {
    if exchange {
        serde_json::from_str::<ExchangeOverview>(body)
            .map(|overview| overview.into_overview(game, category))
    } else {
        serde_json::from_str(body)
    }
}

fn gem_matches(line: &OverviewRow, item: &ParsedItem) -> bool {
    item.gem_level()
        .is_none_or(|level| line.gem_level == Some(level))
        && line.gem_quality.unwrap_or_default() == item.quality.unwrap_or_default()
        && line.corrupted.unwrap_or_default() == item.flags.corrupted
}
