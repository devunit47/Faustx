use faustx_data::Locale;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityInputHandler, Focusable, SharedString, Subscription,
    Window,
    component::input::{InputEvent, InputState},
};

use crate::{desktop::Surface, model::Model};

use super::{FIELDS, Field, Overlay, conditions, tr};

fn font_placeholder(locale: Locale) -> &'static str {
    tr(locale, "フォント名で検索", "Search installed fonts")
}

impl Overlay {
    pub(super) fn create_fields(
        log_path: SharedString,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Entity<InputState>; FIELDS] {
        let inputs = [
            Self::lookup_placeholder(locale),
            Self::watch_currency_placeholder(locale),
            "",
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
            font_placeholder(locale),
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

    pub(super) fn observe_fields(
        inputs: &[Entity<InputState>; FIELDS],
        surface: Surface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let mut subscriptions = Vec::with_capacity(FIELDS + 1);
        for (index, input) in inputs.iter().enumerate() {
            subscriptions.push(
                cx.observe_in(input, window, move |overlay, input, window, cx| {
                    let value = input.read(cx).value();
                    let marked = input.update(cx, |state, cx| state.marked_text_range(window, cx));
                    overlay.input_changed(index, value, marked, cx);
                }),
            );
        }
        if surface == Surface::Main {
            subscriptions.push(Self::observe_client_log_input(
                &inputs[Field::ClientLogPath as usize],
                window,
                cx,
            ));
        }
        subscriptions
    }

    pub(super) fn model_changed(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming_folder.as_ref().is_some_and(|(game, id)| {
            !model
                .read(cx)
                .local
                .saved
                .get(*game)
                .folders
                .iter()
                .any(|folder| folder.id == *id)
        }) {
            self.renaming_folder = None;
        }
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
            self.sync_client_log_input(model, window, cx);
            let locale = model.read(cx).locale;
            for (field, label) in [
                (Field::Lookup, Self::lookup_placeholder(locale)),
                (Field::FontFamily, font_placeholder(locale)),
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

    fn sync_client_log_input(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = model.read(cx);
        let revision = (model.market.game, model.workflow.log_path_revision);
        if self.synced_client_log == revision {
            return;
        }
        let index = Field::ClientLogPath as usize;
        let value = SharedString::from(model.workflow.log_path.clone());
        self.synced_client_log = revision;
        if self.values[index] != value || self.preedit[index].is_some() {
            self.values[index] = value.clone();
            self.preedit[index] = None;
            self.inputs[index].update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    fn observe_client_log_input(
        input: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, |overlay, input, event, window, cx| {
            if !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                || input.update(cx, |state, cx| {
                    state.marked_text_range(window, cx).is_some()
                })
            {
                return;
            }
            let path = input.read(cx).value();
            let model = overlay.model.read(cx);
            if model.market.game == overlay.synced_client_log.0
                && !model.workflow.log_path_locked()
                && path.as_ref() != model.workflow.log_path
            {
                overlay.update_model(cx, |model| model.set_client_log_path(&path));
            }
        })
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

    pub(super) fn input_changed(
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
            cx.notify();
        }
    }

    pub(super) fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs[field as usize]
    }

    pub(super) fn value(&self, field: Field) -> &str {
        &self.values[field as usize]
    }

    pub(super) fn is_composing(&self, field: Field) -> bool {
        self.preedit[field as usize].is_some()
    }

    pub(super) fn focus_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bound_inputs.unmark(window, cx);
        self.focus.focus(window, cx);
        for (input, preedit) in self.inputs.iter().zip(&mut self.preedit) {
            if preedit.take().is_some() {
                input.update(cx, |state, cx| state.unmark_text(window, cx));
            }
        }
    }

    pub(super) fn external_condition_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.external_conditions
            .draft
            .iter()
            .flat_map(conditions::ConditionDraft::inputs)
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }
}
