use gpui_kit::{
    Anchor, Context, Div, ParentElement, SharedString, Styled,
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

use super::{
    Model, Overlay, active_palette, setting_group, setting_hint, setting_path, setting_row,
    sub_card, tr,
};
use crate::{
    model::Message,
    overlay::{Field, SelectionButton, price::filter_choice, segment},
    theme,
};

impl Overlay {
    pub(super) fn theme_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let data_dir = model.data_dir.as_deref();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::theme_cards(model, cx))
            .children(data_dir.map(|directory| {
                let path = theme::themes_directory(directory);
                setting_path(
                    "theme-directory",
                    tr(locale, "保存先", "Save location"),
                    &path,
                    cx,
                )
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("reload-themes")
                            .label(tr(locale, "テーマ再読込", "Reload themes"))
                            .small()
                            .disabled(data_dir.is_none())
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.confirming_theme_template = None;
                                overlay.update_model(cx, |model| {
                                    model.reload_themes();
                                    model.status =
                                        Message::new("テーマを再読込しました", "Themes reloaded");
                                });
                            })),
                    )
                    .child(
                        Button::new("open-themes")
                            .label(tr(locale, "テーマフォルダを開く", "Open themes folder"))
                            .small()
                            .disabled(data_dir.is_none())
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay
                                    .model
                                    .update(cx, |model, cx| model.open_themes_directory(cx));
                            })),
                    )
                    .child(
                        Button::new("write-theme")
                            .label(tr(
                                locale,
                                "カスタムテーマのひな形を作成",
                                "Create custom theme template",
                            ))
                            .small()
                            .disabled(
                                data_dir.is_none() || self.confirming_theme_template.is_some(),
                            )
                            .on_click(
                                cx.listener(|overlay, _, _, cx| overlay.plan_theme_template(cx)),
                            ),
                    ),
            )
            .children(
                self.confirming_theme_template
                    .as_ref()
                    .map(|template| Self::theme_template_confirmation(model, template, cx)),
            )
    }

    fn theme_template_confirmation(
        model: &Model,
        template: &theme::ThemeTemplate,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let name = &template.name;
        let message = match locale {
            faustx_core::Locale::Ja => format!("テーマ「{name}」のひな形を作成します。"),
            faustx_core::Locale::En => format!("Create a template for the theme “{name}”?"),
        };
        sub_card(active_palette(model))
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1p5()
            .child(div().text_sm().child(message))
            .child(setting_hint(cx, template.path().display().to_string()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(
                        Button::new("confirm-theme-template")
                            .label(tr(locale, "作成する", "Create"))
                            .small()
                            .primary()
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.create_theme_template(cx);
                            })),
                    )
                    .child(
                        Button::new("cancel-theme-template")
                            .label(tr(locale, "キャンセル", "Cancel"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.confirming_theme_template = None;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn plan_theme_template(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some(directory) = model.data_dir.as_deref() else {
            return;
        };
        match theme::ThemeTemplate::next(directory, &model.themes) {
            Ok(template) => {
                self.confirming_theme_template = Some(template);
                cx.notify();
            }
            Err(error) => self.update_model(cx, |model| {
                model.status = Message::new(
                    format!("ひな形の保存先を確認できませんでした · {error}"),
                    format!("Could not check the template location · {error}"),
                );
            }),
        }
    }

    fn create_theme_template(&mut self, cx: &mut Context<Self>) {
        let Some(template) = self.confirming_theme_template.take() else {
            return;
        };
        let filename = template.filename();
        self.update_model(cx, |model| {
            model.status = match template.write() {
                Ok(()) => {
                    model.reload_themes();
                    Message::new(
                        format!("{filename} を作成しました"),
                        format!("Created {filename}"),
                    )
                }
                Err(error) => Message::new(
                    format!("{filename} を作成できませんでした · {error}"),
                    format!("Could not create {filename} · {error}"),
                ),
            };
        });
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
                .child(
                    segment(cx).children(
                        [
                            ("font-small", "小", "Small", 14),
                            ("font-normal", "標準", "Normal", 16),
                            ("font-large", "大", "Large", 18),
                            ("font-extra-large", "特大", "Extra large", 20),
                        ]
                        .into_iter()
                        .map(|(id, ja, en, value)| {
                            size_button(id, tr(locale, ja, en), Some(value))
                                .ghost()
                                .highlight_selected(size == value)
                        }),
                    ),
                )
                .child(
                    segment(cx)
                        .child(
                            size_button("font-decrease", "−", Some(size - 1))
                                .ghost()
                                .accessibility_label(tr(
                                    locale,
                                    "文字を小さく",
                                    "Decrease font size",
                                ))
                                .disabled(size == theme::MIN_FONT_SIZE),
                        )
                        .child(
                            size_button("font-increase", "+", Some(size + 1))
                                .ghost()
                                .accessibility_label(tr(
                                    locale,
                                    "文字を大きく",
                                    "Increase font size",
                                ))
                                .disabled(size == theme::MAX_FONT_SIZE),
                        ),
                )
                .child(
                    size_button(
                        "font-size-reset",
                        tr(locale, "既定に戻す", "Restore default"),
                        None,
                    )
                    .ghost()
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
        let mut choices = vec![(None, tr(locale, "既定", "Default").to_owned())];
        choices.extend(QUICK_FONTS.into_iter().filter_map(|family| {
            let family = model.installed_font_family(family)?;
            Some((Some(family.to_owned()), family.to_owned()))
        }));
        let selected = model.settings.font_family.as_ref().map(|family| {
            model
                .installed_font_family(family)
                .unwrap_or(family)
                .to_owned()
        });
        if let Some(family) = selected.as_ref().filter(|family| {
            !choices
                .iter()
                .any(|(choice, _)| choice.as_ref() == Some(family))
        }) {
            choices.push((Some(family.clone()), resolved.to_owned()));
        }
        setting_group(tr(locale, "フォント", "Font family"))
            .child(div().child(filter_choice(
                cx,
                ("quick-font", tr(locale, "フォントを選択", "Choose a font")),
                selected,
                choices,
                false,
                Anchor::TopLeft,
                |overlay, family, cx| {
                    overlay.update_model(cx, |model| model.select_font_family(family));
                },
            )))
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
                                .aria_label(tr(
                                    locale,
                                    "フォント名で検索",
                                    "Search by font family",
                                )),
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
