use std::{cell::Cell, rc::Rc, time::Duration};

use faustx_core::ReferencePrice;
use faustx_data::{GameVersion, Locale};
use faustx_win32::{Command, MemoryUsage};
use gpui_kit::{
    AsyncApp, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, WindowControlArea,
    assets::IconName,
    base::{Disableable, Selectable, StyledExt},
    canvas,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    deferred, div, img,
    prelude::FluentBuilder,
    px, rems, rgb,
};

use crate::{
    desktop::{HEADER_ICON, Surface},
    model::{Message, Model},
    settings::{CloseBehavior, MajorCurrency, MinimizeBehavior, is_private_league},
    theme,
    worker::Job,
};

use super::{
    MAIN_TABS, MainTab, Overlay, SelectionButton, Tab, badge,
    freshness::Freshness,
    game_tag, main_fixture, main_tab_after_scroll,
    price::{currency_icon_sized, currency_number, major_currency_names, reference_source_label},
    segment, tr, vertical_divider,
};

impl Overlay {
    pub(super) fn toolbar(
        &self,
        model: &Model,
        palette: theme::Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let is_main = self.info.surface == Surface::Main;
        let close_label = close_button_label(
            locale,
            self.info.surface,
            self.info.tray_ready,
            model.settings.close_behavior,
        );
        let drag = || {
            div()
                .h(px(28.))
                .items_center()
                .flex()
                .cursor_grab()
                .window_control_area(WindowControlArea::Drag)
        };
        let major_rate = is_main
            .then(|| toolbar_major_rate(model, palette))
            .flatten();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1p5()
            .px_3()
            .py_1()
            .when(compact, |bar| bar.gap_1().px_2())
            .when(is_main && !compact, Styled::py_1p5)
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.panel))
            .child(
                drag()
                    .flex_shrink_0()
                    .font_semibold()
                    .px_1()
                    .gap_2()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|overlay, _, window, cx| overlay.focus.focus(window, cx)),
                    )
                    .child(img(HEADER_ICON).size(px(16.)).flex_shrink_0())
                    .when(is_main && !compact, |title| {
                        title.text_base().child("Faustx")
                    })
                    .id("toolbar-drag-title")
                    .tooltip(|window, cx| Tooltip::new("Faustx").build(window, cx)),
            )
            .when(is_main && !compact, |bar| {
                bar.child(vertical_divider(palette))
            })
            .child(if is_main {
                Self::game_switch(model, palette, cx)
            } else {
                game_tag(model.market.game, palette)
            })
            .child(self.league_trigger(model, palette, cx))
            .child(drag().flex_1().min_w(px(8.)))
            .when_some(major_rate, |bar, rate| {
                bar.child(rate).child(vertical_divider(palette))
            })
            .child(self.pin_button(locale, cx))
            .when(is_main, |bar| bar.child(self.minimize_button(model, cx)))
            .child(
                Button::new("close")
                    .accessibility_label(close_label)
                    .small()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(close_label)
                    .on_click(cx.listener(|overlay, _, _, _| overlay.close())),
            )
            .children(
                self.toolbar_fit
                    .clone()
                    .filter(|_| !is_main || model.major_currency_rate().is_some())
                    .map(|fit| {
                        canvas(
                            move |bounds, window, _| {
                                fit.set(
                                    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
                                        && bounds.right() <= window.content_mask().bounds.right(),
                                );
                            },
                            |_, (), _, _| {},
                        )
                        .size(px(0.))
                    }),
            )
    }

    pub(crate) async fn verify_compact_toolbar(view: &Entity<Self>, cx: &mut AsyncApp) -> bool {
        let (league, font_size, locale, price) = view.update(cx, |view, cx| {
            let model = view.model.read(cx);
            (
                model.market.league.clone(),
                model.settings.font_size,
                model.locale,
                model.major_currency_rate().cloned(),
            )
        });
        let fit = Rc::new(Cell::new(false));
        view.update(cx, |view, cx| {
            view.toolbar_fit = Some(fit.clone());
            view.update_model(cx, |model| {
                model.market.league = "Long Private Challenge League (PL1234567890)".into();
                model.select_font_size(Some(theme::MAX_FONT_SIZE));
                model.set_major_rate(Some(ReferencePrice {
                    name: "Divine Orb".into(),
                    source: faustx_core::ReferenceSource::PoeNinja,
                    base_amount: 492.3,
                    base_currency: MajorCurrency::Base.id(model.market.game).into(),
                    divine_amount: Some(1.),
                    change_7d_percent: None,
                    trend_currency: None,
                    listing_count: None,
                    icon_url: None,
                    fetched_at_unix_secs: None,
                    sparkline_7d: Vec::new(),
                    related: Vec::new(),
                }));
            });
        });
        let mut fits = true;
        for locale in [Locale::Ja, Locale::En] {
            fit.set(false);
            view.update(cx, |view, cx| {
                view.update_model(cx, |model| model.select_locale(locale));
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            fits &= fit.get();
        }
        view.update(cx, |view, cx| {
            view.toolbar_fit = None;
            view.update_model(cx, |model| {
                model.market.league = league;
                model.select_font_size(font_size);
                model.select_locale(locale);
                model.set_major_rate(price);
            });
        });
        fits
    }

    fn pin_button(&self, locale: Locale, cx: &Context<Self>) -> Button {
        let label = if self.pinned {
            tr(locale, "最前面の固定を解除", "Unpin from front")
        } else {
            tr(locale, "最前面に固定", "Pin to front")
        };
        Button::new("pin-overlay")
            .small()
            .ghost()
            .icon(IconName::Pin)
            .tooltip(label)
            .accessibility_label(label)
            .highlight_selected(self.pinned)
            .on_click(cx.listener(|overlay, _, _, cx| {
                overlay.set_pinned(!overlay.pinned, cx);
                if overlay.info.surface == Surface::Price
                    && let Some(native) = overlay.native
                {
                    drop(
                        overlay
                            .commands
                            .unbounded_send(Command::SetPricePinned(native, overlay.pinned)),
                    );
                }
            }))
    }

    fn minimize_button(&self, model: &Model, cx: &Context<Self>) -> Button {
        let locale = model.locale;
        let label =
            if self.info.tray_ready && model.settings.minimize_behavior == MinimizeBehavior::Tray {
                tr(locale, "タスクトレイに最小化", "Minimize to tray")
            } else {
                tr(locale, "タスクバーに最小化", "Minimize to taskbar")
            };
        Button::new("minimize")
            .small()
            .ghost()
            .icon(IconName::Minus)
            .tooltip(label)
            .accessibility_label(label)
            .on_click(cx.listener(|overlay, _, _, _| {
                drop(overlay.commands.unbounded_send(Command::MinimizeMain));
            }))
    }

    fn league_trigger(&self, model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let open = self.league_picker_open;
        div()
            .relative()
            .min_w_0()
            .max_w(rems(13.5))
            .flex_shrink(1.)
            .child(
                Button::new("league-picker")
                    .small()
                    .ghost()
                    .max_w_full()
                    .border_1()
                    .bg(rgb(if open {
                        palette.selected
                    } else {
                        palette.panel
                    }))
                    .border_color(rgb(if open {
                        palette.highlight
                    } else {
                        palette.border_strong
                    }))
                    .accessibility_label(tr(model.locale, "リーグを選択", "Select league"))
                    .tooltip(format!(
                        "{} · {}",
                        tr(model.locale, "リーグを選択", "Select league"),
                        model.market.league
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(model.market.league.clone()),
                    )
                    .child(
                        Icon::new(if open {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .small(),
                    )
                    .aria_expanded(open)
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.league_picker_open = !overlay.league_picker_open;
                        cx.notify();
                    })),
            )
            .when(open, |trigger| {
                trigger.child(deferred(Self::league_picker(model, palette, cx)).with_priority(2))
            })
    }

    fn league_picker(model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let heading = match model.market.game {
            GameVersion::Poe1 => tr(model.locale, "PoE 1 リーグ", "PoE 1 Leagues"),
            GameVersion::Poe2 => tr(model.locale, "PoE 2 リーグ", "PoE 2 Leagues"),
        };
        let (challenge, permanent, private) = partition_leagues(model.available_leagues());
        let before_permanent = !challenge.is_empty() && !permanent.is_empty();
        let before_private =
            (!challenge.is_empty() || !permanent.is_empty()) && !private.is_empty();
        let divider = || {
            div()
                .my_1()
                .mx_1()
                .border_t_1()
                .border_color(rgb(palette.border_strong))
        };
        let make_option = |league| Self::league_option(league, model, cx);
        div()
            .absolute()
            .top_full()
            .left_0()
            .mt(px(7.))
            .w(px(236.))
            .min_w(rems(13.5))
            .flex()
            .flex_col()
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.window_border))
            .rounded_md()
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(heading),
            )
            .child(
                div()
                    .id("league-options")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .px_1()
                    .pb_1()
                    .children(challenge.into_iter().map(&make_option))
                    .when(before_permanent, |list| list.child(divider()))
                    .children(permanent.into_iter().map(&make_option))
                    .when(before_private, |list| list.child(divider()))
                    .children(private.into_iter().map(make_option)),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.panel))
                    .px_1()
                    .py_1()
                    .child(
                        Self::model_button(
                            cx,
                            "refresh-leagues",
                            tr(model.locale, "リーグ更新", "Refresh leagues"),
                            |model| {
                                model.submit(
                                    Job::Leagues(model.market.game),
                                    Message::new("リーグを取得中…", "Fetching leagues…"),
                                );
                            },
                        )
                        .ghost()
                        .tooltip(tr(
                            model.locale,
                            "取引可能なリーグ一覧を更新",
                            "Refresh trade leagues",
                        ))
                        .icon(IconName::RefreshCw)
                        .text_color(rgb(theme::readable_text(palette.highlight, palette.panel)))
                        .disabled(!model.can_submit()),
                    ),
            )
    }

    fn league_option(league: String, model: &Model, cx: &Context<Self>) -> Button {
        let selected = league == model.market.league;
        Button::new(SharedString::from(format!("league-option-{league}")))
            .small()
            .ghost()
            .w_full()
            .accessibility_label(league.clone())
            .tooltip(league.clone())
            .child(div().flex_1().min_w_0().truncate().child(league.clone()))
            .when(selected, |button| {
                button.child(Icon::new(IconName::Check).small())
            })
            .highlight_selected(selected)
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.league_picker_open = false;
                overlay.focus_overlay(window, cx);
                overlay.update_model(cx, |model| {
                    model.select_league(league.clone());
                    model.ensure_major_currency_rate();
                });
            }))
    }

    fn game_switch(model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        segment(cx).flex_nowrap().flex_shrink_0().children(
            [(GameVersion::Poe1, "PoE 1"), (GameVersion::Poe2, "PoE 2")].map(|(game, name)| {
                Button::new(name)
                    .small()
                    .ghost()
                    .label(name)
                    .tooltip(format!(
                        "{} {name}",
                        tr(model.locale, "ゲームを切り替え", "Switch game to")
                    ))
                    .when(model.market.game != game, |button| {
                        button.text_color(rgb(theme::readable_text(
                            palette.secondary,
                            palette.surface,
                        )))
                    })
                    .highlight_selected(model.market.game == game)
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.league_picker_open = false;
                        overlay.update_model(cx, |model| {
                            model.switch_game(game);
                            model.ensure_major_currency_rate();
                        });
                    }))
            }),
        )
    }

    pub(super) fn close(&mut self) {
        self.clear_listing_hover();
        if let Some(native) = self.native {
            drop(self.commands.unbounded_send(Command::HideWindow(native)));
        }
    }

    fn main_tab_buttons(
        &self,
        locale: Locale,
        palette: theme::Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut tabs = div().flex().flex_wrap().min_w_0().items_center().gap_1();
        for MainTab {
            tab,
            id,
            icon,
            ja,
            en,
            tooltip_ja,
            tooltip_en,
        } in MAIN_TABS
        {
            let full_label = tr(locale, ja, en);
            let label = match (compact, locale, tab) {
                (true, Locale::Ja, Tab::Lookup) => "辞書",
                (true, Locale::En, Tab::Exchange) => "Rates",
                (true, Locale::En, Tab::Saved) => "Saved",
                _ => full_label,
            };
            let button = Button::new(id)
                .small()
                .h_8()
                .when(!compact, |button| button.px_2p5().icon(icon))
                .when(compact, |button| button.px_1().h_7())
                .label(label)
                .accessibility_label(full_label)
                .tooltip(tr(locale, tooltip_ja, tooltip_en))
                .on_click(cx.listener(move |overlay, _, window, cx| {
                    overlay.change_tab(tab, window, cx);
                }));
            let selected = self.tab == tab;
            tabs = tabs.child(
                div()
                    .relative()
                    .py_1()
                    .children(
                        self.main_fixture
                            .as_ref()
                            .filter(|_| tab == MAIN_TABS[0].tab)
                            .map(main_fixture::MainLayout::tab_probe),
                    )
                    .border_b_2()
                    .border_color(if selected {
                        cx.theme().button_primary
                    } else {
                        cx.theme().transparent
                    })
                    .child(
                        button
                            .ghost()
                            .selected(selected)
                            .when(selected, |button| {
                                button
                                    .bg(rgb(palette.panel))
                                    .text_color(rgb(theme::category_text(
                                        palette.accent,
                                        palette.panel,
                                    )))
                                    .font_semibold()
                            })
                            .when(!selected, |button| {
                                button.text_color(rgb(theme::readable_text(
                                    palette.secondary,
                                    palette.panel,
                                )))
                            }),
                    ),
            );
        }
        tabs
    }

    pub(super) fn tabs(
        &self,
        locale: Locale,
        palette: theme::Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_3()
            .when(compact, Styled::px_2)
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.panel))
            .on_scroll(
                cx.listener(|overlay, event: &gpui_kit::ScrollEvent, window, cx| {
                    let delta = event.delta.pixel_delta(window.line_height());
                    if let Some(tab) = main_tab_after_scroll(overlay.tab, overlay.return_tab, delta)
                    {
                        cx.stop_propagation();
                        if tab != overlay.tab {
                            overlay.change_tab(tab, window, cx);
                        }
                    }
                }),
            )
            .child(self.main_tab_buttons(locale, palette, compact, cx))
            .child(
                div()
                    .flex_1()
                    .h(px(28.))
                    .cursor_grab()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .children(
                        self.main_fixture
                            .as_ref()
                            .map(main_fixture::MainLayout::price_button_probe),
                    )
                    .child(
                        Self::price_check_button("open-price-check", locale, cx)
                            .when(!compact, |button| button.icon(IconName::Scale).h_7())
                            .when(compact, Styled::px_1p5),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .children(
                        self.main_fixture
                            .as_ref()
                            .map(main_fixture::MainLayout::settings_probe),
                    )
                    .child(self.settings_button(locale, compact, cx)),
            )
    }

    pub(super) fn price_check_button(
        id: &'static str,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(id)
            .small()
            .primary()
            .font_semibold()
            .label(tr(locale, "価格チェック", "Price Check"))
            .tooltip(tr(
                locale,
                "価格チェックを別ウィンドウで開く",
                "Open Price Check in a separate window",
            ))
            .on_click(cx.listener(|overlay, _, window, cx| overlay.show_appraisal(window, cx)))
    }

    fn settings_button(&self, locale: Locale, compact: bool, cx: &Context<Self>) -> Button {
        let open = self.tab == Tab::Settings;
        let label = if open {
            tr(locale, "戻る", "Back")
        } else {
            tr(locale, "設定", "Settings")
        };
        Button::new("settings")
            .small()
            .ghost()
            .icon(if open {
                IconName::ArrowLeft
            } else {
                IconName::Settings
            })
            .when(!compact, |button| button.label(label).h_7())
            .flex_shrink_0()
            .accessibility_label(label)
            .tooltip(if open {
                tr(
                    locale,
                    "設定を閉じて元の画面に戻る",
                    "Close settings and go back",
                )
            } else {
                label
            })
            .aria_expanded(open)
            .on_click(cx.listener(|overlay, _, window, cx| {
                let tab = if overlay.tab == Tab::Settings {
                    overlay.return_tab
                } else {
                    Tab::Settings
                };
                overlay.change_tab(tab, window, cx);
            }))
    }

    pub fn set_idle_memory(&mut self, usage: Option<MemoryUsage>, cx: &mut Context<Self>) {
        if self.info.idle_memory.map(|usage| usage.to_string())
            != usage.map(|usage| usage.to_string())
        {
            self.info.idle_memory = usage;
            cx.notify();
        }
    }

    pub fn set_visible_memory(&mut self, usage: Option<MemoryUsage>, cx: &mut Context<Self>) {
        if self.visible_memory.map(|usage| usage.to_string())
            != usage.map(|usage| usage.to_string())
        {
            self.visible_memory = usage;
            cx.notify();
        }
    }

    pub(super) fn footer(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let status = model.status.text(locale).to_owned();
        let rate_limited = status.contains("429");
        let warnings = model.warnings.len()
            + model.themes.warnings.len()
            + usize::from(model.settings_warning.is_some())
            + usize::from(model.settings_save_warning.is_some())
            + usize::from(model.selected_theme_id() != model.settings.theme_id)
            + usize::from(model.unavailable_font_family().is_some());
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .min_h(rems(1.75))
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                Icon::new(if rate_limited {
                    IconName::TriangleAlert
                } else if model.busy {
                    IconName::Clock
                } else {
                    IconName::Info
                })
                .small(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(rate_limited, |row| row.text_color(cx.theme().warning))
                    .child(status.clone())
                    .id("status-message")
                    .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx)),
            )
            .when(rate_limited, |row| {
                row.child(badge("429", cx.theme().warning))
            })
            .when(warnings > 0, |row| {
                row.child(badge(
                    format!("{} {warnings}", tr(locale, "警告", "Warnings")),
                    cx.theme().warning,
                ))
            })
            .children(
                model
                    .available_release()
                    .map(|release| Self::release_button("footer-release", release, locale, cx)),
            )
    }
}

fn toolbar_major_rate(model: &Model, palette: theme::Palette) -> Option<impl IntoElement> {
    let price = model.major_currency_rate()?;
    let game = model.market.game;
    let locale = model.locale;
    let (_, divine) = major_currency_names(game, MajorCurrency::Divine);
    let (_, base) = major_currency_names(game, MajorCurrency::Base);
    let label = |text| {
        div()
            .text_xs()
            .text_color(rgb(theme::readable_text(
                palette.secondary,
                palette.surface,
            )))
            .child(text)
    };
    let price_for_tooltip = price.clone();
    Some(
        div()
            .id("toolbar-major-rate")
            .flex()
            .items_center()
            .gap_1()
            .whitespace_nowrap()
            .flex_shrink_0()
            .child(label("1"))
            .child(currency_icon_sized(
                model,
                game,
                divine,
                price.icon_url.as_deref(),
                16.,
            ))
            .child(label("="))
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(rgb(theme::category_text(
                        palette.categories().currency,
                        palette.surface,
                    )))
                    .child(toolbar_rate_number(price.base_amount)),
            )
            .child(currency_icon_sized(model, game, base, None, 16.))
            .tooltip(move |window, cx| {
                Tooltip::new(toolbar_rate_tooltip(game, locale, &price_for_tooltip))
                    .build(window, cx)
            }),
    )
}

fn toolbar_rate_number(value: f64) -> String {
    if value >= 10.0 {
        format!("{:.0}", value.round())
    } else {
        currency_number(value)
    }
}

fn toolbar_rate_tooltip(game: GameVersion, locale: Locale, price: &ReferencePrice) -> String {
    let (divine_ja, divine_en) = major_currency_names(game, MajorCurrency::Divine);
    let (base_ja, base_en) = major_currency_names(game, MajorCurrency::Base);
    let divine = tr(locale, divine_ja, divine_en);
    let base = tr(locale, base_ja, base_en);
    let amount = currency_number(price.base_amount);
    let source = reference_source_label(price.source, locale);
    let mut tooltip = format!("1 {divine} = {amount} {base}\n{source}");
    if let Some(freshness) = Freshness::for_price(price, locale) {
        tooltip.push_str(" · ");
        tooltip.push_str(&freshness.label);
    }
    tooltip
}

fn is_permanent_league(name: &str) -> bool {
    let mut tokens = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .peekable();
    tokens.peek().is_some()
        && tokens.all(|token| {
            token.eq_ignore_ascii_case("standard")
                || token.eq_ignore_ascii_case("hardcore")
                || token.eq_ignore_ascii_case("hc")
                || token.eq_ignore_ascii_case("ruthless")
        })
}

pub(super) fn partition_leagues(leagues: Vec<String>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut challenge = Vec::new();
    let mut permanent = Vec::new();
    let mut private = Vec::new();
    for league in leagues {
        if is_private_league(&league) {
            private.push(league);
        } else if is_permanent_league(&league) {
            permanent.push(league);
        } else {
            challenge.push(league);
        }
    }
    (challenge, permanent, private)
}

fn close_button_label(
    locale: Locale,
    surface: Surface,
    tray_ready: bool,
    behavior: CloseBehavior,
) -> &'static str {
    if surface != Surface::Main {
        tr(locale, "ウィンドウを閉じる", "Close window")
    } else if behavior.closes_to_tray(tray_ready) {
        tr(locale, "トレイへ閉じる", "Close to tray")
    } else {
        tr(locale, "Faustx を終了", "Quit Faustx")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::ReferenceSource;

    #[test]
    fn close_behavior_only_uses_a_ready_tray_when_configured() {
        assert!(CloseBehavior::Tray.closes_to_tray(true));
        assert!(!CloseBehavior::Tray.closes_to_tray(false));
        assert!(!CloseBehavior::Quit.closes_to_tray(true));
        assert!(!CloseBehavior::Quit.closes_to_tray(false));
    }

    #[test]
    fn close_button_label_matches_the_action_in_both_locales() {
        for (locale, tray, quit, close) in [
            (
                Locale::Ja,
                "トレイへ閉じる",
                "Faustx を終了",
                "ウィンドウを閉じる",
            ),
            (Locale::En, "Close to tray", "Quit Faustx", "Close window"),
        ] {
            for (behavior, ready, main_label) in [
                (CloseBehavior::Tray, true, tray),
                (CloseBehavior::Tray, false, quit),
                (CloseBehavior::Quit, true, quit),
                (CloseBehavior::Quit, false, quit),
            ] {
                assert_eq!(
                    close_button_label(locale, Surface::Main, ready, behavior),
                    main_label
                );
                assert_eq!(
                    close_button_label(locale, Surface::Price, ready, behavior),
                    close
                );
            }
        }
    }

    #[test]
    fn toolbar_rate_numbers_round_large_rates_and_keep_small_decimals() {
        for (value, expected) in [
            (492.3, "492"),
            (164.5, "165"),
            (10.4, "10"),
            (9.75, "9.75"),
            (8.5, "8.5"),
            (1.254, "1.25"),
        ] {
            assert_eq!(toolbar_rate_number(value), expected);
        }
    }

    #[test]
    fn toolbar_rate_tooltip_localizes_both_markets_and_shows_source_and_freshness() {
        let price = ReferencePrice {
            name: "Divine Orb".into(),
            source: ReferenceSource::OfficialExchange,
            base_amount: 492.3,
            base_currency: String::new(),
            divine_amount: Some(1.),
            change_7d_percent: None,
            trend_currency: None,
            listing_count: None,
            icon_url: None,
            fetched_at_unix_secs: None,
            sparkline_7d: Vec::new(),
            related: Vec::new(),
        };
        for (game, locale, expected) in [
            (
                GameVersion::Poe1,
                Locale::Ja,
                "1 神のオーブ = 492.3 カオスオーブ\n公式 Exchange",
            ),
            (
                GameVersion::Poe1,
                Locale::En,
                "1 Divine Orb = 492.3 Chaos Orb\nOfficial Exchange",
            ),
            (
                GameVersion::Poe2,
                Locale::Ja,
                "1 神のオーブ = 492.3 高貴なオーブ\n公式 Exchange",
            ),
            (
                GameVersion::Poe2,
                Locale::En,
                "1 Divine Orb = 492.3 Exalted Orb\nOfficial Exchange",
            ),
        ] {
            assert_eq!(toolbar_rate_tooltip(game, locale, &price), expected);
        }
        let recent_price = ReferencePrice {
            source: ReferenceSource::PoeNinja,
            fetched_at_unix_secs: Some(u64::MAX),
            ..price
        };
        assert!(
            toolbar_rate_tooltip(GameVersion::Poe2, Locale::En, &recent_price)
                .ends_with("\npoe.ninja · Just now")
        );
        assert!(
            toolbar_rate_tooltip(GameVersion::Poe2, Locale::Ja, &recent_price)
                .ends_with("\npoe.ninja · たった今")
        );
    }
}
