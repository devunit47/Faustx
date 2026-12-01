use faustx_data::Locale;
use faustx_win32::Command;
use gpui_kit::{
    Context, Div, IntoElement, ParentElement, SharedString, Styled,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        switch::Switch,
    },
    div, px,
};

use super::{
    Overlay, active_palette, game_label, hint, localized_memory, pill_badge, section_body,
    section_card, sub_card, titled_card, tr,
};
use crate::{model::Model, theme};

mod appearance;
mod appraisal;
mod chat;
mod data;
mod diagnostics;
mod general;
mod hotkeys;
mod notifications;
mod sound;
mod updates;

pub(super) use sound::SoundControls;

fn setting_row(
    label: impl Into<SharedString>,
    detail: Option<Div>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .child(
            div()
                .flex_1()
                .min_w_32()
                .text_sm()
                .child(label.into())
                .children(detail),
        )
        .child(div().ml_auto().min_w_0().max_w_full().child(control))
}

fn setting_hint(cx: &Context<Overlay>, text: impl Into<SharedString>) -> Div {
    hint(cx, text).text_xs()
}

fn setting_group(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1p5()
        .child(div().text_sm().font_semibold().child(title.into()))
}

fn setting_toggle(label: &'static str, detail: Option<Div>, switch: Switch) -> Div {
    setting_row(label, detail, switch.accessibility_label(label))
}

impl Overlay {
    pub(super) fn settings_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let card = |ja, en, body| titled_card(palette, tr(locale, ja, en), body);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(card(
                "一般",
                "General",
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Self::language_controls(model, cx))
                    .child(self.window_size_controls(model, cx))
                    .child(Self::minimize_behavior_controls(model, cx))
                    .child(Self::window_position_controls(model, cx))
                    .child(Self::reset_position_control(locale, cx)),
            ))
            .child(card(
                "ホットキー",
                "Hotkeys",
                self.hotkey_controls(model, cx),
            ))
            .child(card(
                "チャット操作",
                "Chat actions",
                self.chat_controls(model, cx),
            ))
            .child(card(
                "査定",
                "Price Check",
                Self::appraisal_controls(model, cx),
            ))
            .child(card(
                "通知と音声",
                "Notifications and sound",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Self::toast_controls(model, cx))
                    .child(
                        setting_group(tr(locale, "通知音", "Alert sounds"))
                            .child(Self::sound_switches(model, cx))
                            .children(
                                self.sound_controls.as_ref().map(|controls| {
                                    controls.render(model, self.native.is_some(), cx)
                                }),
                            ),
                    ),
            ))
            .child(card(
                "外観・テーマ",
                "Appearance & themes",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Self::theme_controls(model, cx))
                    .child(
                        setting_group(tr(locale, "文字", "Text"))
                            .child(Self::font_size_controls(model, cx))
                            .child(self.font_family_controls(model, cx))
                            .child(sub_card(palette).child(setting_row(
                                tr(locale, "文字プレビュー", "Text preview"),
                                None,
                                div().text_base().child("日本語 English 123,456"),
                            ))),
                    ),
            ))
            .child(card(
                "データ・辞書",
                "Data & dictionary",
                Self::data_settings(model, cx),
            ))
            .child(card(
                "診断",
                "Diagnostics",
                Self::diagnostic_controls(model, cx),
            ))
            .child(card(
                "危険 Mod の登録",
                "Registered dangerous mods",
                Self::danger_mod_controls(model, cx),
            ))
            .child(card(
                "更新",
                "Updates",
                Self::update_card_content(model, cx),
            ))
            .child(card(
                "システム情報",
                "System information",
                self.system_info(model, cx),
            ))
            .child(Self::quit_control(palette, locale, cx))
    }

    fn quit_control(palette: theme::Palette, locale: Locale, cx: &Context<Self>) -> Div {
        section_card(palette).child(
            section_body().items_start().child(
                Button::new("quit-faustx")
                    .small()
                    .label(tr(locale, "Faustx を終了", "Quit Faustx"))
                    .on_click(cx.listener(|overlay, _, _, _| {
                        drop(overlay.commands.unbounded_send(Command::Quit));
                    })),
            ),
        )
    }

    fn danger_mod_controls(model: &Model, cx: &Context<Self>) -> Div {
        use faustx_data::GameVersion::{Poe1, Poe2};

        let locale = model.locale;
        let palette = active_palette(model);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_hint(
                cx,
                tr(
                    locale,
                    "登録済みの Mod です。登録機能は今後別の画面で提供予定です。",
                    "These mods are registered. Registration will be available on another screen in the future.",
                ),
            ))
            .children([Poe1, Poe2].map(|game| {
                let entries = model.settings.danger_mods.for_game(game);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(setting_row(
                        game_label(game),
                        None,
                        pill_badge(
                            if entries.is_empty() {
                                tr(locale, "登録なし", "No entries").to_owned()
                            } else {
                                entries.len().to_string()
                            },
                            palette.text_soft,
                            palette,
                        ),
                    ))
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .child(entry.label.clone()),
                            )
                            .child(
                                Button::new((game_label(game), index))
                                    .small()
                                    .danger()
                                    .outline()
                                    .label(tr(locale, "警告登録を解除", "Remove warning"))
                                    .on_click(cx.listener(move |overlay, _, _, cx| {
                                        overlay.update_model(cx, |model| {
                                            let entries =
                                                model.settings.danger_mods.for_game_mut(game);
                                            if index < entries.len() {
                                                entries.remove(index);
                                            }
                                        });
                                    })),
                            )
                    }))
            }))
    }

    fn system_info(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let count = model.local.saved.all_bookmarks().count();
        div().flex().flex_col().items_start().gap_1().children(
            [
                (
                    tr(locale, "保存トレード", "Saved trades"),
                    count.to_string(),
                ),
                (
                    tr(locale, "待機時メモリ", "Idle memory"),
                    localized_memory(self.info.idle_memory, locale),
                ),
                (
                    tr(locale, "表示時メモリ", "Visible memory"),
                    localized_memory(self.visible_memory, locale),
                ),
            ]
            .map(|(label, value)| {
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().w(px(148.)).flex_shrink_0().child(label))
                    .child(setting_hint(cx, value))
            }),
        )
    }
}
