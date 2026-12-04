use std::time::Instant;

use super::{InFlightTradeRequest, Message, Model, PendingResult};
use crate::worker::{Event, HISTORY_FILE, Job, JobError, Output};

impl Model {
    pub fn can_submit(&self) -> bool {
        !self.busy && self.jobs.is_some() && self.dictionary.is_some()
    }

    pub fn submit(&mut self, job: Job, message: Message) {
        if !self.can_submit() {
            return;
        }
        let prices = matches!(job, Job::Prices(..));
        let trade_request_id = job.trade_request_id();
        if self
            .jobs
            .as_ref()
            .is_some_and(|sender| sender.send(job).is_ok())
        {
            self.busy = true;
            self.status = message;
            if prices {
                self.price_filters_dirty = false;
                self.replace_prices(None);
            }
            self.in_flight_trade = trade_request_id.map(|id| {
                self.last_trade_request_id = id;
                InFlightTradeRequest {
                    id,
                    results_revision: self.price_results_revision,
                    loading_message: self.status.clone(),
                }
            });
        } else {
            self.worker_stopped();
        }
    }

    pub fn worker_stopped(&mut self) {
        self.jobs = None;
        self.catalog_syncing.clear();
        self.busy = false;
        self.in_flight_trade = None;
        self.appraisal_requests.trade = false;
        self.appraisal_requests.reference = false;
        let log_was_locked = self.workflow.log_path_locked();
        self.workflow.stop_monitors();
        if log_was_locked {
            self.restore_client_log_path();
        }
        self.status = Message::new("ワーカーの接続が終了しました", "Worker disconnected");
    }

    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Ready {
                dictionary,
                catalog_file_modified_at,
                catalog_syncing,
                local,
                warnings,
            } => {
                self.replace_dictionary(dictionary);
                self.catalog_file_modified_at = catalog_file_modified_at;
                self.catalog_syncing.extend(catalog_syncing);
                self.local = local;
                self.warnings = warnings;
                self.status = Message::new("準備完了", "Ready");
                if let Some((text, game, automatic)) = self.clipboard_pending.take() {
                    self.parse_clipboard(text, game, automatic);
                }
                self.ensure_major_currency_rate();
            }
            Event::Complete(result) => self.finish_job(result),
            Event::TradeComplete(id, result) => self.finish_trade_request(id, result),
            Event::LeaguesSynced(game, leagues) => {
                if !self.manual_league_updates.contains(&game) {
                    self.apply_league_list(game, leagues, false);
                }
            }
            Event::MajorRate {
                market,
                request_id,
                price,
                observed_leagues,
            } => {
                self.apply_major_rate(&market, request_id, price, observed_leagues, Instant::now());
                return;
            }
            Event::CatalogSynced(game, dictionary, report, warning) => {
                self.catalog_syncing.remove(&game);
                self.replace_dictionary(dictionary);
                self.record_catalog_sync(game);
                self.refresh_item_from_dictionary(game);
                self.warnings
                    .retain(|warning| !warning.starts_with("catalog.json ·"));
                if let Some(error) = &warning {
                    self.warnings.push(format!("catalog.json · {error}"));
                }
                if self.market.game == game && !self.busy {
                    self.status = if warning.is_some() {
                        Message::new(
                            "辞書を更新しました。キャッシュの保存に失敗しました",
                            "Dictionary updated. Could not save the cache.",
                        )
                    } else {
                        let unpaired = report.unpaired_items;
                        Message::new(
                            format!("辞書を同期しました · 対訳未対応のアイテム {unpaired} 件"),
                            format!("Dictionary synced · {unpaired} unpaired items"),
                        )
                    };
                }
            }
            Event::CatalogSyncFailed(game, error) => {
                self.catalog_syncing.remove(&game);
                if self.market.game == game && !self.busy {
                    self.status = match error {
                        JobError::RateLimit(wait) => Message::new(
                            format!(
                                "辞書の同期はレート制限中です · {} 秒後に再試行してください",
                                wait.seconds
                            ),
                            format!("Dictionary sync rate limited · retry in {} s", wait.seconds),
                        ),
                        JobError::Detail(detail) => Message::new(
                            format!("辞書の同期に失敗しました · {detail}"),
                            format!("Dictionary sync failed · {detail}"),
                        ),
                    };
                }
            }
            Event::Workflow(update) => {
                self.apply_workflow(update);
            }
            Event::LiveWorkflow(update) => self.apply_live_update(update),
        }
        self.run_pending_watched_rates();
    }

    fn finish_job(&mut self, result: Result<Output, JobError>) {
        if let Some(game) = self.workflow.log_starting_for.take()
            && result.is_err()
            && game != self.market.game
        {
            self.restore_client_log_path();
        }
        self.in_flight_trade = None;
        self.busy = false;
        if result.is_err() && self.pending_result == Some(PendingResult::WatchedRates) {
            self.pending_result = None;
        }
        self.status = match result {
            Ok(output) => self.apply(output),
            Err(JobError::RateLimit(wait)) => {
                self.defer_trade_searches(wait);
                let seconds = wait.seconds;
                match wait.reason {
                    super::TradeWaitReason::Site => Message::new(
                        format!(
                            "公式 Trade のレート制限（429） · {seconds} 秒待って再試行してください"
                        ),
                        format!("Official Trade rate limit (429) · retry in {seconds} s"),
                    ),
                    super::TradeWaitReason::LocalPace => Message::new(
                        format!(
                            "公式 Trade の制限を避けるため、{seconds} 秒後に再試行してください"
                        ),
                        format!("Trade pacing active · retry in {seconds} s"),
                    ),
                }
            }
            Err(JobError::Detail(detail)) => Message::new(
                format!("処理に失敗しました · {detail}"),
                format!("Operation failed · {detail}"),
            ),
        };
        self.run_pending_appraisal();
    }

    fn finish_trade_request(&mut self, id: u64, result: Result<Output, JobError>) {
        let Some(request) = self.in_flight_trade.take_if(|request| request.id == id) else {
            return;
        };
        if request.results_revision == self.price_results_revision {
            self.finish_job(result);
            return;
        }

        self.busy = false;
        match result {
            Ok(Output::Prices(output)) => {
                self.apply_price_history(output.history, output.history_warning);
            }
            // The cooldown applies to subsequent requests even if the view changed.
            Err(JobError::RateLimit(wait)) => self.defer_trade_searches(wait),
            _ => {}
        }
        self.run_pending_appraisal();
    }

    pub(super) fn apply(&mut self, output: Output) -> Message {
        match output {
            Output::Leagues(game, leagues) => {
                if self.apply_league_list(game, leagues, true) {
                    self.manual_league_updates.insert(game);
                    Message::new("リーグ一覧を更新しました", "Leagues updated")
                } else {
                    Message::new("リーグが見つかりませんでした", "No leagues found")
                }
            }
            Output::Prices(output) => self.apply_prices(*output),
            Output::MorePrices {
                search_id,
                listings,
                consumed,
            } => {
                if let Some(prices) = &mut self.prices
                    && prices.search_id == search_id
                {
                    prices.append_listings(listings, consumed);
                    self.price_results_revision = self.price_results_revision.wrapping_add(1);
                    let count = prices.summary.count;
                    Message::new(
                        format!("価格付き出品を合計 {count} 件取得しました"),
                        format!("Fetched {count} priced listings in total"),
                    )
                } else {
                    self.status.clone()
                }
            }
            Output::ReferencePrice(result) => self.apply_reference_price(result),
            Output::WatchedRates(output) => self.apply_watched_rates(*output),
            Output::Saved {
                saved,
                imported,
                edited,
                saved_game,
            } => self.apply_saved(saved, imported, edited.as_ref(), saved_game),
            Output::Export(result) => match result {
                Ok(()) => Message::new("JSON をコピーしました", "Copied JSON"),
                Err(error) => Message::new(
                    format!("JSON をコピーできませんでした · {error}"),
                    format!("Could not copy JSON · {error}"),
                ),
            },
            Output::History(history) => {
                self.local.history = history;
                self.clear_warning(HISTORY_FILE);
                Message::new("検索履歴を更新しました", "Search history updated")
            }
            Output::Workflow(update) => self.apply_workflow(update),
        }
    }

    pub(super) fn clear_warning(&mut self, file: &str) {
        self.warnings.retain(|warning| {
            !warning
                .strip_prefix(file)
                .is_some_and(|tail| tail.starts_with(" ·"))
        });
    }
}
