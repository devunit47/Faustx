use faustx_data::Locale;
use faustx_win32::Command;
use gpui_kit::{
    Context, Div, IntoElement, ParentElement, SharedString, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div, rems,
};

use super::{Model, Overlay, setting_hint, setting_row, setting_row_with_label_width, tr};
use crate::{
    desktop::resize_overlay,
    overlay::{SelectionButton, main_fixture::MainLayout, segment},
    settings::{
        CloseBehavior, MinimizeBehavior, OverlayPositionMode, StartupBehavior, WindowSizePreset,
    },
};

fn window_setting_row(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    setting_row_with_label_width(label, None, control, rems(4.))
        .gap_x_2()
        .gap_y_0p5()
}

impl Overlay {
    pub(super) fn window_position_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "ウィンドウを開く位置", "Window placement"),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "メイン画面と価格チェック画面に適用",
                    "Applies to the main and Price Check windows",
                ),
            )),
            segment(cx).children(
                [
                    (
                        OverlayPositionMode::Remembered,
                        "position-remembered",
                        tr(locale, "前回の位置", "Last position"),
                    ),
                    (
                        OverlayPositionMode::NearCursor,
                        "position-cursor",
                        tr(locale, "カーソル付近", "Near cursor"),
                    ),
                ]
                .map(|(mode, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.position_mode = mode;
                    })
                    .ghost()
                    .highlight_selected(model.settings.position_mode == mode)
                }),
            ),
        )
    }

    pub(super) fn reset_position_control(locale: Locale, cx: &Context<Self>) -> Div {
        setting_row(
            tr(locale, "メイン画面の位置", "Main window position"),
            None,
            Button::new("reset-position")
                .label(tr(locale, "中央に戻す", "Center on primary monitor"))
                .small()
                .on_click(cx.listener(|overlay, _, _, _| {
                    drop(
                        overlay
                            .commands
                            .unbounded_send(Command::ResetOverlayPosition),
                    );
                })),
        )
    }

    pub(super) fn startup_behavior_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "起動時の動作", "On startup"),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "初回起動時はメイン画面を表示します",
                    "The main window opens automatically on first launch",
                ),
            )),
            segment(cx).gap_0p5().children(
                [
                    (
                        StartupBehavior::Tray,
                        "startup-tray",
                        tr(locale, "タスクトレイに格納", "Start in system tray"),
                    ),
                    (
                        StartupBehavior::ShowMain,
                        "startup-show",
                        tr(locale, "メイン画面を表示", "Show main window"),
                    ),
                ]
                .map(|(behavior, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.startup_behavior = behavior;
                    })
                    .compact()
                    .ghost()
                    .highlight_selected(model.settings.startup_behavior == behavior)
                }),
            ),
        )
        .gap_y_0p5()
        .relative()
        .children(
            self.main_fixture
                .as_ref()
                .map(MainLayout::startup_behavior_probe),
        )
    }

    pub(super) fn minimize_behavior_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        window_setting_row(
            tr(locale, "最小化したとき", "When minimized"),
            segment(cx).children(
                [
                    (
                        MinimizeBehavior::Taskbar,
                        "minimize-taskbar",
                        tr(locale, "タスクバーに残す", "Taskbar"),
                    ),
                    (
                        MinimizeBehavior::Tray,
                        "minimize-tray",
                        tr(locale, "タスクトレイに格納", "System tray"),
                    ),
                ]
                .map(|(behavior, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.minimize_behavior = behavior;
                    })
                    .ghost()
                    .highlight_selected(model.settings.minimize_behavior == behavior)
                }),
            ),
        )
    }

    pub(super) fn close_behavior_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        window_setting_row(
            tr(locale, "×ボタンで閉じたとき", "When closed"),
            segment(cx).children(
                [
                    (
                        CloseBehavior::Tray,
                        "close-tray",
                        tr(locale, "タスクトレイに格納", "Close to system tray"),
                    ),
                    (
                        CloseBehavior::Quit,
                        "close-quit",
                        tr(locale, "アプリを終了", "Quit Faustx"),
                    ),
                ]
                .map(|(behavior, id, label)| {
                    let button = Self::model_button(cx, id, label, move |model| {
                        model.settings.close_behavior = behavior;
                    })
                    .ghost()
                    .highlight_selected(model.settings.close_behavior == behavior);
                    div().relative().child(button).children(
                        self.main_fixture
                            .as_ref()
                            .map(|fixture| fixture.close_behavior_probe(behavior)),
                    )
                }),
            ),
        )
    }

    pub(super) fn window_size_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let settings = &model.settings;
        window_setting_row(
            tr(locale, "メイン画面のサイズ", "Main window size"),
            segment(cx).children(
                [
                    (
                        WindowSizePreset::Compact,
                        "window-compact",
                        tr(locale, "コンパクト", "Compact"),
                    ),
                    (
                        WindowSizePreset::Standard,
                        "window-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        WindowSizePreset::Wide,
                        "window-wide",
                        tr(locale, "ワイド", "Wide"),
                    ),
                ]
                .map(|(preset, id, name)| {
                    let (width, height) = preset.dimensions();
                    Button::new(id)
                        .small()
                        .label(name)
                        .tooltip(format!("{name} ({width}×{height})"))
                        .ghost()
                        .highlight_selected(settings.window_size.unwrap_or_default() == preset)
                        .disabled(self.native.is_none())
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            let Some(native) = overlay.native else { return };
                            let model = overlay.model.clone();
                            cx.spawn(async move |overlay, cx| {
                                if overlay.upgrade().is_some() {
                                    resize_overlay(&model, native, preset, cx);
                                }
                            })
                            .detach();
                        }))
                }),
            ),
        )
    }

    pub(super) fn language_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        window_setting_row(
            tr(locale, "表示言語", "Display language"),
            segment(cx).children(
                [(Locale::Ja, "JA", "日本語"), (Locale::En, "EN", "English")].map(
                    |(choice, id, label)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.select_locale(choice);
                        })
                        .ghost()
                        .highlight_selected(locale == choice)
                    },
                ),
            ),
        )
    }
}
