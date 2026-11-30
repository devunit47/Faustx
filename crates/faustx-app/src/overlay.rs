mod conditions;
mod exchange;
mod freshness;
mod history;
mod main_fixture;
mod preferences;
mod price;
mod saved;
pub(crate) mod toast;
mod workflow;

use std::{
    collections::HashSet,
    rc::Rc,
    time::{Duration, Instant},
};

use faustx_data::{CatalogView, GameVersion, Locale, LookupHit, LookupKind, LookupRequest};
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
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        scroll::ScrollableElement,
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    deferred, div, img, point,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::{HEADER_ICON, Surface, memory_label, resize_price_overlay},
    model::{Message, Model},
    settings::{MinimizeBehavior, is_private_league},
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tab {
    Price,
    Lookup,
    Saved,
    Exchange,
    Whispers,
    Settings,
}

#[derive(Clone, Copy)]
struct MainTab {
    tab: Tab,
    id: &'static str,
    ja: &'static str,
    en: &'static str,
    tooltip_ja: &'static str,
    tooltip_en: &'static str,
}

const MAIN_TABS: [MainTab; 4] = [
    MainTab {
        tab: Tab::Exchange,
        id: "exchange-tab",
        ja: "通貨相場",
        en: "Currency rates",
        tooltip_ja: "登録した通貨のレートと推移を確認",
        tooltip_en: "Check rates and trends for watched currencies",
    },
    MainTab {
        tab: Tab::Saved,
        id: "saved-tab",
        ja: "保存トレード",
        en: "Saved trades",
        tooltip_ja: "保存した検索条件と査定履歴を管理・ライブ監視",
        tooltip_en: "Manage saved trade searches, history, and live alerts",
    },
    MainTab {
        tab: Tab::Lookup,
        id: "lookup-tab",
        ja: "辞書検索",
        en: "Dictionary",
        tooltip_ja: "アイテム・Mod・通貨を日英で検索",
        tooltip_en: "Search items, mods, and currencies in English or Japanese",
    },
    MainTab {
        tab: Tab::Whispers,
        id: "whispers-tab",
        ja: "ウィスパー",
        en: "Whispers",
        tooltip_ja: "Client.txt の取引ウィスパーを監視・返信",
        tooltip_en: "Monitor and reply to trade whispers from Client.txt",
    },
];

fn main_tab_after_scroll(
    tab: Tab,
    return_tab: Tab,
    delta: gpui_kit::Point<gpui_kit::Pixels>,
) -> Option<Tab> {
    let axis = if delta.y == px(0.) { delta.x } else { delta.y };
    if axis == px(0.) {
        return None;
    }
    let base = if tab == Tab::Settings {
        return_tab
    } else {
        tab
    };
    let index = MAIN_TABS.iter().position(|entry| entry.tab == base)?;
    let next = if axis < px(0.) {
        (index + 1) % MAIN_TABS.len()
    } else {
        (index + MAIN_TABS.len() - 1) % MAIN_TABS.len()
    };
    Some(MAIN_TABS[next].tab)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PriceView {
    Appraisal,
    History,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SavedView {
    Bookmarks,
    History,
}

#[derive(Clone, Copy)]
enum Field {
    Lookup,
    WatchCurrency,
    FolderTitle,
    BookmarkFilter,
    BookmarkTitle,
    BookmarkTags,
    BookmarkNote,
    BookmarkTarget,
    BookmarkTargetAmount,
    BookmarkTargetCurrency,
    ClientLogPath,
    Hotkey,
    UnpinnedHotkey,
    MainWindowHotkey,
    FontFamily,
    ChatShortcutName,
    ChatShortcutCommand,
    ChatShortcutKey,
}

const FIELDS: usize = Field::ChatShortcutKey as usize + 1;

pub struct OverlayInfo {
    pub surface: Surface,
    pub initial_pinned: bool,
    pub tray_ready: bool,
    pub idle_memory: Option<MemoryUsage>,
}

#[derive(Default)]
struct CollapsibleControls {
    folder_manager_open: bool,
    whisper_path_expanded: bool,
}

#[allow(clippy::struct_excessive_bools)] // Independent UI states that can be active together.
pub struct Overlay {
    inputs: [Entity<InputState>; FIELDS],
    values: [SharedString; FIELDS],
    preedit: [Option<String>; FIELDS],
    synced_hotkeys: [Option<String>; 3],
    chat_shortcut_edit: Option<usize>,
    show_sent_whispers: bool,
    purchase_expiry: Option<(Instant, gpui_kit::Task<()>)>,
    bookmark_edit: saved::BookmarkEdit,
    external_conditions: price::ExternalConditions,
    confirming_folder: Option<(GameVersion, String)>,
    collapsed_folders: HashSet<(GameVersion, String)>,
    collapsible: CollapsibleControls,
    currency_registration: exchange::CurrencyRegistration,
    model: Entity<Model>,
    native: Option<OverlayWindow>,
    frame_border: Option<u32>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    commands: UnboundedSender<Command>,
    info: OverlayInfo,
    tab: Tab,
    league_picker_open: bool,
    pinned: bool,
    ignore_blur_until: Option<Instant>,
    price_view: PriceView,
    listing_hover: price::ListingHoverState,
    bound_inputs: price::bounds::BoundInputs,
    roll_drag: Option<(u64, usize)>,
    roll_layout_check: Option<Rc<price::roll::LayoutCheck>>,
    main_fixture: Option<Rc<main_fixture::MainLayout>>,
    saved_view: SavedView,
    client_log_candidates: Option<Vec<workflow::ClientLogCandidate>>,
    browsing_client_log: bool,
    sound_controls: Option<preferences::SoundControls>,
    lookup_kind: Option<LookupKind>,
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
        let initial_tab = if info.surface == Surface::Price {
            Tab::Price
        } else {
            MAIN_TABS[0].tab
        };
        if info.surface == Surface::Main {
            model.update(cx, |model, _| model.editing_bookmark = None);
        }
        freshness::observe_age(cx);
        let log_path = SharedString::from(model.read(cx).workflow.log_path.clone());
        let inputs = Self::create_fields(log_path.clone(), model.read(cx).locale, window, cx);
        let mut subscriptions =
            vec![cx.observe_in(&model, window, |overlay, model, window, cx| {
                overlay.model_changed(&model, window, cx);
            })];
        if let Some(native) = native {
            subscriptions.push(
                cx.observe_window_visibility(window, move |overlay, _, _, _| {
                    drop(
                        overlay
                            .commands
                            .unbounded_send(Command::OverlayVisibilityChanged(native)),
                    );
                }),
            );
        }
        if info.surface == Surface::Price
            && let Some(native) = native
        {
            subscriptions.push(Self::observe_price_size(&model, native, cx));
            subscriptions.push(Self::observe_price_activation(native, window, cx));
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
        let mut values: [SharedString; FIELDS] = Default::default();
        values[Field::ClientLogPath as usize] = log_path;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let state = model.read(cx);
        let frame_border = state
            .themes
            .palette(state.selected_theme_id())
            .window_border;
        let volume = state.settings.alert_sound_volume;
        let game = state.market.game;
        let sound_controls = (info.surface == Surface::Main).then(|| {
            let (controls, subscription) = preferences::SoundControls::new(volume, cx);
            subscriptions.push(subscription);
            controls
        });
        let mut overlay = Self {
            inputs,
            values,
            preedit: Default::default(),
            synced_hotkeys: [None, None, None],
            chat_shortcut_edit: None,
            show_sent_whispers: false,
            purchase_expiry: None,
            bookmark_edit: saved::BookmarkEdit::default(),
            external_conditions: price::ExternalConditions::default(),
            confirming_folder: None,
            collapsed_folders: HashSet::new(),
            collapsible: CollapsibleControls::default(),
            currency_registration: exchange::CurrencyRegistration::new(game),
            model,
            native,
            frame_border: Some(frame_border),
            focus,
            scroll: ScrollHandle::new(),
            commands,
            pinned: info.initial_pinned,
            info,
            tab: initial_tab,
            league_picker_open: false,
            ignore_blur_until: None,
            price_view: PriceView::Appraisal,
            listing_hover: price::ListingHoverState::default(),
            bound_inputs: price::bounds::BoundInputs::default(),
            roll_drag: None,
            roll_layout_check: None,
            main_fixture: None,
            saved_view: SavedView::Bookmarks,
            client_log_candidates: None,
            browsing_client_log: false,
            sound_controls,
            lookup_kind: None,
            return_tab: initial_tab,
            visible_memory: None,
            _subscriptions: subscriptions,
        };
        let model = overlay.model.clone();
        overlay.model_changed(&model, window, cx);
        overlay
    }

    fn observe_price_activation(
        native: OverlayWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let mut was_active = window.is_window_active();
        cx.observe_window_activation(window, move |overlay, window, _| {
            let active = window.is_window_active();
            if should_hide_on_blur(
                was_active,
                active,
                overlay.pinned,
                &mut overlay.ignore_blur_until,
                Instant::now(),
            ) {
                drop(
                    overlay
                        .commands
                        .unbounded_send(Command::OverlayBlurred(native)),
                );
            }
            was_active = active;
        })
    }

    fn observe_price_size(
        model: &Entity<Model>,
        native: OverlayWindow,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let mut current = model.read(cx).price_window_dimensions();
        cx.observe(model, move |_, model, cx| {
            let dimensions = model.read(cx).price_window_dimensions();
            if dimensions != current {
                current = dimensions;
                cx.spawn(async move |overlay, cx| {
                    let still_selected = overlay
                        .read_with(cx, |overlay, cx| {
                            overlay.model.read(cx).price_window_dimensions() == dimensions
                        })
                        .unwrap_or(false);
                    if still_selected {
                        resize_price_overlay(native, dimensions);
                    }
                })
                .detach();
            }
        })
    }

    fn create_fields(
        log_path: SharedString,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Entity<InputState>; FIELDS] {
        let inputs = [
            "Headhunter, maximum Life, カオスオーブ…",
            Self::watch_currency_placeholder(locale),
            "",
            Self::bookmark_filter_label(locale),
            "",
            "",
            "",
            "",
            "1.5",
            "Divine Orb / 神のオーブ",
            "",
            faustx_win32::DEFAULT_PINNED_HOTKEY,
            faustx_win32::DEFAULT_UNPINNED_HOTKEY,
            "",
            theme::DEFAULT_FONT_FAMILY,
            "",
            "",
            "F5 / Ctrl+F5",
        ]
        .map(|placeholder| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        inputs[Field::ClientLogPath as usize].update(cx, |state, cx| {
            state.set_value(log_path, window, cx);
        });
        inputs
    }

    fn model_changed(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .listing_hover
            .current
            .as_ref()
            .is_some_and(|hover| !self.can_hover_listing(model.read(cx), hover.revision))
        {
            self.clear_listing_hover();
        }
        if self.info.surface == Surface::Price {
            self.sync_bound_inputs(model, window, cx);
            self.sync_external_conditions(model, window, cx);
        } else {
            self.sync_currency_registration(model.read(cx).market.game, window, cx);
            self.sync_hotkey_inputs(model, window, cx);
            let locale = model.read(cx).locale;
            for (field, label) in [
                (Field::BookmarkFilter, Self::bookmark_filter_label(locale)),
                (
                    Field::WatchCurrency,
                    Self::watch_currency_placeholder(locale),
                ),
            ] {
                if self
                    .input(field)
                    .read(cx)
                    .presentation()
                    .placeholder()
                    .as_ref()
                    != label
                {
                    self.input(field).update(cx, |state, cx| {
                        state.set_placeholder(label, window, cx);
                    });
                }
            }
        }
        if let Some(native) = self.native {
            let model = model.read(cx);
            let border = model
                .themes
                .palette(model.selected_theme_id())
                .window_border;
            if self.frame_border != Some(border) {
                cx.spawn(async move |_, _| native.apply_frame_appearance(border))
                    .detach();
                self.frame_border = Some(border);
            }
        }
        cx.notify();
    }

    fn sync_hotkey_inputs(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hotkeys = {
            let model = model.read(cx);
            [
                model.active_hotkey.clone(),
                model.unpinned_hotkey.clone(),
                model.main_window_hotkey.clone(),
            ]
        };
        for (slot, (field, active)) in [
            Field::Hotkey,
            Field::UnpinnedHotkey,
            Field::MainWindowHotkey,
        ]
        .into_iter()
        .zip(hotkeys)
        .enumerate()
        {
            if self.synced_hotkeys[slot] == active {
                continue;
            }
            let text = SharedString::from(active.clone().unwrap_or_default());
            self.synced_hotkeys[slot] = active;
            self.values[field as usize] = text.clone();
            self.preedit[field as usize] = None;
            self.inputs[field as usize].update(cx, |state, cx| {
                state.set_value(text, window, cx);
            });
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
            if index == Field::WatchCurrency as usize {
                self.currency_registration.selected = None;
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
        self.bound_inputs.unmark(window, cx);
        self.focus.focus(window, cx);
        for (input, preedit) in self.inputs.iter().zip(&mut self.preedit) {
            if preedit.take().is_some() {
                input.update(cx, |state, cx| state.unmark_text(window, cx));
            }
        }
    }

    pub(crate) fn show_initial_currency_rates(&mut self, cx: &mut Context<Self>) {
        if self.tab == Tab::Exchange {
            self.model.update(cx, |model, cx| {
                model.set_currency_rates_visible(true);
                cx.notify();
            });
        }
    }

    fn change_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_listing_hover();
        self.focus_overlay(window, cx);
        if tab == Tab::Whispers && self.model.read(cx).data_dir.is_some() {
            self.client_log_candidates = Some(workflow::client_log_candidates());
        }
        if tab == Tab::Settings {
            crate::desktop::ensure_font_names(&self.model, cx);
        } else {
            self.return_tab = tab;
        }
        let was_exchange = self.tab == Tab::Exchange;
        self.tab = tab;
        if was_exchange != (tab == Tab::Exchange) {
            self.update_model(cx, |model| {
                model.set_currency_rates_visible(tab == Tab::Exchange);
            });
        }
        self.league_picker_open = false;
        self.scroll_to_top();
        self.confirming_folder = None;
        self.collapsible.folder_manager_open = false;
        cx.notify();
    }

    pub(crate) fn show_appraisal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.info.surface == Surface::Price {
            self.price_view = PriceView::Appraisal;
            self.change_tab(Tab::Price, window, cx);
        } else {
            drop(self.commands.unbounded_send(Command::ShowPriceCheck));
        }
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool, cx: &mut Context<Self>) {
        if self.pinned == pinned {
            return;
        }
        self.pinned = pinned;
        if self.info.surface == Surface::Main
            && let Some(native) = self.native
        {
            drop(
                self.commands
                    .unbounded_send(Command::SetTopmost(native, pinned)),
            );
        }
        cx.notify();
    }

    pub fn preserve_on_next_blur(&mut self) {
        self.ignore_blur_until = Instant::now().checked_add(Duration::from_secs(3));
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn external_condition_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.external_conditions
            .draft
            .iter()
            .flat_map(conditions::ConditionDraft::inputs)
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn replay_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        search: Search,
        bookmark_id: Option<String>,
        model: &Model,
    ) -> Button {
        Button::new(id)
            .small()
            .label(tr(model.locale, "検索", "Search"))
            .tooltip(tr(
                model.locale,
                "この条件で再検索",
                "Search again using these filters",
            ))
            .disabled(!model.can_submit())
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.update_model(cx, |model| {
                    if let Some(id) = &bookmark_id {
                        model.replay_bookmark(search.clone(), id.clone());
                    } else {
                        model.replay_search(search.clone());
                    }
                });
                overlay.show_appraisal(window, cx);
            }))
    }

    pub(crate) fn update_model(&self, cx: &mut Context<Self>, action: impl FnOnce(&mut Model)) {
        let appearance = self.model.update(cx, |model, cx| {
            let before = model.appearance();
            action(model);
            model.persist_settings();
            let after = model.appearance();
            cx.notify();
            (before != after).then_some(after)
        });
        if let Some(appearance) = appearance {
            theme::apply(&appearance, cx);
        }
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

    fn clipboard_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: fn(&mut Model, Result<Option<String>, String>),
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                if !overlay.model.read(cx).can_submit() {
                    return;
                }
                cx.spawn(async move |overlay, cx| {
                    let result =
                        faustx_win32::read_clipboard_text().map_err(|error| error.to_string());
                    drop(overlay.update(cx, |overlay, cx| {
                        overlay.update_model(cx, |model| action(model, result));
                    }));
                })
                .detach();
            }))
    }

    fn trade_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        url: impl Fn(&Model) -> String + 'static,
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.preserve_on_next_blur();
                let url = url(overlay.model.read(cx));
                let model = overlay.model.downgrade();
                cx.spawn(async move |_, cx| {
                    Model::open_trade_url(model, url, cx).await;
                })
                .detach();
            }))
    }

    fn toolbar(&self, model: &Model, palette: theme::Palette, cx: &Context<Self>) -> Div {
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
            .when(
                !self.info.tray_ready && self.info.surface == Surface::Main,
                |bar| {
                    bar.child(
                        Button::new("quit")
                            .small()
                            .label(tr(locale, "終了", "Quit"))
                            .tooltip(tr(locale, "Faustx を終了する", "Quit Faustx"))
                            .on_click(cx.listener(|overlay, _, _, _| {
                                drop(overlay.commands.unbounded_send(Command::Quit));
                            })),
                    )
                },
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

    fn close(&mut self) {
        self.clear_listing_hover();
        if let Some(native) = self.native {
            drop(self.commands.unbounded_send(Command::HideWindow(native)));
        }
    }

    fn tabs(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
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

    fn footer(&self, model: &Model, cx: &Context<Self>) -> Div {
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

    fn lookup_filters(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
        div().flex().items_center().flex_wrap().gap_1().children(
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
                    .children(kind.map(|kind| {
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(lookup_color(kind, palette)))
                    }))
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
    }

    fn lookup_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::Lookup);
        let palette = active_palette(model);
        let results = model.dictionary.as_ref().map(|catalog| {
            let (hits, count) = catalog.lookup_with_count(&LookupRequest {
                query: query.to_string(),
                game: Some(model.market.game),
                kind: self.lookup_kind,
                limit: Some(40),
            });
            (catalog, hits, count)
        });
        let controls = command_card(palette)
            .relative()
            .children(
                self.main_fixture
                    .as_ref()
                    .map(main_fixture::MainLayout::lookup_probe),
            )
            .child(
                section_body()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_32().child(
                                    Input::new(self.input(Field::Lookup))
                                        .small()
                                        .bg(rgb(palette.surface))
                                        .aria_label(tr(
                                            locale,
                                            "日英辞書を検索",
                                            "Search English/Japanese dictionary",
                                        )),
                                ),
                            )
                            .children(results.as_ref().map(|(_, hits, count)| {
                                let shown = hits.len();
                                pill_badge(
                                    match locale {
                                        Locale::Ja if shown < *count => {
                                            format!("表示 {shown} / 一致 {count}件")
                                        }
                                        Locale::En if shown < *count => {
                                            format!("Showing {shown} of {count} matches")
                                        }
                                        Locale::Ja => format!("一致 {count}件"),
                                        Locale::En => format!("{count} matches"),
                                    },
                                    palette.accent,
                                    palette,
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(self.lookup_filters(locale, palette, cx))
                            .child(
                                Self::dictionary_sync(model, "lookup-sync-catalog", cx).ml_auto(),
                            ),
                    ),
            );
        div().flex().flex_col().gap_2().child(controls).children(
            results
                .map(|(catalog, hits, count)| self.lookup_results(catalog, hits, count, model, cx)),
        )
    }

    fn lookup_results(
        &self,
        catalog: &dyn CatalogView,
        hits: Vec<LookupHit>,
        count: usize,
        model: &Model,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let remaining = count.saturating_sub(hits.len());
        let palette = active_palette(model);
        let card = section_card(palette);
        if hits.is_empty() {
            let empty = if self.value(Field::Lookup).trim().is_empty() {
                tr(
                    locale,
                    "アイテム名・Mod・通貨名を入力してください。",
                    "Enter an item, modifier or currency name.",
                )
            } else {
                tr(locale, "一致する項目がありません。", "No matches.")
            };
            return card.child(section_body().child(hint(cx, empty)));
        }
        let composing = self.is_composing(Field::Lookup);
        let save_disabled = !model.can_submit() || composing;
        let [kind, japanese, english, category, actions] = lookup_heading_labels(locale);
        card.child(lookup_columns(
            table_header_row(palette),
            div().child(kind),
            div().child(japanese),
            div().child(english),
            div().child(category),
            div().text_right().child(actions),
        ))
        .children(hits.into_iter().enumerate().map(|(index, hit)| {
            let trade_hit = hit.clone();
            let save_hit = hit.clone();
            let actions = div()
                .flex()
                .justify_end()
                .gap_1()
                .child(
                    Button::new(("lookup-trade", index))
                        .small()
                        .primary()
                        .outline()
                        .label(tr(locale, "公式トレード", "Official Trade"))
                        .child(Icon::new(IconName::ExternalLink).small())
                        .tooltip(tr(
                            locale,
                            "公式トレードをブラウザで開く",
                            "Open Official Trade in the browser",
                        ))
                        .disabled(composing)
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            let Some(url) = overlay.model.read(cx).lookup_browser_url(&trade_hit)
                            else {
                                overlay.model.update(cx, |model, cx| {
                                    model.status = Message::new(
                                        "この項目の公式トレード検索条件がありません。",
                                        "No Official Trade search filter is available for this entry.",
                                    );
                                    cx.notify();
                                });
                                return;
                            };
                            overlay.preserve_on_next_blur();
                            let model = overlay.model.downgrade();
                            cx.spawn(async move |_, cx| {
                                Model::open_trade_url(model, url, cx).await;
                            })
                            .detach();
                        })),
                )
                .child(
                    Self::model_button(
                        cx,
                        ("lookup-save", index),
                        tr(locale, "保存", "Save"),
                        move |model| model.save_lookup(save_hit.clone()),
                    )
                    .disabled(save_disabled),
                );
            lookup_row(catalog, &hit, locale, palette, actions)
        }))
        .children((remaining > 0).then(|| {
            let message = match locale {
                Locale::Ja => format!(
                    "ほか {remaining} 件は表示していません。さらに詳しく入力するか種別で絞り込んでください。"
                ),
                Locale::En => format!(
                    "{remaining} more matches are not shown. Type more or filter by type to narrow results."
                ),
            };
            section_body().child(hint(cx, message).text_xs())
        }))
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        self.schedule_purchase_expiry(model, cx);
        let palette = active_palette(model);
        let (scroll_id, content) = match self.tab {
            Tab::Price => ("price-content", self.price_panel(model, palette, cx)),
            Tab::Lookup => ("lookup-content", self.lookup_panel(model, cx)),
            Tab::Saved => ("saved-content", self.saved_and_history(model, cx)),
            Tab::Exchange => ("exchange-content", self.exchange_panel(model, cx)),
            Tab::Whispers => ("whispers-content", self.whisper_panel(model, cx)),
            Tab::Settings => ("settings-content", self.settings_panel(model, cx)),
        };
        let scroll = &self.scroll;
        let price = self.tab == Tab::Price;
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
                    && !overlay.bound_inputs.is_editing(window, cx)
                    && !overlay.external_condition_input_focused(window, cx)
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
            .text_sm()
            .child(self.toolbar(model, palette, cx))
            .when(self.info.surface == Surface::Main, |root| {
                root.child(self.tabs(model.locale, palette, cx))
            })
            .child(
                div()
                    .min_h_0()
                    .when(price, Styled::min_w_0)
                    .flex_1()
                    .bg(rgb(palette.canvas))
                    .relative()
                    .child(
                        div()
                            .id(scroll_id)
                            .size_full()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .when(price, |view| view.min_w_0().overflow_x_hidden())
                            .lock_scroll_axis()
                            .child(
                                div()
                                    .w_full()
                                    .px_3()
                                    .pr_4()
                                    .when(price, |content| content.min_w_0().pl_4())
                                    .py_2()
                                    .child(content),
                            ),
                    )
                    .vertical_scrollbar(scroll),
            )
            .child(self.footer(model, cx))
            .children(self.listing_card(model))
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

fn lookup_color(kind: LookupKind, palette: theme::Palette) -> u32 {
    let categories = palette.categories();
    match kind {
        LookupKind::Item => categories.dict_item,
        LookupKind::Stat => categories.dict_mod,
        LookupKind::Currency => categories.dict_currency,
    }
}

fn lookup_heading_labels(locale: Locale) -> [&'static str; 5] {
    [
        tr(locale, "種別", "Type"),
        tr(locale, "日本語", "Japanese"),
        tr(locale, "英語", "English"),
        tr(locale, "区分", "Category"),
        tr(locale, "操作", "Actions"),
    ]
}

fn lookup_columns(row: Div, kind: Div, ja: Div, en: Div, detail: Div, actions: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(kind.w(px(64.)).flex_shrink_0())
        .child(ja.flex_1().min_w_0().truncate())
        .child(en.flex_1().min_w_0().truncate())
        .child(detail.w(px(72.)).flex_shrink_0().truncate())
        .child(actions.w(px(196.)).flex_shrink_0())
}

fn lookup_row(
    catalog: &dyn CatalogView,
    hit: &LookupHit,
    locale: Locale,
    palette: theme::Palette,
    actions: Div,
) -> Div {
    let color = lookup_color(hit.kind, palette);
    let (kind, detail) = match hit.kind {
        LookupKind::Item => (
            tr(locale, "アイテム", "Item"),
            catalog
                .items()
                .find(|entry| entry.game == hit.game && entry.id == hit.id)
                .map(|entry| entry.category),
        ),
        LookupKind::Stat => ("Mod", hit.id.split_once('.').map(|(kind, _)| kind)),
        LookupKind::Currency => (tr(locale, "通貨", "Currency"), Some(hit.id.as_str())),
    };
    let ja = if hit.text.ja.is_empty() {
        "—"
    } else {
        &hit.text.ja
    };
    lookup_columns(
        striped_row(palette, Some(color)),
        div().flex().child(kind_tag(kind, color, palette)),
        div().font_semibold().child(ja.to_owned()),
        div()
            .text_color(rgb(theme::readable_text(palette.text_soft, palette.panel)))
            .child(hit.text.en.clone()),
        div()
            .text_xs()
            .text_color(rgb(theme::readable_text(palette.secondary, palette.panel)))
            .child(detail.unwrap_or("").to_owned()),
        actions,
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

fn active_palette(model: &Model) -> theme::Palette {
    model.themes.palette(model.selected_theme_id())
}

fn section_card(palette: theme::Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .bg(rgb(palette.panel))
        .text_color(rgb(theme::readable_text(palette.text, palette.panel)))
        .border_1()
        .border_color(rgb(palette.border_strong))
        .rounded_md()
        .overflow_hidden()
}

fn section_header(palette: theme::Palette) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .bg(rgb(palette.surface))
        .text_color(rgb(theme::readable_text(palette.text, palette.surface)))
        .border_b_1()
        .border_color(rgb(palette.border))
}

fn table_header_row(palette: theme::Palette) -> Div {
    div()
        .bg(rgb(palette.surface))
        .border_b_1()
        .border_color(rgb(palette.border))
        .text_xs()
        .text_color(rgb(theme::readable_text(
            palette.text_soft,
            palette.surface,
        )))
        .px_2()
        .pl(px(11.))
        .py_0p5()
}

fn striped_row(palette: theme::Palette, stripe_color: Option<u32>) -> Div {
    // Give the category stripe its own border color, independent of the row rule.
    div()
        .relative()
        .border_b_1()
        .border_color(rgb(palette.border))
        .px_2()
        .pl(px(11.))
        .py_0p5()
        .children(stripe_color.map(|color| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .border_l(px(3.))
                .border_color(rgb(color))
        }))
}

fn sub_card(palette: theme::Palette) -> Div {
    div()
        .bg(rgb(palette.surface))
        .text_color(rgb(theme::readable_text(palette.text, palette.surface)))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded_sm()
        .px_2()
        .py_1()
}

fn vertical_divider(palette: theme::Palette) -> Div {
    div()
        .w(px(1.))
        .h(px(14.))
        .flex_shrink_0()
        .bg(rgb(palette.border_strong))
}

fn section_body() -> Div {
    div().flex().flex_col().min_w_0().gap_1p5().px_2().py_1p5()
}

fn titled_card(palette: theme::Palette, title: impl Into<SharedString>, body: Div) -> Div {
    section_card(palette)
        .child(section_header(palette).child(heading(title)))
        .child(section_body().child(body))
}

fn command_card(palette: theme::Palette) -> Div {
    let background = theme::tint(palette.panel, palette.accent, 6);
    section_card(palette)
        .bg(rgb(background))
        .text_color(rgb(theme::readable_text(palette.text, background)))
        .border_color(rgb(theme::tint(palette.border_strong, palette.accent, 42)))
}

fn segment(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .flex_wrap()
        .p_0p5()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().secondary)
}

fn kind_tag(text: impl Into<SharedString>, color: u32, palette: theme::Palette) -> Div {
    let background = theme::tint(palette.panel, color, 12);
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .bg(rgb(background))
        .text_color(rgb(theme::category_text(color, background)))
        .text_xs()
        .child(text.into())
}

fn pill_badge(text: impl Into<SharedString>, color: u32, palette: theme::Palette) -> Div {
    kind_tag(text, color, palette).rounded_full()
}

fn tr(locale: Locale, ja: &'static str, en: &'static str) -> &'static str {
    match locale {
        Locale::Ja => ja,
        Locale::En => en,
    }
}

fn game_color(game: GameVersion, palette: theme::Palette) -> u32 {
    let colors = palette.categories();
    match game {
        GameVersion::Poe1 => colors.poe1,
        GameVersion::Poe2 => colors.poe2,
    }
}

fn game_tag(game: GameVersion, palette: theme::Palette) -> Div {
    kind_tag(game_label(game), game_color(game, palette), palette).font_semibold()
}

pub(crate) fn game_label(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "PoE 1",
        GameVersion::Poe2 => "PoE 2",
    }
}

fn working_set_mb(usage: MemoryUsage) -> usize {
    usage.working_set_bytes / 1_000_000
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

fn partition_leagues(leagues: Vec<String>) -> (Vec<String>, Vec<String>, Vec<String>) {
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

fn should_hide_on_blur(
    was_active: bool,
    active: bool,
    pinned: bool,
    ignore_blur_until: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if active {
        *ignore_blur_until = None;
        return false;
    }
    if !was_active || pinned {
        return false;
    }
    ignore_blur_until.take().is_none_or(|until| now > until)
}

#[cfg(test)]
mod tests {
    #[test]
    fn main_tab_tooltips_describe_each_tab_in_both_languages() {
        for tab in super::MAIN_TABS {
            for (label, tooltip) in [(tab.ja, tab.tooltip_ja), (tab.en, tab.tooltip_en)] {
                assert!(!tooltip.trim().is_empty());
                assert_ne!(label, tooltip);
            }
        }
    }

    #[test]
    fn main_tab_scroll_uses_vertical_then_horizontal_and_wraps() {
        use super::{Tab, main_tab_after_scroll, point, px};
        let scroll =
            |tab, return_tab, x, y| main_tab_after_scroll(tab, return_tab, point(px(x), px(y)));
        for (tab, x, y, expected) in [
            (Tab::Exchange, 1., -1., Some(Tab::Saved)),
            (Tab::Saved, -1., 1., Some(Tab::Exchange)),
            (Tab::Saved, -1., 0., Some(Tab::Lookup)),
            (Tab::Lookup, -1., 0., Some(Tab::Whispers)),
            (Tab::Whispers, 1., 0., Some(Tab::Lookup)),
            (Tab::Whispers, 0., -1., Some(Tab::Exchange)),
            (Tab::Exchange, 0., 1., Some(Tab::Whispers)),
            (Tab::Exchange, 0., 0., None),
        ] {
            assert_eq!(scroll(tab, Tab::Exchange, x, y), expected);
        }
        assert_eq!(
            scroll(Tab::Settings, Tab::Saved, 0., -1.),
            Some(Tab::Lookup)
        );
        assert_eq!(
            scroll(Tab::Settings, Tab::Exchange, 0., 1.),
            Some(Tab::Whispers)
        );
        assert_eq!(scroll(Tab::Settings, Tab::Whispers, 0., 0.), None);
    }

    use std::time::{Duration, Instant};

    use super::{Locale, lookup_heading_labels, partition_leagues, should_hide_on_blur};

    #[test]
    fn translates_the_dictionary_english_column() {
        assert_eq!(lookup_heading_labels(Locale::Ja)[2], "英語");
        assert_eq!(lookup_heading_labels(Locale::En)[2], "English");
    }

    #[test]
    fn keeps_overlay_open_when_browser_launch_causes_blur() {
        let now = Instant::now();
        let mut ignore = now.checked_add(Duration::from_secs(3));
        assert!(!should_hide_on_blur(true, false, false, &mut ignore, now));
        assert!(ignore.is_none());
        // After re-activating and blurring normally, auto-hide resumes.
        assert!(!should_hide_on_blur(false, true, false, &mut ignore, now));
        assert!(should_hide_on_blur(true, false, false, &mut ignore, now));
        // An expired suppression window no longer blocks blur auto-hide.
        let mut expired = Some(now);
        assert!(should_hide_on_blur(
            true,
            false,
            false,
            &mut expired,
            now + Duration::from_secs(1)
        ));
    }

    #[test]
    fn separates_challenge_permanent_and_private_leagues() {
        let (challenge, permanent, private) = partition_leagues(vec![
            "Standard".into(),
            "My League (PL12345)".into(),
            "Hardcore".into(),
            "Mirage".into(),
            "Hardcore Mirage".into(),
            "Ruthless".into(),
            "HC Ruthless".into(),
            "Ruthless Mirage".into(),
            "Dawn of the Hunt".into(),
            "HC Dawn of the Hunt".into(),
            "Standard (PL999)".into(),
            "Private Gauntlet".into(),
            "pl98765".into(),
            "PL123abc".into(),
            "Privately Hosted".into(),
        ]);
        assert_eq!(
            challenge,
            vec![
                "Mirage",
                "Hardcore Mirage",
                "Ruthless Mirage",
                "Dawn of the Hunt",
                "HC Dawn of the Hunt",
                "PL123abc",
                "Privately Hosted",
            ]
        );
        assert_eq!(
            permanent,
            vec!["Standard", "Hardcore", "Ruthless", "HC Ruthless"]
        );
        assert_eq!(
            private,
            [
                "My League (PL12345)",
                "Standard (PL999)",
                "Private Gauntlet",
                "pl98765"
            ]
        );
    }
}
