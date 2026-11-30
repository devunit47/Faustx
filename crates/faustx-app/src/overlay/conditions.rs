use std::collections::HashMap;

use faustx_core::{
    GameVersion, Locale, TradeQuery, TradeStatus,
    trade_conditions::{
        ConditionEdits, ConditionField, ConditionValues, FieldEdits, GroupEdits, StatEdits,
        TradeConditions, editable_group, group_has_range, read_conditions, weighted_group,
    },
};
use faustx_data::{CatalogView, LocalizedText};
use gpui_kit::{
    Anchor, AppContext, Context, Div, Entity, EntityInputHandler, InteractiveElement,
    ParentElement, Styled, Window,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        switch::Switch,
    },
    div, px,
};

use super::{
    Overlay, active_palette, hint,
    price::{filter_choice, price_currency_choices, trade_status_label},
    sub_card, tr,
};
use crate::model::Model;

use ConditionField::{Max, Min, Option as Choice, Weight};

pub(super) struct ConditionDraft {
    status: Option<ChoiceDraft>,
    currency: ChoiceDraft,
    price: [Cell; 2],
    groups: Vec<GroupDraft>,
}

#[derive(Clone, Copy)]
pub(super) enum ConditionEditor {
    Bookmark,
    Price,
}

impl ConditionEditor {
    fn draft_mut(self, overlay: &mut Overlay) -> Option<&mut ConditionDraft> {
        match self {
            Self::Bookmark => overlay.bookmark_edit.conditions.as_mut(),
            Self::Price => overlay.external_conditions.draft.as_mut(),
        }
    }
}

struct ChoiceDraft {
    original: Option<String>,
    selected: Option<String>,
}

#[derive(Clone, Copy)]
enum ChoiceField {
    Status,
    Currency,
}

struct GroupDraft {
    kind: String,
    row: RowDraft,
    filters: Vec<FilterDraft>,
}

struct FilterDraft {
    id: String,
    name: Option<LocalizedText>,
    row: RowDraft,
}

struct RowDraft {
    original_enabled: bool,
    enabled: bool,
    removed: bool,
    cells: Vec<Cell>,
}

struct Cell {
    field: ConditionField,
    original: String,
    input: Option<Entity<InputState>>,
}

#[derive(Clone, Copy)]
struct RowAddress {
    editor: ConditionEditor,
    group: usize,
    filter: Option<usize>,
}

impl ConditionDraft {
    pub(super) fn for_official_query(
        query: &TradeQuery,
        catalog: Option<&dyn CatalogView>,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Option<Self> {
        let conditions = read_conditions(query.raw_official_payload.as_ref()?)?;
        Some(Self::new(&conditions, query.game, catalog, window, cx))
    }

    fn new(
        conditions: &TradeConditions,
        game: GameVersion,
        catalog: Option<&dyn CatalogView>,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Self {
        let mut names = HashMap::new();
        for stat in catalog.into_iter().flat_map(CatalogView::stats) {
            if stat.game == game {
                names.entry(stat.stat_id).or_insert(stat.template);
            }
        }
        Self {
            status: Some(ChoiceDraft::new(conditions.status.option_text())),
            currency: ChoiceDraft::new(conditions.price.option_text()),
            price: [Min, Max]
                .map(|field| Cell::new(field, conditions.price.text(field), true, window, cx)),
            groups: conditions
                .groups
                .iter()
                .map(|group| {
                    let editable = editable_group(group.kind);
                    let group_fields = if group_has_range(group.kind) || !editable {
                        &[Min, Max][..]
                    } else {
                        &[]
                    };
                    let filter_fields = if weighted_group(group.kind) || !editable {
                        &[Min, Max, Weight][..]
                    } else {
                        &[Min, Max][..]
                    };
                    GroupDraft {
                        kind: group.kind.to_owned(),
                        row: RowDraft::new(
                            group.enabled,
                            cells(group_fields, group.values, editable, window, cx),
                        ),
                        filters: group
                            .filters
                            .iter()
                            .map(|filter| FilterDraft {
                                id: filter.id.to_owned(),
                                name: names.get(filter.id).map(|text| (*text).to_owned()),
                                row: RowDraft::new(
                                    filter.enabled,
                                    cells(filter_fields, filter.values, editable, window, cx),
                                ),
                            })
                            .collect(),
                    }
                })
                .collect(),
        }
    }

    pub(super) fn for_query(
        query: &TradeQuery,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Self {
        Self {
            status: None,
            currency: ChoiceDraft::new(query.price_currency.clone()),
            price: [(Min, query.price_range.min), (Max, query.price_range.max)].map(
                |(field, bound)| {
                    let text = bound.map_or_else(String::new, |value| value.to_string());
                    Cell::new(field, text, true, window, cx)
                },
            ),
            groups: Vec::new(),
        }
    }

    pub(super) fn edits(
        &self,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Option<ConditionEdits> {
        self.collect_edits(&mut |input| {
            input.update(cx, |input, cx| {
                input
                    .marked_text_range(window, cx)
                    .is_none()
                    .then(|| input.value())
            })
        })
    }

    pub(super) fn has_changes(&self, cx: &Context<Overlay>) -> bool {
        self.collect_edits(&mut |input| Some(input.read(cx).value()))
            .is_some_and(|edits| !edits.is_empty())
    }

    pub(super) fn inputs(&self) -> impl Iterator<Item = &Entity<InputState>> {
        self.price
            .iter()
            .chain(self.groups.iter().flat_map(|group| {
                group
                    .row
                    .cells
                    .iter()
                    .chain(group.filters.iter().flat_map(|filter| &filter.row.cells))
            }))
            .filter_map(|cell| cell.input.as_ref())
    }

    fn collect_edits(
        &self,
        read: &mut impl FnMut(&Entity<InputState>) -> Option<gpui_kit::SharedString>,
    ) -> Option<ConditionEdits> {
        let mut edits = ConditionEdits {
            price: field_edits(&self.price, read)?,
            ..ConditionEdits::default()
        };
        if let Some(status) = &self.status {
            status.write_edit(&mut edits.status);
        }
        self.currency.write_edit(&mut edits.price);
        for (index, group) in self.groups.iter().enumerate() {
            let mut group_edits = GroupEdits {
                row: group.row.edits(read)?,
                ..GroupEdits::default()
            };
            if !group_edits.row.remove {
                for (index, filter) in group.filters.iter().enumerate() {
                    let filter_edits = filter.row.edits(read)?;
                    if !filter_edits.is_empty() {
                        group_edits.filters.insert(index, filter_edits);
                    }
                }
            }
            if !group_edits.row.is_empty() || !group_edits.filters.is_empty() {
                edits.groups.insert(index, group_edits);
            }
        }
        Some(edits)
    }

    pub(super) fn render(
        &self,
        editor: ConditionEditor,
        game: GameVersion,
        model: &Model,
        cx: &Context<Overlay>,
    ) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.status.as_ref().map(|status| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(matches!(editor, ConditionEditor::Bookmark).then(|| {
                        div()
                            .font_semibold()
                            .child(tr(locale, "条件", "Conditions"))
                    }))
                    .child(hint(
                        cx,
                        tr(
                            locale,
                            "数値欄を空にすると値を解除します。",
                            "Clear a number field to remove its value.",
                        ),
                    ))
                    .child(status.render(editor, ChoiceField::Status, game, locale, cx))
            }))
            .child(
                div()
                    .font_semibold()
                    .child(tr(locale, "検索価格", "Search price")),
            )
            .child(
                self.currency
                    .render(editor, ChoiceField::Currency, game, locale, cx),
            )
            .child(render_cells(&self.price, locale, cx))
            .children(
                self.groups
                    .iter()
                    .enumerate()
                    .filter(|(_, group)| !group.row.removed)
                    .map(|(group, draft)| {
                        let editable = editable_group(&draft.kind);
                        sub_card(active_palette(model))
                            .id(("condition-group", group))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(draft.row.render(
                                group_label(&draft.kind, locale),
                                editable.then_some(RowAddress {
                                    editor,
                                    group,
                                    filter: None,
                                }),
                                model,
                                cx,
                            ))
                            .children(
                                draft
                                    .filters
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, filter)| !filter.row.removed)
                                    .map(|(index, filter)| {
                                        div().id(("condition-filter", index)).ml_2().child(
                                            filter.row.render(
                                                stat_label(
                                                    &filter.id,
                                                    filter.name.as_ref(),
                                                    locale,
                                                ),
                                                editable.then_some(RowAddress {
                                                    editor,
                                                    group,
                                                    filter: Some(index),
                                                }),
                                                model,
                                                cx,
                                            ),
                                        )
                                    }),
                            )
                    }),
            )
    }
}

impl ChoiceDraft {
    fn new(original: Option<String>) -> Self {
        Self {
            selected: original.clone(),
            original,
        }
    }

    fn write_edit(&self, edits: &mut FieldEdits) {
        if self.selected != self.original {
            edits.insert(Choice, self.selected.clone());
        }
    }

    fn render(
        &self,
        editor: ConditionEditor,
        field: ChoiceField,
        game: GameVersion,
        locale: Locale,
        cx: &Context<Overlay>,
    ) -> Div {
        let (id, label) = match field {
            ChoiceField::Status => (
                "bookmark-listing-status",
                tr(locale, "出品状態", "Listing status"),
            ),
            ChoiceField::Currency => ("bookmark-search-currency", tr(locale, "通貨", "Currency")),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(hint(cx, label))
            .child(filter_choice(
                cx,
                (id, label),
                self.selected.clone(),
                field.choices(game, locale, self.original.as_deref()),
                false,
                Anchor::TopLeft,
                move |overlay, value, cx| {
                    if let Some(draft) = editor.draft_mut(overlay) {
                        let choice = match field {
                            ChoiceField::Status => draft.status.as_mut(),
                            ChoiceField::Currency => Some(&mut draft.currency),
                        };
                        if let Some(choice) = choice {
                            choice.selected = value;
                            cx.notify();
                        }
                    }
                },
            ))
    }
}

impl ChoiceField {
    fn choices(
        self,
        game: GameVersion,
        locale: Locale,
        original: Option<&str>,
    ) -> Vec<(Option<String>, String)> {
        let unspecified = tr(locale, "指定なし", "Not specified");
        let mut choices: Vec<_> = match self {
            Self::Status => {
                // Both games use the status options shared with the appraisal search.
                std::iter::once((None, unspecified))
                    .chain(TradeStatus::ALL.map(|status| {
                        let label = if status == TradeStatus::Any {
                            tr(locale, "すべての出品", "Any listing")
                        } else {
                            trade_status_label(status, locale)
                        };
                        (Some(status.official_option().to_owned()), label)
                    }))
                    .map(|(id, label)| (id, label.to_owned()))
                    .collect()
            }
            Self::Currency => price_currency_choices(game, locale)
                .into_iter()
                .map(|(id, label)| {
                    let label = if id.is_none() { unspecified } else { label };
                    (id, label.to_owned())
                })
                .collect(),
        };
        if let Some(original) = original
            && !choices
                .iter()
                .any(|(id, _)| id.as_deref() == Some(original))
        {
            let label = if original.trim().is_empty() {
                format!("{original:?}")
            } else {
                original.to_owned()
            };
            choices.push((Some(original.to_owned()), label));
        }
        choices
    }
}

fn stat_label<'a>(id: &'a str, name: Option<&'a LocalizedText>, locale: Locale) -> &'a str {
    name.map(|text| text.get(locale))
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(id)
}

fn group_label(kind: &str, locale: Locale) -> &str {
    match kind {
        "and" => tr(locale, "すべて一致 (and)", "All (and)"),
        "not" => tr(locale, "除外 (not)", "Exclude (not)"),
        "count" => tr(locale, "一致数 (count)", "Match count (count)"),
        "weight" => tr(locale, "加重合計 (weight)", "Weighted sum (weight)"),
        "weight2" => tr(locale, "加重合計 (weight2)", "Weighted sum (weight2)"),
        "if" => tr(locale, "条件付き (if)", "Conditional (if)"),
        "" => tr(locale, "種類不明のグループ", "Unknown group"),
        _ => kind,
    }
}

impl RowDraft {
    fn new(enabled: bool, cells: Vec<Cell>) -> Self {
        Self {
            original_enabled: enabled,
            enabled,
            removed: false,
            cells,
        }
    }

    fn edits(
        &self,
        read: &mut impl FnMut(&Entity<InputState>) -> Option<gpui_kit::SharedString>,
    ) -> Option<StatEdits> {
        if self.removed {
            return Some(StatEdits {
                remove: true,
                ..StatEdits::default()
            });
        }
        Some(StatEdits {
            remove: false,
            enabled: (self.enabled != self.original_enabled).then_some(self.enabled),
            values: field_edits(&self.cells, read)?,
        })
    }

    fn render(
        &self,
        label: &str,
        address: Option<RowAddress>,
        model: &Model,
        cx: &Context<Overlay>,
    ) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().child(label.to_owned()))
                    .children(address.map(|address| {
                        Switch::new("condition-enabled")
                            .small()
                            .label(tr(locale, "有効", "Enabled"))
                            .checked(self.enabled)
                            .on_change(cx.listener(move |overlay, enabled, _, cx| {
                                if let Some(row) = address.get_mut(overlay) {
                                    row.enabled = *enabled;
                                    cx.notify();
                                }
                            }))
                    }))
                    .children(address.map(|address| {
                        Button::new("remove-condition")
                            .small()
                            .ghost()
                            .label(tr(locale, "削除", "Remove"))
                            .on_click(cx.listener(move |overlay, _, _, cx| {
                                if let Some(row) = address.get_mut(overlay) {
                                    row.removed = true;
                                    cx.notify();
                                }
                            }))
                    }))
                    .children(address.is_none().then(|| {
                        hint(
                            cx,
                            if self.enabled {
                                tr(locale, "参照のみ・有効", "Read only · Enabled")
                            } else {
                                tr(locale, "参照のみ・無効", "Read only · Disabled")
                            },
                        )
                    })),
            )
            .child(render_cells(&self.cells, locale, cx))
    }
}

impl RowAddress {
    fn get_mut(self, overlay: &mut Overlay) -> Option<&mut RowDraft> {
        let group = self.editor.draft_mut(overlay)?.groups.get_mut(self.group)?;
        match self.filter {
            Some(index) => group.filters.get_mut(index).map(|filter| &mut filter.row),
            None => Some(&mut group.row),
        }
    }
}

fn cells(
    fields: &[ConditionField],
    values: ConditionValues<'_>,
    editable: bool,
    window: &mut Window,
    cx: &mut Context<Overlay>,
) -> Vec<Cell> {
    fields
        .iter()
        .map(|&field| Cell::new(field, values.text(field), editable, window, cx))
        .collect()
}

impl Cell {
    fn new(
        field: ConditionField,
        original: String,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Overlay>,
    ) -> Self {
        let input = editable.then(|| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(original.clone(), window, cx);
                state
            })
        });
        Self {
            field,
            original,
            input,
        }
    }
}

fn field_edits(
    cells: &[Cell],
    read: &mut impl FnMut(&Entity<InputState>) -> Option<gpui_kit::SharedString>,
) -> Option<FieldEdits> {
    let mut edits = FieldEdits::new();
    for cell in cells {
        if let Some(input) = &cell.input {
            let value = read(input)?;
            let value = value.trim();
            if value != cell.original.trim() {
                edits.insert(cell.field, (!value.is_empty()).then(|| value.to_owned()));
            }
        }
    }
    Some(edits)
}

fn render_cells(cells: &[Cell], locale: Locale, cx: &Context<Overlay>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .children(cells.iter().filter_map(|cell| {
            let label = match cell.field {
                Min => tr(locale, "最小", "Min"),
                Max => tr(locale, "最大", "Max"),
                Weight => tr(locale, "重み", "Weight"),
                Choice => return None,
            };
            if let Some(input) = &cell.input {
                Some(
                    div()
                        .flex_1()
                        .min_w(px(84.))
                        .child(hint(cx, label.to_owned()))
                        .child(Input::new(input).small().aria_label(label.to_owned())),
                )
            } else {
                (!cell.original.is_empty()).then(|| hint(cx, format!("{label} {}", cell.original)))
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::trade_conditions::{apply_edits, read_conditions};
    use serde_json::json;

    #[test]
    fn imported_choices_keep_unknown_ids_until_explicitly_replaced_or_cleared() {
        let price_path = "/query/filters/trade_filters/filters/price";
        let payload = json!({
            "query": {
                "status": {"option": "future-status"},
                "filters": {"trade_filters": {"filters": {"price": {
                    "option": "future-currency", "max": 2
                }}}}
            }
        });
        let imported = read_conditions(&payload).unwrap();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let mut status = ChoiceDraft::new(imported.status.option_text());
            let mut currency = ChoiceDraft::new(imported.price.option_text());
            for (field, draft, unknown, known) in [
                (ChoiceField::Status, &status, "future-status", "available"),
                (
                    ChoiceField::Currency,
                    &currency,
                    "future-currency",
                    match game {
                        GameVersion::Poe1 => "chaos_divine",
                        GameVersion::Poe2 => "exalted_divine",
                    },
                ),
            ] {
                for (locale, unspecified) in
                    [(Locale::Ja, "指定なし"), (Locale::En, "Not specified")]
                {
                    let choices = field.choices(game, locale, draft.original.as_deref());
                    assert_eq!(choices.first(), Some(&(None, unspecified.into())));
                    assert!(choices.iter().any(|(id, _)| id.as_deref() == Some(known)));
                    assert!(choices.contains(&(Some(unknown.into()), unknown.into())));
                    assert_eq!(draft.selected.as_deref(), Some(unknown));
                }
            }

            let mut edits = ConditionEdits {
                price: [(Max, Some("3".into()))].into(),
                ..ConditionEdits::default()
            };
            status.write_edit(&mut edits.status);
            currency.write_edit(&mut edits.price);
            let edited = apply_edits(&payload, &edits).unwrap();
            assert_eq!(edited["query"]["status"]["option"], "future-status");
            assert_eq!(
                edited.pointer(price_path),
                Some(&json!({"option": "future-currency", "max": 3}))
            );

            status.selected = None;
            currency.selected = Some("divine".into());
            status.write_edit(&mut edits.status);
            currency.write_edit(&mut edits.price);
            let edited = apply_edits(&payload, &edits).unwrap();
            assert!(edited["query"].get("status").is_none());
            assert_eq!(
                edited.pointer(price_path),
                Some(&json!({"option": "divine", "max": 3}))
            );
        }
    }
}
