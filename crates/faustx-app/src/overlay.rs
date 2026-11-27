mod exchange;
mod price;

use faustx_data::{Catalog, GameVersion, Locale, LookupHit, LookupKind, LookupRequest};
use faustx_win32::{Command, MemoryUsage};
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    AppContext, Context, Div, ElementId, Entity, EntityInputHandler, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, Styled, Subscription, Window, WindowControlArea,
    base::{Disableable, Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        scroll::ScrollableElement,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::memory_label,
    model::{Message, Model},
    worker::Job,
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
    Exchange,
}

pub struct OverlayInfo {
    pub hotkey: Option<&'static str>,
    pub tray_ready: bool,
    pub game: Option<GameVersion>,
    pub idle_memory: Option<MemoryUsage>,
}

pub struct Overlay {
    inputs: [Entity<InputState>; 4],
    values: [SharedString; 4],
    preedit: [Option<String>; 4],
    model: Entity<Model>,
    focus: FocusHandle,
    commands: UnboundedSender<Command>,
    info: OverlayInfo,
    tab: Tab,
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
        let inputs = [
            "Headhunter, maximum Life, カオスオーブ…",
            "Divine Orb / 神のオーブ",
            "Chaos Orb / カオスオーブ",
            "1.5",
        ]
        .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        let mut subscriptions = vec![cx.observe(&model, |_, _, cx| cx.notify())];
        for (index, input) in inputs.iter().enumerate() {
            subscriptions.push(
                cx.observe_in(input, window, move |overlay, input, window, cx| {
                    overlay.input_changed(&input, index, window, cx);
                }),
            );
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            inputs,
            values: Default::default(),
            preedit: Default::default(),
            model,
            focus,
            commands,
            info,
            tab: Tab::Price,
            visible_memory: None,
            _subscriptions: subscriptions,
        }
    }

    fn input_changed(
        &mut self,
        input: &Entity<InputState>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = input.read(cx).value();
        let marked = input.update(cx, |state, cx| state.marked_text_range(window, cx));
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
            if index != 0 {
                self.update_model(cx, Model::clear_conversion);
            }
            cx.notify();
        }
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
                Self::model_button(cx, name, name, move |model| model.switch_game(game))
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
                Self::model_button(
                    cx,
                    "league",
                    preview(&model.market.league, 20),
                    Model::cycle_league,
                )
                .disabled(!model.can_cycle_league()),
            )
            .child(
                Self::model_button(
                    cx,
                    "refresh-leagues",
                    tr(locale, "リーグ更新", "Refresh leagues"),
                    |model| {
                        model.submit(
                            Job::Leagues(model.market.game),
                            Message::new("リーグを取得中…", "Fetching leagues…"),
                        );
                    },
                )
                .disabled(!model.can_submit()),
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
                Tab::Exchange,
                "exchange-tab",
                tr(locale, "Currency Exchange 相場", "Currency Exchange"),
            ),
        ] {
            let button = Button::new(id).small().label(label).on_click(cx.listener(
                move |overlay, _, window, cx| {
                    overlay.focus.focus(window, cx);
                    overlay.tab = tab;
                    cx.notify();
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
                footer.child(div().text_color(rgb(0x0087_3f15)).child(preview(
                    &format!(
                        "{} · {}",
                        tr(locale, "ローカルデータの警告", "Local data warning"),
                        model.warnings.join(" / ")
                    ),
                    150,
                )))
            })
            .child(format!(
                "{} {}    {} {}    {} {}",
                tr(locale, "切替", "Toggle"),
                shortcut,
                tr(locale, "直前のゲーム", "Previous game"),
                game,
                tr(locale, "保存トレード", "Saved trades"),
                model.saved_count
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
        let query = &self.values[0];
        let count = query.chars().count();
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
            .child(Input::new(&self.inputs[0]))
            .child(hint(format!(
                "{} {count}    IME {}",
                tr(locale, "文字数", "Characters"),
                self.preedit[0]
                    .as_deref()
                    .map_or_else(|| "—".to_owned(), |text| preview(text, 40)),
            )));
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
            panel = panel.children(hits.iter().map(|hit| lookup_row(catalog, hit, locale)));
        }
        panel
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let (scroll_id, content) = match self.tab {
            Tab::Price => ("price-content", Self::price_panel(model, cx)),
            Tab::Lookup => ("lookup-content", self.lookup_panel(model, cx)),
            Tab::Exchange => ("exchange-content", self.exchange_panel(model, cx)),
        };
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|overlay, event: &KeyDownEvent, window, cx| {
                let composing = match overlay.tab {
                    Tab::Price => false,
                    Tab::Lookup => overlay.preedit[0].is_some(),
                    Tab::Exchange => overlay.preedit[1..].iter().any(Option::is_some),
                };
                if event.keystroke.key == "escape"
                    && !composing
                    && !overlay
                        .inputs
                        .iter()
                        .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
                {
                    overlay.close();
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
                    .overflow_y_scrollbar()
                    .id(scroll_id)
                    .child(div().w_full().px_4().py_3().child(content)),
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
                .w(px(100.))
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(SECONDARY))
                .child(detail.unwrap_or("").to_owned()),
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
