use std::time::Duration;

use faustx_win32::OverlayWindow;
use gpui_kit::{AppContext, AsyncApp, WindowBounds, WindowKind, WindowOptions, px, size};

use crate::{
    diagnostics,
    model::Model,
    overlay::toast::{self, Toast},
};

use super::{Desktop, OpenToast, bounds::toast_bounds};

impl Desktop {
    pub(super) fn sync_toast(&mut self, cx: &mut AsyncApp) {
        let Some((width, height, corner, border)) = cx.update(|cx| {
            let model = self.model.read(cx);
            let height = toast_height(model)?;
            let palette = model.themes.palette(model.selected_theme_id());
            Some((
                toast::width(model.resolved_font_size()),
                height,
                model.settings.toast_corner,
                palette.window_border,
            ))
        }) else {
            self.close_toast(cx);
            return;
        };
        let Some((area, dpi)) =
            OverlayWindow::toast_work_area(self.toast.as_ref().map(|open| open.native))
        else {
            return;
        };
        let bounds = toast_bounds(area, dpi, corner, width, height);
        if self.toast.is_none() {
            self.toast = self.open_toast(width, height, border, cx);
        }
        let Some(open) = &mut self.toast else { return };
        if open.border != border {
            open.native.apply_frame_appearance(border);
            open.border = border;
        }
        // Win32 can synchronously deliver move/size events to GPUI.
        if open.bounds != Some(bounds) {
            if let Err(error) = open.native.show_toast_at(bounds) {
                log::warn!("ミニ通知バーを配置できませんでした ({error})");
                self.close_toast(cx);
                return;
            }
            open.bounds = Some(bounds);
        }
        open.view.update(cx, |_, cx| cx.notify());
        if !self.startup_crashes.is_empty()
            && cx.update(|cx| self.model.read(cx).crash_notice.is_some())
        {
            let crashes = std::mem::take(&mut self.startup_crashes);
            let model = self.model.clone();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .spawn(async move { diagnostics::acknowledge(crashes) })
                    .await;
                cx.background_executor().timer(Duration::from_secs(8)).await;
                model.update(cx, |model, cx| {
                    model.crash_notice = None;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn open_toast(
        &self,
        width: u16,
        height: u16,
        border: u32,
        cx: &mut AsyncApp,
    ) -> Option<OpenToast> {
        let preferred = size(px(f32::from(width)), px(f32::from(height)));
        let bounds = cx.update(|cx| WindowBounds::centered(None, preferred, cx));
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            window_bounds: Some(bounds),
            titlebar: None,
            focus: false,
            show: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let model = self.model.clone();
        let commands = self.commands.clone();
        let mut native = None;
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    native = OverlayWindow::from_window(window);
                    let close_model = model.clone();
                    window.on_window_should_close(cx, move |_, cx| {
                        close_model.update(cx, |model, cx| {
                            model.dismiss_toasts();
                            cx.notify();
                        });
                        false
                    });
                    cx.new(|_| Toast::new(model, commands))
                })
            })
            .inspect_err(|error| log::warn!("ミニ通知バーを開けませんでした ({error:#})"))
            .ok()?;
        let configured = native.and_then(|native| match native.configure_toast(border) {
            Ok(()) => Some(native),
            Err(error) => {
                log::warn!("ミニ通知バーを非アクティブにできませんでした ({error})");
                None
            }
        });
        if let Some(native) = configured {
            Some(OpenToast {
                window,
                view,
                native,
                bounds: None,
                border,
            })
        } else {
            drop(window.update(cx, |_, window, _| window.remove_window()));
            None
        }
    }

    pub(super) fn close_toast(&mut self, cx: &mut AsyncApp) {
        if let Some(open) = self.toast.take() {
            open.native.hide();
            drop(
                open.window
                    .update(cx, |_, window, _| window.remove_window()),
            );
            drop(open);
            if !self.has_visible_overlay() {
                self.sync_memory_sampling(cx);
            }
        }
    }
}

pub(super) fn toast_height(model: &Model) -> Option<u16> {
    let whispers =
        model.workflow.toast_whispers().count() + model.workflow.toast_purchase_replies().count();
    let live = model.workflow.toast_live_notices().count();
    (model.tray_guidance.is_some()
        || model.crash_notice.is_some()
        || (model.settings.toast_notifications
            && (whispers > 0 || live > 0 || model.workflow.chat_feedback.is_some())))
    .then(|| {
        let font_size = model.resolved_font_size();
        toast::height(whispers, live, font_size)
            + if model.tray_guidance.is_some() {
                toast::tray_guidance_height(font_size)
            } else {
                0
            }
    })
}
