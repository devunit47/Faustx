use faustx_core::{GameVersion, Locale, MarketScope, trade_client::is_trade_league_name};

use super::{ItemSelection, Model};
use crate::{
    settings::{CATALOG_STALE_SECS, game_key, trade_leagues},
    worker::{Dictionary, Job, catalog_needs_sync, now},
};

impl Model {
    pub fn switch_game(&mut self, game: GameVersion) {
        if self.market.game != game {
            self.market = MarketScope {
                game,
                league: self.settings.resolved_league(game).into(),
            };
            if !self.workflow.log_path_locked() {
                self.restore_client_log_path();
                self.workflow.log_error = None;
            }
            self.editing_bookmark = None;
            self.set_item(None);
            self.clipboard_pending = None;
            self.clear_market_results(true);
            if self.catalog_needs_sync(game) {
                self.sync_catalog(game);
            }
        }
    }

    pub fn catalog_syncing(&self, game: GameVersion) -> bool {
        self.catalog_syncing.contains(&game)
    }

    pub fn catalog_needs_sync(&self, game: GameVersion) -> bool {
        self.dictionary
            .as_ref()
            .is_some_and(|catalog| catalog_needs_sync(catalog.as_ref(), game))
    }

    pub fn catalog_synced_at(&self, game: GameVersion) -> Option<u64> {
        if self.dictionary.is_none() || self.catalog_needs_sync(game) {
            return None;
        }
        self.settings
            .catalog_synced_at
            .get(game_key(game))
            .copied()
            .or(self.catalog_file_modified_at)
    }

    pub fn catalog_update_recommended(&self, game: GameVersion, now_unix_secs: u64) -> bool {
        self.catalog_synced_at(game)
            .is_some_and(|synced_at| now_unix_secs.saturating_sub(synced_at) >= CATALOG_STALE_SECS)
    }

    pub(super) fn record_catalog_sync(&mut self, game: GameVersion) {
        if let Ok(synced_at) = now() {
            self.settings
                .catalog_synced_at
                .insert(game_key(game).into(), synced_at);
            self.persist_settings();
        }
    }

    pub fn can_sync_catalog(&self, game: GameVersion) -> bool {
        self.jobs.is_some() && self.data_dir.is_some() && !self.catalog_syncing(game)
    }

    pub fn sync_catalog(&mut self, game: GameVersion) {
        if !self.can_sync_catalog(game) {
            return;
        }
        if self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(Job::Catalog(game)).is_ok())
        {
            self.catalog_syncing.insert(game);
        } else {
            self.worker_stopped();
        }
    }

    pub(super) fn clear_market_results(&mut self, market_changed: bool) {
        self.external_search = None;
        self.price_bookmark = None;
        self.clear_prices();
        self.clear_reference_price();
        if market_changed {
            self.clear_watched_prices();
        } else {
            self.clear_watched_rows();
        }
    }

    pub fn select_locale(&mut self, locale: Locale) {
        if self.locale != locale {
            self.locale = locale;
            self.clear_prices();
            self.mark_market_filter_changed();
        }
    }

    fn mark_market_filter_changed(&mut self) {
        if self
            .item
            .as_ref()
            .is_some_and(|selection| !selection.uses_currency_panel())
        {
            self.price_filters_dirty = true;
        }
    }

    pub fn available_leagues(&self) -> Vec<String> {
        let official = self
            .settings
            .league_lists
            .get(game_key(self.market.game))
            .into_iter()
            .flatten();
        let observed = self.leagues.get(&self.market.game).into_iter().flatten();
        let mut leagues = trade_leagues(official.chain(observed).cloned());
        if is_trade_league_name(&self.market.league) && !leagues.contains(&self.market.league) {
            leagues.insert(0, self.market.league.clone());
        }
        if leagues.is_empty() {
            leagues.push("Standard".into());
        }
        leagues
    }

    pub fn select_league(&mut self, league: String) {
        if self.available_leagues().contains(&league) {
            self.settings
                .leagues
                .insert(game_key(self.market.game).into(), league.clone());
            if league != self.market.league {
                self.market.league = league;
                self.clear_market_results(true);
                self.mark_market_filter_changed();
                if self
                    .item
                    .as_ref()
                    .is_some_and(ItemSelection::uses_currency_panel)
                {
                    self.appraisal_requests.reference = true;
                    self.run_pending_appraisal();
                }
            }
        }
    }

    pub fn active_league(&self, game: GameVersion) -> &str {
        if game == self.market.game {
            &self.market.league
        } else {
            self.settings.resolved_league(game)
        }
    }

    pub(super) fn replace_dictionary(&mut self, dictionary: Dictionary) {
        self.dictionary = Some(dictionary);
        self.saved_item_names.take();
    }

    pub(super) fn update_leagues(
        &mut self,
        game: GameVersion,
        leagues: impl IntoIterator<Item = String>,
    ) {
        let mut ids = trade_leagues(leagues);
        if !ids.iter().any(|id| id == "Standard") {
            ids.push("Standard".to_owned());
        }
        self.leagues.insert(game, ids);
    }

    pub(super) fn apply_league_list(
        &mut self,
        game: GameVersion,
        leagues: Vec<String>,
        manual: bool,
    ) -> bool {
        let leagues = trade_leagues(leagues);
        if leagues.is_empty() {
            return false;
        }
        self.settings
            .league_lists
            .insert(game_key(game).into(), leagues);
        if let Ok(synced_at) = now() {
            self.settings
                .leagues_synced_at
                .insert(game_key(game).into(), synced_at);
        }
        self.leagues.remove(&game);
        // Keep the market used by a foreground operation or a displayed result.
        if game == self.market.game
            && (manual
                || !(self.busy
                    || self.prices.is_some()
                    || self.reference_price.is_some()
                    || !self.currency_rates.prices.is_empty()))
        {
            let league = self.settings.resolved_league(game);
            if self.market.league != league {
                self.market.league = league.to_owned();
                self.clear_market_results(true);
                self.ensure_major_currency_rate();
            }
        }
        self.persist_settings();
        true
    }
}
