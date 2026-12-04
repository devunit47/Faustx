use gpui_kit::{
    AppContext, Context, Entity, EntityInputHandler, Focusable, SharedString, Subscription, Window,
    component::input::InputState,
};

use super::{Overlay, compact_number, tr};
use crate::model::{ItemSelection, Message, MinimumFilter, ModBounds, ModRow, Model};
use faustx_core::Locale;

#[derive(Clone, Copy)]
pub(super) enum Bound {
    Min,
    Max,
}

impl Bound {
    pub(super) const ALL: [Self; 2] = [Self::Min, Self::Max];

    fn get(self, bounds: ModBounds) -> Option<f64> {
        match self {
            Self::Min => bounds.min,
            Self::Max => bounds.max,
        }
    }

    pub(super) fn caption(self, locale: Locale) -> &'static str {
        match self {
            Self::Min => tr(locale, "最小", "Min"),
            Self::Max => tr(locale, "最大", "Max"),
        }
    }
}

struct BoundInput {
    state: Entity<InputState>,
    value: SharedString,
    spec: BoundSpec,
    showing_automatic: bool,
    composing: bool,
    _subscription: Subscription,
}

struct BoundSpec {
    explicit: Option<f64>,
    automatic: SharedString,
    caption: &'static str,
}

impl BoundSpec {
    fn for_row(selection: &ItemSelection, row: ModRow, locale: Locale) -> [Self; 2] {
        let (roll, negated) = selection.row_roll(row);
        let bounds = selection.bounds(row);
        let mode = selection.row_auto_bound_mode(row);
        Bound::ALL.map(|bound| {
            let automatic = match bound {
                Bound::Min => ModBounds {
                    min: None,
                    ..bounds
                }
                .effective_min(roll, selection.margin_fraction(), negated, mode),
                Bound::Max => ModBounds {
                    max: None,
                    ..bounds
                }
                .effective_max(roll, selection.margin_fraction(), mode),
            };
            Self {
                explicit: bound.get(bounds),
                automatic: automatic
                    .map_or_else(SharedString::default, |value| compact_number(value).into()),
                caption: bound.caption(locale),
            }
        })
    }

    fn display(&self) -> SharedString {
        self.explicit.map_or_else(
            || self.automatic.clone(),
            |number| number.to_string().into(),
        )
    }
}

impl BoundInput {
    fn new(
        revision: u64,
        row: ModRow,
        bound: Bound,
        spec: BoundSpec,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Self {
        let value = spec.display();
        let state = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(spec.caption);
            state.set_value(value.clone(), window, cx);
            state
        });
        let subscription = cx.observe_in(&state, window, move |overlay, state, window, cx| {
            overlay.bound_changed(revision, row, bound, &state, window, cx);
        });
        Self {
            state,
            value,
            showing_automatic: spec.explicit.is_none() && !spec.automatic.is_empty(),
            spec,
            composing: false,
            _subscription: subscription,
        }
    }

    fn sync(&mut self, spec: BoundSpec, window: &mut Window, cx: &mut Context<Overlay>) {
        let refresh_value = self.spec.explicit != spec.explicit
            || (self.spec.automatic != spec.automatic
                && spec.explicit.is_none()
                && (self.showing_automatic || self.value.is_empty())
                && !self.composing);
        if refresh_value {
            self.show_spec(&spec, window, cx);
        }
        if self.spec.caption != spec.caption {
            self.state.update(cx, |state, cx| {
                state.set_placeholder(spec.caption, window, cx);
            });
        }
        self.spec = spec;
    }

    fn show_spec(&mut self, spec: &BoundSpec, window: &mut Window, cx: &mut Context<Overlay>) {
        self.showing_automatic = spec.explicit.is_none() && !spec.automatic.is_empty();
        self.value = spec.display();
        self.state.update(cx, |state, cx| {
            state.set_value(self.value.clone(), window, cx);
        });
    }

    fn explicit_text(&self) -> &str {
        if self.showing_automatic {
            ""
        } else {
            &self.value
        }
    }

    fn matches_bound(&self, bound: Option<f64>) -> bool {
        let text = self.explicit_text().trim();
        if text.is_empty() {
            bound.is_none()
        } else {
            text.parse::<f64>().map(Some).ok() == Some(bound)
        }
    }
}

#[derive(Default)]
pub(in crate::overlay) struct BoundInputs {
    revision: Option<u64>,
    minimums: [Option<FilterInput>; MinimumFilter::ALL.len()],
    price: Option<[FilterInput; 2]>,
    price_locale: Option<Locale>,
    mod_count: usize,
    pseudo_count: usize,
    rows: Vec<BoundRow>,
}

pub(super) struct FilterInput {
    pub(super) state: Entity<InputState>,
    pub(super) composing: bool,
    _subscription: Subscription,
}

impl FilterInput {
    fn new(
        value: SharedString,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Overlay>,
        on_change: impl Fn(&mut Overlay, Entity<InputState>, &mut Window, &mut Context<Overlay>)
        + 'static,
    ) -> Self {
        let state = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_value(value, window, cx);
            state
        });
        let subscription = cx.observe_in(&state, window, on_change);
        Self {
            state,
            composing: false,
            _subscription: subscription,
        }
    }
}

struct BoundRow {
    inputs: [BoundInput; 2],
    invalid: bool,
    pending: bool,
}

impl BoundInputs {
    fn reset_filters(
        &mut self,
        revision: u64,
        locale: Locale,
        minimum_texts: &[Option<SharedString>; MinimumFilter::ALL.len()],
        price_texts: &[SharedString; 2],
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) {
        self.revision = Some(revision);
        self.minimums = std::array::from_fn(|index| {
            let filter = MinimumFilter::ALL[index];
            let value = minimum_texts[index].clone()?;
            Some(FilterInput::new(
                value,
                "",
                window,
                cx,
                move |overlay, state, window, cx| {
                    overlay.minimum_changed(revision, filter, &state, window, cx);
                },
            ))
        });
        self.price = Some(Bound::ALL.map(|bound| {
            FilterInput::new(
                price_texts[bound as usize].clone(),
                bound.caption(locale),
                window,
                cx,
                move |overlay, state, window, cx| {
                    overlay.price_bound_changed(revision, bound, &state, window, cx);
                },
            )
        }));
        self.price_locale = Some(locale);
        self.rows.clear();
    }

    fn sync_price_locale(
        &mut self,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) {
        if self.price_locale != Some(locale)
            && let Some(price) = &self.price
        {
            for (bound, input) in Bound::ALL.into_iter().zip(price) {
                input.state.update(cx, |state, cx| {
                    state.set_placeholder(bound.caption(locale), window, cx);
                });
            }
            self.price_locale = Some(locale);
        }
    }

    fn index(&self, row: ModRow) -> usize {
        match row {
            ModRow::Modifier(index) => index,
            ModRow::Pseudo(index) => self.mod_count + index,
            ModRow::Equipment(index) => self.mod_count + self.pseudo_count + index,
        }
    }

    pub(super) fn minimum(&self, filter: MinimumFilter) -> Option<&FilterInput> {
        self.minimums[filter as usize].as_ref()
    }

    pub(super) fn price(&self, bound: Bound) -> Option<&FilterInput> {
        self.price.as_ref().map(|inputs| &inputs[bound as usize])
    }

    pub(super) fn has_pending_price(&self) -> bool {
        self.price.iter().flatten().any(|input| input.composing)
    }

    pub(super) fn has_pending_minimum(&self) -> bool {
        self.minimums.iter().flatten().any(|input| input.composing)
    }

    pub(super) fn state(&self, row: ModRow, bound: Bound) -> Option<&Entity<InputState>> {
        self.rows
            .get(self.index(row))
            .map(|row| &row.inputs[bound as usize].state)
    }

    pub(super) fn has_uncommitted_bounds(&self, selection: &ItemSelection) -> bool {
        selection.rows().zip(&self.rows).any(|(row, inputs)| {
            selection.is_row_visible(row)
                && (inputs.invalid || inputs.inputs.iter().any(|input| input.composing))
        })
    }

    pub(in crate::overlay) fn is_editing(&self, window: &Window, cx: &Context<Overlay>) -> bool {
        self.is_editing_mods(window, cx)
            || self
                .minimums
                .iter()
                .flatten()
                .chain(self.price.iter().flatten())
                .any(|input| {
                    input.composing || input.state.read(cx).focus_handle(cx).is_focused(window)
                })
    }

    fn is_editing_mods(&self, window: &Window, cx: &Context<Overlay>) -> bool {
        self.rows.iter().flat_map(|row| &row.inputs).any(|input| {
            input.composing || input.state.read(cx).focus_handle(cx).is_focused(window)
        })
    }

    pub(in crate::overlay) fn unmark(&mut self, window: &mut Window, cx: &mut Context<Overlay>) {
        for input in self
            .minimums
            .iter()
            .flatten()
            .chain(self.price.iter().flatten())
            .filter(|input| input.composing)
        {
            input
                .state
                .update(cx, |state, cx| state.unmark_text(window, cx));
        }
        for input in self
            .rows
            .iter_mut()
            .flat_map(|row| &mut row.inputs)
            .filter(|input| input.composing)
        {
            input
                .state
                .update(cx, |state, cx| state.unmark_text(window, cx));
        }
    }
}

impl Overlay {
    pub(crate) fn self_test_edit_special_minimum(
        &self,
        filter: MinimumFilter,
        initial: &str,
        edited: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(input) = self.bound_inputs.minimum(filter) else {
            return false;
        };
        if input.state.read(cx).value().as_ref() != initial {
            return false;
        }
        input.state.update(cx, |state, cx| {
            state.set_value(edited.to_owned(), window, cx);
        });
        true
    }

    pub(crate) fn self_test_roll_min(
        &self,
        row: ModRow,
        cx: &Context<Self>,
    ) -> Option<SharedString> {
        self.bound_inputs
            .state(row, Bound::Min)
            .map(|input| input.read(cx).value())
    }

    pub(crate) fn self_test_edit_roll_min(
        &self,
        row: ModRow,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.bound_inputs
            .state(row, Bound::Min)
            .is_some_and(|input| {
                input.update(cx, |state, cx| {
                    state.set_value(value.to_owned(), window, cx);
                });
                true
            })
    }

    pub(super) fn update_roll_slider(
        &mut self,
        revision: u64,
        row: ModRow,
        ratio: Option<f64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model.read(cx).item_revision != revision {
            return;
        }
        let index = self.bound_inputs.index(row);
        let draft = self.bound_inputs.rows.get(index).filter(|row| row.invalid);
        let reset = self.model.update(cx, |model, cx| {
            let changed = model.edit_trade_filters(|item| item.set_roll_bound(row, ratio));
            let selection = model.item.as_ref()?;
            let bounds = selection.bounds(row);
            let reset = draft.map(|draft| {
                let (active, opposite) = if selection.row_auto_bound_mode(row).uses_max() {
                    (Bound::Max, Bound::Min)
                } else {
                    (Bound::Min, Bound::Max)
                };
                let opposite_valid =
                    draft.inputs[opposite as usize].matches_bound(opposite.get(bounds));
                (active, active.get(bounds), opposite_valid)
            });
            if reset.map_or(changed, |(_, _, opposite_valid)| opposite_valid) {
                model.status = Message::new("検索条件を更新しました", "Search filter updated");
            }
            if changed || reset.is_some() {
                cx.notify();
            }
            reset
        });
        // An explicit slider gesture replaces a draft on its active side, including when
        // the committed value already equals the clicked value.
        if let Some((active, value, opposite_valid)) = reset {
            let row = &mut self.bound_inputs.rows[index];
            let input = &mut row.inputs[active as usize];
            let spec = BoundSpec {
                explicit: value,
                automatic: input.spec.automatic.clone(),
                caption: input.spec.caption,
            };
            input.show_spec(&spec, window, cx);
            input.spec = spec;
            row.invalid = !opposite_valid;
            cx.notify();
        }
    }

    pub(crate) fn self_test_edit_price_inputs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let row = ModRow::Modifier(0);
        let (Some(min), Some(max), Some(level)) = (
            self.bound_inputs.state(row, Bound::Min),
            self.bound_inputs.state(row, Bound::Max),
            self.bound_inputs
                .minimum(MinimumFilter::ItemLevel)
                .map(|input| &input.state),
        ) else {
            return false;
        };
        min.update(cx, |state, cx| state.set_value("70", window, cx));
        max.update(cx, |state, cx| state.set_value("90", window, cx));
        if level.read(cx).value().as_ref() != "84" {
            return false;
        }
        level.update(cx, |state, cx| state.set_value("83", window, cx));
        let equipment = ModRow::Equipment(0);
        for (bound, value) in [(Bound::Min, "190"), (Bound::Max, "240")] {
            let Some(input) = self.bound_inputs.state(equipment, bound) else {
                return false;
            };
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        for (filter, initial, edited) in [
            (MinimumFilter::Sockets, "6", "5"),
            (MinimumFilter::Links, "5", "4"),
            (MinimumFilter::MemoryStrands, "78", "56"),
        ] {
            let Some(input) = self.bound_inputs.minimum(filter) else {
                return false;
            };
            if input.state.read(cx).value().as_ref() != initial {
                return false;
            }
            input
                .state
                .update(cx, |state, cx| state.set_value(edited, window, cx));
            input.state.read(cx).focus_handle(cx).focus(window, cx);
        }
        for (bound, value) in [(Bound::Min, "1.5"), (Bound::Max, "12.5")] {
            let Some(input) = self.bound_inputs.price(bound) else {
                return false;
            };
            input
                .state
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.bound_inputs.is_editing(window, cx)
    }

    pub(in crate::overlay) fn sync_bound_inputs(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = model.read(cx);
        let revision = state.item_revision;
        let locale = state.locale;
        let Some(selection) = &state.item else {
            if self.bound_inputs.is_editing(window, cx) {
                self.focus_overlay(window, cx);
            }
            self.bound_inputs = BoundInputs::default();
            return;
        };
        let reset = self.bound_inputs.revision != Some(revision);
        let minimum_texts = reset.then(|| {
            MinimumFilter::ALL.map(|filter| selection.minimum_text(filter).map(SharedString::from))
        });
        let price_texts = reset.then(|| {
            selection
                .price_range_texts
                .each_ref()
                .map(|text| SharedString::from(text.as_str()))
        });
        let visible = !selection.conditions_collapsed;
        let mod_count = selection.mods.len();
        let pseudo_count = selection.pseudos.len();
        let desired: Vec<_> = selection
            .rows()
            .map(|row| (row, BoundSpec::for_row(selection, row, locale)))
            .collect();
        let hiding_edited_row = !reset
            && selection
                .rows()
                .zip(&self.bound_inputs.rows)
                .any(|(row, inputs)| {
                    !selection.is_row_visible(row)
                        && inputs.inputs.iter().any(|input| {
                            input.composing
                                || input.state.read(cx).focus_handle(cx).is_focused(window)
                        })
                });
        if hiding_edited_row
            || (reset && self.bound_inputs.is_editing(window, cx))
            || (!visible && self.bound_inputs.is_editing_mods(window, cx))
        {
            self.focus_overlay(window, cx);
        }
        if let Some((minimum_texts, price_texts)) = minimum_texts.zip(price_texts) {
            self.bound_inputs.reset_filters(
                revision,
                locale,
                &minimum_texts,
                &price_texts,
                window,
                cx,
            );
            self.bound_inputs.mod_count = mod_count;
            self.bound_inputs.pseudo_count = pseudo_count;
        }
        self.bound_inputs.sync_price_locale(locale, window, cx);
        for (row, specs) in desired {
            if reset {
                let [min, max] = specs;
                self.bound_inputs.rows.push(BoundRow {
                    inputs: [
                        BoundInput::new(revision, row, Bound::Min, min, window, cx),
                        BoundInput::new(revision, row, Bound::Max, max, window, cx),
                    ],
                    invalid: false,
                    pending: false,
                });
            } else {
                let index = self.bound_inputs.index(row);
                for (input, spec) in self.bound_inputs.rows[index].inputs.iter_mut().zip(specs) {
                    input.sync(spec, window, cx);
                }
            }
        }
    }

    fn price_bound_changed(
        &mut self,
        revision: u64,
        bound: Bound,
        state: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bound_inputs.revision != Some(revision)
            || self.model.read(cx).item_revision != revision
        {
            return;
        }
        let Some(inputs) = self.bound_inputs.price.as_mut() else {
            return;
        };
        let composing = state.update(cx, |state, cx| {
            state.marked_text_range(window, cx).is_some()
        });
        let input = &mut inputs[bound as usize];
        if input.composing != composing {
            input.composing = composing;
            cx.notify();
        }
        if inputs.iter().any(|input| input.composing) {
            return;
        }
        let [min, max] = inputs.each_ref().map(|input| input.state.read(cx).value());
        self.model.update(cx, |model, cx| {
            if model.edit_price_range(&min, &max) {
                cx.notify();
            }
        });
    }

    fn minimum_changed(
        &mut self,
        revision: u64,
        filter: MinimumFilter,
        state: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bound_inputs.revision != Some(revision)
            || self.model.read(cx).item_revision != revision
        {
            return;
        }
        let Some(input) = self.bound_inputs.minimums[filter as usize].as_mut() else {
            return;
        };
        let composing = state.update(cx, |state, cx| {
            state.marked_text_range(window, cx).is_some()
        });
        if input.composing != composing {
            input.composing = composing;
            cx.notify();
        }
        if composing {
            return;
        }
        let value = state.read(cx).value();
        if self
            .model
            .read(cx)
            .item
            .as_ref()
            .is_some_and(|item| item.minimum_text(filter) != Some(value.as_ref()))
        {
            self.update_model(cx, |model| model.edit_price_minimum(filter, &value));
        }
    }

    fn bound_changed(
        &mut self,
        revision: u64,
        row: ModRow,
        bound: Bound,
        state: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bound_inputs.revision != Some(revision)
            || self.model.read(cx).item_revision != revision
        {
            return;
        }
        let index = self.bound_inputs.index(row);
        let inputs = &mut self.bound_inputs.rows[index];
        let input = &mut inputs.inputs[bound as usize];
        let composing = state.update(cx, |state, cx| {
            state.marked_text_range(window, cx).is_some()
        });
        let value = state.read(cx).value();
        let composition_changed = input.composing != composing;
        input.composing = composing;
        let committed = !composing && input.value != value;
        if committed {
            input.value = value;
            input.showing_automatic = false;
            inputs.pending = true;
        }
        if !inputs.pending || inputs.inputs.iter().any(|input| input.composing) {
            if composition_changed {
                cx.notify();
            }
            return;
        }
        inputs.pending = false;
        let [min, max] = &inputs.inputs;
        let explicit = self.model.update(cx, |model, cx| {
            model.item.as_ref()?;
            let explicit = if model.edit_trade_filters(|item| {
                item.edit_bounds(row, min.explicit_text(), max.explicit_text())
            }) {
                model.status = Message::new("検索条件を更新しました", "Search filter updated");
                model.item.as_ref().map(|item| item.bounds(row))
            } else {
                model.status = Message::new(
                    "有限の数値を入力し、最小を最大以下にしてください",
                    "Use finite numbers and keep Min at or below Max",
                );
                None
            };
            cx.notify();
            explicit
        });
        inputs.invalid = explicit.is_none();
        if let Some(bounds) = explicit {
            inputs.inputs[Bound::Min as usize].spec.explicit = bounds.min;
            inputs.inputs[Bound::Max as usize].spec.explicit = bounds.max;
        }
    }
}
