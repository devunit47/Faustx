use std::time::{Duration, Instant};

use faustx_win32::{
    ChatError, ChatTarget, CopyMode, ForegroundWindow, HotkeyPress, Resident, send_chat_command,
    validate_hotkey_spec, write_clipboard_text,
};
use gpui_kit::AsyncApp;

use crate::{
    model::{ClipboardLoad, Message, Model, chat_error_message},
    settings::{ChatMode, Settings},
};

use super::{Desktop, Surface};

pub(super) fn configure_startup_hotkeys(state: &mut Model, resident: &mut Resident) {
    if let Some(spec) = state.settings.main_window_hotkey.as_deref()
        && let Err(error) =
            resident.set_main_window_hotkey(Some(spec), chat_hotkey_specs(&state.settings))
    {
        resident
            .warnings
            .push(format!("{spec} を設定できませんでした ({error})"));
    }
    state.hotkey_status = startup_hotkey_status(&state.settings, resident);
    if state.hotkey_status.is_some() {
        log::warn!("startup hotkeys differ from saved assignments");
    }
    sync_chat_shortcuts(state, resident);
}

fn startup_hotkey_status(settings: &Settings, resident: &Resident) -> Option<Message> {
    [
        (settings.hotkey.as_deref(), &resident.hotkey),
        (
            settings.unpinned_hotkey.as_deref(),
            &resident.unpinned_hotkey,
        ),
        (
            settings.main_window_hotkey.as_deref(),
            &resident.main_window_hotkey,
        ),
    ]
    .into_iter()
    .any(|(spec, active)| {
        spec.is_some_and(|spec| {
            !validate_hotkey_spec(spec).is_ok_and(|label| active.as_ref() == Some(&label))
        })
    })
    .then(|| {
        Message::new(
            "保存済みのキーと現在の割り当てが異なります",
            "Current shortcuts differ from the saved assignments",
        )
    })
}

impl Desktop {
    pub(super) async fn handle_hotkey(&mut self, mut press: HotkeyPress, cx: &mut AsyncApp) {
        let mut resume_price = None;
        if press.game.is_none()
            && let Some(open) = self.open(Surface::Price)
        {
            let Some((target, game)) = ForegroundWindow::under_cursor()
                .and_then(|window| Some((window, window.game_version()?)))
            else {
                if open.native.is_foreground() {
                    self.hide(Surface::Price, true, cx);
                } else {
                    self.show_price_check(press.previous, Some(press.pinned), cx);
                }
                return;
            };
            if open.native.is_foreground() {
                resume_price = Some(open.native);
                open.view.update(cx, |view, _| view.preserve_on_next_blur());
            }
            if !focus_for_copy(target, cx).await {
                log::warn!("item copy skipped: could not focus the game window");
                return;
            }
            press.previous = Some(target);
            press.game = Some(game);
        }
        let mode = cx.update(|cx| self.model.read(cx).settings.copy_mode);
        if let (Some(game), Some(window)) = (press.game, press.previous) {
            log::info!(
                "game detected game={game:?} exe={}",
                window.game_executable_for_log()
            );
        }
        let in_game_auto_copy = press.game.is_some() && mode != CopyMode::ManualOnly;
        let started = Instant::now();
        let result = cx
            .background_executor()
            .spawn(async move { press.copy_item(mode) })
            .await;
        log_copy_result(&result, mode, started.elapsed());
        if press.game.is_some() && ForegroundWindow::capture() != press.previous {
            log::debug!("item copy result ignored: focus changed");
            return;
        }
        let loaded = self.model.update(cx, |model, cx| {
            let loaded = model.apply_hotkey_copy(result, press.game);
            model.persist_settings();
            cx.notify();
            loaded
        });
        let current_pinned = self
            .open(Surface::Price)
            .map(|open| cx.update(|cx| open.view.read(cx).is_pinned()));
        match hotkey_action(current_pinned, loaded, in_game_auto_copy, press.pinned) {
            HotkeyAction::Show | HotkeyAction::Refresh => {
                self.show_price_check(press.previous, Some(press.pinned), cx);
            }
            HotkeyAction::SetPin => {
                if let Some(open) = &mut self.windows[Surface::Price as usize] {
                    open.previous = press.previous;
                    open.chat_origin = press.previous.zip(press.game);
                    open.view
                        .update(cx, |view, cx| view.set_pinned(press.pinned, cx));
                    let _activated = open.native.activate();
                }
                self.sync_outside_click_watch(cx);
            }
            HotkeyAction::Hide => self.hide(Surface::Price, true, cx),
            HotkeyAction::NotifyCopyFailure => self.show_timed_feedback(
                Message::new(
                    "価格チェック用のアイテムを読み取れませんでした",
                    "Could not read the item",
                ),
                cx,
            ),
            HotkeyAction::Keep => {
                if let Some(native) = resume_price {
                    let _activated = native.activate();
                }
            }
        }
    }

    pub(super) async fn handle_chat(
        &mut self,
        command: String,
        target: Option<ChatTarget>,
        copy_only: bool,
        toast: bool,
        cx: &mut AsyncApp,
    ) {
        let copy = copy_only
            || cx.update(|cx| self.model.read(cx).settings.chat_mode == ChatMode::CopyOnly);
        let foreground_only = matches!(target, Some(ChatTarget::Foreground(_)));
        let (result, copied) = cx
            .background_executor()
            .spawn(async move {
                if !copy && let Some(target) = target {
                    let result = send_chat_command(&command, target);
                    match &result {
                        Ok(()) => log::info!("direct chat input succeeded"),
                        Err(error) => {
                            log::warn!("direct chat input failed: {}", chat_failure_kind(error));
                        }
                    }
                    // A missing or ambiguous destination is reported before any input.
                    if foreground_only || !matches!(result, Err(ChatError::WindowMissing)) {
                        return (result, false);
                    }
                }
                if let Some(ChatTarget::Foreground(window)) = target
                    && ForegroundWindow::capture() != Some(window)
                {
                    return (Err(ChatError::Focus), true);
                }
                (
                    write_clipboard_text(&command)
                        .map_err(|error| ChatError::Clipboard(error.to_string())),
                    true,
                )
            })
            .await;
        let notify = toast || (result.is_err() && foreground_only);
        let message = match result {
            Ok(()) if copied => Message::new(
                "コピーしました。ゲーム内チャットへ手動で貼り付けて送信してください",
                "Copied. Paste and send it manually in game chat.",
            ),
            Ok(()) => Message::new(
                "チャットの送信キーを入力しました。チャット欄が空のときに使ってください。",
                "Chat keystrokes sent. Use direct send with an empty chat box.",
            ),
            Err(error) => chat_error_message(error),
        };
        self.show_chat_feedback(message, notify, cx);
    }

    pub(super) fn show_chat_feedback(&mut self, message: Message, toast: bool, cx: &mut AsyncApp) {
        self.model.update(cx, |model, cx| {
            model.status = message.clone();
            cx.notify();
        });
        if toast {
            self.show_timed_feedback(message, cx);
        }
    }

    fn show_timed_feedback(&mut self, message: Message, cx: &mut AsyncApp) {
        if self.model.update(cx, |model, cx| {
            if model.settings.toast_notifications {
                model.workflow.chat_feedback = Some(message);
                cx.notify();
                return true;
            }
            false
        }) {
            let model = self.model.clone();
            self.chat_feedback = cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                model.update(cx, |model, cx| {
                    model.workflow.chat_feedback = None;
                    cx.notify();
                });
            });
        }
    }

    pub(super) fn save_hotkeys(
        &self,
        result: Result<(), String>,
        main_window: bool,
        cx: &mut AsyncApp,
    ) {
        if result.is_ok() {
            log::info!("hotkey registration changed");
        } else {
            log::warn!("hotkey registration update failed");
        }
        self.model.update(cx, |model, cx| {
            let message = match result {
                Ok(()) => {
                    if main_window {
                        model
                            .main_window_hotkey
                            .clone_from(&self.resident.main_window_hotkey);
                        model
                            .settings
                            .main_window_hotkey
                            .clone_from(&model.main_window_hotkey);
                    } else {
                        model.active_hotkey.clone_from(&self.resident.hotkey);
                        model
                            .unpinned_hotkey
                            .clone_from(&self.resident.unpinned_hotkey);
                        model.settings.hotkey.clone_from(&model.active_hotkey);
                        model
                            .settings
                            .unpinned_hotkey
                            .clone_from(&model.unpinned_hotkey);
                    }
                    sync_chat_shortcuts(model, &self.resident);
                    model.persist_settings();
                    let pinned = model.active_hotkey.as_deref().unwrap_or_default();
                    let unpinned = model.unpinned_hotkey.as_deref().unwrap_or_default();
                    if let Some(warning) = &model.settings_save_warning {
                        Message::new(
                            format!("ホットキーを変更しました · 保存に失敗しました ({warning})"),
                            format!("Hotkey changed · could not save ({warning})"),
                        )
                    } else if main_window {
                        if let Some(key) = &model.main_window_hotkey {
                            Message::new(
                                format!("メイン画面のホットキーを設定しました · {key}"),
                                format!("Main window hotkey set · {key}"),
                            )
                        } else {
                            Message::new(
                                "メイン画面のホットキーを解除しました",
                                "Main window hotkey cleared",
                            )
                        }
                    } else {
                        Message::new(
                            format!("ピン留め {pinned} · ピン留めなし {unpinned}"),
                            format!("Pinned {pinned} · Unpinned {unpinned}"),
                        )
                    }
                }
                Err(error) => Message::new(
                    format!("ホットキーを変更できませんでした · {error}"),
                    format!("Could not change hotkey · {error}"),
                ),
            };
            model.hotkey_status = Some(message.clone());
            model.status = message;
            cx.notify();
        });
    }
}

pub fn log_copy_result(result: &Result<Option<String>, String>, mode: CopyMode, elapsed: Duration) {
    let elapsed = elapsed.as_millis();
    match result {
        Ok(Some(text)) if !text.trim().is_empty() => {
            log::info!("item copy mode={mode:?} result=received elapsed_ms={elapsed}");
        }
        Ok(_) => log::debug!("item copy mode={mode:?} result=no_text elapsed_ms={elapsed}"),
        Err(_) => log::warn!(
            "item copy mode={mode:?} result=clipboard_or_input_failure elapsed_ms={elapsed}"
        ),
    }
}

fn chat_failure_kind(error: &ChatError) -> &'static str {
    match error {
        ChatError::InvalidCommand => "invalid command",
        ChatError::WindowMissing => "game window missing or ambiguous",
        ChatError::Focus => "game window unavailable or focus changed",
        ChatError::Busy => "another copy or chat action in progress",
        ChatError::KeysHeld => "modifier keys held",
        ChatError::Input => "key injection failed",
        ChatError::Clipboard(_) => "clipboard write failed",
        ChatError::RestoreClipboard(_) => "clipboard restore failed",
    }
}

pub(super) fn chat_hotkey_specs(settings: &Settings) -> impl Iterator<Item = &str> {
    settings
        .chat_shortcuts
        .iter()
        .filter_map(|entry| entry.hotkey.as_deref())
}

pub(super) fn sync_chat_shortcuts(model: &mut Model, resident: &Resident) {
    model.workflow.chat_shortcut_warnings = resident.set_chat_shortcuts(
        model
            .settings
            .chat_shortcuts
            .iter()
            .map(|entry| (entry.hotkey.as_deref(), entry.command.as_str())),
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HotkeyAction {
    Show,
    Refresh,
    SetPin,
    Hide,
    Keep,
    NotifyCopyFailure,
}

pub(super) fn hotkey_action(
    current_pinned: Option<bool>,
    loaded: ClipboardLoad,
    in_game_auto_copy: bool,
    requested_pinned: bool,
) -> HotkeyAction {
    match (current_pinned, loaded) {
        (None, ClipboardLoad::Ignored) if in_game_auto_copy => HotkeyAction::NotifyCopyFailure,
        (None, _) => HotkeyAction::Show,
        (Some(_), ClipboardLoad::New) => HotkeyAction::Refresh,
        (Some(current), ClipboardLoad::Same) if current != requested_pinned => HotkeyAction::SetPin,
        (Some(_), ClipboardLoad::Same) => HotkeyAction::Hide,
        (Some(_), ClipboardLoad::Ignored) => HotkeyAction::Keep,
    }
}

async fn focus_for_copy(target: ForegroundWindow, cx: &AsyncApp) -> bool {
    if ForegroundWindow::capture() == Some(target) {
        return true;
    }
    let _requested = target.restore();
    let started = Instant::now();
    while ForegroundWindow::capture() != Some(target) {
        if started.elapsed() >= Duration::from_millis(150) {
            return false;
        }
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
    true
}
