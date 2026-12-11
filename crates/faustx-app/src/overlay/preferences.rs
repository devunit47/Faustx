use faustx_data::Locale;
use faustx_win32::Command;
use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, Rems, SharedString,
    StatefulInteractiveElement, Styled,
    assets::IconName,
    base::{Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        switch::Switch,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rems, rgb,
};

use super::{
    Overlay, active_palette, game_label, hint, localized_memory, pill_badge, sub_card, titled_card,
    tr,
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

#[derive(Default, Clone, Copy, Eq, PartialEq)]
pub(super) enum SettingsSection {
    #[default]
    General,
    Appraisal,
    Controls,
    Notifications,
    Appearance,
    System,
}

impl SettingsSection {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appraisal,
        Self::Controls,
        Self::Notifications,
        Self::Appearance,
        Self::System,
    ];

    fn label(self, locale: Locale) -> &'static str {
        let (ja, en) = match self {
            Self::General => ("一般", "General"),
            Self::Appraisal => ("価格チェック", "Price Check"),
            Self::Controls => ("操作", "Controls"),
            Self::Notifications => ("通知と音声", "Notifications & sound"),
            Self::Appearance => ("外観", "Appearance"),
            Self::System => ("システム", "System"),
        };
        tr(locale, ja, en)
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Monitor,
            Self::Appraisal => IconName::SlidersHorizontal,
            Self::Controls => IconName::Keyboard,
            Self::Notifications => IconName::Bell,
            Self::Appearance => IconName::Palette,
            Self::System => IconName::Cpu,
        }
    }
}

fn setting_row(
    label: impl Into<SharedString>,
    detail: Option<Div>,
    control: impl IntoElement,
) -> Div {
    setting_row_with_label_width(label, detail, control, rems(8.))
}

fn setting_row_with_label_width(
    label: impl Into<SharedString>,
    detail: Option<Div>,
    control: impl IntoElement,
    label_width: Rems,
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
                .min_w(label_width)
                .text_sm()
                .child(label.into())
                .children(detail),
        )
        .child(div().ml_auto().min_w_0().max_w_full().child(control))
}

fn setting_hint(cx: &Context<Overlay>, text: impl Into<SharedString>) -> Div {
    hint(cx, text).text_xs()
}

fn setting_path(
    id: &'static str,
    label: &'static str,
    path: &std::path::Path,
    cx: &Context<Overlay>,
) -> Div {
    let value = path.display().to_string();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(div().text_sm().child(label))
        .child(
            setting_hint(cx, value.clone())
                .truncate()
                .id(id)
                .tooltip(move |window, cx| Tooltip::new(value.clone()).build(window, cx)),
        )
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

fn has_danger_mods(model: &Model) -> bool {
    use faustx_data::GameVersion::{Poe1, Poe2};

    [Poe1, Poe2]
        .into_iter()
        .any(|game| !model.settings.danger_mods.for_game(game).is_empty())
}

impl Overlay {
    pub(super) fn settings_sidebar(
        &self,
        model: &Model,
        palette: theme::Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(166.))
            .gap_1()
            .px_2()
            .py_3()
            .when(compact, Styled::p_1)
            .bg(rgb(palette.panel))
            .border_r_1()
            .border_color(rgb(palette.border))
            .children(
                SettingsSection::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, section)| {
                        let label = section.label(model.locale);
                        let selected = self.settings_section == section;
                        Button::new(("settings-category", index))
                            .ghost()
                            .when(!compact, |button| button.icon(section.icon()))
                            .w_full()
                            .justify_start()
                            .h_auto()
                            .min_h_9()
                            .when(compact, Styled::min_h_7)
                            .px_1p5()
                            .py_1()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_left()
                                    .whitespace_normal()
                                    .child(label),
                            )
                            .accessibility_label(label)
                            .selected(selected)
                            .when(selected, |button| {
                                button
                                    .font_semibold()
                                    .bg(rgb(palette.selected))
                                    .text_color(rgb(theme::category_text(
                                        palette.accent,
                                        palette.selected,
                                    )))
                            })
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                if overlay.settings_section != section {
                                    overlay.focus_overlay(window, cx);
                                    overlay.settings_section = section;
                                    overlay.scroll_to_top();
                                    cx.notify();
                                }
                            }))
                    }),
            )
    }

    pub(super) fn settings_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let card = |ja, en, body| titled_card(palette, tr(locale, ja, en), body);
        let stack = div().flex().flex_col().min_w_0().gap_2p5();
        match self.settings_section {
            SettingsSection::General => stack.child(titled_card(
                palette,
                SettingsSection::General.label(locale),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(model.resolved_font_size() > 18, Styled::gap_0p5)
                    .child(Self::language_controls(model, cx))
                    .child(self.window_size_controls(model, cx))
                    .child(self.startup_behavior_controls(model, cx))
                    .child(Self::minimize_behavior_controls(model, cx))
                    .child(self.close_behavior_controls(model, cx))
                    .child(Self::window_position_controls(model, cx))
                    .child(Self::reset_position_control(locale, cx)),
            )),
            SettingsSection::Appraisal => stack.child(titled_card(
                palette,
                SettingsSection::Appraisal.label(locale),
                Self::appraisal_controls(model, cx),
            )),
            SettingsSection::Controls => stack
                .child(card(
                    "ホットキー",
                    "Hotkeys",
                    self.hotkey_controls(model, cx),
                ))
                .child(card(
                    "チャット操作",
                    "Chat actions",
                    self.chat_controls(model, cx),
                )),
            SettingsSection::Notifications => {
                stack.child(titled_card(
                    palette,
                    SettingsSection::Notifications.label(locale),
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(Self::toast_controls(model, cx))
                        .child(
                            setting_group(tr(locale, "通知音", "Alert sounds"))
                                .child(Self::sound_switches(model, cx))
                                .children(self.sound_controls.as_ref().map(|controls| {
                                    controls.render(model, self.native.is_some(), cx)
                                })),
                        ),
                ))
            }
            SettingsSection::Appearance => stack
                .child(card(
                    "配色テーマ",
                    "Color theme",
                    Self::theme_cards(model, cx),
                ))
                .child(card(
                    "文字",
                    "Text",
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(Self::font_size_controls(model, cx))
                        .child(self.font_family_controls(model, cx))
                        .child(
                            sub_card(palette)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(setting_hint(
                                    cx,
                                    format!(
                                        "{} · {} px",
                                        model.resolved_font_family(),
                                        model.resolved_font_size()
                                    ),
                                ))
                                .child(div().text_base().child(tr(
                                    locale,
                                    "神のオーブを検索　Divine Orb　1,234.5",
                                    "Search Divine Orb　神のオーブ　1,234.5",
                                ))),
                        ),
                ))
                .child(card(
                    "カスタムテーマ",
                    "Custom themes",
                    self.custom_theme_controls(model, cx),
                )),
            SettingsSection::System => self.system_settings(model, palette, cx),
        }
    }

    fn system_settings(&self, model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let card = |ja, en, body| titled_card(palette, tr(locale, ja, en), body);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2p5()
            .child(card(
                "バージョンと更新",
                "Version and updates",
                Self::update_card_content(model, cx),
            ))
            .child(card(
                "データと辞書",
                "Data and dictionary",
                Self::data_settings(model, cx),
            ))
            .child(card(
                "診断とシステム情報",
                "Diagnostics and system information",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Self::diagnostic_controls(model, cx))
                    .child(self.system_info(model, cx)),
            ))
            .when(has_danger_mods(model), |stack| {
                stack.child(card(
                    "危険 Mod の登録",
                    "Registered dangerous mods",
                    Self::danger_mod_controls(model, cx),
                ))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .child(
                        Button::new("quit-faustx")
                            .small()
                            .danger()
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
