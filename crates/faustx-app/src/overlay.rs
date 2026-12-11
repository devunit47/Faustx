mod actions;
mod chrome;
mod components;
mod conditions;
mod exchange;
mod freshness;
mod history;
mod inputs;
mod lookup;
mod main_fixture;
mod preferences;
mod price;
mod saved;
#[cfg(test)]
mod tests;
pub(crate) mod toast;
mod workflow;

use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    time::{Duration, Instant},
};

use faustx_data::{GameVersion, Locale, LookupKind};
use faustx_win32::{Command, MemoryUsage, OverlayWindow};
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window,
    assets::IconName,
    base::InteractiveElementExt,
    component::{input::InputState, scroll::ScrollableElement, theme::ActiveTheme},
    deferred, div, point,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::{
    desktop::{Surface, resize_price_overlay},
    model::Model,
    theme,
};

pub(crate) use components::game_label;

use components::{
    SelectionButton, active_palette, badge, command_card, game_color, game_tag, guide, heading,
    hint, kind_tag, localized_memory, pill_badge, preview, section_body, section_card,
    section_header, segment, striped_row, sub_card, table_header_row, titled_card, tr,
    vertical_divider,
};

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
    icon: IconName,
    ja: &'static str,
    en: &'static str,
    tooltip_ja: &'static str,
    tooltip_en: &'static str,
}

const MAIN_TABS: [MainTab; 4] = [
    MainTab {
        tab: Tab::Exchange,
        id: "exchange-tab",
        icon: IconName::ChartLine,
        ja: "通貨相場",
        en: "Currency rates",
        tooltip_ja: "登録した通貨のレートと推移を確認",
        tooltip_en: "Check rates and trends for watched currencies",
    },
    MainTab {
        tab: Tab::Saved,
        id: "saved-tab",
        icon: IconName::Bookmark,
        ja: "保存・履歴",
        en: "Saved & history",
        tooltip_ja: "保存した検索条件や価格チェックの履歴を管理し、定期巡回で新着を確認",
        tooltip_en: "Manage saved searches and price check history. Check new listings with periodic polling.",
    },
    MainTab {
        tab: Tab::Lookup,
        id: "lookup-tab",
        icon: IconName::BookOpen,
        ja: "辞書検索",
        en: "Dictionary",
        tooltip_ja: "アイテム・Mod・通貨を日英で検索",
        tooltip_en: "Search items, mods, and currencies in English or Japanese",
    },
    MainTab {
        tab: Tab::Whispers,
        id: "whispers-tab",
        icon: IconName::MessageCircle,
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

#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum ChatEditor {
    #[default]
    Closed,
    Add,
    Edit(usize),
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
    FolderRename,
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
    live_help_open: bool,
}

#[allow(clippy::struct_excessive_bools)] // Independent UI states that can be active together.
pub struct Overlay {
    inputs: [Entity<InputState>; FIELDS],
    values: [SharedString; FIELDS],
    preedit: [Option<String>; FIELDS],
    synced_hotkeys: [Option<String>; 3],
    chat_editor: ChatEditor,
    show_sent_whispers: bool,
    purchase_expiry: Option<(Instant, gpui_kit::Task<()>)>,
    bookmark_edit: saved::BookmarkEdit,
    external_conditions: price::ExternalConditions,
    confirming_folder: Option<(GameVersion, String)>,
    renaming_folder: Option<(GameVersion, String)>,
    confirming_theme_template: Option<theme::ThemeTemplate>,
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
    listing_hover: price::ListingHoverState,
    bound_inputs: price::bounds::BoundInputs,
    roll_drag: Option<(u64, usize)>,
    roll_layout_check: Option<Rc<price::roll::LayoutCheck>>,
    main_fixture: Option<Rc<main_fixture::MainLayout>>,
    toolbar_fit: Option<Rc<Cell<bool>>>,
    price_bookmark_actions_fit: Option<Rc<Cell<bool>>>,
    saved_view: SavedView,
    client_log_candidates: Option<Vec<workflow::ClientLogCandidate>>,
    browsing_client_log: bool,
    synced_client_log: (GameVersion, u64),
    settings_section: preferences::SettingsSection,
    sound_controls: Option<preferences::SoundControls>,
    lookup_kind: Option<LookupKind>,
    lookup_examples: Option<lookup::Examples>,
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
            if info.surface == Surface::Price {
                subscriptions.push(Self::observe_price_size(&model, native, cx));
                subscriptions.push(Self::observe_price_activation(native, window, cx));
            }
        }
        subscriptions.extend(Self::observe_fields(&inputs, info.surface, window, cx));
        let mut values: [SharedString; FIELDS] = Default::default();
        values[Field::ClientLogPath as usize] = log_path;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let state = model.read(cx);
        let frame_border = active_palette(state).window_border;
        let volume = state.settings.alert_sound_volume;
        let game = state.market.game;
        let synced_client_log = (game, state.workflow.log_path_revision);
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
            chat_editor: ChatEditor::default(),
            show_sent_whispers: false,
            purchase_expiry: None,
            bookmark_edit: saved::BookmarkEdit::default(),
            external_conditions: price::ExternalConditions::default(),
            confirming_folder: None,
            renaming_folder: None,
            confirming_theme_template: None,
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
            listing_hover: price::ListingHoverState::default(),
            bound_inputs: price::bounds::BoundInputs::default(),
            roll_drag: None,
            roll_layout_check: None,
            main_fixture: None,
            toolbar_fit: None,
            price_bookmark_actions_fit: None,
            saved_view: SavedView::Bookmarks,
            client_log_candidates: None,
            browsing_client_log: false,
            synced_client_log,
            settings_section: preferences::SettingsSection::default(),
            sound_controls,
            lookup_kind: None,
            lookup_examples: None,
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

    pub(crate) fn show_initial_currency_rates(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            if self.tab == Tab::Exchange {
                model.set_currency_rates_visible(true);
            }
            model.ensure_major_currency_rate();
            cx.notify();
        });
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
        if tab == Tab::Lookup {
            self.input(Field::Lookup)
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
        if was_exchange != (tab == Tab::Exchange) {
            self.update_model(cx, |model| {
                model.set_currency_rates_visible(tab == Tab::Exchange);
            });
        }
        self.league_picker_open = false;
        self.scroll_to_top();
        self.confirming_folder = None;
        self.renaming_folder = None;
        self.confirming_theme_template = None;
        self.collapsible.folder_manager_open = false;
        self.collapsible.live_help_open = false;
        cx.notify();
    }

    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_tab(Tab::Settings, window, cx);
    }

    pub(crate) fn showing_settings(&self) -> bool {
        self.tab == Tab::Settings
    }

    pub(crate) fn show_appraisal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.info.surface == Surface::Price {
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
    fn scrollable_content(
        &mut self,
        model: &Model,
        palette: theme::Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> gpui_kit::Div {
        let (scroll_id, content) = match self.tab {
            Tab::Price => ("price-content", self.price_panel(model, palette, cx)),
            Tab::Lookup => ("lookup-content", self.lookup_panel(model, compact, cx)),
            Tab::Saved => ("saved-content", self.saved_and_history(model, cx)),
            Tab::Exchange => ("exchange-content", self.exchange_panel(model, compact, cx)),
            Tab::Whispers => ("whispers-content", self.whisper_panel(model, cx)),
            Tab::Settings => ("settings-content", self.settings_panel(model, cx)),
        };
        let scroll = &self.scroll;
        let price = self.tab == Tab::Price;
        let settings = self.tab == Tab::Settings;
        div()
            .flex()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .bg(rgb(palette.canvas))
            .when(settings, |row| {
                row.child(self.settings_sidebar(model, palette, compact, cx))
            })
            .child(
                div()
                    .min_h_0()
                    .min_w_0()
                    .flex_1()
                    .relative()
                    .child(
                        div()
                            .id(scroll_id)
                            .size_full()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .when(price || settings, |view| view.min_w_0().overflow_x_hidden())
                            .lock_scroll_axis()
                            .child(
                                div()
                                    .w_full()
                                    .px_4()
                                    .py_2()
                                    .when(!price && !compact, Styled::py_3)
                                    .when(
                                        compact || (price && model.resolved_font_size() > 18),
                                        |content| content.px_2().pr_3(),
                                    )
                                    .when(price, Styled::min_w_0)
                                    .child(content),
                            ),
                    )
                    .vertical_scrollbar(scroll),
            )
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        self.schedule_purchase_expiry(model, cx);
        let palette = active_palette(model);
        let nav_width = match model.locale {
            Locale::Ja => 42.,
            Locale::En => 46.,
        };
        let compact = self.info.surface == Surface::Main
            && window.viewport_size().width < window.rem_size() * nav_width;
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
            .child(self.toolbar(model, palette, compact, cx))
            .when(self.info.surface == Surface::Main, |root| {
                root.child(self.tabs(model.locale, palette, compact, cx))
            })
            .child(self.scrollable_content(model, palette, compact, cx))
            .child(Self::footer(model, cx))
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
