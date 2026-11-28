mod exchange;
mod history;
mod preferences;
mod price;
mod saved;
pub(crate) mod toast;
mod workflow;

use faustx_data::{Catalog, GameVersion, Locale, LookupHit, LookupKind, LookupRequest};
use faustx_win32::{Command, MemoryUsage, OverlayWindow};
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    App, AppContext, Context, Div, ElementId, Entity, EntityInputHandler, FocusHandle, Focusable,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowControlArea,
    assets::IconName,
    base::{Disableable, InteractiveElementExt, Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState, TextareaState},
        scroll::ScrollableElement,
        theme::ActiveTheme,
    },
    deferred, div, point,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::memory_label,
    model::{Message, Model},
    theme,
    worker::{Job, Search},
};

trait SelectionButton {
    fn highlight_selected(self, selected: bool) -> Self;
}

impl SelectionButton for Button {
    fn highlight_selected(self, selected: bool) -> Self {
        if selected {
            self.primary().selected(true)
        } else {
            self
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Tab {
    Price,
    Lookup,
    Saved,
    Exchange,
    Whispers,
    Settings,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ExchangeView {
    Trend,
    Conversion,
    Bulk,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PriceView {
    Appraisal,
    Comparison,
    History,
}

#[derive(Clone, Copy)]
enum Field {
    Lookup,
    From,
    To,
    Amount,
    FolderTitle,
    BookmarkFilter,
    BookmarkTitle,
    BookmarkTags,
    BookmarkNote,
    BookmarkTarget,
    RateCurrency,
    RateAmount,
    RateNote,
    ClientLogPath,
    Hotkey,
    ModBound,
    BulkText,
}

const SINGLE_LINE_FIELDS: usize = Field::BulkText as usize;
const FIELDS: usize = SINGLE_LINE_FIELDS + 1;
const CONVERSION_FIELDS: [Field; 3] = [Field::From, Field::To, Field::Amount];

pub struct OverlayInfo {
    pub tray_ready: bool,
    pub game: Option<GameVersion>,
    pub idle_memory: Option<MemoryUsage>,
}

pub struct Overlay {
    inputs: [Entity<InputState>; SINGLE_LINE_FIELDS],
    bulk_input: Entity<TextareaState>,
    values: [SharedString; FIELDS],
    preedit: [Option<String>; FIELDS],
    original_fields: [SharedString; saved::EDIT_FIELDS.len()],
    edit_folder: Option<String>,
    confirming_folder: Option<String>,
    trend_currency: Option<String>,
    model: Entity<Model>,
    native: Option<OverlayWindow>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    commands: UnboundedSender<Command>,
    info: OverlayInfo,
    tab: Tab,
    league_picker_open: bool,
    pinned: bool,
    price_view: PriceView,
    grouped_prices: bool,
    mod_editor: Option<price::ModEditor>,
    client_log_candidates: Option<Vec<workflow::ClientLogCandidate>>,
    lookup_kind: Option<LookupKind>,
    exchange_view: ExchangeView,
    return_tab: Tab,
    visible_memory: Option<MemoryUsage>,
    _subscriptions: Vec<Subscription>,
}

impl Overlay {
    pub fn new(
        info: OverlayInfo,
        model: Entity<Model>,
        commands: UnboundedSender<Command>,
        native: Option<OverlayWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        model.update(cx, |model, _| model.editing_bookmark = None);
        let log_path = SharedString::from(model.read(cx).workflow.log_path.clone());
        let inputs = [
            "Headhunter, maximum Life, カオスオーブ…",
            "Divine Orb / 神のオーブ",
            "Chaos Orb / カオスオーブ",
            "1.5",
            "",
            "",
            "",
            "",
            "",
            "",
            "Divine Orb / 神のオーブ",
            "",
            "",
            r"C:\…\logs\Client.txt",
            "Ctrl+Alt+D",
            "",
        ]
        .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        inputs[Field::ClientLogPath as usize].update(cx, |state, cx| {
            state.set_value(log_path.clone(), window, cx);
        });
        let bulk_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder("Chaos Orb 20\n神のオーブ × 2")
        });
        let mut subscriptions =
            vec![cx.observe_in(&model, window, |overlay, model, window, cx| {
                overlay.model_changed(&model, window, cx);
            })];
        if let Some(native) = native {
            let mut was_active = window.is_window_active();
            subscriptions.push(
                cx.observe_window_activation(window, move |overlay, window, _| {
                    let active = window.is_window_active();
                    if was_active && !active && !overlay.pinned {
                        drop(
                            overlay
                                .commands
                                .unbounded_send(Command::OverlayBlurred(native)),
                        );
                    }
                    was_active = active;
                }),
            );
        }
        for (index, input) in inputs.iter().enumerate() {
            subscriptions.push(
                cx.observe_in(input, window, move |overlay, input, window, cx| {
                    let value = input.read(cx).value();
                    let marked = input.update(cx, |state, cx| state.marked_text_range(window, cx));
                    overlay.input_changed(index, value, marked, cx);
                }),
            );
        }
        subscriptions.push(
            cx.observe_in(&bulk_input, window, |overlay, input, window, cx| {
                let value = input.read(cx).value();
                let marked = input.update(cx, |state, cx| state.marked_text_range(window, cx));
                overlay.input_changed(Field::BulkText as usize, value, marked, cx);
            }),
        );
        let mut values: [SharedString; FIELDS] = Default::default();
        values[Field::ClientLogPath as usize] = log_path;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            inputs,
            bulk_input,
            values,
            preedit: Default::default(),
            original_fields: Default::default(),
            edit_folder: None,
            confirming_folder: None,
            trend_currency: None,
            model,
            native,
            focus,
            scroll: ScrollHandle::new(),
            commands,
            info,
            tab: Tab::Price,
            league_picker_open: false,
            pinned: false,
            price_view: PriceView::Appraisal,
            grouped_prices: true,
            mod_editor: None,
            client_log_candidates: None,
            lookup_kind: None,
            exchange_view: ExchangeView::Trend,
            return_tab: Tab::Price,
            visible_memory: None,
            _subscriptions: subscriptions,
        }
    }

    fn model_changed(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .mod_editor
            .is_some_and(|editor| editor.revision != model.read(cx).item_revision)
        {
            self.focus_overlay(window, cx);
        }
        cx.notify();
    }

    fn input_changed(
        &mut self,
        index: usize,
        value: SharedString,
        marked: Option<std::ops::Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let preedit = marked.map(|range| {
            let units: Vec<_> = value
                .encode_utf16()
                .skip(range.start)
                .take(range.len())
                .collect();
            String::from_utf16_lossy(&units)
        });
        if self.values[index] != value || self.preedit[index] != preedit {
            self.values[index] = value;
            self.preedit[index] = preedit;
            if CONVERSION_FIELDS
                .iter()
                .any(|field| *field as usize == index)
            {
                self.update_model(cx, Model::clear_conversion);
            }
            if index == Field::ClientLogPath as usize && self.preedit[index].is_none() {
                let path = self.value(Field::ClientLogPath);
                self.update_model(cx, |model| path.clone_into(&mut model.workflow.log_path));
            }
            cx.notify();
        }
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs[field as usize]
    }

    fn value(&self, field: Field) -> &str {
        &self.values[field as usize]
    }

    fn is_composing(&self, field: Field) -> bool {
        self.preedit[field as usize].is_some()
    }

    fn focus_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mod_editor = None;
        self.focus.focus(window, cx);
        for (input, preedit) in self.inputs.iter().zip(&mut self.preedit) {
            if preedit.take().is_some() {
                input.update(cx, |state, cx| state.unmark_text(window, cx));
            }
        }
        if self.preedit[Field::BulkText as usize].take().is_some() {
            self.bulk_input
                .update(cx, |state, cx| state.unmark_text(window, cx));
        }
    }

    fn change_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_overlay(window, cx);
        if tab == Tab::Whispers && self.model.read(cx).data_dir.is_some() {
            self.client_log_candidates = Some(workflow::client_log_candidates());
        }
        if tab != Tab::Settings {
            self.return_tab = tab;
        }
        self.tab = tab;
        self.league_picker_open = false;
        self.scroll_to_top();
        self.confirming_folder = None;
        cx.notify();
    }

    fn show_appraisal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.price_view = PriceView::Appraisal;
        self.change_tab(Tab::Price, window, cx);
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn refresh_appraisal(
        &mut self,
        game: Option<GameVersion>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.info.game = game;
        self.show_appraisal(window, cx);
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn replay_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        search: Search,
        model: &Model,
    ) -> Button {
        Button::new(id)
            .small()
            .label(tr(model.locale, "検索", "Search"))
            .disabled(!model.can_submit())
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.update_model(cx, |model| model.replay_search(search.clone()));
                overlay.show_appraisal(window, cx);
            }))
    }

    fn update_model(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Model)) {
        let palette = self.model.update(cx, |model, cx| {
            let before = model.themes.palette(model.selected_theme_id());
            action(model);
            model.persist_settings();
            let after = model.themes.palette(model.selected_theme_id());
            cx.notify();
            (before != after).then_some(after)
        });
        if let Some(palette) = palette {
            theme::apply(palette, cx);
            if let Some(native) = self.native {
                native.apply_frame_appearance(palette.window_border);
            }
        }
    }

    pub fn set_visible_memory(&mut self, usage: Option<MemoryUsage>, cx: &mut Context<Self>) {
        self.visible_memory = usage;
        cx.notify();
    }

    fn model_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: impl Fn(&mut Model) + 'static,
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.update_model(cx, &action);
            }))
    }

    fn toolbar(&self, model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let pin_label = if self.pinned {
            tr(locale, "ピン留めを解除", "Unpin overlay")
        } else {
            tr(locale, "オーバーレイをピン留め", "Pin overlay")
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
            .border_color(cx.theme().border)
            .child(
                drag()
                    .font_semibold()
                    .px_1()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|overlay, _, window, cx| overlay.focus.focus(window, cx)),
                    )
                    .child("Faustx"),
            )
            .child(Self::game_switch(model, palette, cx))
            .child(drag().flex_1().min_w(px(8.)))
            .child(self.league_trigger(model, palette, cx))
            .child(
                Button::new("pin-overlay")
                    .small()
                    .ghost()
                    .label(tr(locale, "ピン", "Pin"))
                    .tooltip(pin_label)
                    .accessibility_label(pin_label)
                    .highlight_selected(self.pinned)
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.pinned = !overlay.pinned;
                        cx.notify();
                    })),
            )
            .child(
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
            .child(
                Button::new("close")
                    .accessibility_label(tr(locale, "閉じる", "Close"))
                    .small()
                    .ghost()
                    .label("×")
                    .on_click(cx.listener(|overlay, _, _, _| overlay.close())),
            )
            .when(!self.info.tray_ready, |bar| {
                bar.child(
                    Button::new("quit")
                        .small()
                        .label(tr(locale, "終了", "Quit"))
                        .on_click(cx.listener(|overlay, _, _, _| {
                            drop(overlay.commands.unbounded_send(Command::Quit));
                        })),
                )
            })
    }

    fn league_trigger(&self, model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let open = self.league_picker_open;
        div()
            .relative()
            .min_w_0()
            .child(
                Button::new("league-picker")
                    .small()
                    .ghost()
                    .accessibility_label(tr(model.locale, "リーグを選択", "Select league"))
                    .when(!open, |button| button.tooltip(model.market.league.clone()))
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
        let (challenge, permanent) = partition_leagues(model.available_leagues());
        let has_divider = !challenge.is_empty() && !permanent.is_empty();
        let make_option = |league: String| {
            let selected = league == model.market.league;
            Button::new(SharedString::from(format!("league-option-{league}")))
                .small()
                .ghost()
                .w_full()
                .accessibility_label(league.clone())
                .child(div().flex_1().min_w_0().truncate().child(league.clone()))
                .when(selected, |button| button.child("✓"))
                .highlight_selected(selected)
                .on_click(cx.listener(move |overlay, _, window, cx| {
                    overlay.league_picker_open = false;
                    overlay.focus_overlay(window, cx);
                    overlay.update_model(cx, |model| model.select_league(league.clone()));
                }))
        };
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
                    .when(has_divider, |list| {
                        list.child(
                            div()
                                .my_1()
                                .mx_1()
                                .border_t_1()
                                .border_color(rgb(palette.border_strong)),
                        )
                    })
                    .children(permanent.into_iter().map(make_option)),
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
                        .child("↻")
                        .text_color(rgb(theme::readable_text(palette.highlight, palette.panel)))
                        .disabled(!model.can_submit()),
                    ),
            )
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

    fn close(&self) {
        drop(self.commands.unbounded_send(Command::Hide));
    }

    fn tabs(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border);
        for (tab, id, label) in [
            (
                Tab::Price,
                "price-tab",
                tr(locale, "プライスチェック", "Price check"),
            ),
            (
                Tab::Lookup,
                "lookup-tab",
                tr(locale, "辞書検索", "Dictionary"),
            ),
            (
                Tab::Saved,
                "saved-tab",
                tr(locale, "保存トレード", "Saved trades"),
            ),
            (
                Tab::Exchange,
                "exchange-tab",
                tr(locale, "相場・査定", "Exchange & appraisal"),
            ),
            (
                Tab::Whispers,
                "whispers-tab",
                tr(locale, "ウィスパー", "Whispers"),
            ),
        ] {
            let button = Button::new(id).small().label(label).on_click(cx.listener(
                move |overlay, _, window, cx| {
                    overlay.change_tab(tab, window, cx);
                },
            ));
            let selected = self.tab == tab;
            tabs = tabs.child(
                div()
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
                                    palette.canvas,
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

    fn footer(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let shortcut =
            model
                .active_hotkey
                .as_deref()
                .unwrap_or(tr(locale, "未登録", "Unregistered"));
        let memory = self.visible_memory.map_or_else(
            || "WS —".to_owned(),
            |usage| format!("WS {} MB", usage.working_set_bytes / 1_000_000),
        );
        let status = model.status.text(locale);
        let rate_limited = status.contains("429");
        let warnings = model.warnings.len()
            + model.themes.warnings.len()
            + usize::from(model.settings_warning.is_some())
            + usize::from(model.settings_save_warning.is_some())
            + usize::from(model.selected_theme_id() != model.settings.theme_id);
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(25.))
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
                    .child(status.to_owned()),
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
            .child(
                div()
                    .flex_shrink_0()
                    .child(format!("{shortcut}  ·  {memory}")),
            )
    }

    fn lookup_filters(&self, locale: Locale, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .children(
                [
                    (None, "all", tr(locale, "すべて", "All")),
                    (
                        Some(LookupKind::Item),
                        "item",
                        tr(locale, "アイテム", "Items"),
                    ),
                    (Some(LookupKind::Stat), "stat", "Mod"),
                    (
                        Some(LookupKind::Currency),
                        "currency",
                        tr(locale, "通貨", "Currencies"),
                    ),
                ]
                .map(|(kind, id, label)| {
                    Button::new(id)
                        .small()
                        .ghost()
                        .label(label)
                        .highlight_selected(self.lookup_kind == kind)
                        .on_click(cx.listener(move |overlay, _, window, cx| {
                            overlay.focus_overlay(window, cx);
                            overlay.lookup_kind = kind;
                            overlay.scroll_to_top();
                            cx.notify();
                        }))
                }),
            )
            .child(div().flex_1())
            .child(
                Button::new("dictionary-settings")
                    .small()
                    .ghost()
                    .label(tr(locale, "辞書同期…", "Dictionary sync…"))
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.change_tab(Tab::Settings, window, cx);
                    })),
            )
    }

    fn lookup_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::Lookup);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Input::new(self.input(Field::Lookup))
                    .small()
                    .bg(cx.theme().secondary)
                    .aria_label(tr(
                        locale,
                        "日英辞書を検索",
                        "Search English/Japanese dictionary",
                    )),
            )
            .child(self.lookup_filters(locale, cx));
        if let Some((catalog, index)) = &model.dictionary {
            let hits = index.lookup(&LookupRequest {
                query: query.to_string(),
                game: Some(model.market.game),
                kind: self.lookup_kind,
                limit: Some(40),
            });
            if hits.is_empty() {
                let empty = if query.trim().is_empty() {
                    tr(
                        locale,
                        "アイテム名・Mod・通貨名を入力してください。",
                        "Enter an item, modifier or currency name.",
                    )
                } else {
                    tr(locale, "一致する項目がありません。", "No matches.")
                };
                panel = panel.child(hint(cx, empty));
            }
            panel = panel.children(hits.into_iter().enumerate().map(|(index, hit)| {
                let row = lookup_row(catalog, &hit, locale, cx);
                let search_hit = hit.clone();
                let disabled = !model.can_submit() || self.is_composing(Field::Lookup);
                row.child(
                    Button::new(("lookup-search", index))
                        .small()
                        .label(tr(locale, "検索", "Search"))
                        .disabled(disabled)
                        .on_click(cx.listener(move |overlay, _, window, cx| {
                            overlay
                                .update_model(cx, |model| model.search_lookup(search_hit.clone()));
                            overlay.show_appraisal(window, cx);
                        })),
                )
                .child(
                    Self::model_button(
                        cx,
                        ("lookup-save", index),
                        tr(locale, "保存", "Save"),
                        move |model| model.save_lookup(hit.clone()),
                    )
                    .disabled(disabled),
                )
            }));
        }
        panel
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let palette = model.themes.palette(model.selected_theme_id());
        let (scroll_id, content) = match self.tab {
            Tab::Price => ("price-content", self.price_panel(model, palette, cx)),
            Tab::Lookup => ("lookup-content", self.lookup_panel(model, cx)),
            Tab::Saved => ("saved-content", self.saved_panel(model, cx)),
            Tab::Exchange => ("exchange-content", self.exchange_panel(model, cx)),
            Tab::Whispers => ("whispers-content", self.whisper_panel(model, cx)),
            Tab::Settings => ("settings-content", self.settings_panel(model, cx)),
        };
        let scroll = &self.scroll;
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|overlay, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && overlay.league_picker_open {
                    overlay.league_picker_open = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let composing = overlay.preedit.iter().any(Option::is_some);
                if event.keystroke.key == "escape"
                    && !composing
                    && !overlay
                        .bulk_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    && !overlay
                        .inputs
                        .iter()
                        .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
                {
                    if overlay.tab == Tab::Settings {
                        overlay.change_tab(overlay.return_tab, window, cx);
                    } else {
                        overlay.close();
                    }
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(palette.window_border))
            .bg(cx.theme().title_bar)
            .text_color(cx.theme().foreground)
            .font_family("Yu Gothic UI")
            .text_sm()
            .child(self.toolbar(model, palette, cx))
            .child(self.tabs(model.locale, palette, cx))
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .bg(cx.theme().background)
                    .relative()
                    .child(
                        div()
                            .id(scroll_id)
                            .size_full()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .lock_scroll_axis()
                            .child(div().w_full().px_3().pr_4().py_2().child(content)),
                    )
                    .vertical_scrollbar(scroll),
            )
            .child(self.footer(model, cx))
            .when(self.league_picker_open, |root| {
                root.child(
                    deferred(div().absolute().inset_0().occlude().on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|overlay, _, _, cx| {
                            overlay.league_picker_open = false;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ))
                    .with_priority(1),
                )
            })
    }
}

fn lookup_row(catalog: &Catalog, hit: &LookupHit, locale: Locale, cx: &App) -> Div {
    let (kind, detail) = match hit.kind {
        LookupKind::Item => (
            tr(locale, "アイテム", "Item"),
            catalog
                .items
                .iter()
                .find(|entry| entry.game == hit.game && entry.id == hit.id)
                .map(|entry| entry.category.as_str()),
        ),
        LookupKind::Stat => (
            tr(locale, "Mod", "Mod"),
            hit.id.split_once('.').map(|(kind, _)| kind),
        ),
        LookupKind::Currency => (tr(locale, "通貨", "Currency"), Some(hit.id.as_str())),
    };
    let ja = if hit.text.ja.is_empty() {
        "—"
    } else {
        &hit.text.ja
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w(px(64.))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_semibold()
                .child(ja.to_owned()),
        )
        .child(div().flex_1().min_w_0().child(hit.text.en.clone()))
        .child(
            div()
                .w(px(72.))
                .flex_shrink_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(preview(detail.unwrap_or(""), 16)),
        )
}

fn heading(text: impl Into<SharedString>) -> Div {
    div().text_base().font_semibold().child(text.into())
}

fn hint(cx: &App, text: impl Into<SharedString>) -> Div {
    div()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .bg(color.opacity(0.12))
        .text_color(color)
        .text_xs()
        .child(text.into())
}

fn tr(locale: Locale, ja: &'static str, en: &'static str) -> &'static str {
    match locale {
        Locale::Ja => ja,
        Locale::En => en,
    }
}

fn game_label(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "PoE 1",
        GameVersion::Poe2 => "PoE 2",
    }
}

fn localized_memory(usage: Option<MemoryUsage>, locale: Locale) -> String {
    if usage.is_some() {
        memory_label(usage)
    } else {
        tr(locale, "計測できませんでした", "Unavailable").to_owned()
    }
}

fn preview(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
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

fn partition_leagues(leagues: Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut challenge = Vec::new();
    let mut permanent = Vec::new();
    for league in leagues {
        if is_permanent_league(&league) {
            permanent.push(league);
        } else {
            challenge.push(league);
        }
    }
    (challenge, permanent)
}

#[cfg(test)]
mod tests {
    use super::partition_leagues;

    #[test]
    fn separates_challenge_and_permanent_leagues() {
        let (challenge, permanent) = partition_leagues(vec![
            "Standard".into(),
            "Hardcore".into(),
            "Mirage".into(),
            "Hardcore Mirage".into(),
            "Ruthless".into(),
            "HC Ruthless".into(),
            "Ruthless Mirage".into(),
            "Dawn of the Hunt".into(),
            "HC Dawn of the Hunt".into(),
        ]);
        assert_eq!(
            challenge,
            vec![
                "Mirage",
                "Hardcore Mirage",
                "Ruthless Mirage",
                "Dawn of the Hunt",
                "HC Dawn of the Hunt",
            ]
        );
        assert_eq!(
            permanent,
            vec!["Standard", "Hardcore", "Ruthless", "HC Ruthless"]
        );
    }
}
