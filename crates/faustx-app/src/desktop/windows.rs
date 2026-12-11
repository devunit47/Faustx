use std::time::Duration;

use faustx_win32::{Command, ForegroundWindow, OverlayWindow};
use gpui_kit::{AppContext, AsyncApp, WindowBounds, WindowKind, WindowOptions};

use crate::{
    diagnostics,
    model::Message,
    overlay::{Overlay, OverlayInfo},
};

use super::{Desktop, OpenOverlay, Surface, ensure_font_names, resize_price_overlay};

impl Desktop {
    pub(super) fn open(&self, surface: Surface) -> Option<&OpenOverlay> {
        self.windows[surface as usize].as_ref()
    }

    pub(super) fn show_from_tray(
        &mut self,
        previous: Option<ForegroundWindow>,
        settings: bool,
        cx: &mut AsyncApp,
    ) {
        self.show_main(previous, cx);
        if settings && let Some(open) = self.open(Surface::Main) {
            drop(open.window.update(cx, |_, window, cx| {
                open.view
                    .update(cx, |view, cx| view.open_settings(window, cx));
            }));
        }
    }

    pub(super) fn show_main(&mut self, previous: Option<ForegroundWindow>, cx: &mut AsyncApp) {
        if let Some(open) = self.open(Surface::Main) {
            if !open.native.is_visible() {
                let _activated = open.native.restore_and_activate();
            } else if !open.native.is_foreground() {
                let _activated = open.native.activate();
            }
        } else {
            self.show(Surface::Main, previous, true, None, cx);
        }
    }

    pub(super) fn show_price_check(
        &mut self,
        previous: Option<ForegroundWindow>,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) {
        let game = previous.and_then(ForegroundWindow::game_version);
        if let Some(open) = &mut self.windows[Surface::Price as usize] {
            if !open.native.is_foreground() {
                open.previous = previous;
                if let Some(origin) = previous.zip(game) {
                    open.chat_origin = Some(origin);
                }
            }
            drop(open.window.update(cx, |_, window, cx| {
                open.view.update(cx, |view, cx| {
                    if let Some(pinned) = pinned {
                        view.set_pinned(pinned, cx);
                    }
                    view.show_appraisal(window, cx);
                });
            }));
            let _activated = open.native.activate();
            self.sync_outside_click_watch(cx);
        } else {
            self.show(Surface::Price, previous, true, pinned, cx);
        }
    }

    fn validate_configured_fonts(&self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            let model = self.model.read(cx);
            if model.locale == faustx_data::Locale::Ja || model.configured_font_family().is_some() {
                ensure_font_names(&self.model, cx);
            }
        });
    }

    pub(super) fn show(
        &mut self,
        surface: Surface,
        previous: Option<ForegroundWindow>,
        focus: bool,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) {
        self.validate_configured_fonts(cx);
        let (window_bounds, display_id, remember_position) =
            cx.update(|cx| self.placement(surface, cx));
        let is_main = surface == Surface::Main;
        let options = WindowOptions {
            kind: if is_main {
                WindowKind::Normal
            } else {
                WindowKind::PopUp
            },
            window_bounds: Some(window_bounds),
            display_id,
            titlebar: None,
            focus: false,
            is_movable: true,
            is_resizable: false,
            is_minimizable: is_main,
            ..Default::default()
        };

        let game = previous.and_then(ForegroundWindow::game_version);
        let info = self.overlay_info(surface, pinned, cx);
        let model = self.model.clone();
        if let Some(game) = game {
            model.update(cx, |model, cx| {
                model.switch_game(game);
                model.persist_settings();
                cx.notify();
            });
        }
        let commands = self.commands.clone();
        let mut native = None;
        let result = cx.update(|cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                if model.read(cx).data_dir.is_some() {
                    diagnostics::record_gpu(window);
                }
                native = OverlayWindow::from_window(window);
                let close_commands = commands.clone();
                window.on_window_should_close(cx, move |_, _| {
                    // The command receiver may already be closed during shutdown.
                    if let Some(native) = native {
                        drop(close_commands.unbounded_send(Command::HideWindow(native)));
                    }
                    false
                });
                cx.new(|cx| Overlay::new(info, model, commands, native, window, cx))
            })
        });

        match (result, native) {
            (Ok((window, view)), Some(native)) => {
                let configuration = if is_main {
                    let pinned = cx.update(|cx| view.read(cx).is_pinned());
                    native.configure_main(pinned)
                } else {
                    native.configure()
                };
                if let Err(error) = configuration {
                    log::warn!("ウィンドウを枠なしで表示できませんでした ({error})");
                    drop(window.update(cx, |_, window, _| window.remove_window()));
                    return;
                }
                if surface == Surface::Price {
                    // GPUI's initial HWND includes a non-client frame in its
                    // outer size. Apply the requested size after stripping it.
                    let dimensions = cx.update(|cx| self.model.read(cx).price_window_dimensions());
                    resize_price_overlay(native, dimensions);
                }
                let palette = cx.update(|cx| {
                    let model = self.model.read(cx);
                    model.themes.palette(model.selected_theme_id())
                });
                native.apply_frame_appearance(palette.window_border);
                if focus && !native.activate() {
                    log::warn!("Windows がオーバーレイのフォーカス移動を許可しませんでした。");
                }
                view.update(cx, Overlay::show_initial_currency_rates);
                self.windows[surface as usize] = Some(OpenOverlay {
                    window,
                    view,
                    native,
                    previous,
                    chat_origin: previous.zip(game),
                    remember_position,
                });
                self.sync_hook_windows(cx);
                self.sync_memory_sampling(cx);
            }
            (Ok((window, _)), None) => {
                log::warn!("オーバーレイの HWND を取得できませんでした。");
                drop(window.update(cx, |_, window, _| window.remove_window()));
            }
            (Err(error), _) => log::warn!("オーバーレイを開けませんでした ({error:#})"),
        }
    }

    fn overlay_info(
        &self,
        surface: Surface,
        pinned: Option<bool>,
        cx: &mut AsyncApp,
    ) -> OverlayInfo {
        OverlayInfo {
            surface,
            initial_pinned: surface == Surface::Price
                && cx.update(|cx| self.model.read(cx).settings.initial_price_pin(pinned)),
            tray_ready: self.resident.tray_ready,
            idle_memory: self.idle_memory,
        }
    }

    pub(super) fn hide_main_to_tray(&mut self, cx: &mut AsyncApp) {
        self.hide(Surface::Main, true, cx);
        if !self
            .model
            .update(cx, |model, _| model.begin_tray_guidance())
        {
            return;
        }
        self.sync_toast(cx);
        if self.toast.is_none() {
            self.model.update(cx, |model, _| model.tray_guidance = None);
            return;
        }
        self.model.update(cx, |model, cx| {
            model.mark_tray_guidance_shown();
            cx.notify();
        });
        let model = self.model.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            model.update(cx, |model, cx| {
                model.tray_guidance = None;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn hide(&mut self, surface: Surface, restore_previous: bool, cx: &mut AsyncApp) {
        let Some(open) = self.windows[surface as usize].take() else {
            return;
        };
        self.sync_hook_windows(cx);
        if restore_previous
            && open.native.is_foreground()
            && let Some(previous) = open.previous
        {
            if previous.restore() {
                log::debug!("focus restored");
            } else {
                log::warn!("直前のウィンドウにフォーカスを戻せませんでした。");
            }
        }
        let remember_position = open.remember_position && !open.native.is_minimized();
        // GPUI destroys the HWND asynchronously. Hide it before taking an idle sample.
        open.native.hide();
        // A window already removed by GPUI needs no further cleanup.
        drop(open.window.update(cx, |_, window, cx| {
            open.view.update(cx, |view, _| view.clear_listing_hover());
            if surface == Surface::Main {
                self.model.update(cx, |model, _| {
                    model.set_currency_rates_visible(false);
                });
            }
            let bounds = window.window_bounds();
            if remember_position && let WindowBounds::Windowed(bounds) = bounds {
                self.last_display[surface as usize] =
                    window.display(cx).map(|display| display.id());
                self.model.update(cx, |model, cx| {
                    match surface {
                        Surface::Main => model.settings.window_bounds = Some(bounds.into()),
                        Surface::Price => model.settings.price_window_bounds = Some(bounds.into()),
                    }
                    model.persist_settings();
                    cx.notify();
                });
            }
            window.remove_window();
        }));
        drop(open);
        self.sync_memory_sampling(cx);
    }

    pub(super) fn reset_position(&mut self, cx: &mut AsyncApp) {
        let Some(open) = &self.windows[Surface::Main as usize] else {
            return;
        };
        let result = open.native.center_on_primary_work_area();
        self.model.update(cx, |model, cx| {
            model.status = match result {
                Ok(()) => {
                    self.last_display[Surface::Main as usize] = None;
                    model.settings.window_bounds = None;
                    model.persist_settings();
                    Message::new("位置をリセットしました", "Window position reset")
                }
                Err(error) => Message::new(
                    format!("位置をリセットできませんでした · {error}"),
                    format!("Could not reset window position · {error}"),
                ),
            };
            cx.notify();
        });
    }
}
