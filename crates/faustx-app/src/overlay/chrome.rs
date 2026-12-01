use faustx_data::{GameVersion, Locale};
use faustx_win32::{Command, MemoryUsage};
use gpui_kit::{
    Context, Div, InteractiveElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WindowControlArea,
    assets::IconName,
    base::{Disableable, Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    deferred, div, img,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::{HEADER_ICON, Surface},
    model::{Message, Model},
    settings::{MinimizeBehavior, is_private_league},
    theme,
    worker::Job,
};

use super::{
    MAIN_TABS, MainTab, Overlay, SelectionButton, Tab, badge, game_label, main_fixture,
    main_tab_after_scroll, tr, working_set_mb,
};

impl Overlay {
    pub(super) fn toolbar(
        &self,
        model: &Model,
        palette: theme::Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let is_main = self.info.surface == Surface::Main;
        let close_label = if is_main && self.info.tray_ready {
            tr(locale, "トレイへ閉じる", "Close to tray")
        } else {
            tr(locale, "ウィンドウを閉じる", "Close window")
        };
        let drag = || {
            div()
                .h(px(28.))
                .items_center()
                .flex()
                .cursor_grab()
                .window_control_area(WindowControlArea::Drag)
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(palette.border_strong))
            .bg(rgb(palette.surface))
            .child(
                drag()
                    .font_semibold()
                    .px_1()
                    .gap_1()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|overlay, _, window, cx| overlay.focus.focus(window, cx)),
                    )
                    .child(img(HEADER_ICON).size(px(16.)).flex_shrink_0())
                    .child("Faustx"),
            )
            .child(if self.info.surface == Surface::Price {
                badge(game_label(model.market.game), cx.theme().muted_foreground)
            } else {
                Self::game_switch(model, palette, cx)
            })
            .child(drag().flex_1().min_w(px(8.)))
            .child(self.league_trigger(model, palette, cx))
            .when(is_main, |bar| {
                bar.child(
                    Button::new("settings")
                        .small()
                        .ghost()
                        .icon(IconName::Settings)
                        .tooltip(tr(locale, "設定", "Settings"))
                        .accessibility_label(tr(locale, "設定", "Settings"))
                        .highlight_selected(self.tab == Tab::Settings)
                        .aria_expanded(self.tab == Tab::Settings)
                        .on_click(cx.listener(|overlay, _, window, cx| {
                            let tab = if overlay.tab == Tab::Settings {
                                overlay.return_tab
                            } else {
                                Tab::Settings
                            };
                            overlay.change_tab(tab, window, cx);
                        })),
                )
            })
            .child(self.pin_button(locale, cx))
            .when(is_main, |bar| bar.child(self.minimize_button(model, cx)))
            .child(
                Button::new("close")
                    .accessibility_label(close_label)
                    .small()
                    .ghost()
                    .label("×")
                    .tooltip(close_label)
                    .on_click(cx.listener(|overlay, _, _, _| overlay.close())),
            )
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
            .max_w(px(184.))
            .child(
                Button::new("league-picker")
                    .small()
                    .ghost()
                    .max_w_full()
                    .accessibility_label(tr(model.locale, "リーグを選択", "Select league"))
                    .tooltip(format!(
                        "{} · {}",
                        tr(model.locale, "リーグを選択", "Select league"),
                        model.market.league
                    ))
                    .when(open, |button| {
                        button
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.highlight))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(model.market.league.clone()),
                    )
                    .child(if open { "▴" } else { "▾" })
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
            .right_0()
            .mt(px(7.))
            .w(px(236.))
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
                        .child("↻")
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
            .when(selected, |button| button.child("✓"))
            .highlight_selected(selected)
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.league_picker_open = false;
                overlay.focus_overlay(window, cx);
                overlay.update_model(cx, |model| model.select_league(league.clone()));
            }))
    }

    fn game_switch(model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .children(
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
                                palette.canvas,
                            )))
                        })
                        .highlight_selected(model.market.game == game)
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            overlay.league_picker_open = false;
                            overlay.update_model(cx, |model| model.switch_game(game));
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

    pub(super) fn tabs(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(palette.border_strong))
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
            );
        for MainTab {
            tab,
            id,
            ja,
            en,
            tooltip_ja,
            tooltip_en,
        } in MAIN_TABS
        {
            let label = tr(locale, ja, en);
            let button = Button::new(id)
                .small()
                .label(label)
                .tooltip(tr(locale, tooltip_ja, tooltip_en))
                .on_click(cx.listener(move |overlay, _, window, cx| {
                    overlay.change_tab(tab, window, cx);
                }));
            let selected = self.tab == tab;
            tabs = tabs.child(
                div()
                    .relative()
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
                            .rounded_none()
                            .selected(selected)
                            .when(selected, |button| {
                                button
                                    .bg(rgb(palette.selected))
                                    .text_color(rgb(theme::readable_text(
                                        palette.text,
                                        palette.selected,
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
        tabs.child(
            div()
                .flex_1()
                .h(px(28.))
                .cursor_grab()
                .window_control_area(WindowControlArea::Drag),
        )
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
        // Settings rounds to one decimal place, while the footer truncates to whole MB.
        let displayed = |usage: Option<MemoryUsage>| {
            usage.map(|usage| (usage.to_string(), working_set_mb(usage)))
        };
        if displayed(self.visible_memory) != displayed(usage) {
            self.visible_memory = usage;
            cx.notify();
        }
    }

    pub(super) fn footer(&self, model: &Model, cx: &Context<Self>) -> Div {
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
            .min_h(gpui_kit::rems(25. / 16.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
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
            .when(self.info.surface == Surface::Main, |row| {
                let memory = self.visible_memory.map_or_else(
                    || "WS —".to_owned(),
                    |usage| format!("WS {} MB", working_set_mb(usage)),
                );
                row.child(div().flex_shrink_0().child(memory))
            })
    }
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
