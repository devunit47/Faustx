use std::{path::Path, time::Instant};

use faustx_core::{
    Locale,
    live_search::{BookmarkKey, LiveSearchNotification},
    whisper::{TradeWhisper, WhisperAction, WhisperDirection, format_chat_command},
};
use faustx_win32::{AlertSound, AlertSoundError, Command, mute_alert_sound};

use super::{LiveNotice, Message, NOTIFICATION_LIMIT, WHISPER_LIMIT, WhisperRow, WorkflowModel};
use crate::{
    model::Model,
    settings::game_for_log,
    worker::{
        Job, JobError,
        workflow::{LiveRun, LiveUpdate, WorkflowJob, WorkflowUpdate},
    },
};

impl Model {
    pub fn set_client_log_path(&mut self, path: &str) {
        if !self.workflow.log_path_locked() {
            let path = path.trim().trim_matches('"').trim();
            path.clone_into(&mut self.workflow.log_path);
            self.workflow.log_path_revision = self.workflow.log_path_revision.wrapping_add(1);
            self.settings.set_client_log_path(self.market.game, path);
            self.workflow.log_error = None;
        }
    }

    pub(in crate::model) fn restore_client_log_path(&mut self) {
        self.settings
            .client_log_path(self.market.game)
            .unwrap_or_default()
            .clone_into(&mut self.workflow.log_path);
        self.workflow.log_path_revision = self.workflow.log_path_revision.wrapping_add(1);
    }

    pub fn play_notification_sound(&self, sound: AlertSound) {
        if !cfg!(test) && self.data_dir.is_some() {
            sound.play(
                self.settings.alert_sounds.get(sound),
                self.settings.alert_sound_volume,
            );
        }
    }

    pub fn set_alert_sound_volume(&mut self, volume: u8) {
        let volume = volume.min(100);
        if !cfg!(test) && volume == 0 && self.settings.alert_sound_volume != 0 {
            mute_alert_sound();
        }
        self.settings.alert_sound_volume = volume;
    }

    pub fn set_alert_sound(&mut self, sound: AlertSound, path: Option<&str>) {
        self.settings.alert_sounds.set(sound, path);
    }

    pub fn preview_alert_sound(
        &self,
        sound: AlertSound,
    ) -> futures::channel::oneshot::Receiver<Result<(), AlertSoundError>> {
        let volume = if cfg!(test) || self.data_dir.is_none() {
            0
        } else {
            self.settings.alert_sound_volume
        };
        sound.preview(self.settings.alert_sounds.get(sound), volume)
    }

    pub fn dismiss_toasts(&mut self) {
        self.crash_notice = None;
        self.tray_guidance = None;
        self.workflow.dismiss_toasts();
    }

    pub fn set_toast_notifications(&mut self, enabled: bool) {
        self.settings.toast_notifications = enabled;
        if !enabled {
            self.workflow.chat_feedback = None;
            self.workflow.hide_purchase_replies();
            for row in &mut self.workflow.whispers {
                row.show_in_toast = false;
            }
            for row in &mut self.workflow.notifications {
                row.show_in_toast = false;
            }
        }
    }

    pub fn show_test_toast(&mut self) {
        if !self.settings.toast_notifications {
            self.status = Message::new(
                "ミニ通知バーが OFF のためテスト表示できません",
                "Enable the mini notification bar to show a test notification",
            );
            return;
        }
        let item_name = match self.locale {
            Locale::Ja => "ヘッドハンター (テスト通知)",
            Locale::En => "Headhunter (Test Notification)",
        };
        let trade = TradeWhisper {
            direction: WhisperDirection::Incoming,
            player: "TestBuyer".into(),
            item_name: item_name.into(),
            price_amount: Some(55.0),
            price_currency: Some("divine".into()),
            league: Some(self.market.league.clone()),
            stash_tab: Some("Sell".into()),
            position: Some((5, 12)),
            raw_message: "Test notification".into(),
            locale: self.locale,
            log_timestamp: None,
        };
        self.workflow.present_players.insert("testbuyer".into());
        self.workflow.whispers.push_front(WhisperRow {
            id: self.workflow.next_whisper_id,
            show_in_toast: true,
            game: self.market.game,
            trade,
        });
        self.workflow.next_whisper_id += 1;
        self.workflow.whispers.truncate(WHISPER_LIMIT);
        self.status = Message::new("テスト通知を表示しました", "Test notification shown");
    }

    pub fn monitor_log(&mut self, path: &str) {
        if !self.can_submit() {
            return;
        }
        let path = if self.workflow.monitoring_log {
            None
        } else {
            let path = path.trim().trim_matches('"').trim();
            if path.is_empty() {
                return;
            }
            self.set_client_log_path(path);
            self.save_settings();
            let standard_game = game_for_log(Path::new(path));
            let path_kind = if standard_game.is_some() {
                "standard"
            } else {
                "custom"
            };
            log::info!("Client.txt monitor start requested path_kind={path_kind}");
            self.workflow.log_game = Some(standard_game.unwrap_or(self.market.game));
            Some(path.into())
        };
        self.workflow.log_error = None;
        self.submit(
            Job::Workflow(WorkflowJob::MonitorLog(path)),
            Message::new("ログ監視を設定中…", "Updating log monitoring…"),
        );
        if self.busy && !self.workflow.monitoring_log {
            self.workflow.log_starting_for = Some(self.market.game);
        }
    }

    pub fn whisper_command(&self, id: usize, action: WhisperAction) -> Option<String> {
        let trade = &self
            .workflow
            .whispers
            .iter()
            .find(|row| row.id == id)?
            .trade;
        let command = format_chat_command(&trade.player, action, Locale::En);
        (!command.is_empty()).then_some(command)
    }

    pub fn whisper_chat_action(
        &self,
        id: usize,
        action: WhisperAction,
        toast: bool,
    ) -> Option<Command> {
        let row = self.workflow.whispers.iter().find(|row| row.id == id)?;
        Some(Command::ChatAction {
            text: self.whisper_command(id, action)?,
            game: Some(row.game),
            copy_only: false,
            toast,
        })
    }

    pub fn watch_bookmark(&mut self, id: BookmarkKey) {
        if self.workflow.watched.contains(&id) {
            self.apply_workflow(WorkflowUpdate::WatchingBookmark(id.clone(), None));
            self.send_live_stop(WorkflowJob::WatchBookmark(id, None));
            return;
        }
        self.submit(
            Job::Workflow(WorkflowJob::WatchBookmark(id, Some(LiveRun::default()))),
            Message::new("監視対象を更新中…", "Updating watched searches…"),
        );
    }

    pub fn toggle_periodic_live(&mut self) {
        if self.workflow.periodic {
            WorkflowModel::cancel_run(self.workflow.periodic_run.as_ref());
            let message = self.apply_workflow(WorkflowUpdate::Periodic(false));
            self.workflow.live_status = Some(message);
            self.send_live_stop(WorkflowJob::Periodic(None));
            return;
        }
        if !self.can_start_live() {
            return;
        }
        let run = LiveRun::default();
        self.workflow.periodic_run = Some(run.clone());
        self.submit(
            Job::Workflow(WorkflowJob::Periodic(Some((self.locale, run)))),
            Message::new("定期巡回を設定中…", "Setting up periodic polling…"),
        );
    }

    pub fn check_live(&mut self) {
        if self.workflow.checking_live {
            WorkflowModel::cancel_run(self.workflow.manual_run.as_ref());
            self.apply_workflow(WorkflowUpdate::ManualChecking(false));
            self.send_live_stop(WorkflowJob::CancelLiveCheck);
            return;
        }
        if !self.can_start_live() {
            return;
        }
        let run = LiveRun::default();
        self.workflow.manual_run = Some(run.clone());
        self.submit(
            Job::Workflow(WorkflowJob::CheckLive(self.locale, run)),
            Message::new("監視対象をチェック中…", "Checking watched searches…"),
        );
    }

    pub fn can_start_live(&self) -> bool {
        self.can_submit() && !self.workflow.watched.is_empty() && !self.trade_rate_limited()
    }

    pub fn can_stop_live(&self) -> bool {
        self.jobs.is_some()
    }

    fn send_live_stop(&mut self, job: WorkflowJob) {
        if self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(Job::Workflow(job)).is_err())
        {
            self.worker_stopped();
        }
    }

    pub(in crate::model) fn apply_live_update(&mut self, live: LiveUpdate) {
        if live.run.cancelled()
            || live
                .bookmark
                .as_ref()
                .is_some_and(|id| !self.workflow.watched.contains(id))
        {
            return;
        }
        self.apply_workflow(live.update);
    }

    fn apply_live_stopped(
        &mut self,
        watched: &[BookmarkKey],
        periodic: bool,
        checking: bool,
    ) -> Message {
        self.workflow.watched.retain(|id| watched.contains(id));
        self.workflow
            .watch_runs
            .retain(|id, _| self.workflow.watched.contains(id));
        self.workflow.periodic &= periodic;
        self.workflow.checking_live &= checking;
        Message::new("監視対象を更新しました", "Updated watched searches")
    }

    fn apply_watching_bookmark(&mut self, id: BookmarkKey, run: Option<LiveRun>) -> Message {
        if let Some(run) = run {
            self.workflow.stopped_bookmarks.remove(&id);
            self.workflow.watch_runs.insert(id.clone(), run);
            self.workflow.watched.insert(id);
        } else {
            if let Some(run) = self.workflow.watch_runs.remove(&id) {
                run.cancel();
            }
            self.workflow.watched.remove(&id);
            self.workflow.stop_live_if_unwatched();
        }
        Message::new("監視対象を更新しました", "Updated watched searches")
    }

    pub(in crate::model) fn apply_workflow(&mut self, update: WorkflowUpdate) -> Message {
        match update {
            WorkflowUpdate::MonitoringLog(active) => {
                self.workflow.monitoring_log = active;
                self.workflow.present_players.clear();
                self.workflow.reset_chat_contacts();
                if active {
                    Message::new("Client.txt の監視を開始しました", "Watching Client.txt")
                } else {
                    self.restore_client_log_path();
                    Message::new(
                        "Client.txt の監視を停止しました",
                        "Stopped watching Client.txt",
                    )
                }
            }
            WorkflowUpdate::LogEvents(events) => {
                let has_alert = self.workflow.add_log_events(
                    events,
                    self.market.game,
                    Instant::now(),
                    self.settings.toast_notifications,
                );
                if has_alert && self.settings.whisper_alert_sound && self.workflow.monitoring_log {
                    self.play_notification_sound(AlertSound::Whisper);
                }
                Message::new("ログを読み取りました", "Read new log entries")
            }
            WorkflowUpdate::LogStopped(error) => {
                self.workflow.monitoring_log = false;
                self.restore_client_log_path();
                self.workflow.present_players.clear();
                self.workflow.reset_chat_contacts();
                self.workflow.log_error = Some(Message::new(
                    format!("Client.txt を読み取れず監視を停止しました · {error}"),
                    format!("Could not read Client.txt. Monitoring stopped. · {error}"),
                ));
                Message::new("ログ監視を停止しました", "Log monitoring stopped")
            }
            WorkflowUpdate::WatchingBookmark(id, run) => self.apply_watching_bookmark(id, run),
            WorkflowUpdate::Periodic(active) => {
                let active =
                    active && !WorkflowModel::run_cancelled(self.workflow.periodic_run.as_ref());
                self.workflow.periodic = active;
                self.workflow.live_status = None;
                if active {
                    Message::new("定期巡回を開始しました", "Started periodic polling")
                } else {
                    Message::new("定期巡回を停止しました", "Stopped periodic polling")
                }
            }
            WorkflowUpdate::ManualChecking(active) => {
                let active =
                    active && !WorkflowModel::run_cancelled(self.workflow.manual_run.as_ref());
                self.workflow.checking_live = active;
                let message = if active {
                    Message::new("監視対象をチェック中…", "Checking watched searches…")
                } else {
                    Message::new("手動チェックを停止しました", "Stopped the manual check")
                };
                self.workflow.live_status = Some(message.clone());
                message
            }
            WorkflowUpdate::LiveStopped {
                watched,
                periodic,
                checking,
            } => self.apply_live_stopped(&watched, periodic, checking),
            WorkflowUpdate::BookmarkStopped {
                id,
                reason,
                periodic,
                checking,
            } => {
                self.workflow.watched.remove(&id);
                self.workflow.watch_runs.remove(&id);
                self.workflow.periodic &= periodic;
                self.workflow.checking_live &= checking;
                self.workflow.stopped_bookmarks.insert(
                    id,
                    Message::new(
                        format!("監視を停止しました · {reason}"),
                        format!("Watch stopped · {reason}"),
                    ),
                );
                Message::new("監視対象を停止しました", "Stopped a watched search")
            }
            WorkflowUpdate::LiveChecked {
                notifications,
                periodic,
                checking,
                error,
            } => {
                self.workflow.checking_live &= checking;
                self.apply_live_check(notifications, periodic, error)
            }
        }
    }

    fn apply_live_check(
        &mut self,
        notifications: Vec<LiveSearchNotification>,
        periodic: bool,
        error: Option<JobError>,
    ) -> Message {
        let toast_enabled = self.settings.toast_notifications && self.workflow.periodic;
        self.workflow.periodic &= periodic;
        let count: usize = notifications
            .iter()
            .map(|notice| notice.new_listings.len())
            .sum();
        if self.settings.live_alert_sound && count > 0 {
            let sound = if notifications
                .iter()
                .any(|notice| notice.matched_target_count > 0)
            {
                AlertSound::LiveTargetHit
            } else {
                AlertSound::LiveListing
            };
            self.play_notification_sound(sound);
        }
        for notice in notifications {
            self.workflow.notifications.push_front(LiveNotice {
                id: self.workflow.next_notice_id,
                show_in_toast: toast_enabled && !notice.new_listings.is_empty(),
                notice,
            });
            self.workflow.next_notice_id += 1;
        }
        self.workflow.notifications.truncate(NOTIFICATION_LIMIT);
        if let Some(JobError::RateLimit(wait)) = &error {
            self.defer_trade_searches(*wait);
        }
        self.workflow.live_status = Some(match error {
            Some(JobError::RateLimit(wait)) => match wait.reason {
                crate::worker::TradeWaitReason::Site => Message::new(
                    "公式 Trade のレート制限でチェックを停止しました",
                    "Checks stopped due to the Official Trade rate limit",
                ),
                crate::worker::TradeWaitReason::LocalPace => Message::new(
                    "公式 Trade の制限を避けるため、チェックを停止しました",
                    "Checks stopped by Trade pacing",
                ),
            },
            Some(JobError::Detail(error)) => Message::new(
                format!("チェックできない検索があります · {error}"),
                format!("Could not check a search · {error}"),
            ),
            None => Message::new(
                format!("チェック完了 · 新着 {count} 件"),
                format!("Check complete · {count} new listings"),
            ),
        });
        Message::new("保存トレードを確認しました", "Checked watched trades")
    }
}
