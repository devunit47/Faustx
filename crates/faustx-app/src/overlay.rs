mod exchange;
mod history;
mod price;
mod saved;
mod workflow;

use faustx_data::{Catalog, GameVersion, Locale, LookupHit, LookupKind, LookupRequest};
use faustx_win32::{Command, MemoryUsage};
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    AppContext, Context, Div, ElementId, Entity, EntityInputHandler, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowControlArea,
    base::{Disableable, InteractiveElementExt, Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState, TextareaState},
        scroll::ScrollableElement,
    },
    div, point,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::memory_label,
    model::{Message, Model},
    worker::{Job, Search},
};

const INK: u32 = 0x0013_2432;
const SECONDARY: u32 = 0x0047_5d6f;
const LINE: u32 = 0x00d2_dee7;
const SURFACE: u32 = 0x00f4_f7fb;
const PAPER: u32 = 0x00ff_ffff;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Tab {
    Price,
    Lookup,
    Saved,
    Exchange,
    Workflow,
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
    BulkText,
}

const SINGLE_LINE_FIELDS: usize = Field::BulkText as usize;
const FIELDS: usize = SINGLE_LINE_FIELDS + 1;
const CONVERSION_FIELDS: [Field; 3] = [Field::From, Field::To, Field::Amount];

pub struct OverlayInfo {
    pub hotkey: Option<&'static str>,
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
    focus: FocusHandle,
    scroll: ScrollHandle,
    league_scroll: ScrollHandle,
    commands: UnboundedSender<Command>,
    info: OverlayInfo,
    tab: Tab,
    workflow_tab: workflow::WorkflowTab,
    league_picker_open: bool,
    visible_memory: Option<MemoryUsage>,
    _subscriptions: Vec<Subscription>,
}

impl Overlay {
    pub fn new(
        info: OverlayInfo,
        model: Entity<Model>,
        commands: UnboundedSender<Command>,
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
        let mut subscriptions = vec![cx.observe(&model, |_, _, cx| cx.notify())];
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
            focus,
            scroll: ScrollHandle::new(),
            league_scroll: ScrollHandle::new(),
            commands,
            info,
            tab: Tab::Price,
            workflow_tab: workflow::WorkflowTab::Whispers,
            league_picker_open: false,
            visible_memory: None,
            _subscriptions: subscriptions,
        }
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
        self.league_picker_open = false;
        self.tab = tab;
        self.scroll_to_top();
        self.confirming_folder = None;
        cx.notify();
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn open_league_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_overlay(window, cx);
        if !self.league_picker_open {
            self.league_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.league_picker_open = true;
        cx.notify();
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
                overlay.change_tab(Tab::Price, window, cx);
            }))
    }

    fn update_model(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Model)) {
        self.model.update(cx, |model, cx| {
            action(model);
            cx.notify();
        });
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

    fn toolbar(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_4()
            .pt_3();
        header = header.child(
            div()
                .mr_1()
                .font_semibold()
                .text_base()
                .cursor_grab()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|overlay, _, window, cx| overlay.focus.focus(window, cx)),
                )
                .child("Faustx"),
        );
        for (game, name) in [(GameVersion::Poe1, "PoE 1"), (GameVersion::Poe2, "PoE 2")] {
            header = header.child(
                Button::new(name)
                    .small()
                    .label(name)
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.league_picker_open = false;
                        overlay.update_model(cx, |model| model.switch_game(game));
                    }))
                    .selected(model.market.game == game),
            );
        }
        for (locale, name) in [(Locale::Ja, "日本語"), (Locale::En, "English")] {
            header = header.child(
                Self::model_button(cx, name, name, move |model| {
                    if model.locale != locale {
                        model.locale = locale;
                        model.clear_prices();
                    }
                })
                .selected(model.locale == locale),
            );
        }
        header
            .child(
                Button::new("league")
                    .small()
                    .label(format!("{} ▾", preview(&model.market.league, 20)))
                    .selected(self.league_picker_open)
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        if overlay.league_picker_open {
                            overlay.league_picker_open = false;
                            cx.notify();
                        } else {
                            overlay.open_league_picker(window, cx);
                        }
                    })),
            )
            .child(
                Button::new("refresh-leagues")
                    .small()
                    .label(tr(locale, "リーグ更新", "Refresh leagues"))
                    .disabled(!model.can_submit())
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.open_league_picker(window, cx);
                        overlay.update_model(cx, |model| {
                            model.submit(
                                Job::Leagues(model.market.game),
                                Message::new("リーグを取得中…", "Fetching leagues…"),
                            );
                        });
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(28.))
                    .cursor_grab()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                Button::new("close")
                    .small()
                    .label(tr(locale, "閉じる", "Close"))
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

    fn close(&self) {
        let command = if self.info.tray_ready || self.info.hotkey.is_some() {
            Command::Hide
        } else {
            Command::Quit
        };
        drop(self.commands.unbounded_send(command));
    }

    fn league_picker(model: &Model, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(heading(tr(model.locale, "リーグを選択", "Select a league")))
            .children(model.available_leagues().into_iter().map(|league| {
                let selected = league == model.market.league;
                let button = Button::new(SharedString::from(format!("league-option-{league}")))
                    .small()
                    .label(league.clone())
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.league_picker_open = false;
                        overlay.update_model(cx, |model| model.select_league(league.clone()));
                    }));
                if selected { button.primary() } else { button }
            }))
    }

    fn tabs(&self, locale: Locale, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE));
        for (tab, id, label) in [
            (
                Tab::Price,
                "price-tab",
                tr(locale, "プライスチェック", "Price check"),
            ),
            (
                Tab::Lookup,
                "lookup-tab",
                tr(locale, "英日クロス検索", "EN/JA lookup"),
            ),
            (
                Tab::Saved,
                "saved-tab",
                tr(locale, "保存トレード", "Saved trades"),
            ),
            (
                Tab::Exchange,
                "exchange-tab",
                tr(locale, "Currency Exchange 相場", "Currency Exchange"),
            ),
            (
                Tab::Workflow,
                "workflow-tab",
                tr(locale, "トレード支援", "Workflow"),
            ),
        ] {
            let button = Button::new(id).small().label(label).on_click(cx.listener(
                move |overlay, _, window, cx| {
                    overlay.change_tab(tab, window, cx);
                },
            ));
            tabs = tabs.child(if self.tab == tab {
                button.primary()
            } else {
                button.ghost()
            });
        }
        tabs.child(
            div()
                .flex_1()
                .h(px(28.))
                .cursor_grab()
                .window_control_area(WindowControlArea::Drag),
        )
    }

    fn footer(&self, model: &Model) -> Div {
        let locale = model.locale;
        let shortcut = self
            .info
            .hotkey
            .unwrap_or(tr(locale, "未登録", "Unregistered"));
        let game = match self.info.game {
            Some(GameVersion::Poe1) => "PoE 1",
            Some(GameVersion::Poe2) => "PoE 2",
            None => tr(locale, "未検出", "None detected"),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(LINE))
            .text_xs()
            .text_color(rgb(SECONDARY))
            .child(
                div()
                    .text_color(rgb(INK))
                    .font_semibold()
                    .child(preview(model.status.text(locale), 150)),
            )
            .when(!model.warnings.is_empty(), |footer| {
                footer.children(model.warnings.iter().map(|warning| {
                    div()
                        .text_color(rgb(0x0087_3f15))
                        .child(preview(warning, 105))
                }))
            })
            .child(format!(
                "{} {}    {} {}    {} {}",
                tr(locale, "切替", "Toggle"),
                shortcut,
                tr(locale, "直前のゲーム", "Previous game"),
                game,
                tr(locale, "保存トレード", "Saved trades"),
                model
                    .local
                    .saved
                    .folders
                    .iter()
                    .map(|folder| folder.bookmarks.len())
                    .sum::<usize>()
            ))
            .child(format!(
                "{} {}    {} {}",
                tr(locale, "待機時", "Idle"),
                localized_memory(self.info.idle_memory, locale),
                tr(locale, "表示時", "Visible"),
                localized_memory(self.visible_memory, locale)
            ))
    }

    fn lookup_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::Lookup);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(tr(
                        locale,
                        "英語・日本語で検索",
                        "Search in English or Japanese",
                    )))
                    .child(
                        Self::model_button(
                            cx,
                            "sync-catalog",
                            tr(locale, "公式日英辞書を同期", "Sync official dictionary"),
                            |model| {
                                model.submit(
                                    Job::Catalog(model.market.game),
                                    Message::new(
                                        "公式日英辞書を同期中…",
                                        "Syncing official dictionary…",
                                    ),
                                );
                            },
                        )
                        .disabled(!model.can_submit()),
                    ),
            )
            .child(Input::new(self.input(Field::Lookup)));
        if let Some((catalog, index)) = &model.dictionary {
            let hits = index.lookup(&LookupRequest {
                query: query.to_string(),
                game: Some(model.market.game),
                kind: None,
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
                panel = panel.child(hint(empty));
            }
            panel = panel.children(hits.into_iter().enumerate().map(|(index, hit)| {
                let row = lookup_row(catalog, &hit, locale);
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
                            overlay.change_tab(Tab::Price, window, cx);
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
        let (scroll_id, scroll, content) = if self.league_picker_open {
            (
                "league-picker",
                &self.league_scroll,
                Self::league_picker(model, cx),
            )
        } else {
            let (id, content) = match self.tab {
                Tab::Price => ("price-content", Self::price_panel(model, cx)),
                Tab::Lookup => ("lookup-content", self.lookup_panel(model, cx)),
                Tab::Saved => ("saved-content", self.saved_panel(model, cx)),
                Tab::Exchange => ("exchange-content", self.exchange_panel(model, cx)),
                Tab::Workflow => ("workflow-content", self.workflow_panel(model, cx)),
            };
            (id, &self.scroll, content)
        };
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|overlay, event: &KeyDownEvent, window, cx| {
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
                    if overlay.league_picker_open {
                        overlay.league_picker_open = false;
                        cx.notify();
                    } else {
                        overlay.close();
                    }
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(SURFACE))
            .text_color(rgb(INK))
            .font_family("Yu Gothic UI")
            .text_sm()
            .child(self.toolbar(model, cx))
            .child(self.tabs(model.locale, cx))
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .bg(rgb(PAPER))
                    .relative()
                    .child(
                        div()
                            .id(scroll_id)
                            .size_full()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .lock_scroll_axis()
                            .child(div().w_full().px_4().py_3().child(content)),
                    )
                    .vertical_scrollbar(scroll),
            )
            .child(self.footer(model))
    }
}

fn lookup_row(catalog: &Catalog, hit: &LookupHit, locale: Locale) -> Div {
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
        .border_color(rgb(LINE))
        .child(
            div()
                .w(px(64.))
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(SECONDARY))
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
                .text_color(rgb(SECONDARY))
                .child(preview(detail.unwrap_or(""), 16)),
        )
}

fn heading(text: impl Into<SharedString>) -> Div {
    div().text_base().font_semibold().child(text.into())
}

fn hint(text: impl Into<SharedString>) -> Div {
    div().text_color(rgb(SECONDARY)).child(text.into())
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
