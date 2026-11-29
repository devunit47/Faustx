use std::collections::{HashSet, VecDeque};

use faustx_core::{
    Locale, SavedTradeStore,
    live_search::LiveSearchNotification,
    whisper::{ClientLogEvent, TradeWhisper, WhisperAction, WhisperDirection, format_chat_command},
};

use faustx_win32::{
    AlertSound, ChatError, ChatShortcutIssue, is_single_chat_command, play_alert_sound,
};

use super::{Message, Model};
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
    present_players: HashSet<String>,
    next_whisper_id: usize,
    last_whisper: Option<String>,
    last_incoming: Option<String>,
    pub chat_feedback: Option<Message>,
    pub chat_shortcut_warnings: Vec<(usize, ChatShortcutIssue)>,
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
        self.chat_feedback = None;
        self.whispers.retain(|row| !row.show_in_toast);
        self.notifications.retain(|row| !row.show_in_toast);
    }

    pub(super) fn stop_monitors(&mut self) {
        self.monitoring_log = false;
        self.periodic = false;
        self.present_players.clear();
        self.reset_chat_contacts();
    }

    fn reset_chat_contacts(&mut self) {
        self.last_whisper = None;
        self.last_incoming = None;
    }

    pub fn resolve_chat_command(&self, template: &str) -> Result<String, Message> {
        resolve_chat_template(
            template,
            self.last_whisper.as_deref(),
            self.last_incoming.as_deref(),
        )
        .map_err(|placeholder| match placeholder {
            Some(placeholder) => Message::new(
                format!("{placeholder} に使う相手のウィスパーがありません"),
                format!("No whisper available for {placeholder}"),
            ),
            None => chat_error_message(ChatError::InvalidCommand),
        })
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
                    if trade.direction == WhisperDirection::Incoming {
                        self.last_whisper = Some(trade.player.clone());
                        self.last_incoming = Some(trade.player.clone());
                    }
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
                ClientLogEvent::IncomingWhisper { player, .. } => {
                    self.last_incoming = Some(player);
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
            self.workflow.chat_feedback = None;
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

    pub(super) fn apply_workflow(&mut self, update: WorkflowUpdate) -> Message {
        match update {
            WorkflowUpdate::MonitoringLog(active) => {
                self.workflow.monitoring_log = active;
                self.workflow.present_players.clear();
                self.workflow.reset_chat_contacts();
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
                self.workflow.reset_chat_contacts();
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
pub(crate) fn chat_error_message(error: ChatError) -> Message {
    match error {
        ChatError::InvalidCommand => Message::new(
            "チャットコマンドは有効なプレースホルダを使った 1 行で入力してください",
            "Enter a single chat command with valid placeholders",
        ),
        ChatError::WindowMissing => Message::new(
            "PoE のウィンドウが見つかりません",
            "Could not find a PoE window",
        ),
        ChatError::Focus => Message::new(
            "PoE を前面にできなかったか、送信中にフォーカスが移りました",
            "Could not focus PoE, or focus changed during chat input",
        ),
        ChatError::Busy => Message::new(
            "別の入力操作が実行中です",
            "Another input operation is in progress",
        ),
        ChatError::KeysHeld => Message::new(
            "キーを離してからチャット操作をやり直してください",
            "Release the keys and try the chat action again",
        ),
        ChatError::Input => Message::new(
            "チャット入力に失敗しました",
            "Could not enter the chat command",
        ),
        ChatError::Clipboard(error) => Message::new(
            format!("クリップボードを使えませんでした · {error}"),
            format!("Could not use the clipboard · {error}"),
        ),
        ChatError::RestoreClipboard(error) => Message::new(
            format!("クリップボードの復元に失敗しました · {error}"),
            format!("Could not restore the clipboard · {error}"),
        ),
    }
}

fn resolve_chat_template(
    template: &str,
    last_whisper: Option<&str>,
    last_incoming: Option<&str>,
) -> Result<String, Option<&'static str>> {
    let mut pending = template;
    let mut command = String::with_capacity(template.len());
    while let Some((prefix, rest)) = pending.split_once(['{', '}']) {
        command.push_str(prefix);
        let placeholder = pending.get(prefix.len()..).ok_or(None)?;
        let (name, value) = [
            ("{last_whisper}", last_whisper),
            ("{last_incoming}", last_incoming),
        ]
        .into_iter()
        .find(|(name, _)| placeholder.starts_with(name))
        .ok_or(None)?;
        command.push_str(value.ok_or(Some(name))?);
        pending = &rest[name.len() - 1..];
    }
    command.push_str(pending);
    if !is_single_chat_command(&command) {
        return Err(None);
    }
    Ok(command)
}

pub(crate) fn valid_chat_template(template: &str) -> bool {
    resolve_chat_template(template, Some("Player"), Some("Player")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_distinct_whisper_contacts_without_using_outgoing_or_test_rows() {
        let mut workflow = WorkflowModel::default();
        workflow.add_log_events(
            [
                "@From Buyer: Hi, I would like to buy your Ring in Standard.",
                "@To Seller: Hi, I would like to buy your Ring in Standard.",
                "@From <Guild> Visitor: hello",
            ]
            .into_iter()
            .filter_map(faustx_core::whisper::parse_client_log_line)
            .collect(),
            false,
        );
        assert_eq!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks")
                .ok()
                .as_deref(),
            Some("@Buyer thanks")
        );
        assert_eq!(
            workflow
                .resolve_chat_command("/invite {last_incoming}")
                .ok()
                .as_deref(),
            Some("/invite Visitor")
        );
        workflow.whispers.clear();
        assert!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks")
                .is_ok()
        );
        workflow.stop_monitors();
        assert!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks")
                .is_err()
        );
        assert!(
            workflow
                .resolve_chat_command("/invite {last_incoming}")
                .is_err()
        );
    }

    #[test]
    fn rejects_missing_or_unknown_placeholders_and_multi_line_templates() {
        assert_eq!(
            resolve_chat_template("@{last_whisper} thanks", None, Some("Visitor")),
            Err(Some("{last_whisper}"))
        );
        assert_eq!(
            resolve_chat_template("/hideout {last_incoming}", Some("Buyer"), None),
            Err(Some("{last_incoming}"))
        );
        assert_eq!(
            resolve_chat_template("{last_incoming}{last_whisper}", Some("B"), Some("A")),
            Ok("AB".into())
        );
        for text in ["{seller}", "}/exit", "/hideout\n/exit"] {
            assert!(!valid_chat_template(text));
        }
    }
}
