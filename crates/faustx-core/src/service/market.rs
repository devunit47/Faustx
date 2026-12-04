use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use faustx_data::{CatalogView, CurrencyRef, normalize};
use serde::{Deserialize, Serialize};

use crate::exchange::{
    ConversionRates, CurrencyConversion, ExchangeError, ExchangeSnapshot, PriceTrend,
    base_metadata, latest_completed_hour,
};
use crate::model::GameVersion;
use crate::trade_client::{ListingPriceRates, base_trade_currency};

use super::{CoreService, MarketScope};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MarketCurrency {
    pub market: MarketScope,
    pub currency_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SyncExchangeRequest {
    pub market: MarketScope,
    pub now_unix_secs: u64,
    pub hours: u8,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ConvertCurrencyRequest {
    pub market: MarketScope,
    pub from: String,
    pub to: String,
    pub amount: f64,
}

#[derive(Debug, Default)]
pub(super) struct ExchangeSnapshots {
    entries: HashMap<MarketScope, (ExchangeSnapshot, AtomicU64)>,
    selected: HashMap<GameVersion, String>,
    access_count: AtomicU64,
}

impl ExchangeSnapshots {
    pub(super) fn get(&self, market: &MarketScope) -> Option<&ExchangeSnapshot> {
        let (snapshot, last_used) = self.entries.get(market)?;
        last_used.fetch_max(
            self.access_count.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        Some(snapshot)
    }

    fn insert(&mut self, market: &MarketScope, snapshot: ExchangeSnapshot) -> &ExchangeSnapshot {
        const LEAGUES_PER_GAME: usize = 4;
        if !self.entries.contains_key(market)
            && self
                .entries
                .keys()
                .filter(|key| key.game == market.game)
                .count()
                >= LEAGUES_PER_GAME
        {
            let selected = self.selected.get(&market.game);
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| key.game == market.game && selected != Some(&key.league))
                .min_by_key(|(_, (_, last_used))| last_used.load(Ordering::Relaxed))
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        let last_used = *self.access_count.get_mut();
        *self.access_count.get_mut() += 1;
        &self
            .entries
            .entry(market.clone())
            .insert_entry((snapshot, AtomicU64::new(last_used)))
            .into_mut()
            .0
    }
}

impl CoreService {
    /// # Errors
    /// Returns an error if the exchange window fails to load.
    pub fn sync_exchange(
        &mut self,
        request: &SyncExchangeRequest,
    ) -> Result<&ExchangeSnapshot, ExchangeError> {
        let snapshot = self.exchange.sync(
            request.market.game,
            &request.market.league,
            request.now_unix_secs,
            request.hours,
        )?;
        Ok(self.snapshots.insert(&request.market, snapshot))
    }

    /// Protects the selected league for this game from snapshot eviction.
    pub fn set_selected_exchange_league(&mut self, game: GameVersion, league: &str) {
        self.snapshots.selected.insert(game, league.into());
    }

    #[must_use]
    pub fn exchange_snapshot(&self, market: &MarketScope) -> Option<&ExchangeSnapshot> {
        self.snapshots.get(market)
    }

    /// Loads available hourly data from disk without issuing requests.
    ///
    /// # Errors
    /// Returns an error if the disk cache cannot be read.
    pub fn load_cached_exchange(
        &mut self,
        request: &SyncExchangeRequest,
    ) -> Result<(), ExchangeError> {
        let snapshot = self.exchange.sync_cached(
            request.market.game,
            &request.market.league,
            request.now_unix_secs,
            request.hours,
        )?;
        if snapshot.hours_available > 0 {
            self.snapshots.insert(&request.market, snapshot);
        }
        Ok(())
    }

    #[must_use]
    pub fn price_trend(&self, request: &MarketCurrency) -> Option<PriceTrend> {
        let snapshot = self.exchange_snapshot(&request.market)?;
        let rates = ConversionRates {
            game: snapshot.game,
            snapshot: Some(snapshot),
        };
        let (id, _) = rates
            .resolve(
                self.catalog.as_ref(),
                self.catalog.as_ref(),
                &request.currency_id,
            )
            .ok()?;
        snapshot.price_trend(id)
    }

    /// # Errors
    /// Returns an error for unsynchronized markets, unknown currencies or unavailable rates.
    pub fn convert_currency(
        &self,
        request: &ConvertCurrencyRequest,
    ) -> Result<CurrencyConversion, ExchangeError> {
        ConversionRates {
            game: request.market.game,
            snapshot: self.exchange_snapshot(&request.market),
        }
        .convert(
            self.catalog.as_ref(),
            self.catalog.as_ref(),
            &request.from,
            &request.to,
            request.amount,
        )
    }

    /// Returns a synchronized base-unit quote, or the base currency's unit rate.
    #[must_use]
    pub fn exchange_rate(
        &self,
        market: &MarketScope,
        currency: &str,
    ) -> Option<(String, Option<crate::LocalizedText>, f64)> {
        let rates = ConversionRates {
            game: market.game,
            snapshot: self.exchange_snapshot(market),
        };
        let (id, entry, rate) = rates
            .valuation_quote(self.catalog.as_ref(), self.catalog.as_ref(), currency)
            .ok()?;
        Some((
            id.to_owned(),
            entry.map(|entry| entry.name.to_owned()),
            rate,
        ))
    }

    /// Converts a live listing using only local data. Current official exchange quotes
    /// take precedence over existing poe.ninja currency quotes.
    #[must_use]
    pub fn convert_live_price(
        &self,
        market: &MarketScope,
        amount: f64,
        from: &str,
        to: &str,
    ) -> Option<f64> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        self.convert_live_price_at(market, amount, from, to, now.as_secs())
    }

    #[must_use]
    pub fn convert_live_price_at(
        &self,
        market: &MarketScope,
        amount: f64,
        from: &str,
        to: &str,
        now_unix_secs: u64,
    ) -> Option<f64> {
        let rates = ConversionRates {
            game: market.game,
            snapshot: self.exchange_snapshot(market),
        };
        let resolve = |text: &str| {
            let key = normalize(text);
            let matches = |value: &str| normalize(value) == key;
            let entries = || {
                self.catalog
                    .currencies()
                    .filter(|entry| entry.game == market.game)
            };
            entries()
                .find(|entry| matches(entry.id) || matches(entry.metadata_id))
                .or_else(|| {
                    let mut matches = entries().filter(|entry| {
                        matches(entry.name.en)
                            || matches(entry.name.ja)
                            || entry.aliases.iter().any(&matches)
                    });
                    let entry = matches.next()?;
                    matches.next().is_none().then_some(entry)
                })
        };
        let from_entry = resolve(from);
        let to_entry = resolve(to);
        if from_entry
            .zip(to_entry)
            .is_some_and(|(from, to)| from.id == to.id)
        {
            return Some(amount);
        }
        let quote = |text, entry: Option<CurrencyRef<'_>>| {
            let id = entry.map_or(text, |entry| entry.id);
            if let Ok((metadata, _, rate)) =
                rates.valuation_quote(self.catalog.as_ref(), self.catalog.as_ref(), id)
                && has_current_official_quote(&rates, metadata, now_unix_secs)
            {
                return Some(rate);
            }
            let name = entry.map_or(text, |entry| entry.name.en);
            self.poe_ninja.cached_currency_rate(market, name)
        };
        Some(amount * (quote(from, from_entry)? / quote(to, to_entry)?))
    }

    /// Rates in Chaos or Exalted per Trade currency ID.
    /// Reads only local market data and omits currencies without a usable quote.
    #[must_use]
    pub fn listing_price_rates(&self, market: &MarketScope) -> ListingPriceRates {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        self.listing_price_rates_at(market, now)
    }

    /// Builds the local listing price rates at the given Unix time.
    #[must_use]
    pub fn listing_price_rates_at(&self, market: &MarketScope, now: u64) -> ListingPriceRates {
        let snapshot = self
            .exchange_snapshot(market)
            .filter(|snapshot| snapshot.latest_hour == latest_completed_hour(now));
        let cached = if snapshot.is_none() {
            self.exchange
                .sync_cached(market.game, &market.league, now, 1)
                .ok()
        } else {
            None
        };
        let official = ConversionRates {
            game: market.game,
            snapshot: snapshot.or(cached.as_ref()),
        };
        let base = base_trade_currency(market.game);
        let mut rates = ListingPriceRates::from([(base.to_owned(), 1.0)]);
        let mut ninja = None;
        for entry in self
            .catalog
            .currencies()
            .filter(|entry| entry.game == market.game && entry.id != base)
        {
            let rate = official
                .metadata_for(self.catalog.as_ref(), entry)
                .filter(|id| has_current_official_quote(&official, id, now))
                .and_then(|id| official.rate(id).ok())
                .filter(|rate| rate.is_finite() && *rate > 0.0)
                .or_else(|| {
                    ninja
                        .get_or_insert_with(|| self.poe_ninja.cached_currency_rates(market))
                        .get(&normalize(entry.name.en))
                        .copied()
                });
            if let Some(rate) = rate {
                rates.insert(entry.id.to_owned(), rate);
            }
        }
        rates
    }
}

fn has_current_official_quote(rates: &ConversionRates<'_>, metadata: &str, now: u64) -> bool {
    let current_hour = latest_completed_hour(now);
    metadata == base_metadata(rates.game)
        || rates
            .snapshot
            .and_then(|snapshot| snapshot.hourly_prices.get(metadata))
            .is_some_and(|points| {
                points
                    .iter()
                    .any(|point| point.hour_unix_secs == current_hour)
            })
}
