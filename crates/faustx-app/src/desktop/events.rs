use std::{cell::Cell, process::ExitCode};

use faustx_win32::{ChatTarget, Command, ForegroundWindow, OverlayWindow};
use futures::{StreamExt, channel::mpsc::UnboundedReceiver};
use gpui_kit::AsyncApp;

use crate::settings::MinimizeBehavior;

use super::{
    Desktop, Surface,
    hotkeys::{chat_hotkey_specs, sync_chat_shortcuts},
    self_test::run_self_test,
};

impl Desktop {
    pub(super) async fn run_startup(
        mut self,
        self_test: bool,
        startup: Option<Surface>,
        events: UnboundedReceiver<Command>,
        outcome: &Cell<ExitCode>,
        cx: &mut AsyncApp,
    ) {
        if self_test {
            let passed = run_self_test(&mut self, cx).await;
            outcome.set(if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
            self.handle(&Command::Quit, cx);
            return;
        }
        if let Some(surface) = startup {
            self.show(surface, ForegroundWindow::capture(), true, None, cx);
        }
        if !self.startup_crashes.is_empty() {
            self.sync_toast(cx);
        }
        if self.windows.iter().all(Option::is_none)
            && !self.resident.tray_ready
            && self.resident.hotkey.is_none()
            && self.resident.main_window_hotkey.is_none()
        {
            cx.update(|cx| cx.quit());
            return;
        }
        outcome.set(ExitCode::SUCCESS);
        self.run_commands(events, cx).await;
    }

    async fn run_commands(&mut self, mut events: UnboundedReceiver<Command>, cx: &mut AsyncApp) {
        while let Some(command) = events.next().await {
            match command {
                Command::Hotkey(press) => self.handle_hotkey(press, cx).await,
                Command::ChatHotkey(target, template) => {
                    if ForegroundWindow::capture() == Some(target) {
                        let command = cx.update(|cx| {
                            self.model
                                .read(cx)
                                .workflow
                                .resolve_chat_command(&template, target.game_version())
                        });
                        match command {
                            Ok(command) => {
                                self.handle_chat(
                                    command,
                                    Some(ChatTarget::Foreground(target)),
                                    false,
                                    false,
                                    cx,
                                )
                                .await;
                            }
                            Err(message) => self.show_chat_feedback(message, true, cx),
                        }
                    }
                }
                Command::ChatAction {
                    text,
                    game,
                    copy_only,
                    toast,
                } => {
                    self.handle_chat(text, Some(ChatTarget::Activate(game)), copy_only, toast, cx)
                        .await;
                }
                Command::PriceChatAction { text, game } => {
                    let target =
                        self.open(Surface::Price)
                            .and_then(|open| match open.chat_origin {
                                Some((window, origin_game)) if origin_game == game => {
                                    Some(ChatTarget::ActivateWindow(window))
                                }
                                Some(_) => None,
                                None => Some(ChatTarget::Activate(Some(game))),
                            });
                    self.handle_chat(text, target, false, true, cx).await;
                }
                Command::SyncToast => self.sync_toast(cx),
                _ => {
                    if self.handle(&command, cx) {
                        break;
                    }
                }
            }
        }
    }

    pub(super) fn handle(&mut self, command: &Command, cx: &mut AsyncApp) -> bool {
        // Native window changes can dispatch GPUI events synchronously. Keep
        // them outside App updates, including when reading model settings below.
        match command {
            Command::Hotkey(_)
            | Command::ChatHotkey(..)
            | Command::ChatAction { .. }
            | Command::PriceChatAction { .. }
            | Command::SyncToast => {}
            Command::SyncChatShortcuts => self.model.update(cx, |model, cx| {
                sync_chat_shortcuts(model, &self.resident);
                cx.notify();
            }),
            Command::ShowOverlay => self.show_main(ForegroundWindow::capture(), cx),
            Command::ShowFromTray { previous, settings } => {
                self.show_from_tray(*previous, *settings, cx);
            }
            Command::SetTrayLocale(locale) => self.resident.set_tray_locale(*locale),
            Command::ShowPriceCheck => self.show_price_check(ForegroundWindow::capture(), None, cx),
            Command::MinimizeMain => {
                if let Some(open) = self.open(Surface::Main) {
                    let behavior = cx.update(|cx| self.model.read(cx).settings.minimize_behavior);
                    if behavior == MinimizeBehavior::Tray && self.resident.tray_ready {
                        self.hide_main_to_tray(cx);
                    } else {
                        open.native.minimize();
                    }
                }
            }
            Command::SetTopmost(native, pinned) => {
                if self.surface_for(*native) == Some(Surface::Main)
                    && let Err(error) = native.set_topmost(*pinned)
                {
                    log::warn!("メイン画面の最前面設定を変更できませんでした ({error})");
                }
            }
            Command::SetPricePinned(native, pinned) => {
                if self.open(Surface::Price).is_some_and(|open| {
                    open.native == *native
                        && cx.update(|cx| open.view.read(cx).is_pinned() == *pinned)
                }) {
                    self.sync_outside_click_watch(cx);
                }
            }
            Command::HideWindow(native) => {
                if self.close_window(*native, cx) {
                    return true;
                }
            }
            Command::OverlayBlurred(native) => {
                // Focus can move to a native popup without leaving Price Check.
                if self.outside_click_target(cx) == Some(*native)
                    && (!native.can_restore_focus()
                        || self
                            .open(Surface::Main)
                            .is_some_and(|main| main.native.is_foreground()))
                {
                    self.hide(Surface::Price, false, cx);
                }
            }
            Command::OutsideClick(native) => {
                if self.outside_click_target(cx) == Some(*native) {
                    self.hide(Surface::Price, false, cx);
                }
            }
            Command::OverlayVisibilityChanged(native) => {
                if self.surface_for(*native).is_some() {
                    self.sync_memory_sampling(cx);
                }
            }
            Command::ResetOverlayPosition => self.reset_position(cx),
            Command::SetHotkey(spec) | Command::SetUnpinnedHotkey(spec) => {
                let pinned = matches!(command, Command::SetHotkey(_));
                let result = self.resident.set_hotkey(pinned, spec.as_deref());
                self.save_hotkeys(result, false, cx);
            }
            Command::SetMainWindowHotkey(spec) => {
                let result = cx.update(|cx| {
                    self.resident.set_main_window_hotkey(
                        spec.as_deref(),
                        chat_hotkey_specs(&self.model.read(cx).settings),
                    )
                });
                self.save_hotkeys(result, true, cx);
            }
            Command::SwapHotkeys => {
                let result = self.resident.swap_hotkeys();
                self.save_hotkeys(result, false, cx);
            }
            Command::SetPoeOnly(value) => self.resident.set_poe_only(*value),
            Command::Quit => return self.quit(cx),
        }
        if self.windows.iter().all(Option::is_none)
            && !self.resident.tray_ready
            && self.resident.hotkey.is_none()
            && self.resident.main_window_hotkey.is_none()
        {
            return self.quit(cx);
        }
        false
    }

    fn close_window(&mut self, native: OverlayWindow, cx: &mut AsyncApp) -> bool {
        match self.surface_for(native) {
            Some(Surface::Main) => {
                let behavior = cx.update(|cx| self.model.read(cx).settings.close_behavior);
                if !behavior.closes_to_tray(self.resident.tray_ready) {
                    return self.quit(cx);
                }
                self.hide_main_to_tray(cx);
            }
            Some(Surface::Price) => self.hide(Surface::Price, true, cx),
            None => {}
        }
        false
    }

    fn quit(&mut self, cx: &mut AsyncApp) -> bool {
        self.close_toast(cx);
        self.hide(Surface::Price, true, cx);
        self.hide(Surface::Main, true, cx);
        cx.update(|cx| cx.quit());
        true
    }

    fn surface_for(&self, native: OverlayWindow) -> Option<Surface> {
        [Surface::Main, Surface::Price]
            .into_iter()
            .find(|&surface| self.open(surface).is_some_and(|open| open.native == native))
    }

    pub(super) fn sync_hook_windows(&self, cx: &mut AsyncApp) {
        self.resident.set_overlays(
            self.open(Surface::Main).map(|open| open.native),
            self.open(Surface::Price).map(|open| open.native),
        );
        self.sync_outside_click_watch(cx);
    }

    pub(super) fn outside_click_target(&self, cx: &mut AsyncApp) -> Option<OverlayWindow> {
        let open = self.open(Surface::Price)?;
        cx.update(|cx| (!open.view.read(cx).is_pinned()).then_some(open.native))
    }

    pub(super) fn sync_outside_click_watch(&self, cx: &mut AsyncApp) {
        self.resident
            .set_outside_click_watch(self.outside_click_target(cx));
    }
}
