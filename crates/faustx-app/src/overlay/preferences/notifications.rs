use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{Sizable, button::ButtonVariants, switch::Switch},
    div,
};

use super::{Model, Overlay, setting_group, setting_row, setting_toggle, tr};
use crate::{
    overlay::{SelectionButton, segment},
    settings::ToastCorner,
};

impl Overlay {
    pub(super) fn toast_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "ミニ通知バー", "Mini notification bar"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().min_w_32().child(setting_toggle(
                            tr(locale, "通知バーを表示", "Show the notification bar"),
                            None,
                            Switch::new("toast-notifications")
                                .small()
                                .checked(model.settings.toast_notifications)
                                .on_change(cx.listener(|overlay, enabled, _, cx| {
                                    overlay.update_model(cx, |model| {
                                        model.set_toast_notifications(*enabled);
                                    });
                                })),
                        )),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "test-toast",
                            tr(locale, "テスト通知", "Test notification"),
                            Model::show_test_toast,
                        )
                        .disabled(!model.settings.toast_notifications),
                    ),
            )
            .child(setting_row(
                tr(locale, "通知バーの位置", "Notification bar position"),
                None,
                segment(cx).children(
                    [
                        (
                            ToastCorner::BottomRight,
                            "toast-br",
                            tr(locale, "右下", "Bottom right"),
                        ),
                        (
                            ToastCorner::TopRight,
                            "toast-tr",
                            tr(locale, "右上", "Top right"),
                        ),
                        (
                            ToastCorner::BottomLeft,
                            "toast-bl",
                            tr(locale, "左下", "Bottom left"),
                        ),
                        (
                            ToastCorner::TopLeft,
                            "toast-tl",
                            tr(locale, "左上", "Top left"),
                        ),
                    ]
                    .map(|(corner, id, label)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.settings.toast_corner = corner;
                        })
                        .ghost()
                        .highlight_selected(model.settings.toast_corner == corner)
                    }),
                ),
            ))
    }

    pub(super) fn sound_switches(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(setting_toggle(
                tr(
                    locale,
                    "定期巡回（疑似ライブ）の通知音",
                    "Play sounds for periodic search",
                ),
                None,
                Switch::new("live-alert-sound")
                    .small()
                    .checked(model.settings.live_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.settings.live_alert_sound = *enabled);
                    })),
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "ウィスパー受信時に通知音を鳴らす",
                    "Play sounds for incoming whispers",
                ),
                None,
                Switch::new("whisper-alert-sound")
                    .small()
                    .checked(model.settings.whisper_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.whisper_alert_sound = *enabled;
                        });
                    })),
            ))
    }
}
