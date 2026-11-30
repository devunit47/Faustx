use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

use faustx_core::{
    GameSavedTrades, GameVersion, Locale,
    live_search::{BookmarkKey, LiveSearchNotification},
    whisper::{ClientLogEvent, TradeWhisper, WhisperAction, WhisperDirection, format_chat_command},
};

use faustx_win32::{
    AlertSound, AlertSoundError, ChatError, ChatShortcutIssue, Command, is_single_chat_command,
    mute_alert_sound,
};

use super::{Message, Model};
use crate::settings::ActiveLeagues;
use crate::worker::{
    Job, JobError,
    workflow::{LiveRun, LiveUpdate, WorkflowJob, WorkflowUpdate},
};

const WHISPER_LIMIT: usize = 30;
const NOTIFICATION_LIMIT: usize = 30;
const PURCHASE_LIFETIME: Duration = Duration::from_mins(30);

pub struct WhisperRow {
    pub id: usize,
    pub trade: TradeWhisper,
    game: GameVersion,
    show_in_toast: bool,
}

pub struct PurchaseRow {
    pub id: usize,
    pub trade: TradeWhisper,
    pub game: GameVersion,
    pub completed: bool,
    pub expires_at: Instant,
    pub reply: Option<PurchaseReply>,
}

pub struct PurchaseReply {
    pub id: usize,
    pub message: String,
    show_in_toast: bool,
}

impl PurchaseRow {
    pub fn is_pending(&self, now: Instant) -> bool {
        !self.completed && now < self.expires_at
    }

    pub fn resend(&self) -> Command {
        self.chat_action(
            format!("@{} {}", self.trade.player, self.trade.raw_message),
            false,
        )
    }

    pub fn visit_hideout(&self) -> Command {
        self.chat_action(
            format!("/hideout {}", self.trade.player),
            self.game == GameVersion::Poe2,
        )
    }

    fn chat_action(&self, text: String, copy_only: bool) -> Command {
        Command::ChatAction {
            text,
            game: Some(self.game),
            copy_only,
            toast: false,
        }
    }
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
    pub purchases: VecDeque<PurchaseRow>,
    pub log_game: Option<GameVersion>,
    pub watched: HashSet<BookmarkKey>,
    watch_runs: HashMap<BookmarkKey, LiveRun>,
    pub stopped_bookmarks: HashMap<BookmarkKey, Message>,
    pub periodic: bool,
    pub checking_live: bool,
    periodic_run: Option<LiveRun>,
    manual_run: Option<LiveRun>,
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

    pub fn complete_purchase(&mut self, id: usize) {
        if let Some(row) = self.purchases.iter_mut().find(|row| row.id == id) {
            row.completed = true;
            if let Some(reply) = &mut row.reply {
                reply.show_in_toast = false;
            }
        }
    }

    pub fn dismiss_purchase_reply(&mut self, id: usize) {
        if let Some(reply) = self
            .purchases
            .iter_mut()
            .filter_map(|row| row.reply.as_mut())
            .find(|reply| reply.id == id)
        {
            reply.show_in_toast = false;
        }
    }

    pub fn toast_purchase_replies(&self) -> impl Iterator<Item = (&PurchaseRow, &PurchaseReply)> {
        self.purchases.iter().filter_map(|row| {
            row.reply
                .as_ref()
                .filter(|reply| reply.show_in_toast)
                .map(|reply| (row, reply))
        })
    }

    fn hide_purchase_replies(&mut self) {
        for reply in self
            .purchases
            .iter_mut()
            .filter_map(|row| row.reply.as_mut())
        {
            reply.show_in_toast = false;
        }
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
        self.hide_purchase_replies();
        self.whispers.retain(|row| !row.show_in_toast);
        self.notifications.retain(|row| !row.show_in_toast);
    }

    pub(super) fn stop_monitors(&mut self) {
        Self::cancel_run(self.periodic_run.as_ref());
        Self::cancel_run(self.manual_run.as_ref());
        for (_, run) in self.watch_runs.drain() {
            run.cancel();
        }
        self.monitoring_log = false;
        self.periodic = false;
        self.checking_live = false;
        self.present_players.clear();
        self.reset_chat_contacts();
    }

    fn cancel_run(run: Option<&LiveRun>) {
        if let Some(run) = run {
            run.cancel();
        }
    }

    fn run_cancelled(run: Option<&LiveRun>) -> bool {
        run.is_some_and(LiveRun::cancelled)
    }

    fn stop_live_if_unwatched(&mut self) {
        if self.watched.is_empty() {
            Self::cancel_run(self.periodic_run.as_ref());
            Self::cancel_run(self.manual_run.as_ref());
            self.periodic = false;
            self.checking_live = false;
        }
    }

    fn reset_chat_contacts(&mut self) {
        self.last_whisper = None;
        self.last_incoming = None;
    }

    pub fn resolve_chat_command(
        &self,
        template: &str,
        game: Option<GameVersion>,
    ) -> Result<String, Message> {
        let matching_game = self.log_game.is_none() || self.log_game == game;
        resolve_chat_template(
            template,
            self.last_whisper.as_deref().filter(|_| matching_game),
            self.last_incoming.as_deref().filter(|_| matching_game),
        )
        .map_err(|placeholder| match placeholder {
            Some(placeholder) => Message::new(
                format!("{placeholder} に使う相手のウィスパーがありません"),
                format!("No whisper available for {placeholder}"),
            ),
            None => chat_error_message(ChatError::InvalidCommand),
        })
    }

    pub(super) fn reconcile(&mut self, store: &GameSavedTrades, edited: Option<&BookmarkKey>) {
        let ids: HashSet<_> = store
            .all_bookmarks()
            .map(|bookmark| (bookmark.game, bookmark.id.as_str()))
            .collect();
        self.watched
            .retain(|(game, id)| ids.contains(&(*game, id.as_str())));
        self.watch_runs.retain(|id, _| self.watched.contains(id));
        let edited = edited.map(|(game, id)| (*game, id.as_str()));
        self.stopped_bookmarks.retain(|(game, id), _| {
            let key = (*game, id.as_str());
            ids.contains(&key) && edited != Some(key)
        });
        self.notifications.retain(|row| {
            let key = (row.notice.game, row.notice.bookmark_id.as_str());
            ids.contains(&key) && edited != Some(key)
        });
        self.stop_live_if_unwatched();
    }

    fn add_log_events(
        &mut self,
        events: Vec<ClientLogEvent>,
        game: GameVersion,
        now: Instant,
        toast_enabled: bool,
    ) -> bool {
        let toast_enabled = toast_enabled && self.monitoring_log;
        let game = self.log_game.unwrap_or(game);
        let mut has_alert = false;
        for event in events {
            match event {
                ClientLogEvent::TradeWhisper(trade)
                    if trade.direction == WhisperDirection::Outgoing =>
                {
                    self.purchases.push_front(PurchaseRow {
                        id: self.next_whisper_id,
                        game,
                        trade,
                        completed: false,
                        expires_at: now + PURCHASE_LIFETIME,
                        reply: None,
                    });
                    self.next_whisper_id += 1;
                    self.purchases.truncate(WHISPER_LIMIT);
                }
                ClientLogEvent::TradeWhisper(trade) => {
                    self.last_whisper = Some(trade.player.clone());
                    self.last_incoming = Some(trade.player.clone());
                    has_alert = true;
                    self.whispers.push_front(WhisperRow {
                        id: self.next_whisper_id,
                        show_in_toast: toast_enabled,
                        game,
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
                ClientLogEvent::IncomingWhisper { player, message } => {
                    let key = player.to_lowercase();
                    if let Some(row) = self.purchases.iter_mut().find(|row| {
                        row.game == game
                            && row.is_pending(now)
                            && row.trade.player.to_lowercase() == key
                    }) {
                        row.reply = Some(PurchaseReply {
                            id: self.next_whisper_id,
                            message,
                            show_in_toast: toast_enabled,
                        });
                        self.next_whisper_id += 1;
                        has_alert = true;
                    }
                    self.last_incoming = Some(player);
                }
            }
        }
        has_alert
    }
}

impl Model {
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

    pub fn set_toast_notifications(&mut self, enabled: bool) {
        self.settings.toast_notifications = enabled;
        if !enabled {
            self.clear_copied_trade_notices();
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
            path.clone_into(&mut self.workflow.log_path);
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
            Message::new("定期チェックを設定中…", "Updating periodic checks…"),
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

    pub(super) fn apply_live_update(&mut self, live: LiveUpdate) {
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
                    Message::new("定期チェックを開始しました", "Started periodic checks")
                } else {
                    Message::new("定期チェックを停止しました", "Stopped periodic checks")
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
        if let Some(JobError::RateLimit(seconds)) = &error {
            self.defer_trade_searches(*seconds);
        }
        self.workflow.live_status = Some(match error {
            Some(JobError::RateLimit(_)) => Message::new(
                "公式 Trade のレート制限でチェックを停止しました",
                "Checks stopped due to the Official Trade rate limit",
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

fn game_for_log(path: &Path) -> Option<GameVersion> {
    let directory = path.parent()?.parent()?.file_name()?.to_str()?;
    if directory.eq_ignore_ascii_case("Path of Exile 2") {
        Some(GameVersion::Poe2)
    } else if directory.eq_ignore_ascii_case("Path of Exile") {
        Some(GameVersion::Poe1)
    } else {
        None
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
    fn alert_sound_choices_round_trip_and_preview_reports_file_errors() -> std::io::Result<()> {
        use crate::settings::tests::TestDirectory;

        let directory = TestDirectory::new()?;
        let mut model = Model::new(None, Some(directory.0.clone()));
        model.set_alert_sound_volume(200);
        assert_eq!(model.settings.alert_sound_volume, 100);
        model.set_alert_sound_volume(42);
        for (sound, path) in
            AlertSound::ALL
                .into_iter()
                .zip(["  \"listing.wav\"  ", "target.mp3", "whisper.flac"])
        {
            model.set_alert_sound(sound, Some(path));
        }
        assert_eq!(
            model.settings.alert_sounds.get(AlertSound::LiveListing),
            Some("listing.wav")
        );
        assert_eq!(
            model.settings.alert_sounds.get(AlertSound::LiveTargetHit),
            Some("target.mp3")
        );
        assert_eq!(
            model.settings.alert_sounds.get(AlertSound::Whisper),
            Some("whisper.flac")
        );
        let path = directory.0.join("preview.wav");
        model.set_alert_sound(AlertSound::Whisper, Some(path.to_string_lossy().as_ref()));
        let preview = |model: &Model| {
            futures::executor::block_on(model.preview_alert_sound(AlertSound::Whisper))
        };
        assert_eq!(preview(&model), Ok(Err(AlertSoundError::MissingFile)));
        std::fs::write(&path, b"invalid WAV")?;
        assert_eq!(preview(&model), Ok(Err(AlertSoundError::Decode)));
        model.play_notification_sound(AlertSound::Whisper);
        assert_eq!(
            model.settings.alert_sounds.get(AlertSound::Whisper),
            path.to_str()
        );

        model.set_alert_sound(AlertSound::Whisper, None);
        assert_eq!(preview(&model), Ok(Ok(())));
        model.persist_settings();
        let restored = Model::new(None, Some(directory.0.clone()));
        assert_eq!(restored.settings.alert_sound_volume, 42);
        assert_eq!(restored.settings.alert_sounds, model.settings.alert_sounds);
        Ok(())
    }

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
            GameVersion::Poe1,
            Instant::now(),
            false,
        );
        assert_eq!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
                .ok()
                .as_deref(),
            Some("@Buyer thanks")
        );
        assert_eq!(
            workflow
                .resolve_chat_command("/invite {last_incoming}", Some(GameVersion::Poe1))
                .ok()
                .as_deref(),
            Some("/invite Visitor")
        );
        workflow.whispers.clear();
        assert!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
                .is_ok()
        );
        workflow.stop_monitors();
        assert!(
            workflow
                .resolve_chat_command("@{last_whisper} thanks", Some(GameVersion::Poe1))
                .is_err()
        );
        assert!(
            workflow
                .resolve_chat_command("/invite {last_incoming}", Some(GameVersion::Poe1))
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

    #[test]
    fn tracks_outgoing_requests_and_the_latest_matching_purchase_reply() {
        let start = Instant::now();
        let mut workflow = WorkflowModel {
            monitoring_log: true,
            log_game: Some(GameVersion::Poe2),
            ..WorkflowModel::default()
        };
        let raw = "Hi, I would like to buy your Belt listed for 3 chaos in Standard (stash tab \"Sale\"; position: left 19, top 12)";
        let sent =
            format!("2026/11/27 10:00:00 100 abc [INFO Client 123] @To <Guild> Seller: {raw}");
        let events = |lines: &[&str]| {
            lines
                .iter()
                .filter_map(|line| faustx_core::whisper::parse_client_log_line(line))
                .collect()
        };
        assert!(!workflow.add_log_events(
            events(&[
                "@To Seller: Hi, I would like to buy your Ring in Standard.",
                "@To Seller: thanks",
                &sent,
                "@From Unrelated: hello",
            ]),
            GameVersion::Poe1,
            start,
            true
        ));
        assert_eq!(workflow.purchases.len(), 2);
        assert!(workflow.whispers.is_empty());
        let row = &workflow.purchases[0];
        assert_eq!(row.trade.item_name, "Belt");
        assert_eq!(row.trade.player, "Seller");
        assert_eq!(row.trade.position, Some((19, 12)));
        assert_eq!(row.trade.stash_tab.as_deref(), Some("Sale"));
        assert_eq!(row.trade.league.as_deref(), Some("Standard"));
        assert_eq!(row.trade.price_currency.as_deref(), Some("chaos"));
        assert_eq!(
            row.trade.log_timestamp.as_deref(),
            Some("2026/11/27 10:00:00")
        );
        assert!(
            matches!(row.resend(), Command::ChatAction { text, game: Some(GameVersion::Poe2), copy_only: false, .. } if text == format!("@Seller {raw}"))
        );
        assert!(
            matches!(row.visit_hideout(), Command::ChatAction { text, copy_only: true, .. } if text == "/hideout Seller")
        );

        let id = row.id;
        let reply = events(&["@From <Guild> SELLER: one minute"]);
        assert!(workflow.add_log_events(reply.clone(), GameVersion::Poe1, start, true));
        assert!(
            workflow
                .resolve_chat_command("@{last_incoming} thanks", Some(GameVersion::Poe1))
                .is_err()
        );
        assert!(workflow.purchases[1].reply.is_none());
        assert_eq!(
            workflow
                .toast_purchase_replies()
                .next()
                .map(|(row, reply)| (row.id, reply.message.as_str())),
            Some((id, "one minute"))
        );
        workflow.dismiss_toasts();
        assert_eq!(workflow.toast_purchase_replies().count(), 0);
        assert!(workflow.purchases[0].reply.is_some());
        workflow.complete_purchase(id);
        assert!(!workflow.purchases[0].is_pending(start));
        assert!(
            workflow.purchases[1]
                .is_pending(start + PURCHASE_LIFETIME.saturating_sub(Duration::from_secs(1)))
        );
        assert!(!workflow.add_log_events(
            reply,
            GameVersion::Poe1,
            start + PURCHASE_LIFETIME,
            true
        ));
        assert!(!workflow.purchases[1].is_pending(start + PURCHASE_LIFETIME));
        assert_eq!(workflow.purchases.len(), 2);
    }

    #[test]
    fn identifies_standard_install_log_paths_and_allows_custom_paths() {
        assert_eq!(
            game_for_log(Path::new(r"C:\GameLibrary\PATH OF EXILE 2\logs\Client.txt")),
            Some(GameVersion::Poe2)
        );
        assert_eq!(
            game_for_log(Path::new(r"C:\GameLibrary\Path of Exile\logs\Client.txt")),
            Some(GameVersion::Poe1)
        );
        assert_eq!(game_for_log(Path::new(r"C:\fixture\Client.txt")), None);
    }
}
