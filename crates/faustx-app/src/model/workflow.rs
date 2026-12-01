mod monitoring;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

use faustx_core::{
    GameSavedTrades, GameVersion,
    live_search::{BookmarkKey, LiveSearchNotification},
    whisper::{ClientLogEvent, TradeWhisper, WhisperDirection},
};

use faustx_win32::{ChatError, ChatShortcutIssue, Command, is_single_chat_command};

use super::Message;
use crate::settings::ActiveLeagues;
use crate::worker::workflow::LiveRun;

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
