use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        theme::ActiveTheme,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{Model, Overlay, setting_group, setting_hint, setting_row, tr};
use crate::{
    model::Message,
    overlay::{Field, SelectionButton},
    theme,
};

impl Overlay {
    pub(super) fn theme_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "配色テーマ", "Color theme"))
            .child(Self::theme_cards(model, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("reload-themes")
                            .label(tr(locale, "テーマ再読込", "Reload themes"))
                            .small()
                            .disabled(model.data_dir.is_none())
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.update_model(cx, |model| {
                                    model.reload_themes();
                                    model.status =
                                        Message::new("テーマを再読込しました", "Themes reloaded");
                                });
                            })),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "write-theme",
                            tr(
                                locale,
                                "カスタムテーマのひな形を作成",
                                "Create custom theme template",
                            ),
                            |model| {
                                if let Some(directory) = &model.data_dir {
                                    model.status = match theme::write_template(directory) {
                                        Ok(()) => {
                                            model.reload_themes();
                                            Message::new(
                                                "themes/custom-example.json を作成しました",
                                                "Created themes/custom-example.json",
                                            )
                                        }
                                        Err(error)
                                            if error.kind()
                                                == std::io::ErrorKind::AlreadyExists =>
                                        {
                                            Message::new(
                                                "themes/custom-example.json は作成済みです",
                                                "themes/custom-example.json already exists",
                                            )
                                        }
                                        Err(error) => Message::new(
                                            format!("テンプレートを書き出せませんでした · {error}"),
                                            format!("Could not write theme template · {error}"),
                                        ),
                                    };
                                }
                            },
                        )
                        .disabled(model.data_dir.is_none()),
                    ),
            )
    }

    pub(super) fn font_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let size = model.resolved_font_size();
        let size_button = |id, label, value| {
            Self::model_button(cx, id, label, move |model| model.select_font_size(value))
        };
        setting_row(
            tr(locale, "文字サイズ", "Font size"),
            Some(setting_hint(cx, format!("{size}px"))),
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    [
                        ("font-small", "小", "Small", 14),
                        ("font-normal", "標準", "Normal", 16),
                        ("font-large", "大", "Large", 18),
                        ("font-extra-large", "特大", "Extra large", 20),
                    ]
                    .into_iter()
                    .map(|(id, ja, en, value)| {
                        size_button(id, tr(locale, ja, en), Some(value))
                            .highlight_selected(size == value)
                    }),
                )
                .child(
                    size_button("font-decrease", "−", Some(size - 1))
                        .disabled(size == theme::MIN_FONT_SIZE),
                )
                .child(
                    size_button("font-increase", "+", Some(size + 1))
                        .disabled(size == theme::MAX_FONT_SIZE),
                )
                .child(
                    size_button(
                        "font-size-reset",
                        tr(locale, "既定に戻す", "Restore default"),
                        None,
                    )
                    .disabled(model.settings.font_size.is_none()),
                ),
        )
    }

    pub(super) fn font_family_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        const QUICK_FONTS: [&str; 7] = [
            theme::DEFAULT_FONT_FAMILY,
            "Meiryo UI",
            "Meiryo",
            "BIZ UDPGothic",
            "MS UI Gothic",
            "Noto Sans JP",
            "Segoe UI",
        ];
        let locale = model.locale;
        let resolved = model.resolved_font_family();
        let query = self.value(Field::FontFamily).trim().to_lowercase();
        let composing = self.is_composing(Field::FontFamily);
        let choose = |prefix, family: &str| {
            let id = SharedString::from(format!("{prefix}-{family}"));
            let label = SharedString::from(family.to_owned());
            let value = family.to_owned();
            Self::model_button(cx, id, label, move |model| {
                model.select_font_family(Some(value.clone()));
            })
            .highlight_selected(resolved == family)
        };
        let reset =
            |id, label| Self::model_button(cx, id, label, |model| model.select_font_family(None));
        setting_group(format!(
            "{} · {resolved}",
            tr(locale, "フォント", "Font family")
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(
                    reset("font-default", tr(locale, "既定", "Default"))
                        .highlight_selected(model.settings.font_family.is_none()),
                )
                .children(QUICK_FONTS.into_iter().filter_map(|family| {
                    let family = if model.available_fonts().is_empty() {
                        family
                    } else {
                        model.installed_font_family(family)?
                    };
                    Some(choose("font-quick", family))
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div().flex_1().min_w_32().child(
                        Input::new(self.input(Field::FontFamily))
                            .small()
                            .aria_label(tr(locale, "フォント名", "Font family")),
                    ),
                )
                .child(
                    Button::new("font-apply")
                        .label(tr(locale, "適用", "Apply"))
                        .small()
                        .disabled(query.is_empty() || composing)
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            if !overlay.is_composing(Field::FontFamily) {
                                let family = overlay.value(Field::FontFamily).trim();
                                if !family.is_empty() {
                                    overlay.update_model(cx, |model| {
                                        model.select_font_family(Some(family.to_owned()));
                                    });
                                }
                            }
                        })),
                )
                .child(
                    reset(
                        "font-family-reset",
                        tr(locale, "既定に戻す", "Restore default"),
                    )
                    .disabled(model.settings.font_family.is_none()),
                ),
        )
        .when(!query.is_empty() && !composing, |panel| {
            panel.child(
                div().flex().flex_wrap().gap_1().children(
                    model
                        .available_fonts()
                        .iter()
                        .filter(|family| family.to_lowercase().contains(&query))
                        .take(12)
                        .map(|family| choose("font-match", family)),
                ),
            )
        })
    }

    fn theme_cards(model: &Model, cx: &Context<Self>) -> Div {
        let selected = model.selected_theme_id();
        let palette = cx.theme();

        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(model.themes.choices.iter().map(|choice| {
                let active = selected == choice.id;
                let id = choice.id.clone();
                Button::new(SharedString::from(format!("theme-{id}")))
                    .ghost()
                    .highlight_selected(active)
                    .accessibility_label(choice.name.clone())
                    .h_auto()
                    .min_w(px(160.))
                    .border_1()
                    .border_color(if active {
                        palette.button_primary
                    } else {
                        palette.border
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_1()
                            .py_1()
                            .child(div().font_semibold().child(choice.name.clone()))
                            .child(
                                div().flex().gap_1().children(
                                    [
                                        choice.palette.canvas,
                                        choice.palette.panel,
                                        choice.palette.surface,
                                        choice.palette.text,
                                        choice.palette.accent,
                                        choice.palette.success,
                                    ]
                                    .map(|color| {
                                        div()
                                            .size(px(12.))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(palette.input)
                                            .bg(rgb(color))
                                    }),
                                ),
                            ),
                    )
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.update_model(cx, |model| model.select_theme(&id));
                    }))
            }))
    }
}
