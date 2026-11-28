use std::collections::{HashSet, VecDeque};

use faustx_core::{
    BulkValuationReport, SavedTradeStore,
    live_search::LiveSearchNotification,
    whisper::{ClientLogEvent, TradeWhisper, WhisperAction, WhisperDirection, format_chat_command},
};

use faustx_win32::{AlertSound, play_alert_sound};

use super::{Message, Model, PendingResult, conditions_changed};
use crate::settings::ActiveLeagues;
use crate::worker::{
    Job, JobError,
    workflow::{WorkflowJob, WorkflowUpdate},
};

const WHISPER_LIMIT: usize = 30;
const NOTIFICATION_LIMIT: usize = 30;

pub struct WhisperRow {
    pub id: usize,
    pub trade: TradeWhisper,
    show_in_toast: bool,
}

pub struct LiveNotice {
    pub id: usize,
    pub notice: LiveSearchNotification,
    show_in_toast: bool,
}

#[derive(Default)]
pub struct WorkflowModel {
    pub log_path: String,
    pub active_leagues: ActiveLeagues,
    pub monitoring_log: bool,
    pub whispers: VecDeque<WhisperRow>,
    pub watched: HashSet<String>,
    pub periodic: bool,
    pub notifications: VecDeque<LiveNotice>,
    pub live_status: Option<Message>,
    pub log_error: Option<Message>,
    pub bulk: Option<BulkValuationReport>,
    pub bulk_cache_warning: Option<String>,
    present_players: HashSet<String>,
    next_whisper_id: usize,
    next_notice_id: usize,
}

impl WorkflowModel {
    pub fn player_in_area(&self, player: &str) -> bool {
        self.present_players.contains(&player.to_lowercase())
    }

    pub fn dismiss_whisper(&mut self, id: usize) {
        self.whispers.retain(|row| row.id != id);
    }

    pub fn dismiss_live_notice(&mut self, id: usize) {
        self.notifications.retain(|row| row.id != id);
    }

    pub fn toast_whispers(&self) -> impl Iterator<Item = &WhisperRow> {
        self.whispers.iter().filter(|row| row.show_in_toast)
    }

    pub fn toast_live_notices(&self) -> impl Iterator<Item = &LiveNotice> {
        self.notifications.iter().filter(|row| row.show_in_toast)
    }

    pub fn dismiss_toasts(&mut self) {
        self.whispers.retain(|row| !row.show_in_toast);
        self.notifications.retain(|row| !row.show_in_toast);
    }

    pub(super) fn stop_monitors(&mut self) {
        self.monitoring_log = false;
        self.periodic = false;
        self.present_players.clear();
    }

    pub(super) fn reconcile(&mut self, store: &SavedTradeStore, edited: Option<&str>) {
        let ids: HashSet<_> = store
            .folders
            .iter()
            .flat_map(|folder| &folder.bookmarks)
            .map(|bookmark| bookmark.id.as_str())
            .collect();
        self.watched.retain(|id| ids.contains(id.as_str()));
        self.notifications.retain(|row| {
            let id = row.notice.bookmark_id.as_str();
            ids.contains(id) && edited != Some(id)
        });
        if self.watched.is_empty() {
            self.periodic = false;
        }
    }

    fn add_log_events(&mut self, events: Vec<ClientLogEvent>, toast_enabled: bool) {
        for event in events {
            match event {
                ClientLogEvent::TradeWhisper(trade) => {
                    self.whispers.push_front(WhisperRow {
                        id: self.next_whisper_id,
                        show_in_toast: toast_enabled
                            && self.monitoring_log
                            && trade.direction == WhisperDirection::Incoming,
                        trade,
                    });
                    self.next_whisper_id += 1;
                    self.whispers.truncate(WHISPER_LIMIT);
                }
                ClientLogEvent::Area(area) if area.joined => {
                    self.present_players.insert(area.player.to_lowercase());
                }
                ClientLogEvent::Area(area) => {
                    self.present_players.remove(&area.player.to_lowercase());
                }
            }
        }
    }
}

impl Model {
    pub fn play_notification_sound(&self, sound: AlertSound) {
        if !cfg!(test) && self.data_dir.is_some() {
            play_alert_sound(sound);
        }
    }

    pub fn set_toast_notifications(&mut self, enabled: bool) {
        self.settings.toast_notifications = enabled;
        if !enabled {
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
            faustx_core::Locale::Ja => "ヘッドハンター (テスト通知)",
            faustx_core::Locale::En => "Headhunter (Test Notification)",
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
        };
        self.workflow.present_players.insert("testbuyer".into());
        self.workflow.whispers.push_front(WhisperRow {
            id: self.workflow.next_whisper_id,
            show_in_toast: true,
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
            path.clone_into(&mut self.workflow.log_path);
            Some(path.into())
        };
        self.workflow.log_error = None;
        self.submit(
            Job::Workflow(WorkflowJob::MonitorLog(path)),
            Message::new("ログ監視を設定中…", "Updating log monitoring…"),
        );
    }

    pub fn report_whisper_copy(&mut self, result: Result<(), String>) {
        self.status = match result {
            Ok(()) => Message::new(
                "コピーしました。ゲーム内チャットへ手動で貼り付けて送信してください",
                "Copied. Paste and send it manually in game chat.",
            ),
            Err(error) => Message::new(
                format!("コピーに失敗しました · {error}"),
                format!("Could not copy the command · {error}"),
            ),
        };
    }

    pub fn whisper_command(&self, id: usize, action: WhisperAction) -> Option<String> {
        let trade = &self
            .workflow
            .whispers
            .iter()
            .find(|row| row.id == id)?
            .trade;
        let command = format_chat_command(&trade.player, action, trade.locale);
        (!command.is_empty()).then_some(command)
    }

    pub fn watch_bookmark(&mut self, id: String) {
        let enabled = !self.workflow.watched.contains(&id);
        self.submit(
            Job::Workflow(WorkflowJob::WatchBookmark(id, enabled)),
            Message::new("監視対象を更新中…", "Updating watched searches…"),
        );
    }

    pub fn toggle_periodic_live(&mut self) {
        self.submit(
            Job::Workflow(WorkflowJob::Periodic(
                (!self.workflow.periodic).then_some(self.locale),
            )),
            Message::new("定期チェックを設定中…", "Updating periodic checks…"),
        );
    }

    pub fn check_live(&mut self) {
        self.submit(
            Job::Workflow(WorkflowJob::CheckLive(self.locale)),
            Message::new("監視対象をチェック中…", "Checking watched searches…"),
        );
    }

    pub fn assess_bulk(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.submit(
                Job::Workflow(WorkflowJob::AssessBulk(
                    self.market.clone(),
                    text.to_owned(),
                )),
                Message::new("一括査定中…", "Assessing prices…"),
            );
        }
    }

    pub fn assess_bulk_clipboard(&mut self, result: Result<Option<String>, String>) {
        if self.can_submit() {
            match result {
                Ok(Some(text)) if !text.trim().is_empty() => self.assess_bulk(&text),
                Ok(_) => {
                    self.status = Message::new(
                        "クリップボードにテキストがありません",
                        "The clipboard contains no text",
                    );
                }
                Err(error) => {
                    self.status = Message::new(
                        format!("クリップボード読込に失敗しました · {error}"),
                        format!("Could not read the clipboard · {error}"),
                    );
                }
            }
        }
    }

    pub(super) fn clear_bulk(&mut self) {
        self.workflow.bulk = None;
        self.workflow.bulk_cache_warning = None;
        if self.pending_result == Some(PendingResult::Bulk) {
            self.pending_result = None;
        }
    }

    pub(super) fn apply_workflow(&mut self, update: WorkflowUpdate) -> Message {
        match update {
            WorkflowUpdate::MonitoringLog(active) => {
                self.workflow.monitoring_log = active;
                self.workflow.present_players.clear();
                if active {
                    Message::new("Client.txt の監視を開始しました", "Watching Client.txt")
                } else {
                    Message::new(
                        "Client.txt の監視を停止しました",
                        "Stopped watching Client.txt",
                    )
                }
            }
            WorkflowUpdate::LogEvents(events) => {
                if self.settings.whisper_alert_sound
                    && self.workflow.monitoring_log
                    && events.iter().any(|event| {
                        matches!(event, ClientLogEvent::TradeWhisper(trade)
                        if trade.direction == WhisperDirection::Incoming)
                    })
                {
                    self.play_notification_sound(AlertSound::Whisper);
                }
                self.workflow
                    .add_log_events(events, self.settings.toast_notifications);
                Message::new("ログを読み取りました", "Read new log entries")
            }
            WorkflowUpdate::LogStopped(error) => {
                self.workflow.monitoring_log = false;
                self.workflow.present_players.clear();
                self.workflow.log_error = Some(Message::new(
                    format!("Client.txt を読み取れず監視を停止しました · {error}"),
                    format!("Could not read Client.txt. Monitoring stopped. · {error}"),
                ));
                Message::new("ログ監視を停止しました", "Log monitoring stopped")
            }
            WorkflowUpdate::WatchingBookmark(id, enabled) => {
                if enabled {
                    self.workflow.watched.insert(id);
                } else {
                    self.workflow.watched.remove(&id);
                    if self.workflow.watched.is_empty() {
                        self.workflow.periodic = false;
                    }
                }
                Message::new("監視対象を更新しました", "Updated watched searches")
            }
            WorkflowUpdate::Periodic(active) => {
                self.workflow.periodic = active;
                self.workflow.live_status = None;
                if active {
                    Message::new("定期チェックを開始しました", "Started periodic checks")
                } else {
                    Message::new("定期チェックを停止しました", "Stopped periodic checks")
                }
            }
            WorkflowUpdate::LiveChecked {
                notifications,
                periodic,
                error,
            } => self.apply_live_check(notifications, periodic, error),
            WorkflowUpdate::BulkAssessed(report, warning)
                if self.pending_result == Some(PendingResult::Bulk) =>
            {
                self.pending_result = None;
                self.workflow.bulk = Some(report);
                self.workflow.bulk_cache_warning = warning;
                Message::new("一括査定が完了しました", "Bulk appraisal complete")
            }
            WorkflowUpdate::BulkAssessed(..) => conditions_changed(),
        }
    }

    fn apply_live_check(
        &mut self,
        notifications: Vec<LiveSearchNotification>,
        periodic: bool,
        error: Option<JobError>,
    ) -> Message {
        let toast_enabled = self.settings.toast_notifications && self.workflow.periodic;
        self.workflow.periodic = periodic;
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
        if let Some(JobError::RateLimit(seconds)) = &error {
            self.defer_trade_searches(*seconds);
        }
        self.workflow.live_status = Some(match error {
            Some(JobError::RateLimit(seconds)) => Message::new(
                format!(
                    "公式 Trade のレート制限（429）で定期チェックを停止しました。{seconds} 秒待って再試行してください"
                ),
                format!(
                    "Official Trade rate limit (429). Periodic checks stopped. Retry in {seconds} s."
                ),
            ),
            Some(JobError::Detail(error)) => Message::new(
                format!("チェックできない検索があります · {error}"),
                format!("Could not check a search · {error}"),
            ),
            None => Message::new(
                format!("チェック完了 · 新着 {count} 件"),
                format!("Check complete · {count} new listings"),
            ),
        });
        Message::new("ライブサーチをチェックしました", "Checked live searches")
    }
}
