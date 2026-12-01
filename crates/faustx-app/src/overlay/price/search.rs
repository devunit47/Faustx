use faustx_core::{Locale, trade_conditions::ConditionEdits};
use faustx_data::CatalogView;
use gpui_kit::{
    Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Subscription, Window,
    assets::IconName,
    base::Disableable,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    rgb,
};

use super::{
    filters::{minimum_input_hint, price_range_hint, trade_filters},
    reference::reference_price_button_state,
};
use crate::{
    model::{AppraisalPreset, ItemSelection, Model},
    overlay::{
        Overlay, active_palette, command_card,
        conditions::{ConditionDraft, ConditionEditor},
        heading, hint, section_body, section_header, tr,
    },
    theme::tint,
};

#[derive(Default)]
pub(in crate::overlay) struct ExternalConditions {
    revision: Option<u64>,
    pub(in crate::overlay) draft: Option<ConditionDraft>,
    error: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl Overlay {
    pub(in crate::overlay) fn sync_external_conditions(
        &mut self,
        model: &Entity<Model>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = model.read(cx);
        let Some(search) = state.official_external_search() else {
            self.external_conditions = ExternalConditions::default();
            return;
        };
        let revision = state.item_revision;
        if self.external_conditions.revision == Some(revision) {
            return;
        }
        let query = search.query.clone();
        let catalog = state.dictionary.clone();
        let draft = ConditionDraft::for_official_query(
            &query,
            catalog
                .as_deref()
                .map(|catalog| catalog as &dyn CatalogView),
            window,
            cx,
        );
        let subscriptions = draft
            .iter()
            .flat_map(ConditionDraft::inputs)
            .map(|input| cx.observe(input, |_, _, cx| cx.notify()))
            .collect();
        self.external_conditions = ExternalConditions {
            revision: Some(revision),
            draft,
            error: None,
            _subscriptions: subscriptions,
        };
    }

    fn submit_external_conditions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Model, &ConditionEdits) -> Result<(), &'static str>,
    ) {
        let edits = match &self.external_conditions.draft {
            Some(draft) => draft.edits(window, cx),
            None => Some(ConditionEdits::default()),
        };
        let Some(edits) = edits else {
            self.external_conditions.error =
                Some("文字入力を確定してください / Finish composing the text.");
            cx.notify();
            return;
        };
        let mut result = Ok(());
        self.update_model(cx, |model| result = action(model, &edits));
        self.external_conditions.error = result.err();
        if result.is_ok() {
            self.focus_overlay(window, cx);
        }
        cx.notify();
    }

    fn pending_search_inputs(&self, model: &Model) -> [bool; 3] {
        let pending_bounds = model.item.as_ref().is_some_and(|item| {
            item.preset == AppraisalPreset::Finished
                && self.bound_inputs.has_uncommitted_bounds(item)
        });
        let pending_minimum = model
            .item
            .as_ref()
            .is_some_and(ItemSelection::has_uncommitted_minimum)
            || self.bound_inputs.has_pending_minimum();
        let pending_price = self.bound_inputs.has_pending_price()
            || model
                .item
                .as_ref()
                .is_some_and(ItemSelection::invalid_price_range);
        [pending_bounds, pending_minimum, pending_price]
    }

    fn search_button(&self, model: &Model, cx: &Context<Self>) -> impl IntoElement {
        let locale = model.locale;
        let has_search = model.item.is_some() || model.external_search.is_some();
        let [pending_bounds, pending_minimum, pending_price] = self.pending_search_inputs(model);
        let input_pending = pending_bounds || pending_minimum || pending_price;
        let hover_ready = model.can_hover_search(input_pending, self.roll_drag.is_some());
        let palette = active_palette(model);
        let button = Button::new("search-prices")
            .small()
            .primary()
            .when(hover_ready, |button| {
                button
                    .border_1()
                    .border_color(rgb(tint(palette.accent, palette.accent_text, 55)))
            })
            .label(tr(locale, "検索", "Search"))
            .tooltip(if pending_price {
                price_range_hint(locale)
            } else if pending_minimum {
                minimum_input_hint(locale)
            } else if pending_bounds {
                tr(
                    locale,
                    "最小・最大の入力を確認してください",
                    "Check the Min and Max inputs",
                )
            } else if hover_ready {
                tr(
                    locale,
                    "公式トレードを検索（条件変更後はカーソルを合わせるだけでも検索）",
                    "Search Official Trade (hover to search after filter changes)",
                )
            } else {
                tr(
                    locale,
                    "現在の条件で公式トレードを検索",
                    "Search Official Trade using the current filters",
                )
            })
            .disabled(!has_search || !model.can_submit() || input_pending)
            .on_click(cx.listener(|overlay, _, window, cx| {
                if overlay.bound_inputs.has_pending_price() {
                    return;
                }
                overlay.update_model(cx, Model::search_prices);
                overlay.focus_overlay(window, cx);
            }));
        div()
            .id("search-prices-hover")
            .on_hover(cx.listener(|overlay, hovered: &bool, window, cx| {
                if !*hovered {
                    return;
                }
                let model = overlay.model.read(cx);
                let input_pending = overlay
                    .pending_search_inputs(model)
                    .into_iter()
                    .any(|pending| pending);
                if model.can_hover_search(input_pending, overlay.roll_drag.is_some()) {
                    overlay.update_model(cx, Model::search_prices);
                    overlay.focus_overlay(window, cx);
                }
            }))
            .child(button)
    }

    fn external_search_actions(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let changes_pending = self
            .external_conditions
            .draft
            .as_ref()
            .is_some_and(|draft| draft.has_changes(cx));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("search-external-prices")
                    .small()
                    .primary()
                    .label(tr(locale, "検索", "Search"))
                    .disabled(!model.can_submit())
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.submit_external_conditions(
                            window,
                            cx,
                            Model::search_external_prices,
                        );
                    })),
            )
            .children(model.external_bookmark_id().map(|_| {
                Button::new("overwrite-external-bookmark")
                    .small()
                    .label(tr(locale, "上書き保存", "Save changes"))
                    .tooltip(tr(
                        locale,
                        "編集中の条件を保存トレードに上書き",
                        "Save the edited filters to the original saved trade",
                    ))
                    .disabled(!model.can_save_external_bookmark())
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.submit_external_conditions(
                            window,
                            cx,
                            Model::save_external_bookmark,
                        );
                    }))
            }))
            .children(changes_pending.then(|| {
                hint(
                    cx,
                    tr(
                        locale,
                        "検索に未適用の変更あり",
                        "Changes pending for search",
                    ),
                )
            }))
    }

    pub(super) fn search_bar(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let (disabled, label, tooltip) = reference_price_button_state(
            model.item.as_ref().map(|selection| &selection.item),
            model.can_submit(),
            locale,
            model.reference_price.as_ref(),
        );
        let palette = active_palette(model);
        let external = model.official_external_search();
        command_card(palette)
            .child(section_header(palette).child(heading(tr(locale, "出品条件", "Listing filters"))))
            .child(section_body()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when(external.is_none(), |row| row.child(self.search_button(model, cx)))
                    .when(external.is_some(), |row| row.child(self.external_search_actions(model, cx)))
                    .children(
                        model
                            .item
                            .iter()
                            .flat_map(|selection| trade_filters(selection, &self.bound_inputs, locale, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .when(model.item.is_some(), |row| {
                        row.child(
                            Checkbox::new("remember-trade-filters")
                                .label(tr(locale, "出品条件を記憶", "Remember listing filters"))
                                .tooltip(tr(
                                    locale,
                                    "出品条件と Mod マージンを次回も使用",
                                    "Reuse listing filters and the modifier margin for the next item",
                                ))
                                .checked(model.settings.remember_trade_filters)
                                .on_click(cx.listener(|overlay, checked, _, cx| {
                                    overlay.update_model(cx, |model| {
                                        model.remember_trade_filters(*checked);
                                    });
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .ml_auto()
                            .child(
                                div()
                                    .id("reference-price-tooltip")
                                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                                    .child(
                                        Button::new("reference-price")
                                            .small()
                                            .label(label)
                                            .disabled(disabled)
                                            .on_click(cx.listener(|overlay, _, window, cx| {
                                                overlay.update_model(cx, Model::search_reference_price);
                                                overlay.show_appraisal(window, cx);
                                            })),
                                    ),
                            )
                            .child(official_trade_button(locale, cx)),
                    ),
            )
            .children(self.external_conditions.error.map(|error| {
                let text = error.split_once(" / ")
                    .map_or(error, |(ja, en)| tr(locale, ja, en));
                hint(cx, text)
            }))
            .children(external.and_then(|search| {
                self.external_conditions.draft.as_ref()
                    .map(|draft| draft.render(ConditionEditor::Price, search.query.game, model, cx))
            })))
    }
}

fn official_trade_button(locale: Locale, cx: &Context<Overlay>) -> Button {
    Overlay::trade_button(
        cx,
        "official-trade",
        tr(locale, "公式トレード", "Official Trade"),
        Model::price_browser_url,
    )
    .child(Icon::new(IconName::ExternalLink).small())
    .tooltip(tr(
        locale,
        "公式トレードをブラウザで開く",
        "Open Official Trade in the browser",
    ))
}
