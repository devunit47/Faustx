use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use faustx_core::{MarketScope, ReferencePrice, exchange::PriceTrend};
use faustx_data::{CatalogView, CurrencyRef};

use super::{Message, Model, PendingResult, conditions_changed};
use crate::{
    settings::{MajorCurrency, WatchedCurrencyRate, game_key, is_private_league},
    worker::{Job, WatchedRatesOutput},
};

const MAJOR_RATE_RETRY_DELAY: Duration = Duration::from_secs(240);

#[derive(Default)]
pub(super) struct CurrencyRates {
    pub(super) prices: HashMap<String, ReferencePrice>,
    major_rate: Option<ReferencePrice>,
    major_rate_request_id: u64,
    major_rate_in_flight: bool,
    major_rate_retry_at: Option<Instant>,
    trends: HashMap<String, PriceTrend>,
    latest_hour: Option<u64>,
    visible: bool,
    refresh: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WatchPairError {
    UnknownCurrency,
    SameCurrency,
    Duplicate,
}

impl Model {
    pub fn watch_currency_entry(&self, id: &str) -> Option<CurrencyRef<'_>> {
        self.dictionary
            .as_ref()?
            .currencies()
            .find(|entry| entry.game == self.market.game && entry.id == id)
    }

    pub fn watched_rates(&self) -> &[WatchedCurrencyRate] {
        self.settings
            .watched_currency_rates
            .get(game_key(self.market.game))
            .map_or(&[], Vec::as_slice)
    }

    pub fn watched_rate_price(&self, id: &str) -> Option<&ReferencePrice> {
        self.currency_rates.prices.get(id)
    }

    pub fn major_currency_rate(&self) -> Option<&ReferencePrice> {
        self.currency_rates
            .major_rate
            .as_ref()
            .or_else(|| self.watched_rate_price(MajorCurrency::Divine.id(self.market.game)))
    }

    pub fn ensure_major_currency_rate(&mut self) {
        self.ensure_major_currency_rate_at(Instant::now());
    }

    pub(super) fn ensure_major_currency_rate_at(&mut self, now: Instant) {
        let rates = &mut self.currency_rates;
        let request_id = rates.major_rate_request_id.wrapping_add(1);
        let can_request = !rates.major_rate_in_flight
            && rates
                .major_rate_retry_at
                .is_none_or(|retry_at| now >= retry_at);
        if self.data_dir.is_some()
            && can_request
            && self.major_currency_rate().is_none()
            && self.jobs.as_ref().is_some_and(|sender| {
                sender
                    .send(Job::MajorRate(self.market.clone(), request_id))
                    .is_ok()
            })
        {
            self.currency_rates.major_rate_request_id = request_id;
            self.currency_rates.major_rate_in_flight = true;
            self.currency_rates.major_rate_retry_at = None;
        }
    }

    pub fn watched_rate_trend(&self, id: &str) -> Option<&PriceTrend> {
        self.currency_rates.trends.get(id)
    }

    pub fn watched_rates_latest_hour(&self) -> Option<u64> {
        self.currency_rates.latest_hour
    }

    pub fn validate_watch_pair(&self, pair: &WatchedCurrencyRate) -> Result<(), WatchPairError> {
        let entry = self
            .watch_currency_entry(&pair.from_id)
            .ok_or(WatchPairError::UnknownCurrency)?;
        let game = self.market.game;
        if entry.id == pair.to.id(game) || entry.metadata_id == pair.to.metadata_id(game) {
            return Err(WatchPairError::SameCurrency);
        }
        if self.watched_rates().contains(pair) {
            return Err(WatchPairError::Duplicate);
        }
        Ok(())
    }

    pub fn add_watched_rate(&mut self, pair: WatchedCurrencyRate) -> Result<(), WatchPairError> {
        self.validate_watch_pair(&pair)?;
        self.settings
            .watched_currency_rates
            .entry(game_key(self.market.game).into())
            .or_default()
            .push(pair);
        self.save_settings();
        self.request_watched_rates(false);
        Ok(())
    }

    pub fn remove_watched_rate(&mut self, pair: &WatchedCurrencyRate) {
        let key = game_key(self.market.game);
        let Some(pairs) = self.settings.watched_currency_rates.get_mut(key) else {
            return;
        };
        pairs.retain(|row| row != pair);
        if pairs.is_empty() {
            self.settings.watched_currency_rates.remove(key);
            self.clear_watched_rows();
        } else if !self
            .watched_rates()
            .iter()
            .any(|row| row.from_id == pair.from_id)
        {
            self.currency_rates.prices.remove(&pair.from_id);
            if pair.from_id != MajorCurrency::Divine.id(self.market.game) {
                self.currency_rates.trends.remove(&pair.from_id);
            }
        }
        self.save_settings();
    }

    pub(crate) fn currency_rates_visible(&self) -> bool {
        self.currency_rates.visible
    }

    pub fn set_currency_rates_visible(&mut self, visible: bool) {
        self.currency_rates.visible = visible;
        if visible
            && self.currency_rates.prices.is_empty()
            && self.pending_result != Some(PendingResult::WatchedRates)
        {
            self.request_watched_rates(false);
        }
    }

    pub fn refresh_watched_rates(&mut self) {
        self.request_watched_rates(true);
    }

    fn request_watched_rates(&mut self, force_sync: bool) {
        if !self.watched_rates().is_empty() {
            self.currency_rates.refresh =
                Some(force_sync || self.currency_rates.refresh.unwrap_or_default());
            self.run_pending_watched_rates();
        }
    }

    pub(super) fn clear_watched_prices(&mut self) {
        self.currency_rates.major_rate = None;
        self.currency_rates.major_rate_in_flight = false;
        self.currency_rates.major_rate_retry_at = None;
        self.clear_watched_rows();
    }

    pub(super) fn clear_watched_rows(&mut self) {
        self.currency_rates.prices.clear();
        self.currency_rates.trends.clear();
        self.currency_rates.latest_hour = None;
        self.currency_rates.refresh =
            (self.currency_rates.visible && !self.watched_rates().is_empty()).then_some(false);
        if self.pending_result == Some(PendingResult::WatchedRates) {
            self.pending_result = None;
        }
    }

    pub(super) fn run_pending_watched_rates(&mut self) {
        if self.can_submit()
            && let Some(force_sync) = self.currency_rates.refresh.take()
        {
            self.submit(
                Job::WatchedRates {
                    market: self.market.clone(),
                    currency_ids: self
                        .watched_rates()
                        .iter()
                        .map(|pair| pair.from_id.clone())
                        .collect(),
                    force_sync,
                },
                Message::new(
                    "登録済み通貨の相場を取得中…",
                    "Fetching watched currency rates…",
                ),
            );
            if self.busy {
                self.pending_result = Some(PendingResult::WatchedRates);
            }
        }
    }

    pub(super) fn apply_major_rate(
        &mut self,
        market: &MarketScope,
        request_id: u64,
        price: Option<ReferencePrice>,
        observed_leagues: BTreeSet<String>,
        now: Instant,
    ) {
        if &self.market == market
            && self.currency_rates.major_rate_in_flight
            && self.currency_rates.major_rate_request_id == request_id
        {
            self.update_observed_exchange_leagues(market, observed_leagues);
            self.currency_rates.major_rate_in_flight = false;
            if let Some(price) = price {
                self.set_major_rate(Some(price));
            } else if self.major_currency_rate().is_none() {
                self.currency_rates.major_rate_retry_at = Some(now + MAJOR_RATE_RETRY_DELAY);
            }
        }
    }

    pub(crate) fn set_major_rate(&mut self, price: Option<ReferencePrice>) {
        self.currency_rates.major_rate = price;
        self.currency_rates.major_rate_retry_at = None;
    }

    fn update_observed_exchange_leagues(
        &mut self,
        market: &MarketScope,
        observed_leagues: BTreeSet<String>,
    ) {
        if observed_leagues.is_empty()
            || self
                .settings
                .league_lists
                .get(game_key(market.game))
                .is_some_and(|leagues| !leagues.is_empty())
        {
            return;
        }
        let known = self.leagues.remove(&market.game).unwrap_or_default();
        self.update_leagues(
            market.game,
            known.into_iter().chain(
                observed_leagues
                    .into_iter()
                    .filter(|league| !is_private_league(league)),
            ),
        );
    }

    pub(super) fn apply_watched_rates(&mut self, output: WatchedRatesOutput) -> Message {
        let WatchedRatesOutput {
            market,
            major_rate,
            mut prices,
            mut trends,
            latest_hour,
            observed_leagues,
        } = output;
        self.update_observed_exchange_leagues(&market, observed_leagues);
        if self.market != market || self.pending_result != Some(PendingResult::WatchedRates) {
            return conditions_changed();
        }
        self.pending_result = None;
        prices.retain(|id, _| self.watched_rates().iter().any(|pair| &pair.from_id == id));
        let divine = MajorCurrency::Divine.id(market.game);
        if let Some(price) = major_rate.or_else(|| prices.get(divine).cloned()) {
            self.set_major_rate(Some(price));
        }
        trends.retain(|id, _| {
            id == divine || self.watched_rates().iter().any(|pair| &pair.from_id == id)
        });
        self.currency_rates.prices = prices;
        self.currency_rates.trends = trends;
        self.currency_rates.latest_hour = latest_hour;
        let missing = self
            .watched_rates()
            .iter()
            .filter(|pair| {
                self.watched_rate_price(&pair.from_id)
                    .is_none_or(|price| match pair.to {
                        MajorCurrency::Base => false,
                        MajorCurrency::Divine => price.divine_amount.is_none(),
                    })
            })
            .count();
        if missing == 0 {
            Message::new(
                "登録済み通貨の相場を更新しました",
                "Watched currency rates updated",
            )
        } else {
            Message::new(
                format!("相場を更新しました · 取得できないレート {missing} 件"),
                format!("Rates updated · {missing} unavailable"),
            )
        }
    }
}
