#[cfg(test)]
use faustx_data::Catalog;
pub(super) mod bounds;
mod currency_icon;
pub(super) mod hover_fixture;
mod item_card;
mod listings;
pub(super) mod roll;

use std::{
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use faustx_core::icon_cache::official_icon_url;
use faustx_core::{
    AffixKind, CorruptedFilter, EquipmentMetrics, FracturedFilter, GameVersion, ItemRarity,
    ListedWithin, Locale, ParsedItem, ParsedModifier, ReferenceError, ReferencePrice,
    ReferencePriceResult, ReferenceSource, StatKind, TradeStatus, UnidentifiedCandidate,
    danger_mod::{DangerMod, supports_danger_mods},
    stash_search::{stash_search, stash_search_limit},
    supports_reference_price,
    trade_client::{
        LISTINGS_PER_FETCH, PriceCheckResult, PriceSummary, summarize_listings,
        unique_seller_listings,
    },
    trade_conditions::ConditionEdits,
};
use faustx_data::{CatalogView, builtin_currency_icon};
use faustx_win32::{Command, CopyMode};
use gpui_kit::{
    Anchor, AnyElement, AppContext, Bounds, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, anchored,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::theme::ActiveTheme,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
        tooltip::Tooltip,
    },
    deferred, div, point,
    prelude::FluentBuilder,
    px, rems, rgb, size,
};

use super::{
    Overlay, PriceView, SelectionButton, Tab, active_palette, badge, command_card,
    conditions::{ConditionDraft, ConditionEditor},
    freshness::{Freshness, Stage},
    heading, hint, kind_tag, pill_badge, section_body, section_card, section_header, segment, tr,
};
use crate::model::{
    AppraisalPreset, HiddenModReason, ItemSelection, Message, MinimumFilter, ModRow, Model,
    display_base_type, display_item_name, unknown_base_type,
};
use crate::theme::{Palette, category_text, readable_text, tint};
use crate::{
    settings::{ListingCardSize, SECONDS_PER_DAY},
    worker::now,
};
use bounds::{Bound, BoundInputs, FilterInput};
use item_card::ListingItemCard;
use listings::{ListingRow, listing_rows};

const BOUND_WIDTH: f32 = 56.;
const KIND_WIDTH: f32 = 80.;
const TIER_WIDTH: f32 = 32.;

#[derive(Default)]
pub(super) struct ExternalConditions {
    revision: Option<u64>,
    pub(super) draft: Option<ConditionDraft>,
    error: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl Overlay {
    pub(super) fn sync_external_conditions(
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

    pub(super) fn price_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        if let Some(selection) = &model.item
            && selection.item.rarity == ItemRarity::Currency
        {
            return Self::currency_panel(&selection.item, model, palette, cx);
        }
        let view = if self.price_view == PriceView::Comparison && model.comparison.is_none() {
            PriceView::Appraisal
        } else {
            self.price_view
        };
        let overview = section_card(palette)
            .child(
                section_header(palette)
                    .py_0p5()
                    .when(
                        view != PriceView::Appraisal || model.item.is_none(),
                        |header| header.border_color(rgb(palette.surface)),
                    )
                    .children(model.item.as_ref().map(|selection| {
                        item_heading(selection, model, palette, cx)
                            .flex_1()
                            .min_w(px(160.))
                    }))
                    .child(Self::price_actions(model, view, cx)),
            )
            .when(view == PriceView::Appraisal, |card| {
                card.children(model.item.as_ref().map(|selection| {
                    section_body()
                        .py_1()
                        .children(Self::catalog_hint(&selection.item, model, cx))
                        .child(property_controls(
                            selection,
                            &self.bound_inputs,
                            model.locale,
                            cx,
                        ))
                }))
            });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(overview)
            .child(match view {
                PriceView::History => Self::history_panel(model, cx),
                PriceView::Appraisal => self.appraisal_panel(model, palette, cx),
                PriceView::Comparison => comparison_panel(model, palette, cx),
            })
    }

    fn appraisal_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let mut panel = div().flex().flex_col().min_w_0().gap_2();
        let Some(selection) = &model.item else {
            if let Some(search) = &model.external_search {
                panel = panel.child(heading(search.title.clone()));
            } else if !model.busy {
                let instruction = if let Some(key) = &model.active_hotkey
                    && model.settings.copy_mode != CopyMode::ManualOnly
                {
                    match locale {
                        Locale::Ja => {
                            format!("PoE でアイテムにカーソルを合わせて {key} を押してください。")
                        }
                        Locale::En => format!("Hover over an item in PoE and press {key}."),
                    }
                } else {
                    tr(
                        locale,
                        "PoE でアイテムを手動コピーし、クリップボードを読み込んでください。",
                        "Copy an item manually in PoE, then read the clipboard.",
                    )
                    .to_owned()
                };
                panel = panel.child(hint(cx, instruction));
            }
            return panel.child(self.search_bar(model, cx)).children(
                model
                    .prices
                    .as_ref()
                    .map(|prices| self.price_results(prices, model, palette, cx)),
            );
        };
        panel
            .child(self.modifiers(selection, model, palette, cx))
            .when(
                selection.preset == AppraisalPreset::Finished
                    && !selection.item.modifiers.is_empty(),
                |panel| panel.child(Self::stash_search_controls(selection, locale, palette, cx)),
            )
            .child(self.search_bar(model, cx))
            .children(
                model
                    .prices
                    .as_ref()
                    .map(|prices| self.price_results(prices, model, palette, cx)),
            )
    }

    fn stash_search_controls(
        selection: &ItemSelection,
        locale: Locale,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let query = stash_search(selection.item.modifiers.iter().enumerate().filter_map(
            |(index, modifier)| {
                let row = ModRow::Modifier(index);
                selection.row_selected(row).then(|| {
                    let minimum = selection.bounds(row).effective_min(
                        modifier.trade_value(),
                        selection.margin,
                        modifier.negated,
                        modifier.auto_bound_mode(),
                    );
                    (modifier, minimum)
                })
            },
        ));
        let count = query.chars().count();
        let limit = stash_search_limit(selection.item.game);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("copy-stash-search")
                    .secondary()
                    .small()
                    .label(tr(
                        locale,
                        "選択 Mod で所持品を検索（Ctrl+F 用）",
                        "Find owned items by selected mods (Ctrl+F)",
                    ))
                    .tooltip(tr(
                        locale,
                        "選択した個別 Mod の検索文字列をコピー元の言語でコピーします。ゲームのスタッシュ検索欄（Ctrl+F）に貼り付けると、条件に合う手持ちアイテムがハイライトされます",
                        "Copies a search string for the selected modifiers in the item's language. Paste it into the in-game stash search (Ctrl+F) to highlight matching items you own",
                    ))
                    .disabled(query.is_empty())
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.copy_price_text(
                            &query,
                            Message::new("所持品検索の文字列をコピーしました", "Stash search string copied"),
                            cx,
                        );
                    })),
            )
            .when(count > 0, |row| {
                row.child(hint(cx, format!("{count} / {limit}")).text_xs())
            })
            .when(count > limit, |row| {
                row.child(div().text_xs().text_color(rgb(palette.danger)).child(tr(
                    locale,
                    "想定の文字数上限を超えています",
                    "Exceeds the estimated character limit",
                )))
            })
    }

    fn currency_panel(
        item: &ParsedItem,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let quote = model
            .reference_price
            .as_ref()
            .and_then(|result| match result {
                Ok(ReferencePriceResult::Quote(price)) => Some(price),
                _ => None,
            });
        let names = item.localized_name.as_ref();
        let english = names
            .map(|name| name.en.as_str())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| quote.map(|price| price.name.as_str()));
        let label = names
            .map(|name| name.get(locale))
            .filter(|name| !name.trim().is_empty())
            .or_else(|| (locale == Locale::En).then_some(english).flatten())
            .unwrap_or(&item.name);
        let stack = item.stack_size().filter(|&count| count > 1);
        let target_icon = |size| {
            currency_icon_sized(
                model,
                item.game,
                english.unwrap_or(label),
                quote.and_then(|price| price.icon_url.as_deref()),
                size,
            )
        };
        let header = section_header(palette)
            .child(target_icon(28.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(heading(label.to_owned()).truncate())
                    .children(
                        english
                            .filter(|name| locale == Locale::Ja && *name != label)
                            .map(|name| hint(cx, name.to_owned()).text_xs().truncate()),
                    ),
            )
            .children(stack.map(|count| {
                let count = match locale {
                    Locale::Ja => format!("所持 {count}個"),
                    Locale::En => format!("Stack {count}"),
                };
                pill_badge(count, palette.categories().currency, palette)
            }));
        let panel = section_card(palette).child(header);
        let Some(quote) = quote else {
            return panel.child(
                section_body()
                    .children(
                        model
                            .reference_price
                            .as_ref()
                            .map(|price| reference_chip(price, model, palette, cx)),
                    )
                    .when(model.can_submit() && !matches!(&model.reference_price, Some(Err(error)) if !matches!(error, ReferenceError::Unavailable)), |panel| {
                        panel.child(div().child(Self::model_button(
                            cx,
                            "load-currency-rate",
                            tr(locale, "参考価格を取得", "Load reference price"),
                            Model::search_reference_price,
                        )))
                    }),
            );
        };
        panel.child(
            section_body()
                .children(currency_rate_rows(item.game, quote, stack).map(|rate| {
                    currency_rate_card(&rate, item.game, model, palette, &target_icon, cx)
                }))
                .child(currency_footer(quote, model, palette, cx)),
        )
    }

    fn catalog_hint(item: &ParsedItem, model: &Model, cx: &Context<Self>) -> Option<Div> {
        if !has_unmatched_lines(item) {
            return None;
        }
        let locale = model.locale;
        let game = item.game;
        if model.catalog_syncing(game) {
            return Some(hint(
                cx,
                tr(locale, "公式辞書を同期中…", "Syncing official dictionary…"),
            ));
        }
        if !model.can_sync_catalog(game) {
            return None;
        }
        let (message, button) = if model.catalog_needs_sync(game) {
            (
                tr(
                    locale,
                    "公式辞書が未同期です",
                    "Official dictionary unavailable",
                )
                .to_owned(),
                tr(locale, "辞書を同期", "Sync dictionary"),
            )
        } else {
            let days = dictionary_update_age_days(item, model, now().ok()?)?;
            (
                match locale {
                    Locale::Ja => format!("未照合の項目があります（辞書更新: {days}日前）"),
                    Locale::En => {
                        format!("Some lines are unmatched (dictionary updated {days}d ago)")
                    }
                },
                tr(locale, "辞書を更新", "Update dictionary"),
            )
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(hint(cx, message))
                .child(Self::model_button(
                    cx,
                    "price-sync-catalog",
                    button,
                    move |model| model.sync_catalog(game),
                )),
        )
    }

    fn price_actions(model: &Model, view: PriceView, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let has_search = model.item.is_some() || model.external_search.is_some();
        let baseline_set = model.comparison_baseline.is_some();
        let can_set_baseline = model
            .item
            .as_ref()
            .is_some_and(|item| !item.item.raw_text.is_empty());
        let save = tr(
            locale,
            "現在の検索条件を保存トレードに追加",
            "Save current filters to Saved Trades",
        );
        let baseline = if baseline_set {
            tr(locale, "比較元のセットを解除", "Clear comparison baseline")
        } else {
            tr(
                locale,
                "このアイテムを比較元にセット",
                "Set as comparison baseline",
            )
        };
        let count = model.local.history.len();
        let history = match locale {
            Locale::Ja => format!("履歴 ({count}件)"),
            Locale::En => format!("History ({count})"),
        };
        let history_target = if view == PriceView::History {
            PriceView::Appraisal
        } else {
            PriceView::History
        };
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1p5()
            .ml_auto()
            .when(view == PriceView::History, |row| {
                row.child(
                    Self::price_view_button("back-to-appraisal", PriceView::Appraisal, cx)
                        .label(tr(locale, "査定に戻る", "Back to appraisal")),
                )
            })
            .when(
                view != PriceView::History && model.comparison.is_some(),
                |row| {
                    row.child(
                        segment(cx).children([
                            Self::price_view_button("appraisal", PriceView::Appraisal, cx)
                                .label(tr(locale, "査定", "Appraisal"))
                                .highlight_selected(view == PriceView::Appraisal),
                            Self::price_view_button("comparison", PriceView::Comparison, cx)
                                .label(tr(locale, "比較", "Compare"))
                                .highlight_selected(view == PriceView::Comparison),
                        ]),
                    )
                },
            )
            .child(Self::reload_item_button(locale, cx))
            .child(
                utility_button(Button::new("save-trade"), IconName::BookmarkPlus)
                    .tooltip(save)
                    .accessibility_label(save)
                    .disabled(!has_search || !model.can_submit())
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.update_model(cx, Model::save_prices);
                    })),
            )
            .when(can_set_baseline || baseline_set, |row| {
                row.child(
                    utility_button(Button::new("comparison-baseline"), IconName::Scale)
                        .tooltip(baseline)
                        .accessibility_label(baseline)
                        .highlight_selected(baseline_set)
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            overlay.update_model(cx, Model::toggle_comparison_baseline);
                        })),
                )
            })
            .child(
                utility_button(
                    Self::price_view_button("history", history_target, cx),
                    IconName::Clock,
                )
                .tooltip(history.clone())
                .accessibility_label(history)
                .highlight_selected(view == PriceView::History),
            )
    }

    fn reload_item_button(locale: Locale, cx: &Context<Self>) -> Button {
        let label = tr(
            locale,
            "クリップボードから再読込",
            "Read item from clipboard",
        );
        utility_button(Button::new("clipboard"), IconName::ClipboardPaste)
            .tooltip(label)
            .accessibility_label(label)
            .on_click(cx.listener(|_, _, window, cx| {
                cx.spawn_in(window, async move |overlay, cx| {
                    let result =
                        faustx_win32::read_clipboard_text().map_err(|error| error.to_string());
                    drop(cx.update(|window, cx| {
                        overlay.update(cx, |overlay, cx| {
                            overlay.update_model(cx, |model| model.load_manual_clipboard(result));
                            overlay.show_appraisal(window, cx);
                        })
                    }));
                })
                .detach();
            }))
    }

    fn price_view_button(id: &'static str, view: PriceView, cx: &Context<Self>) -> Button {
        Button::new(id)
            .small()
            .ghost()
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.focus_overlay(window, cx);
                overlay.clear_listing_hover();
                overlay.price_view = view;
                overlay.scroll_to_top();
                cx.notify();
            }))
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

    fn search_bar(&self, model: &Model, cx: &Context<Self>) -> Div {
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

    fn modifiers(
        &self,
        selection: &ItemSelection,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let registered = model.settings.danger_mods.for_game(selection.item.game);
        let danger = danger_mods(&selection.item, registered);
        let warning_count = danger
            .iter()
            .flatten()
            .filter(|(_, marked)| *marked)
            .count();
        let danger_for_row = |row| match row {
            ModRow::Modifier(index) => danger.as_ref()?.get(index),
            _ => None,
        };
        let total = selection.rows().count();
        let mut section = section_card(palette)
            .child(condition_toolbar(
                selection,
                self.roll_layout_check.as_ref(),
                locale,
                palette,
                cx,
            ))
            .when(warning_count != 0, |section| {
                section.child(div().px_2().py_1().text_color(rgb(palette.danger)).child(
                    match locale {
                        Locale::Ja => format!("危険 Mod: {warning_count} 件"),
                        Locale::En => format!("Dangerous mods: {warning_count}"),
                    },
                ))
            });
        if selection.preset == AppraisalPreset::BaseItem {
            return section.child(
                hint(
                    cx,
                    tr(
                        locale,
                        "ベースアイテム検索モード（装備性能・Mod 条件は適用されません）",
                        "Base item search · Equipment metrics and modifier filters are paused",
                    ),
                )
                .px_2()
                .py_1p5(),
            );
        }
        if selection.conditions_collapsed {
            return section;
        }
        if total == 0 {
            return section.child(
                hint(cx, tr(locale, "Mod がありません。", "No modifiers."))
                    .px_2()
                    .py_1p5(),
            );
        }
        let hidden_count = selection.hidden_filter_count();
        if !selection.show_hidden_mods && hidden_count == total && warning_count == 0 {
            let message = match locale {
                Locale::Ja => format!("採用されにくい条件が {hidden_count} 件非表示です"),
                Locale::En => format!("{hidden_count} low-priority filters hidden"),
            };
            return section.child(hint(cx, message).text_xs().px_2().py_1p5());
        }
        section = section.child(condition_header(
            selection,
            self.roll_layout_check.as_ref(),
            locale,
            cx,
        ));
        let modifiers = selection.item.modifiers.iter().enumerate();
        for row in (0..selection.equipment.len())
            .map(ModRow::Equipment)
            .chain(
                modifiers
                    .clone()
                    .filter(|(_, modifier)| modifier.kind == StatKind::Implicit)
                    .map(|(index, _)| ModRow::Modifier(index)),
            )
            .chain((0..selection.pseudos.len()).map(ModRow::Pseudo))
            .chain(
                modifiers
                    .filter(|(_, modifier)| modifier.kind != StatKind::Implicit)
                    .map(|(index, _)| ModRow::Modifier(index)),
            )
            .filter(|&row| {
                selection.is_row_visible(row)
                    || danger_for_row(row).is_some_and(|(_, marked)| *marked)
            })
        {
            section = section.child(self.condition_row(
                selection,
                row,
                danger_for_row(row),
                locale,
                palette,
                cx,
            ));
        }
        section
    }

    fn condition_row(
        &self,
        selection: &ItemSelection,
        row: ModRow,
        danger: Option<&(DangerMod, bool)>,
        locale: Locale,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let reason = selection
            .hidden_reason(row)
            .filter(|_| selection.show_hidden_mods)
            .map(|reason| hidden_reason_text(reason, locale));
        let (matched, kind, tier, text) = match row {
            ModRow::Modifier(index) => {
                let modifier = &selection.item.modifiers[index];
                (
                    modifier.is_matched(),
                    mod_kind(modifier, locale, palette),
                    modifier.tier,
                    mod_text(modifier, selection.item.source_locale, locale, reason, cx),
                )
            }
            ModRow::Pseudo(index) => {
                let pseudo = &selection.item.pseudos[index];
                (
                    true,
                    kind_tag(
                        tr(locale, "疑似", "Pseudo"),
                        palette.categories().pseudo,
                        palette,
                    ),
                    None,
                    condition_value(
                        pseudo.label.get(locale),
                        selection.row_roll(row).0.map(|value| value.to_string()),
                        reason,
                        cx,
                    ),
                )
            }
            ModRow::Equipment(index) => {
                let metric = &selection.equipment[index];
                let kind = if metric.weapon {
                    tr(locale, "武器", "Weapon")
                } else {
                    tr(locale, "防具", "Armour")
                };
                (
                    true,
                    kind_tag(kind, palette.categories().equipment, palette),
                    None,
                    condition_value(
                        metric.label(locale),
                        metric.value.map(compact_number),
                        reason,
                        cx,
                    ),
                )
            }
        };
        let (id, name) = condition_checkbox_label(selection, row, locale);
        let check = Checkbox::new(id)
            .tooltip(tr(locale, "この条件を検索に使う", "Use this search filter"))
            .accessibility_label(name)
            .checked(selection.row_selected(row))
            .disabled(!matched)
            .on_click(cx.listener(move |overlay, checked, _, cx| {
                overlay.update_model(cx, |model| {
                    model.update_trade_filters(|item| item.set_row_selected(row, *checked));
                });
            }));
        let marked = danger.is_some_and(|(_, marked)| *marked);
        table_row(cx)
            .when(selection.row_selected(row), |row| {
                row.bg(rgb(tint(palette.panel, palette.accent, 11)))
            })
            .when(marked, |row| {
                row.bg(rgb(tint(palette.panel, palette.danger, 24)))
            })
            .child(div().w(px(20.)).flex_shrink_0().child(check))
            .child(
                div()
                    .flex()
                    .w(px(KIND_WIDTH))
                    .flex_shrink_0()
                    .child(kind.max_w_full().px_1()),
            )
            .child(tier_cell(tier, palette, cx))
            .child(
                text.when(marked, |text| text.text_color(rgb(palette.danger)))
                    .flex_1()
                    .min_w_0()
                    .children(self.roll_slider(selection, row, locale, cx)),
            )
            .children(danger.map(|(entry, marked)| {
                danger_mod_button(id.1, selection.item.game, entry, *marked, locale, cx)
            }))
            .child(self.mod_bounds_controls(row, matched, locale))
    }

    fn mod_bounds_controls(&self, row: ModRow, matched: bool, locale: Locale) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .children([Bound::Min, Bound::Max].map(|bound| {
                div()
                    .w(px(BOUND_WIDTH))
                    .children(self.bound_inputs.state(row, bound).map(|input| {
                        Input::new(input)
                            .small()
                            .disabled(!matched)
                            .aria_label(bound.caption(locale))
                    }))
            }))
    }
}

fn condition_value(
    label: &str,
    value: Option<String>,
    reason: Option<&str>,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .child(value.map_or_else(|| label.to_owned(), |value| format!("{label}  ·  {value}")))
        .children(reason.map(|text| hint(cx, text).text_xs().line_height(rems(13. / 16.))))
}

fn item_heading(
    selection: &ItemSelection,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let item = &selection.item;
    let locale = model.locale;
    let categories = palette.categories();
    let rarity_color = match item.rarity {
        ItemRarity::Rare => categories.rare,
        ItemRarity::Unique => categories.unique,
        ItemRarity::Magic => categories.magic,
        ItemRarity::Currency => categories.currency,
        ItemRarity::Gem => categories.gem,
        ItemRarity::DivinationCard => categories.divination,
        _ => categories.equipment,
    };
    let exact_label =
        if item.rarity == ItemRarity::Unique && selection.preset == AppraisalPreset::Finished {
            display_item_name(item, locale)
        } else {
            display_base_type(item, locale)
        };
    let name = if let Some(category) = item.category.as_deref() {
        let category = category_label(item.game, category, locale);
        let exact_hint = tr(
            locale,
            "同じベースタイプまたは固有名で検索",
            "Match the base type or unique name",
        );
        let category_hint = tr(locale, "カテゴリ全体を検索", "Search the entire category");
        segment(cx)
            .flex_nowrap()
            .min_w_0()
            .max_w_full()
            .child(
                segment_button(
                    cx,
                    "scope-base",
                    exact_label.clone(),
                    selection.scope_base,
                    |model| {
                        model.update_trade_filters(|item| item.scope_base = true);
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .max_w(px(272.))
                .tooltip(format!("{exact_label}\n{exact_hint}")),
            )
            .child(
                segment_button(
                    cx,
                    "scope-category",
                    category.clone(),
                    !selection.scope_base,
                    |model| {
                        model.update_trade_filters(|item| item.scope_base = false);
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .tooltip(format!("{category}\n{category_hint}")),
            )
    } else {
        div().min_w_0().max_w_full().child(
            heading(exact_label.clone())
                .truncate()
                .id("appraised-item-name")
                .tooltip(move |window, cx| Tooltip::new(exact_label.clone()).build(window, cx)),
        )
    };
    div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(name)
        .child(pill_badge(
            rarity_name(item.rarity, locale),
            rarity_color,
            palette,
        ))
        .children(
            item_flags(item, locale)
                .into_iter()
                .map(|flag| badge(flag, cx.theme().muted_foreground)),
        )
        .children(
            item.metrics
                .as_ref()
                .and_then(|metrics| equipment_badges(metrics, palette)),
        )
        .children(
            model
                .reference_price
                .as_ref()
                .map(|price| reference_chip(price, model, palette, cx)),
        )
}

fn reference_chip(
    price: &Result<ReferencePriceResult, ReferenceError>,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let price = match price {
        Ok(ReferencePriceResult::Quote(price)) => price,
        Ok(ReferencePriceResult::Unidentified {
            unidentified_candidates,
        }) => {
            return candidate_prices(unidentified_candidates, model, palette, cx);
        }
        Err(error) => return reference_error(error, model, cx),
    };
    let source = reference_source_label(price.source, locale);
    let unit = reference_unit(&price.base_currency);
    let divine = price.divine_amount.map_or_else(String::new, |value| {
        format!(" ({} div)", compact_number(value))
    });
    let trend = price
        .change_7d_percent
        .map_or_else(String::new, |change| format!(" · 7d {change:+.1}%"));
    let color = rgb(readable_text(palette.highlight, palette.surface));
    let label = format!(
        "{source} · {} {unit}{divine}{trend}",
        compact_number(price.base_amount)
    );
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .max_w_full()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(badge(label, color.into()))
                .children(reference_sparkline(&price.sparkline_7d, palette, cx))
                .children(reference_refresh(Some(price), model, palette, cx)),
        )
        .when(!price.related.is_empty(), |chip| {
            let quotes = price
                .related
                .iter()
                .map(|quote| {
                    let name = quote
                        .localized_name
                        .as_ref()
                        .map(|name| name.get(locale))
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&quote.name);
                    format!(
                        "{name} {} {}",
                        compact_number(quote.base_amount),
                        reference_unit(&quote.base_currency)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let text = format!("{} · {quotes}", tr(locale, "関連", "Related"));
            chip.child(
                hint(cx, text.clone())
                    .text_xs()
                    .truncate()
                    .id("related-reference-prices")
                    .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx)),
            )
        })
}

fn reference_error(error: &ReferenceError, model: &Model, cx: &Context<Overlay>) -> Div {
    let locale = model.locale;
    let message = match error {
        ReferenceError::Unavailable => tr(
            locale,
            "このアイテム・リーグの参考価格はありません",
            "No reference price for this item or league",
        ),
        ReferenceError::Status(429) => tr(
            locale,
            "相場の取得が制限されています。時間をおいて再試行してください",
            "Price requests are rate-limited. Wait before retrying.",
        ),
        _ => tr(
            locale,
            "相場を取得できませんでした。接続を確認して再試行してください",
            "Could not load prices. Check your connection and retry.",
        ),
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(hint(cx, message).text_xs())
        .when(!matches!(error, ReferenceError::Unavailable), |row| {
            row.child(
                Overlay::model_button(
                    cx,
                    "retry-reference-price",
                    tr(locale, "再試行", "Retry"),
                    Model::refresh_reference_price,
                )
                .disabled(!model.can_submit())
                .tooltip(message),
            )
        })
}

pub(super) fn reference_source_label(source: ReferenceSource, locale: Locale) -> &'static str {
    match source {
        ReferenceSource::CustomRate => tr(locale, "カスタムレート", "Custom rate"),
        ReferenceSource::OfficialExchange => tr(locale, "公式 Exchange", "Official Exchange"),
        ReferenceSource::PoeNinja => "poe.ninja",
    }
}

struct CurrencyUnit {
    id: &'static str,
    en: &'static str,
    ja: &'static str,
}

const CHAOS: CurrencyUnit = CurrencyUnit {
    id: "chaos",
    en: "Chaos Orb",
    ja: "カオスオーブ",
};
const EXALTED: CurrencyUnit = CurrencyUnit {
    id: "exalted",
    en: "Exalted Orb",
    ja: "高貴なオーブ",
};
const DIVINE: CurrencyUnit = CurrencyUnit {
    id: "divine",
    en: "Divine Orb",
    ja: "神のオーブ",
};

pub(super) fn major_currency_names(
    game: GameVersion,
    to: crate::settings::MajorCurrency,
) -> (&'static str, &'static str) {
    use crate::settings::MajorCurrency;
    let unit = match (game, to) {
        (_, MajorCurrency::Divine) => DIVINE,
        (GameVersion::Poe1, MajorCurrency::Base) => CHAOS,
        (GameVersion::Poe2, MajorCurrency::Base) => EXALTED,
    };
    (unit.ja, unit.en)
}

struct CurrencyRate {
    unit: CurrencyUnit,
    amount: Option<f64>,
    stack: Option<(u32, Option<f64>)>,
}

impl CurrencyRate {
    fn inverse_label(&self, locale: Locale) -> Option<String> {
        let inverse = self
            .amount
            .filter(|&amount| 0.0 < amount && amount < 1.0)?
            .recip();
        let value = currency_number(inverse.is_finite().then_some(inverse)?);
        let unit = &self.unit;
        Some(match locale {
            Locale::Ja => format!("参考: 1 {} ≒ {value} 個", unit.ja),
            Locale::En => format!("Ref: 1 {} ≈ {value}", unit.en),
        })
    }
}

fn currency_rate_card(
    rate: &CurrencyRate,
    game: GameVersion,
    model: &Model,
    palette: Palette,
    target_icon: &impl Fn(f32) -> Div,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let unit = tr(locale, rate.unit.ja, rate.unit.en);
    let line = |count, amount, color| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(target_icon(16.))
            .child(div().child(currency_quantity(count, locale)))
            .child(hint(cx, "→"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .font_bold()
                    .text_color(color)
                    .child(currency_amount(amount)),
            )
            .child(currency_icon_sized(model, game, rate.unit.en, None, 20.))
            .child(div().w(px(96.)).flex_shrink_0().child(unit))
    };
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .px_3()
        .py_2()
        .child(line(1, rate.amount, cx.theme().foreground))
        .children(rate.stack.map(|(count, total)| {
            line(
                count,
                total,
                rgb(readable_text(palette.highlight, palette.surface)).into(),
            )
        }))
        .children(rate.inverse_label(locale).map(|label| {
            hint(cx, label)
                .text_xs()
                .text_right()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_1()
        }))
}

fn currency_rate_rows(
    game: GameVersion,
    price: &ReferencePrice,
    count: Option<u32>,
) -> impl Iterator<Item = CurrencyRate> {
    let base = match game {
        GameVersion::Poe1 => CHAOS,
        GameVersion::Poe2 => EXALTED,
    };
    [
        (base, Some(price.base_amount)),
        (DIVINE, price.divine_amount),
    ]
    .into_iter()
    .filter(|(unit, _)| !price.name.eq_ignore_ascii_case(unit.en))
    .map(move |(unit, amount)| {
        let amount = amount.filter(|amount| amount.is_finite() && *amount > 0.0);
        let stack = count.filter(|&count| count > 1).map(|count| {
            let total = amount
                .map(|amount| amount * f64::from(count))
                .filter(|total| total.is_finite());
            (count, total)
        });
        CurrencyRate {
            unit,
            amount,
            stack,
        }
    })
}

pub(super) fn currency_number(value: f64) -> String {
    if 0.0 < value && value < 0.01 {
        return "<0.01".into();
    }
    let rounded = if value < 1e14 {
        // Account for a half-cent represented one float below the exact midpoint.
        (value * 100.0).next_up().round() / 100.0
    } else {
        value
    };
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn currency_quantity(count: u32, locale: Locale) -> String {
    match locale {
        Locale::Ja => format!("{count}個"),
        Locale::En => count.to_string(),
    }
}

fn currency_amount(amount: Option<f64>) -> String {
    amount.map_or_else(|| "—".into(), currency_number)
}

fn currency_source_label(source: ReferenceSource, locale: Locale) -> String {
    let source = reference_source_label(source, locale);
    format!("{}: {source}", tr(locale, "出典", "Source"))
}

pub(super) fn currency_trend_label(unit: Option<&str>, locale: Locale) -> String {
    let name = match unit {
        Some("Chaos Orb") => tr(locale, "カオス", "Chaos"),
        Some("Exalted Orb") => tr(locale, "高貴", "Exalted"),
        Some("Divine Orb") => tr(locale, "神", "Divine"),
        Some(name) => name,
        None => return tr(locale, "過去7日推移", "7d trend").into(),
    };
    match locale {
        Locale::Ja => format!("過去7日({name}建て)"),
        Locale::En => format!("7d ({name})"),
    }
}

fn currency_change_label(change: f64) -> String {
    let sign = if change < 0.0 {
        "−"
    } else if change > 0.0 {
        "+"
    } else {
        "±"
    };
    format!("{sign}{}%", currency_number(change.abs()))
}

fn reference_refresh(
    price: Option<&ReferencePrice>,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Option<Div> {
    let freshness = Freshness::for_price(price?, model.locale)?;
    let disabled = !model.can_submit() || !freshness.can_refresh();
    let button = Overlay::model_button(
        cx,
        "refresh-reference-price",
        freshness.refresh_label(model.locale),
        Model::refresh_reference_price,
    )
    .disabled(disabled);
    let button = match freshness.stage {
        Stage::Fresh => button.ghost(),
        Stage::Aging => button.outline(),
        Stage::Stale => button.primary(),
    };
    let tooltip = freshness.tooltip.clone();
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(freshness.label("reference-price-age", palette, cx))
            .child(
                div()
                    .id("refresh-reference-price-tooltip")
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(button),
            ),
    )
}

fn currency_footer(
    quote: &ReferencePrice,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let change = quote.change_7d_percent.filter(|change| change.is_finite());
    let sparkline = reference_sparkline(&quote.sparkline_7d, palette, cx);
    div()
        .border_t_1()
        .border_color(cx.theme().border)
        .pt_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(hint(cx, currency_source_label(quote.source, locale)).text_xs())
                .children(reference_refresh(Some(quote), model, palette, cx)),
        )
        .when(change.is_some() || sparkline.is_some(), |footer| {
            footer.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(hint(
                        cx,
                        currency_trend_label(quote.trend_currency.as_deref(), locale),
                    ))
                    .children(change.map(|change| {
                        let color = if change > 0.0 {
                            rgb(readable_text(palette.success, palette.surface)).into()
                        } else if change < 0.0 {
                            rgb(readable_text(palette.danger, palette.surface)).into()
                        } else {
                            cx.theme().muted_foreground
                        };
                        div().text_color(color).child(currency_change_label(change))
                    }))
                    .children(sparkline),
            )
        })
}

pub(super) fn currency_icon_sized(
    model: &Model,
    game: GameVersion,
    name: &str,
    quote_icon: Option<&str>,
    size: f32,
) -> Div {
    let slot = div().size(px(size)).flex_shrink_0();
    let Some(directory) = model.data_dir.as_deref() else {
        return slot;
    };
    let entry = model.dictionary.as_ref().and_then(|catalog| {
        catalog
            .currencies()
            .find(|entry| entry.game == game && (entry.name.en == name || entry.name.ja == name))
    });
    let url = entry
        .and_then(|entry| entry.icon_path)
        .and_then(official_icon_url)
        .or_else(|| {
            let unit = [CHAOS, EXALTED, DIVINE]
                .into_iter()
                .find(|unit| name == unit.en || name == unit.ja)?;
            builtin_currency_icon(game, unit.id).and_then(official_icon_url)
        })
        .or_else(|| quote_icon.and_then(official_icon_url));
    slot.children(url.map(|url| currency_icon::image(directory, url)))
}

fn oldest_candidate_quote(candidates: &[UnidentifiedCandidate]) -> Option<&ReferencePrice> {
    candidates
        .iter()
        .filter_map(|candidate| candidate.price.as_ref())
        .filter_map(|price| Some((price.fetched_at_unix_secs?, price)))
        .min_by_key(|(fetched, _)| *fetched)
        .map(|(_, price)| price)
}

fn candidate_prices(
    candidates: &[UnidentifiedCandidate],
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let oldest = oldest_candidate_quote(candidates);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_xs()
        .child(heading(tr(locale, "未鑑定候補", "Unidentified candidates")))
        .children(candidates.iter().enumerate().map(|(index, candidate)| {
            let name = candidate.name.get(locale);
            let name = if name.is_empty() {
                &candidate.name.en
            } else {
                name
            };
            let text = candidate.price.as_ref().map_or_else(
                || name.to_owned(),
                |price| {
                    format!(
                        "{name} · {} {} · poe.ninja",
                        compact_number(price.base_amount),
                        reference_unit(&price.base_currency)
                    )
                },
            );
            hint(cx, text.clone())
                .truncate()
                .id(("unidentified-candidate", index))
                .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        }))
        .children(reference_refresh(oldest, model, palette, cx))
}

fn reference_unit(currency: &str) -> &str {
    match currency {
        "Chaos Orb" => "c",
        "Exalted Orb" => "ex",
        unit => unit,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "A bounded chart height is converted to GPUI pixels."
)]
fn reference_sparkline(
    points: &[Option<f64>],
    palette: Palette,
    cx: &Context<Overlay>,
) -> Option<Div> {
    let points = &points[points.len().saturating_sub(7)..];
    let mut valid = points
        .iter()
        .flatten()
        .copied()
        .filter(|value| value.is_finite());
    let first = valid.next()?;
    let second = valid.next()?;
    let (min, max, last) = valid.fold(
        (first.min(second), first.max(second), second),
        |(min, max, _), point| (min.min(point), max.max(point), point),
    );
    let trend = if last > first {
        palette.success
    } else if last < first {
        palette.danger
    } else {
        palette.highlight
    };
    let scale = min.abs().max(max.abs()).max(1.0);
    let span = max / scale - min / scale;
    Some(
        div()
            .flex()
            .items_end()
            .gap(px(1.))
            .h(px(12.))
            .children(points.iter().map(|point| {
                let Some(value) = point.filter(|value| value.is_finite()) else {
                    return div().w(px(2.)).h(px(1.)).bg(cx.theme().border);
                };
                let height = if span > 0. {
                    2. + 10. * ((value / scale - min / scale) / span)
                } else {
                    7.
                };
                div().w(px(2.)).h(px(height as f32)).bg(rgb(trend))
            })),
    )
}

fn compact_number(value: f64) -> String {
    if value.abs() < 0.01 {
        return value.to_string();
    }
    format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn comparison_panel(model: &Model, palette: Palette, cx: &Context<Overlay>) -> Div {
    let (Some(baseline), Some(candidate), Some(comparison)) =
        (&model.comparison_baseline, &model.item, &model.comparison)
    else {
        return div();
    };
    let locale = model.locale;
    let readable = |color| rgb(readable_text(color, palette.panel)).into();
    let colors = [
        readable(palette.success),
        readable(palette.danger),
        readable(palette.secondary),
    ];
    let mut panel = section_card(palette)
        .child(section_header(palette).child(heading(format!(
            "{} → {}",
            display_item_name(baseline, locale),
            display_item_name(&candidate.item, locale)
        ))))
        .child(
            comparison_columns(
                tr(locale, "項目", "Stat").into(),
                [
                    tr(locale, "比較元", "Baseline").into(),
                    tr(locale, "比較対象", "Candidate").into(),
                    tr(locale, "増減", "Change").into(),
                ],
                colors[2],
                cx,
            )
            .bg(rgb(palette.surface)),
        );
    if comparison.metrics.is_empty() && comparison.stats.is_empty() {
        panel = panel.child(section_body().child(hint(
            cx,
            tr(
                locale,
                "比較できる装備値・Mod はありません",
                "No comparable equipment metrics or modifiers",
            ),
        )));
    }
    panel
        .children(comparison.metrics.iter().map(|row| {
            comparison_row(
                metric_label(&row.metric, locale),
                row.baseline,
                row.candidate,
                row.delta,
                colors,
                cx,
            )
        }))
        .children(comparison.stats.iter().map(|row| {
            let label = row.label.get(locale);
            let label = if label.is_empty() {
                &row.stat_id
            } else {
                label
            };
            comparison_row(
                label.into(),
                row.baseline_value,
                row.candidate_value,
                Some(row.delta),
                colors,
                cx,
            )
        }))
}

fn comparison_row(
    label: String,
    baseline: Option<f64>,
    candidate: Option<f64>,
    delta: Option<f64>,
    [success, danger, muted]: [gpui_kit::Hsla; 3],
    cx: &Context<Overlay>,
) -> Div {
    let number = |value: Option<f64>| value.map_or_else(|| "—".to_owned(), compact_number);
    let (change, color) = match delta {
        Some(delta) if delta > 0.0 => (format!("+{}", compact_number(delta)), success),
        Some(delta) if delta < 0.0 => (compact_number(delta), danger),
        Some(_) => ("0".to_owned(), muted),
        None => ("—".to_owned(), muted),
    };
    comparison_columns(
        label,
        [number(baseline), number(candidate), change],
        color,
        cx,
    )
}

fn comparison_columns(
    label: String,
    [baseline, candidate, delta]: [String; 3],
    delta_color: gpui_kit::Hsla,
    cx: &Context<Overlay>,
) -> Div {
    let value = |text: String| div().w(px(72.)).flex_shrink_0().text_right().child(text);
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .text_sm()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().child(label))
        .child(value(baseline))
        .child(value(candidate))
        .child(value(delta).text_color(delta_color))
}

fn metric_label(metric: &str, locale: Locale) -> String {
    let base = metric.trim_end_matches("_at_q20");
    let label = match base {
        "physical_dps" => tr(locale, "物理 DPS", "Physical DPS"),
        "total_dps" => tr(locale, "総 DPS", "Total DPS"),
        "armour" => tr(locale, "アーマー", "Armour"),
        "evasion" => tr(locale, "回避力", "Evasion"),
        "energy_shield" => tr(locale, "エナジーシールド", "Energy Shield"),
        "ward" => tr(locale, "ウォード", "Ward"),
        _ => base,
    };
    if metric.ends_with("_at_q20") {
        format!("{label} Q20")
    } else {
        label.into()
    }
}

fn equipment_badges(metrics: &EquipmentMetrics, palette: Palette) -> Option<Div> {
    let labels = equipment_labels(metrics);
    (!labels.is_empty()).then(|| {
        div().flex().flex_wrap().items_center().gap_1().children(
            labels
                .into_iter()
                .map(|label| pill_badge(label, palette.categories().equipment, palette)),
        )
    })
}

fn equipment_labels(metrics: &EquipmentMetrics) -> Vec<String> {
    let mut labels = Vec::new();
    if let Some(total) = metrics.total_dps {
        let mut detail = Vec::new();
        if let Some(physical) = metrics.physical_dps {
            detail.push(format!("pDPS {physical:.1}"));
        }
        if let Some(q20) = metrics.total_dps_at_q20 {
            detail.push(format!("Q20 {q20:.1}"));
        }
        let label = if detail.is_empty() {
            format!("DPS {total:.1}")
        } else {
            format!("DPS {total:.1} ({})", detail.join(" / "))
        };
        labels.push(label);
    }
    for (label, value, q20) in [
        ("AR", metrics.armour, metrics.armour_at_q20),
        ("EV", metrics.evasion, metrics.evasion_at_q20),
        ("ES", metrics.energy_shield, metrics.energy_shield_at_q20),
        ("Ward", metrics.ward, metrics.ward_at_q20),
    ] {
        if let Some(value) = value {
            labels.push(q20.map_or_else(
                || format!("{label} {value:.0}"),
                |q20| format!("{label} {value:.0} (Q20 {q20:.0})"),
            ));
        }
    }
    labels
}

fn category_label(game: GameVersion, category: &str, locale: Locale) -> String {
    let names = faustx_core::trade_category_names(game, category);
    let Some((ja, en)) = names else {
        return tr(locale, "カテゴリ全体", "Entire category").into();
    };
    match locale {
        Locale::Ja => format!("すべての{ja}"),
        Locale::En => format!("All {en}"),
    }
}

#[cfg(test)]
mod category_label_tests {
    use faustx_core::parse_item_text;
    use faustx_data::Catalog;

    use super::*;

    #[test]
    fn flask_labels_follow_the_trade_category_in_both_locales() {
        for (game, class, category, ja, en) in [
            (
                GameVersion::Poe1,
                "ライフフラスコ",
                "flask",
                "すべてのフラスコ",
                "All flasks",
            ),
            (
                GameVersion::Poe2,
                "ライフフラスコ",
                "flask.life",
                "すべてのライフフラスコ",
                "All life flasks",
            ),
            (
                GameVersion::Poe2,
                "マナフラスコ",
                "flask.mana",
                "すべてのマナフラスコ",
                "All mana flasks",
            ),
            (
                GameVersion::Poe2,
                "チャーム",
                "flask.charm",
                "すべてのチャーム",
                "All charms",
            ),
        ] {
            let text = format!("アイテムクラス: {class}\nレアリティ: ノーマル\nテストベース");
            let item = parse_item_text(&text, &Catalog::default(), Some(game)).unwrap();
            let actual_category = item.category.as_deref().unwrap();
            assert_eq!(actual_category, category);
            assert_eq!(category_label(game, actual_category, Locale::Ja), ja);
            assert_eq!(category_label(game, actual_category, Locale::En), en);
        }
    }
}

fn utility_button(button: Button, icon: IconName) -> Button {
    button
        .secondary()
        .outline()
        .with_size(px(28.))
        .icon(Icon::new(icon).size(px(16.)))
}

fn minimum_input_hint(locale: Locale) -> &'static str {
    tr(
        locale,
        "下限を半角の整数で入力してください",
        "Enter the minimum as a whole number using digits 0–9",
    )
}

fn minimum_controls(
    selection: &ItemSelection,
    filter: MinimumFilter,
    input: &FilterInput,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let invalid = selection.invalid_minimum(filter);
    let (name, label, width) = match filter {
        MinimumFilter::ItemLevel => (
            "ilvl",
            tr(locale, "アイテムレベルの下限", "Minimum item level"),
            50.,
        ),
        MinimumFilter::GemLevel => (
            "Gem Lv",
            tr(locale, "ジェムレベルの下限", "Minimum gem level"),
            46.,
        ),
        MinimumFilter::Quality => ("Q", tr(locale, "品質の下限", "Minimum quality"), 46.),
        MinimumFilter::Sockets => (
            tr(locale, "ソケット", "Sockets"),
            tr(locale, "ソケット数の下限", "Minimum sockets"),
            46.,
        ),
        MinimumFilter::Links => (
            tr(locale, "リンク", "Links"),
            tr(locale, "リンク数の下限", "Minimum links"),
            46.,
        ),
        MinimumFilter::RuneSockets => (
            tr(locale, "ルーンソケット", "Rune Sockets"),
            tr(locale, "ルーンソケット数の下限", "Minimum rune sockets"),
            46.,
        ),
        MinimumFilter::MemoryStrands => (
            tr(locale, "メモリーストランド", "Memory Strands"),
            tr(
                locale,
                "メモリーストランド数の下限",
                "Minimum Memory Strands",
            ),
            50.,
        ),
        MinimumFilter::EmptyPrefixes => (
            tr(locale, "空きP", "Open P"),
            tr(
                locale,
                "空きプレフィックス数の下限",
                "Minimum empty prefixes",
            ),
            46.,
        ),
        MinimumFilter::EmptySuffixes => (
            tr(locale, "空きS", "Open S"),
            tr(locale, "空きサフィックス数の下限", "Minimum empty suffixes"),
            46.,
        ),
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            Checkbox::new(("minimum-toggle", filter as usize))
                .label(format!("{name}:"))
                .tooltip(label)
                .accessibility_label(label)
                .checked(filter.minimum(&selection.options).is_some())
                .disabled(
                    matches!(filter, MinimumFilter::ItemLevel)
                        && selection.item.item_level.is_none()
                        && selection
                            .minimum_text(filter)
                            .is_none_or(|text| text.trim().is_empty()),
                )
                .on_click(cx.listener(move |overlay, checked, _, cx| {
                    overlay.update_model(cx, |model| {
                        model.update_trade_filters(|item| {
                            item.set_minimum_enabled(filter, *checked);
                        });
                    });
                })),
        )
        .child(
            div()
                .id(("minimum-input", filter as usize))
                .w(px(width))
                .when(invalid, |field| {
                    field.tooltip(move |window, cx| {
                        Tooltip::new(minimum_input_hint(locale)).build(window, cx)
                    })
                })
                .child(
                    Input::new(&input.state)
                        .small()
                        .aria_label(label)
                        .when(invalid, |input| input.border_color(cx.theme().danger)),
                ),
        )
}

fn property_controls(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(preset_controls(selection, locale, cx))
        .children(MinimumFilter::ALL.into_iter().filter_map(|filter| {
            let input = inputs.minimum(filter)?;
            Some(minimum_controls(selection, filter, input, locale, cx))
        }))
        .when(selection.item.game == GameVersion::Poe1, |row| {
            row.children(selection.item.flags.influences.iter().enumerate().map(
                |(index, influence)| {
                    Checkbox::new(("influence", index))
                        .label(format!("{influence:?}"))
                        .tooltip(tr(
                            locale,
                            "このインフルエンスを必須にする",
                            "Require this influence",
                        ))
                        .checked(selection.influences[index])
                        .on_click(cx.listener(move |overlay, checked, _, cx| {
                            overlay.update_model(cx, |model| {
                                model
                                    .update_trade_filters(|item| item.influences[index] = *checked);
                            });
                        }))
                },
            ))
        })
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(trade_choice(
                    cx,
                    (
                        "corruption",
                        tr(
                            locale,
                            "コラプトの検索条件を選択",
                            "Choose a corruption filter",
                        ),
                    ),
                    selection.options.corrupted,
                    [
                        CorruptedFilter::Any,
                        CorruptedFilter::No,
                        CorruptedFilter::Yes,
                    ]
                    .map(|value| (value, corruption_label(value, locale))),
                    false,
                    Anchor::TopRight,
                    |item, value| item.options.corrupted = value,
                ))
                .when(
                    !matches!(
                        selection.item.rarity,
                        ItemRarity::Currency
                            | ItemRarity::Gem
                            | ItemRarity::DivinationCard
                            | ItemRarity::Quest
                    ),
                    |row| {
                        row.child(trade_choice(
                            cx,
                            (
                                "fractured",
                                tr(
                                    locale,
                                    "フラクチャーの検索条件を選択",
                                    "Choose a fractured state filter",
                                ),
                            ),
                            selection.options.fractured,
                            [
                                FracturedFilter::Any,
                                FracturedFilter::No,
                                FracturedFilter::Yes,
                            ]
                            .map(|value| (value, fractured_label(value, locale))),
                            false,
                            Anchor::TopRight,
                            |item, value| item.options.fractured = value,
                        ))
                    },
                ),
        )
}

fn corruption_label(value: CorruptedFilter, locale: Locale) -> &'static str {
    match value {
        CorruptedFilter::Any => tr(locale, "コラプト: 指定なし", "Corruption: Any"),
        CorruptedFilter::No => tr(locale, "非コラプト", "Not corrupted"),
        CorruptedFilter::Yes => tr(locale, "コラプトのみ", "Corrupted only"),
    }
}

fn fractured_label(value: FracturedFilter, locale: Locale) -> &'static str {
    match value {
        FracturedFilter::Any => tr(locale, "フラクチャー: 指定なし", "Fractured: Any"),
        FracturedFilter::No => tr(locale, "非フラクチャー", "Not fractured"),
        FracturedFilter::Yes => tr(locale, "フラクチャーのみ", "Fractured only"),
    }
}

fn preset_controls(selection: &ItemSelection, locale: Locale, cx: &Context<Overlay>) -> Div {
    segment(cx).children(
        [
            (
                AppraisalPreset::Finished,
                "preset-finished",
                tr(locale, "完成品", "Finished"),
            ),
            (
                AppraisalPreset::BaseItem,
                "preset-base",
                tr(locale, "ベース", "Base"),
            ),
        ]
        .map(|(preset, id, label)| {
            segment_button(cx, id, label, selection.preset == preset, move |model| {
                model.update_trade_filters(|item| item.preset = preset);
            })
            .tooltip(match preset {
                AppraisalPreset::Finished => tr(
                    locale,
                    "選択中の Mod 条件で完成品を検索",
                    "Search finished items using selected modifiers",
                ),
                AppraisalPreset::BaseItem => tr(
                    locale,
                    "Mod 条件を外してベースアイテムを検索",
                    "Search base items without modifier filters",
                ),
            })
        }),
    )
}

fn segment_button(
    cx: &Context<Overlay>,
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    apply: impl Fn(&mut Model) + 'static,
) -> Button {
    Overlay::model_button(cx, id, label, move |model| {
        if !selected {
            apply(model);
        }
    })
    .ghost()
    .highlight_selected(selected)
}

fn trade_filters(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    cx: &Context<Overlay>,
) -> [AnyElement; 4] {
    [
        trade_choice(
            cx,
            (
                "trade-status",
                tr(locale, "取引ステータスを選択", "Choose a trade status"),
            ),
            selection.options.status,
            TradeStatus::ALL.map(|value| (value, trade_status_label(value, locale))),
            false,
            Anchor::TopLeft,
            |item, value| item.options.status = value,
        ),
        trade_choice(
            cx,
            (
                "price-currency",
                tr(locale, "出品価格の通貨を選択", "Choose a listing currency"),
            ),
            selection.price_currency.clone(),
            price_currency_choices(selection.item.game, locale),
            false,
            Anchor::TopLeft,
            |item, value| item.price_currency = value,
        ),
        price_range_controls(selection, inputs, locale, cx).into_any_element(),
        trade_choice(
            cx,
            (
                "listed-within",
                tr(
                    locale,
                    "出品期間を選択",
                    "Choose how recently listings were posted",
                ),
            ),
            selection.options.listed_within,
            [
                (ListedWithin::Any, tr(locale, "期間指定なし", "Any date")),
                (ListedWithin::OneDay, tr(locale, "1日", "1 day")),
                (ListedWithin::ThreeDays, tr(locale, "3日", "3 days")),
                (ListedWithin::OneWeek, tr(locale, "1週", "1 week")),
                (ListedWithin::TwoWeeks, tr(locale, "2週", "2 weeks")),
            ],
            false,
            Anchor::TopLeft,
            |item, value| item.options.listed_within = value,
        ),
    ]
}

fn price_range_hint(locale: Locale) -> &'static str {
    tr(
        locale,
        "価格範囲は 0 以上の数値（最小 ≤ 最大）で入力してください",
        "Enter non-negative price bounds (Min ≤ Max)",
    )
}

fn price_range_controls(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let field = |bound: Bound, label| {
        let input = inputs.price(bound)?;
        let invalid = selection.invalid_price_range() || input.composing;
        Some(
            div()
                .id(("price-bound", bound as usize))
                .w(px(54.))
                .when(invalid, |field| {
                    field.tooltip(move |window, cx| {
                        Tooltip::new(price_range_hint(locale)).build(window, cx)
                    })
                })
                .child(
                    Input::new(&input.state)
                        .small()
                        .aria_label(label)
                        .when(invalid, |input| input.border_color(cx.theme().danger)),
                ),
        )
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .children(field(Bound::Min, tr(locale, "価格の最小", "Minimum price")))
        .child(hint(cx, "–"))
        .children(field(Bound::Max, tr(locale, "価格の最大", "Maximum price")))
}

pub(super) fn trade_status_label(value: TradeStatus, locale: Locale) -> &'static str {
    match value {
        TradeStatus::Instant => tr(locale, "インスタントバイアウトのみ", "Instant Buyout"),
        TradeStatus::Available => tr(
            locale,
            "インスタントバイアウトおよび対面トレード",
            "Instant Buyout and In Person",
        ),
        TradeStatus::Online => tr(locale, "対面トレード (オンライン)", "In Person (Online)"),
        TradeStatus::Any => tr(locale, "指定なし", "Any"),
    }
}

pub(super) fn price_currency_choices(
    game: GameVersion,
    locale: Locale,
) -> [(Option<String>, &'static str); 5] {
    let any = (None, tr(locale, "すべての通貨", "Any currency"));
    let chaos = (
        Some("chaos".into()),
        tr(locale, "カオスオーブ", "Chaos Orb"),
    );
    let divine = (
        Some("divine".into()),
        tr(locale, "神のオーブ", "Divine Orb"),
    );
    let exalted = (
        Some("exalted".into()),
        tr(locale, "高貴なオーブ", "Exalted Orb"),
    );
    match game {
        GameVersion::Poe1 => [
            any,
            (
                Some("chaos_divine".into()),
                tr(locale, "カオスまたは神のオーブ", "Chaos or Divine Orbs"),
            ),
            chaos,
            divine,
            exalted,
        ],
        GameVersion::Poe2 => [
            any,
            (
                Some("exalted_divine".into()),
                tr(locale, "高貴なまたは神のオーブ", "Exalted or Divine Orbs"),
            ),
            exalted,
            divine,
            chaos,
        ],
    }
}

fn trade_choice<T: Clone + Eq + 'static, L: Into<SharedString>>(
    cx: &Context<Overlay>,
    (id, tooltip): (&'static str, &'static str),
    selected: T,
    choices: impl IntoIterator<Item = (T, L)>,
    disabled: bool,
    anchor: Anchor,
    apply: fn(&mut ItemSelection, T),
) -> AnyElement {
    filter_choice(
        cx,
        (id, tooltip),
        selected,
        choices,
        disabled,
        anchor,
        move |overlay, value, cx| {
            overlay.update_model(cx, |model| {
                model.update_trade_filters(|item| apply(item, value));
            });
        },
    )
}

pub(super) fn filter_choice<T: Clone + Eq + 'static, L: Into<SharedString>>(
    cx: &Context<Overlay>,
    (id, tooltip): (&'static str, &'static str),
    selected: T,
    choices: impl IntoIterator<Item = (T, L)>,
    disabled: bool,
    anchor: Anchor,
    apply: impl Fn(&mut Overlay, T, &mut Context<Overlay>) + Clone + 'static,
) -> AnyElement {
    let choices: Vec<_> = choices
        .into_iter()
        .map(|(value, label)| (value, label.into()))
        .collect();
    let label = choices
        .iter()
        .find(|(value, _)| *value == selected)
        .map_or_else(|| id.into(), |(_, label)| label.clone());
    let trigger = Button::new(id)
        .small()
        .label(label)
        .tooltip(tooltip)
        .dropdown_caret(true);
    if disabled {
        // The popover handles clicks independently of its trigger button.
        return trigger.disabled(true).into_any_element();
    }
    let overlay = cx.weak_entity();
    trigger
        .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
            choices.iter().cloned().fold(menu, |menu, (value, label)| {
                let current = value == selected;
                let overlay = overlay.clone();
                let apply = apply.clone();
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(current)
                        .on_click(move |_, _, cx| {
                            if !current {
                                let _updated = overlay.update(cx, |overlay, cx| {
                                    apply(overlay, value.clone(), cx);
                                });
                            }
                        }),
                )
            })
        })
        .into_any_element()
}

fn mod_kind(modifier: &ParsedModifier, locale: Locale, palette: Palette) -> Div {
    let colors = palette.categories();
    let (label, color) = match (modifier.kind, modifier.affix_kind) {
        (StatKind::Implicit, _) => (tr(locale, "暗黙", "Implicit"), colors.implicit),
        (StatKind::Crafted, _) => (tr(locale, "クラフト", "Crafted"), colors.crafted),
        (StatKind::Fractured, _) => (tr(locale, "フラクチャー", "Fractured"), colors.fractured),
        (StatKind::Enchant, _) => (tr(locale, "エンチャント", "Enchant"), colors.enchant),
        (StatKind::Rune, _) => (tr(locale, "ルーン", "Rune"), colors.rune),
        (_, Some(AffixKind::Prefix)) => ("P", colors.prefix),
        (_, Some(AffixKind::Suffix)) => ("S", colors.suffix),
        _ => ("Mod", colors.equipment),
    };
    kind_tag(label, color, palette).when(modifier.kind == StatKind::Crafted, |tag| {
        tag.border_1()
            .border_color(rgb(tint(palette.panel, color, 50)))
    })
}

fn mod_text(
    modifier: &ParsedModifier,
    source: Locale,
    locale: Locale,
    reason: Option<&str>,
    cx: &Context<Overlay>,
) -> Div {
    let details = mod_details(modifier, source, locale, reason);
    div()
        .child(modifier.raw_text.clone())
        .when(!details.is_empty(), |cell| {
            cell.child(hint(cx, details).text_xs().line_height(rems(13. / 16.)))
        })
}

fn mod_details(
    modifier: &ParsedModifier,
    source: Locale,
    locale: Locale,
    reason: Option<&str>,
) -> String {
    let translation = modifier
        .matched_template
        .as_ref()
        .map(|template| template.get(locale))
        .filter(|text| source != locale && !text.is_empty());
    [
        translation,
        modifier.is_local.then_some("Local"),
        (!modifier.is_matched()).then_some(tr(locale, "辞書未照合", "Unmatched")),
        (!modifier.ambiguous_stat_ids.is_empty()).then_some(tr(
            locale,
            "複数候補（OR 検索）",
            "Multiple matches (OR search)",
        )),
        reason,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn hidden_reason_text(reason: HiddenModReason, locale: Locale) -> &'static str {
    match reason {
        HiddenModReason::UniqueFixed => tr(locale, "ユニーク固定値", "Fixed unique"),
        HiddenModReason::AggregatedByPseudo => tr(locale, "疑似に集約済み", "In pseudo"),
        HiddenModReason::FlaskUtilityEnchant => {
            tr(locale, "自動発動エンチャント", "Utility enchant")
        }
        HiddenModReason::MapRoll => tr(locale, "マップ通常Mod", "Map mod"),
        HiddenModReason::ReflectedInEquipment => {
            tr(locale, "装備性能に反映済み", "In equipment stats")
        }
        HiddenModReason::RedundantMetric => tr(locale, "合計 DPS と同じ", "Same as Total DPS"),
    }
}

fn tier_cell(tier: Option<u32>, palette: Palette, cx: &Context<Overlay>) -> Div {
    div()
        .w(px(TIER_WIDTH))
        .flex_shrink_0()
        .children(tier.map(|tier| {
            let label = format!("T{tier}");
            if tier == 1 {
                div()
                    .w(px(29.))
                    .text_center()
                    .rounded_full()
                    .text_xs()
                    .font_semibold()
                    .bg(rgb(palette.warning))
                    .text_color(rgb(readable_text(palette.canvas, palette.warning)))
                    .child(label)
            } else {
                hint(cx, label).text_xs()
            }
        }))
}

fn table_row(cx: &Context<Overlay>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_0p5()
        .border_b_1()
        .border_color(cx.theme().border)
}

const MOD_MARGINS: [u8; 5] = [0, 5, 10, 15, 20];

fn margin_label(margin: u8, locale: Locale) -> String {
    let caption = tr(locale, "下限", "Min");
    if margin == 0 {
        format!("{caption} ±0%")
    } else {
        format!("{caption} −{margin}%")
    }
}

fn condition_toolbar(
    selection: &ItemSelection,
    layout_check: Option<&Rc<roll::LayoutCheck>>,
    locale: Locale,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let active = selection
        .rows()
        .filter(|&row| selection.row_selected(row))
        .count();
    let low_priority_count = selection.hidden_filter_count();
    // Existing settings may have a selected value outside the offered presets.
    let margin = selection.margin;
    let choices = MOD_MARGINS
        .into_iter()
        .chain((!MOD_MARGINS.contains(&margin)).then_some(margin))
        .map(|value| (value, margin_label(value, locale)));
    // Match the horizontal padding of table_row for the select-all column.
    section_header(palette)
        .py_0p5()
        .min_w_0()
        .child(
            heading(tr(locale, "検索条件一覧", "Search conditions"))
                .flex_shrink_0()
                .relative()
                .children(layout_check.map(|check| check.probe(|check| &check.heading))),
        )
        .child(pill_badge(
            format!("{active} / {}", selection.rows().count()),
            palette.highlight,
            palette,
        ))
        .child(div().ml_auto().child(trade_choice(
            cx,
            (
                "mod-margin",
                tr(
                    locale,
                    "自動下限のマージンを選択",
                    "Choose a margin for automatic minimums",
                ),
            ),
            margin,
            choices,
            selection.preset == AppraisalPreset::BaseItem,
            Anchor::TopRight,
            |item, value| item.margin = value,
        )))
        .children((low_priority_count > 0).then(|| {
            let label = match (locale, selection.show_hidden_mods) {
                (Locale::Ja, false) => format!("他 {low_priority_count} 件を表示"),
                (Locale::Ja, true) => format!("他 {low_priority_count} 件を隠す"),
                (Locale::En, false) => format!("Show {low_priority_count} hidden"),
                (Locale::En, true) => format!("Hide {low_priority_count} low-priority"),
            };
            Overlay::model_button(cx, "toggle-hidden-conditions", label, |model| {
                if let Some(item) = &mut model.item {
                    item.show_hidden_mods = !item.show_hidden_mods;
                }
            })
            .ghost()
            .tooltip(if selection.show_hidden_mods {
                tr(
                    locale,
                    "未選択の低優先条件を隠す",
                    "Hide unchecked low-priority filters",
                )
            } else {
                tr(locale, "低優先条件を表示", "Show low-priority filters")
            })
        }))
        .child(
            Overlay::model_button(
                cx,
                "collapse-conditions",
                if selection.conditions_collapsed {
                    tr(locale, "条件を開く", "Expand conditions")
                } else {
                    tr(locale, "条件をたたむ", "Collapse conditions")
                },
                |model| {
                    if let Some(item) = &mut model.item {
                        item.conditions_collapsed = !item.conditions_collapsed;
                    }
                },
            )
            .tooltip(if selection.conditions_collapsed {
                tr(locale, "検索条件一覧を表示", "Show the modifier filters")
            } else {
                tr(
                    locale,
                    "検索条件一覧をたたむ",
                    "Collapse the modifier filters",
                )
            })
            .icon(if selection.conditions_collapsed {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            }),
        )
}

fn condition_header(
    selection: &ItemSelection,
    layout_check: Option<&Rc<roll::LayoutCheck>>,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let tooltip = tr(
        locale,
        "表示中の条件を一括で選択／すべて解除",
        "Select visible filters or clear all filters",
    );
    let toggle = Checkbox::new("all-conditions")
        .accessibility_label(tooltip)
        .tooltip(tooltip)
        .checked(selection.all_filters_selected())
        .disabled(selection.selectable_filter_count() == 0)
        .on_click(cx.listener(|overlay, checked, _, cx| {
            overlay.update_model(cx, |model| {
                model.update_trade_filters(|item| item.set_all_filters(*checked));
            });
        }));
    table_row(cx)
        .bg(cx.theme().secondary)
        .text_xs()
        .child(
            div()
                .w(px(20.))
                .flex_shrink_0()
                .relative()
                .child(toggle)
                .children(layout_check.map(|check| check.probe(|check| &check.checkbox))),
        )
        .child(
            hint(cx, tr(locale, "種別", "Type"))
                .w(px(KIND_WIDTH))
                .flex_shrink_0(),
        )
        .child(hint(cx, "Tier").w(px(TIER_WIDTH)).flex_shrink_0())
        .child(hint(cx, tr(locale, "条件", "Filter")).flex_1().min_w_0())
        .child(
            div()
                .flex()
                .gap_1()
                .children([Bound::Min, Bound::Max].map(|bound| {
                    hint(cx, bound.caption(locale))
                        .w(px(BOUND_WIDTH))
                        .text_center()
                        .flex_shrink_0()
                })),
        )
}

fn reference_price_button_state(
    item: Option<&ParsedItem>,
    can_submit: bool,
    locale: Locale,
    result: Option<&Result<ReferencePriceResult, ReferenceError>>,
) -> (bool, &'static str, String) {
    let freshness = result
        .and_then(|result| result.as_ref().ok())
        .and_then(|result| match result {
            ReferencePriceResult::Quote(price) => Some(price.as_ref()),
            ReferencePriceResult::Unidentified {
                unidentified_candidates,
            } => oldest_candidate_quote(unidentified_candidates),
        })
        .and_then(|price| Freshness::for_price(price, locale));
    if let Some(age) = freshness.filter(|age| !age.can_refresh()) {
        return (true, age.refresh_label(locale), age.tooltip);
    }
    let supported = item.is_some_and(supports_reference_price);
    let tooltip = match (item.map(|item| item.game), supported) {
        (_, true) => tr(
            locale,
            "poe.ninja 等から相場目安を取得（ユニーク・占いカード・ジェム・フラグメント等に対応）",
            "Fetch market estimate from poe.ninja (supports uniques, divination cards, gems, fragments, etc.)",
        ),
        (Some(GameVersion::Poe1), false) => tr(
            locale,
            "このアイテムは相場目安の対象外です（ユニーク・占いカード・ジェム・一部フラグメント等のみ対応）",
            "Market estimates are unavailable for this item (uniques, divination cards, gems, and supported fragments only)",
        ),
        (Some(GameVersion::Poe2), false) => tr(
            locale,
            "このアイテムは相場目安の対象外です（通貨・未鑑定ユニーク・対応ジェム／フラグメント等のみ対応）",
            "Market estimates are unavailable for this item (currencies, unidentified uniques, and supported gems/fragments only)",
        ),
        (None, false) => tr(
            locale,
            "アイテムを読み込むと相場目安を取得できます（ユニーク・占いカード・ジェム等に対応）",
            "Load an item to fetch a market estimate (uniques, divination cards, gems, etc.)",
        ),
    };
    (
        !supported || !can_submit,
        estimate_label(locale),
        tooltip.to_owned(),
    )
}

fn estimate_label(locale: Locale) -> &'static str {
    tr(locale, "相場目安", "Estimate")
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

fn display_listing_currency<'a>(
    catalog: Option<&'a dyn CatalogView>,
    game: GameVersion,
    id: &'a str,
    locale: Locale,
) -> &'a str {
    let name = catalog
        .and_then(|catalog| {
            catalog
                .currencies()
                .find(|entry| entry.game == game && entry.id.eq_ignore_ascii_case(id))
        })
        .map(|entry| entry.name.get(locale))
        .filter(|name| !name.trim().is_empty());
    name.unwrap_or_else(|| {
        [CHAOS, DIVINE, EXALTED]
            .iter()
            .find(|unit| unit.id.eq_ignore_ascii_case(id))
            .map_or(id, |unit| tr(locale, unit.ja, unit.en))
    })
}

const LISTING_HOVER_DELAY: Duration = Duration::from_millis(90);

#[derive(Default)]
pub(super) struct ListingHoverState {
    pub(super) current: Option<ListingHover>,
    generation: u64,
    fixture: Option<Rc<hover_fixture::RowPositions>>,
}

pub(super) struct ListingHover {
    pub(super) revision: u64,
    generation: u64,
    id: SharedString,
    position: Point<Pixels>,
    card: Entity<ListingItemCard>,
    visible: bool,
}

impl Overlay {
    pub(crate) fn clear_listing_hover(&mut self) {
        self.listing_hover.current = None;
    }

    pub(super) fn can_hover_listing(&self, model: &Model, revision: u64) -> bool {
        self.tab == Tab::Price
            && (self.price_view == PriceView::Appraisal
                || (self.price_view == PriceView::Comparison && model.comparison.is_none()))
            && !model.settings.grouped_listings
            && model.price_results_revision == revision
            && model.prices.is_some()
    }

    pub(super) fn listing_card(&self, model: &Model) -> Option<impl IntoElement> {
        let hover = self.listing_hover.current.as_ref()?;
        if !hover.visible || !self.can_hover_listing(model, hover.revision) {
            return None;
        }
        let offset = point(px(16.), px(16.));
        let pointer_area = Bounds::new(hover.position - offset, size(px(32.), px(32.)));
        // Keep price rows interactive even when the card overlaps them.
        Some(
            deferred(
                anchored()
                    .attach(pointer_area, Anchor::BottomRight)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div().relative().child(hover.card.clone()).children(
                            self.listing_hover
                                .fixture
                                .as_ref()
                                .map(hover_fixture::RowPositions::card_probe),
                        ),
                    ),
            )
            .with_priority(1),
        )
    }

    fn listing_hover_changed(
        &mut self,
        id: &SharedString,
        revision: u64,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            if let Some(hover) = &self.listing_hover.current
                && hover.id == *id
                && hover.revision == revision
            {
                let generation = hover.generation;
                // Both rows receive the same mouse move. Let the entered row replace
                // the card before clearing it, regardless of listener order.
                cx.defer_in(window, move |overlay, _, cx| {
                    if overlay
                        .listing_hover
                        .current
                        .as_ref()
                        .is_some_and(|hover| hover.generation == generation)
                    {
                        overlay.clear_listing_hover();
                        cx.notify();
                    }
                });
            }
            return;
        }
        let model = self.model.read(cx);
        if !self.can_hover_listing(model, revision) {
            return;
        }
        let Some((item, details)) = model.prices.as_ref().and_then(|prices| {
            let item = prices.listings.iter().find(|item| item.id == id.as_ref())?;
            Some((item, item.item_details.as_ref()?))
        }) else {
            return;
        };
        let card = ListingItemCard::new(
            item,
            details,
            model.locale,
            model.settings.listing_card_size,
        );
        let visible = self
            .listing_hover
            .current
            .as_ref()
            .is_some_and(|hover| hover.visible && hover.revision == revision);
        let generation = self.listing_hover.generation.wrapping_add(1);
        self.listing_hover.generation = generation;
        self.listing_hover.current = Some(ListingHover {
            revision,
            generation,
            id: id.clone(),
            position: window.mouse_position(),
            card: cx.new(|_| card),
            visible,
        });
        if visible {
            cx.notify();
            return;
        }
        let timer = cx.background_executor().timer(LISTING_HOVER_DELAY);
        cx.spawn(async move |overlay, cx| {
            timer.await;
            drop(overlay.update(cx, |overlay, cx| {
                if overlay.can_hover_listing(overlay.model.read(cx), revision)
                    && let Some(hover) = &mut overlay.listing_hover.current
                    && hover.generation == generation
                {
                    hover.visible = true;
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    fn scroll_listing_card(
        &self,
        id: &SharedString,
        event: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.control {
            return;
        }
        let Some(hover) = self.listing_hover.current.as_ref().filter(|hover| {
            hover.visible
                && hover.id == *id
                && self.can_hover_listing(self.model.read(cx), hover.revision)
        }) else {
            return;
        };
        let scroll = &hover.card.read(cx).scroll;
        let max = scroll.max_offset().y;
        if max > px(0.) {
            let delta = event.delta.pixel_delta(window.line_height()).y;
            let offset = (scroll.offset().y + delta).clamp(-max, px(0.));
            scroll.set_offset(point(px(0.), offset));
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn price_results(
        &self,
        prices: &PriceCheckResult,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let grouped = model.settings.grouped_listings;
        let revision = model.price_results_revision;
        let game = model.external_search.as_ref().map_or_else(
            || {
                model
                    .item
                    .as_ref()
                    .map_or(model.market.game, |item| item.item.game)
            },
            |search| search.query.game,
        );
        let catalog = model
            .dictionary
            .as_ref()
            .map(|catalog| catalog.as_ref() as &dyn CatalogView);
        let currency_name = |id| display_listing_currency(catalog, game, id, locale);
        let listings: Vec<_> = if model.settings.unique_seller_listings {
            unique_seller_listings(&prices.listings).collect()
        } else {
            prices.listings.iter().collect()
        };
        let excluded = prices.listings.len() - listings.len();
        let summary = summarize_listings(listings.iter().copied());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|time| i64::try_from(time.as_secs()).ok())
            .unwrap_or_default();
        let mut section = section_card(palette)
            .child(Self::results_heading(prices, excluded, model, palette, cx));
        if listings.is_empty() {
            return section.child(
                section_body()
                    .child(hint(
                        cx,
                        tr(
                            locale,
                            "価格付きの出品はありません。",
                            "No priced listings.",
                        ),
                    ))
                    .children(load_more_listings(prices, model, cx)),
            );
        }
        section = section.child(result_columns(locale, cx));
        let rows = listing_rows(listings, grouped, model.price_search_status);
        let amount_width = listing_amount_width(rows.iter().map(|row| row.amount));
        for (index, listing) in rows.into_iter().enumerate() {
            let has_card = listing.first_detailed_item().is_some();
            let row = result_cells(
                cx,
                listing_price_cell(
                    &listing,
                    (currency_name(listing.currency), amount_width),
                    index,
                    locale,
                    palette,
                    (!has_card, model.settings.hide_seller_names),
                    cx,
                )
                .children(listing_whisper_button(&listing, model, game, cx)),
                div().child(listing.level_label()),
                hint(cx, listing.indexed_label(now, locale)),
            )
            .relative()
            .children(
                self.listing_hover
                    .fixture
                    .as_ref()
                    .and_then(|fixture| fixture.row_probe(index)),
            );
            section = section.child(attach_listing_actions(row, &listing, revision, cx));
        }
        section.child(
            section_body()
                .bg(rgb(palette.surface))
                .gap_1()
                .child(listing_summary(&summary, currency_name, locale, cx))
                .children(load_more_listings(prices, model, cx)),
        )
    }

    fn results_heading(
        prices: &PriceCheckResult,
        excluded: usize,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let grouped = model.settings.grouped_listings;
        let total = prices
            .total
            .map_or_else(|| "—".to_owned(), |total| total.to_string());
        let league = &model.market.league;
        let count = prices.listings.len();
        let summary = match locale {
            Locale::Ja => format!("{league}: 候補 {total} 件 / 取得 {count} 件"),
            Locale::En => format!("{league}: {total} matches / {count} fetched"),
        };
        section_header(palette)
            .child(heading(tr(locale, "価格一覧", "Price listings")))
            .child(hint(cx, summary).text_xs())
            .when(!prices.listings.is_empty(), |row| {
                row.child(
                    segment(cx).ml_auto().children(
                        [
                            (true, "grouped-prices", tr(locale, "まとめ", "Grouped")),
                            (false, "individual-prices", tr(locale, "個別", "Individual")),
                        ]
                        .map(|(value, id, label)| {
                            Button::new(id)
                                .small()
                                .ghost()
                                .label(label)
                                .tooltip(if value {
                                    tr(
                                        locale,
                                        "同じ通貨・価格の出品をまとめる",
                                        "Group listings with the same currency and price",
                                    )
                                } else {
                                    tr(locale, "出品を1件ずつ表示", "Show individual listings")
                                })
                                .highlight_selected(value == grouped)
                                .on_click(cx.listener(move |overlay, _, _, cx| {
                                    overlay.set_listing_grouping(value, cx);
                                }))
                        }),
                    ),
                )
                .child(
                    Checkbox::new("unique-sellers")
                        .label(tr(locale, "1人1件", "Unique sellers"))
                        .tooltip(tr(
                            locale,
                            "同じ出品者は先頭の1件のみ表示",
                            "Show only the first listing per seller",
                        ))
                        .checked(model.settings.unique_seller_listings)
                        .on_click(cx.listener(|overlay, checked, _, cx| {
                            overlay.model.update(cx, |model, cx| {
                                model.set_unique_seller_listings(*checked);
                                cx.notify();
                            });
                        })),
                )
                .when(!grouped, |row| {
                    row.child(Self::listing_card_size_controls(model, cx))
                })
                .when(excluded > 0, |row| {
                    row.child(
                        hint(
                            cx,
                            match locale {
                                Locale::Ja => format!("重複 {excluded} 件を除外"),
                                Locale::En => format!("{excluded} duplicates hidden"),
                            },
                        )
                        .text_xs(),
                    )
                })
            })
    }

    fn listing_card_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        segment(cx)
            .child(hint(cx, tr(locale, "カード", "Card")).pl_1().text_xs())
            .children(
                [
                    (ListingCardSize::Small, "listing-card-small", tr(locale, "小", "S")),
                    (ListingCardSize::Medium, "listing-card-medium", tr(locale, "中", "M")),
                    (ListingCardSize::Large, "listing-card-large", tr(locale, "大", "L")),
                ]
                .map(|(size, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.listing_card_size = size;
                    })
                    .ghost()
                    .highlight_selected(model.settings.listing_card_size == size)
                    .tooltip(tr(
                        locale,
                        "価格行のカードが長いときは、行にカーソルを置いて Ctrl＋ホイールでスクロール",
                        "For long cards, hover the price row and scroll with Ctrl + mouse wheel",
                    ))
                }),
            )
    }

    fn set_listing_grouping(&mut self, grouped: bool, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.set_grouped_listings(grouped);
            cx.notify();
        });
    }

    fn copy_price_text(&self, text: &str, success: Message, cx: &mut Context<Self>) {
        let result = faustx_win32::write_clipboard_text(text);
        self.model.update(cx, |model, cx| {
            model.status = if result.is_ok() {
                success
            } else {
                Message::new(
                    "クリップボードにコピーできませんでした",
                    "Could not copy to the clipboard",
                )
            };
            cx.notify();
        });
    }
}

fn condition_checkbox_label(
    selection: &ItemSelection,
    row: ModRow,
    locale: Locale,
) -> ((&'static str, usize), String) {
    match row {
        ModRow::Modifier(index) => (
            ("mod-check", index),
            selection.item.modifiers[index].raw_text.clone(),
        ),
        ModRow::Pseudo(index) => (
            ("pseudo-check", index),
            selection.item.pseudos[index].label.get(locale).to_owned(),
        ),
        ModRow::Equipment(index) => (
            ("equipment-check", index),
            selection.equipment[index].label(locale).to_owned(),
        ),
    }
}

fn danger_mods(item: &ParsedItem, registered: &[DangerMod]) -> Option<Vec<(DangerMod, bool)>> {
    supports_danger_mods(item).then(|| {
        item.modifiers
            .iter()
            .map(|modifier| {
                let entry = DangerMod::from_modifier(modifier);
                let marked = registered.iter().any(|saved| saved.matches(&entry));
                (entry, marked)
            })
            .collect::<Vec<_>>()
    })
}

fn danger_mod_button(
    index: usize,
    game: GameVersion,
    entry: &DangerMod,
    marked: bool,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Button {
    let entry = entry.clone();
    Button::new(("danger-mod", index))
        .ghost()
        .small()
        .label(if marked { "⚠" } else { "!" })
        .tooltip(if marked {
            tr(
                locale,
                "危険 Mod の登録を解除",
                "Remove from dangerous mods",
            )
        } else {
            tr(locale, "危険 Mod に登録", "Mark as dangerous")
        })
        .on_click(cx.listener(move |overlay, _, _, cx| {
            overlay.update_model(cx, |model| {
                let entries = model.settings.danger_mods.for_game_mut(game);
                if entries.iter().any(|saved| saved.matches(&entry)) {
                    entries.retain(|saved| !saved.matches(&entry));
                } else {
                    entries.push(entry.clone());
                }
            });
        }))
}

fn attach_listing_actions(
    row: Div,
    listing: &ListingRow<'_>,
    revision: u64,
    cx: &Context<Overlay>,
) -> impl IntoElement {
    let whisper = listing.first_listing.purchase_whisper().map(str::to_owned);
    let listing_id = SharedString::from(listing.first_listing.id.clone());
    let row = row
        .id(listing_id.clone())
        .when_some(whisper, |row, whisper| {
            row.cursor_pointer()
                .on_click(cx.listener(move |overlay, _, _, cx| {
                    overlay.copy_price_text(
                        &whisper,
                        Message::new("購入ウィスパーをコピーしました", "Purchase whisper copied"),
                        cx,
                    );
                }))
        })
        .when(listing.first_detailed_item().is_some(), |row| {
            let scroll_id = listing_id.clone();
            row.on_hover(cx.listener(move |overlay, hovered, window, cx| {
                overlay.listing_hover_changed(&listing_id, revision, *hovered, window, cx);
            }))
            .on_scroll(cx.listener(move |overlay, event, window, cx| {
                overlay.scroll_listing_card(&scroll_id, event, window, cx);
            }))
        });
    div().id(("listing-results", revision)).child(row)
}

fn listing_whisper_button(
    listing: &ListingRow<'_>,
    model: &Model,
    game: GameVersion,
    cx: &Context<Overlay>,
) -> Option<Button> {
    let text = listing
        .sendable_purchase_whisper(model.settings.chat_mode)?
        .to_owned();
    let locale = model.locale;
    Some(
        Button::new("send-purchase-whisper")
            .small()
            .secondary()
            .label(tr(locale, "送信", "Send"))
            .tooltip(tr(
                locale,
                "購入ウィスパーをゲーム内チャットに送信",
                "Send the purchase whisper to game chat",
            ))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                cx.stop_propagation();
                drop(overlay.commands.unbounded_send(Command::ChatAction {
                    text: text.clone(),
                    game: Some(game),
                    copy_only: false,
                    toast: true,
                }));
            })),
    )
}

fn listing_summary<'a>(
    summary: &'a PriceSummary,
    currency_name: impl Fn(&'a str) -> &'a str,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .pt_1()
        .children(summary.by_currency.iter().map(|(currency, stats)| {
            let currency = currency_name(currency);
            hint(
                cx,
                format!(
                    "{currency} · {} {} · {} {} · {} {}",
                    stats.count,
                    tr(locale, "件", "listings"),
                    tr(locale, "最安", "Min"),
                    stats.minimum,
                    tr(locale, "中央値", "Median"),
                    stats.median,
                ),
            )
            .text_xs()
        }))
}

fn load_more_listings(
    prices: &PriceCheckResult,
    model: &Model,
    cx: &Context<Overlay>,
) -> Option<Div> {
    let remaining = prices.remaining_ids.len();
    if remaining == 0 {
        return None;
    }
    let count = remaining.min(LISTINGS_PER_FETCH);
    let label = match model.locale {
        Locale::Ja => format!("さらに {count} 件取得（残り {remaining} 件）"),
        Locale::En => format!("Load {count} more ({remaining} left)"),
    };
    let wait = model.trade_retry_wait();
    Some(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pt_1()
            .child(
                Overlay::model_button(cx, "load-more-listings", label, Model::fetch_more_prices)
                    .disabled(!model.can_submit() || wait.is_some()),
            )
            .children(wait.map(|wait| {
                let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() != 0);
                hint(
                    cx,
                    match model.locale {
                        Locale::Ja => format!("429 · {seconds} 秒後に再試行"),
                        Locale::En => format!("429 · retry in {seconds} s"),
                    },
                )
                .text_xs()
            })),
    )
}

fn listing_amount_width(amounts: impl IntoIterator<Item = f64>) -> f32 {
    amounts
        .into_iter()
        .map(|amount| {
            amount
                .to_string()
                .chars()
                .map(|c| if c.is_ascii_digit() { 8.5 } else { 4.5 })
                .sum::<f32>()
                + 3.0
        })
        .fold(18.0, f32::max)
}

fn listing_price_cell(
    listing: &ListingRow<'_>,
    (currency, amount_width): (&str, f32),
    index: usize,
    locale: Locale,
    palette: Palette,
    (show_badge_tooltips, hide_seller_names): (bool, bool),
    cx: &Context<Overlay>,
) -> Div {
    let whisper_hint = listing.purchase_whisper_tooltip(locale);
    let mut price = currency.to_owned();
    if listing.count > 1 {
        use std::fmt::Write as _;
        let _written = write!(price, "  ·  ×{}", listing.count);
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .font_semibold()
                .text_color(rgb(category_text(
                    palette.categories().currency,
                    palette.panel,
                )))
                .child(
                    div()
                        .w(px(amount_width))
                        .flex_shrink_0()
                        .text_right()
                        .whitespace_nowrap()
                        .child(listing.amount.to_string()),
                )
                .child(div().w(px(16.)).flex_shrink_0().text_center().child("×"))
                .child(price)
                .id(("purchase-whisper", index))
                .tooltip(move |window, cx| Tooltip::new(whisper_hint).build(window, cx)),
        )
        .when(listing.has_afk, |cell| {
            cell.child(
                badge(
                    "AFK",
                    rgb(readable_text(palette.warning, palette.surface)).into(),
                )
                .id(("seller-afk", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(locale, "出品者が離席中 (AFK) です", "Seller is AFK"))
                            .build(window, cx)
                    })
                }),
            )
        })
        .when(listing.has_offline, |cell| {
            cell.child(
                badge(
                    tr(locale, "オフライン", "Offline"),
                    rgb(readable_text(palette.danger, palette.surface)).into(),
                )
                .id(("seller-offline", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(locale, "出品者がオフラインです", "Seller is offline"))
                            .build(window, cx)
                    })
                }),
            )
        })
        .when(listing.tab_wide_price, |cell| {
            cell.child(
                badge(
                    "?",
                    rgb(readable_text(palette.warning, palette.surface)).into(),
                )
                .id(("tab-wide-price", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(
                            locale,
                            "タブ一括値付け（ダンプタブ）の可能性",
                            "Tab-wide price (possible dump tab)",
                        ))
                        .build(window, cx)
                    })
                }),
            )
        })
        .children(
            listing
                .account_label(hide_seller_names)
                .map(|account| hint(cx, account.into_owned()).text_xs()),
        )
}

fn result_columns(locale: Locale, cx: &Context<Overlay>) -> Div {
    result_cells(
        cx,
        hint(cx, tr(locale, "価格", "Price")),
        hint(cx, "ilvl"),
        hint(cx, tr(locale, "出品日時", "Listed")),
    )
    .bg(cx.theme().secondary)
    .text_xs()
}

fn result_cells(cx: &Context<Overlay>, price: Div, level: Div, indexed: Div) -> Div {
    table_row(cx)
        .child(price.flex_1().min_w_0())
        .child(level.w(px(62.)).flex_shrink_0().text_right())
        .child(indexed.w(px(124.)).flex_shrink_0().text_right())
}

fn item_flags(item: &ParsedItem, locale: Locale) -> Vec<String> {
    let flags = &item.flags;
    let states = [
        (flags.corrupted, "コラプト状態", "Corrupted"),
        (flags.mirrored, "ミラー済み", "Mirrored"),
        (flags.unidentified, "未鑑定", "Unidentified"),
        (flags.fractured, "フラクチャー", "Fractured"),
        (flags.synthesised, "シンセサイズ", "Synthesised"),
        (flags.split, "分割済み", "Split"),
    ];
    states
        .into_iter()
        .filter(|(flag, _, _)| *flag)
        .map(|(_, ja, en)| tr(locale, ja, en).to_owned())
        .collect()
}

fn rarity_name(rarity: ItemRarity, locale: Locale) -> &'static str {
    match rarity {
        ItemRarity::Normal => tr(locale, "ノーマル", "Normal"),
        ItemRarity::Magic => tr(locale, "マジック", "Magic"),
        ItemRarity::Rare => tr(locale, "レア", "Rare"),
        ItemRarity::Unique => tr(locale, "ユニーク", "Unique"),
        ItemRarity::Currency => tr(locale, "通貨", "Currency"),
        ItemRarity::Gem => tr(locale, "ジェム", "Gem"),
        ItemRarity::DivinationCard => tr(locale, "占いカード", "Divination card"),
        ItemRarity::Quest => tr(locale, "クエストアイテム", "Quest item"),
        ItemRarity::Unknown => tr(locale, "レアリティ不明", "Unknown rarity"),
    }
}

fn has_unmatched_lines(item: &ParsedItem) -> bool {
    unknown_base_type(item) || item.modifiers.iter().any(|modifier| !modifier.is_matched())
}

fn dictionary_update_age_days(item: &ParsedItem, model: &Model, now: u64) -> Option<u64> {
    if !has_unmatched_lines(item) || !model.catalog_update_recommended(item.game, now) {
        return None;
    }
    model
        .catalog_synced_at(item.game)
        .map(|synced_at| now.saturating_sub(synced_at) / SECONDS_PER_DAY)
}

#[cfg(test)]
mod tests {
    #[test]
    fn amount_width_fits_displayed_values() {
        use super::listing_amount_width;
        assert!((listing_amount_width([]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.5]) - 24.5).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0, 1234.0]) - 37.0).abs() < f32::EPSILON);
    }

    use super::*;

    #[test]
    fn unmatched_modifier_recommends_sync_after_seven_days() {
        use faustx_core::CoreService;
        use faustx_data::TradeData;

        let game = GameVersion::Poe1;
        let mut catalog = Catalog::builtin_seed();
        let mut item = faustx_core::parse_item_text(
            "Rarity: Rare\nDoom Cord\nLeather Belt\n--------\n+30 to maximum Life",
            &catalog,
            Some(game),
        )
        .unwrap();
        assert!(!has_unmatched_lines(&item));
        let seen_item = catalog
            .items
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        let stat = catalog
            .stats
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        catalog.items.extend(vec![seen_item; 100]);
        catalog.stats.extend(vec![stat; 100]);
        let data = TradeData {
            items: r#"{"result":[]}"#,
            stats: r#"{"result":[]}"#,
            static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"divine","text":"Divine Orb"}]}]}"#,
        };
        catalog.merge_trade_data(game, data, data).unwrap();
        let synced_at = 1_000;
        let deadline = synced_at + 7 * SECONDS_PER_DAY;
        let mut model = Model::new(None, None);
        model.receive(crate::worker::Event::Ready {
            dictionary: CoreService::new(catalog).dictionary(),
            catalog_file_modified_at: Some(synced_at),
            catalog_syncing: Vec::new(),
            local: crate::worker::LocalData::default(),
            warnings: Vec::new(),
        });
        assert_eq!(model.catalog_synced_at(game), Some(synced_at));
        assert_eq!(model.catalog_synced_at(GameVersion::Poe2), None);
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), None);
        item.modifiers[0].stat_id = None;
        assert_eq!(
            dictionary_update_age_days(&item, &model, deadline - 1),
            None
        );
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), Some(7));
        model
            .settings
            .catalog_synced_at
            .insert("poe1".into(), deadline);
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), None);
    }

    #[test]
    fn reference_price_button_explains_eligibility_in_both_locales() {
        let catalog = Catalog::default();
        let parse =
            |game, header| faustx_core::parse_item_text(header, &catalog, Some(game)).unwrap();
        let gem = parse(GameVersion::Poe1, "Rarity: Gem\nFireball");
        let rare = parse(GameVersion::Poe1, "Rarity: Rare\nDoom Cord\nLeather Belt");
        let unique = parse(GameVersion::Poe2, "Rarity: Unique\nIngenuity\nUtility Belt");
        for (item, supported, ja, en) in [
            (
                Some(&gem),
                true,
                "poe.ninja 等から相場目安を取得（ユニーク・占いカード・ジェム・フラグメント等に対応）",
                "Fetch market estimate from poe.ninja (supports uniques, divination cards, gems, fragments, etc.)",
            ),
            (
                Some(&rare),
                false,
                "このアイテムは相場目安の対象外です（ユニーク・占いカード・ジェム・一部フラグメント等のみ対応）",
                "Market estimates are unavailable for this item (uniques, divination cards, gems, and supported fragments only)",
            ),
            (
                Some(&unique),
                false,
                "このアイテムは相場目安の対象外です（通貨・未鑑定ユニーク・対応ジェム／フラグメント等のみ対応）",
                "Market estimates are unavailable for this item (currencies, unidentified uniques, and supported gems/fragments only)",
            ),
            (
                None,
                false,
                "アイテムを読み込むと相場目安を取得できます（ユニーク・占いカード・ジェム等に対応）",
                "Load an item to fetch a market estimate (uniques, divination cards, gems, etc.)",
            ),
        ] {
            for (locale, tooltip) in [(Locale::Ja, ja), (Locale::En, en)] {
                assert_eq!(
                    reference_price_button_state(item, true, locale, None),
                    (!supported, estimate_label(locale), tooltip.to_owned())
                );
                assert_eq!(
                    reference_price_button_state(item, false, locale, None),
                    (true, estimate_label(locale), tooltip.to_owned())
                );
            }
        }
    }

    #[test]
    fn reference_price_button_blocks_refresh_for_a_fresh_quote()
    -> Result<(), Box<dyn std::error::Error>> {
        let item = faustx_core::parse_item_text(
            "Rarity: Gem\nFireball",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let quote = |fetched_at_unix_secs| {
            Ok(ReferencePriceResult::Quote(Box::new(ReferencePrice {
                name: "Fireball".into(),
                source: ReferenceSource::PoeNinja,
                fetched_at_unix_secs,
                base_amount: 1.0,
                base_currency: "chaos".into(),
                divine_amount: None,
                change_7d_percent: None,
                trend_currency: None,
                listing_count: None,
                note: None,
                icon_url: None,
                sparkline_7d: Vec::new(),
                related: Vec::new(),
            })))
        };
        for (locale, label, tooltip) in [
            (Locale::Ja, "更新不要", "最新のため更新不要です"),
            (Locale::En, "Up to date", "Up to date; no refresh needed"),
        ] {
            let (disabled, actual_label, actual_tooltip) =
                reference_price_button_state(Some(&item), true, locale, Some(&quote(Some(now))));
            assert!(disabled);
            assert_eq!(actual_label, label);
            assert!(actual_tooltip.starts_with(tooltip));
        }
        for result in [
            None,
            Some(Err(ReferenceError::Unavailable)),
            Some(quote(None)),
            Some(quote(Some(now - 900))),
            Some(quote(Some(now - 3600))),
        ] {
            let (disabled, label, _) =
                reference_price_button_state(Some(&item), true, Locale::En, result.as_ref());
            assert!(!disabled);
            assert_eq!(label, "Estimate");
        }
        Ok(())
    }

    #[test]
    fn listing_currencies_follow_the_search_game_and_ui_locale() {
        use faustx_data::{CurrencyEntry, LocalizedText};

        let catalog = Catalog {
            currencies: [
                (
                    GameVersion::Poe1,
                    "ALCHEMY",
                    "錬金術のオーブ",
                    "Orb of Alchemy",
                ),
                (GameVersion::Poe2, "alchemy", "錬金のオーブ", "Alchemy Orb"),
                (GameVersion::Poe2, "divine", "", "Divine Orb (Dictionary)"),
            ]
            .map(|(game, id, ja, en)| CurrencyEntry {
                game,
                id: id.into(),
                category: None,
                metadata_id: String::new(),
                exchange_icon_stem: None,
                icon_path: None,
                name: LocalizedText::new(ja, en),
                aliases: Vec::new(),
            })
            .into(),
            ..Catalog::default()
        };
        for (game, id, ja, en) in [
            (
                GameVersion::Poe1,
                "alchemy",
                "錬金術のオーブ",
                "Orb of Alchemy",
            ),
            (GameVersion::Poe2, "ALCHEMY", "錬金のオーブ", "Alchemy Orb"),
            (
                GameVersion::Poe2,
                "divine",
                "神のオーブ",
                "Divine Orb (Dictionary)",
            ),
            (GameVersion::Poe1, "divine", "神のオーブ", "Divine Orb"),
            (GameVersion::Poe1, "chaos", "カオスオーブ", "Chaos Orb"),
            (GameVersion::Poe2, "EXALTED", "高貴なオーブ", "Exalted Orb"),
            (GameVersion::Poe2, "Unknown-ID", "Unknown-ID", "Unknown-ID"),
        ] {
            assert_eq!(
                display_listing_currency(Some(&catalog), game, id, Locale::Ja),
                ja
            );
            assert_eq!(
                display_listing_currency(Some(&catalog), game, id, Locale::En),
                en
            );
        }
        assert_eq!(
            display_listing_currency(None, GameVersion::Poe1, "divine", Locale::Ja),
            "神のオーブ"
        );
    }

    #[test]
    fn currency_numbers_round_to_two_places_without_trailing_zeroes() {
        for (amount, label) in [
            (0.0, "0"),
            (150.0, "150"),
            (12.50, "12.5"),
            (12.34, "12.34"),
            (12.125, "12.13"),
            (1.005, "1.01"),
            (0.126, "0.13"),
            (0.01, "0.01"),
            (0.004_123_45, "<0.01"),
        ] {
            assert_eq!(currency_number(amount), label);
        }
    }

    #[test]
    fn currency_rates_exclude_self_and_include_stack_totals_in_each_market() {
        let mut price = ReferencePrice {
            fetched_at_unix_secs: None,
            name: String::new(),
            source: ReferenceSource::PoeNinja,
            base_amount: 0.0,
            base_currency: String::new(),
            divine_amount: None,
            change_7d_percent: None,
            trend_currency: None,
            listing_count: None,
            note: None,
            icon_url: None,
            sparkline_7d: vec![],
            related: vec![],
        };
        for (game, base, divine_in_base) in [
            (GameVersion::Poe1, CHAOS, 150.0_f64),
            (GameVersion::Poe2, EXALTED, 240.0),
        ] {
            for (target, amount, divines, expected) in [
                (
                    "Orb of Alchemy",
                    0.25,
                    0.0001,
                    vec![
                        (base.en, "0.25".into(), "5".to_owned()),
                        (DIVINE.en, "<0.01".into(), "<0.01".into()),
                    ],
                ),
                (
                    base.en,
                    1.0,
                    divine_in_base.recip(),
                    vec![(
                        DIVINE.en,
                        "<0.01".into(),
                        currency_number(20.0 / divine_in_base),
                    )],
                ),
                (
                    DIVINE.en,
                    divine_in_base,
                    1.0,
                    vec![(
                        base.en,
                        currency_number(divine_in_base),
                        currency_number(20.0 * divine_in_base),
                    )],
                ),
            ] {
                price.name = target.into();
                price.base_currency = base.en.into();
                price.base_amount = amount;
                price.divine_amount = Some(divines);
                let rows = currency_rate_rows(game, &price, Some(20))
                    .map(|rate| {
                        let (count, total) = rate.stack.unwrap();
                        assert_eq!(count, 20);
                        (
                            rate.unit.en,
                            currency_amount(rate.amount),
                            currency_amount(total),
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(rows, expected);
                for count in [None, Some(1)] {
                    assert!(
                        currency_rate_rows(game, &price, count).all(|rate| rate.stack.is_none())
                    );
                }
            }
        }
        price.divine_amount = None;
        price.name = "Orb of Alchemy".into();
        let divine_rate = currency_rate_rows(GameVersion::Poe1, &price, Some(20))
            .last()
            .unwrap();
        assert_eq!(currency_amount(divine_rate.amount), "—");
        assert_eq!(divine_rate.stack, Some((20, None)));
    }

    #[test]
    fn currency_inverse_is_an_optional_reference_below_one() {
        assert_eq!(currency_quantity(1, Locale::Ja), "1個");
        assert_eq!(currency_quantity(20, Locale::En), "20");
        let mut rate = CurrencyRate {
            unit: DIVINE,
            amount: Some(0.27),
            stack: None,
        };
        assert_eq!(currency_amount(rate.amount), "0.27");
        assert_eq!(
            rate.inverse_label(Locale::Ja).as_deref(),
            Some("参考: 1 神のオーブ ≒ 3.7 個")
        );
        assert_eq!(
            rate.inverse_label(Locale::En).as_deref(),
            Some("Ref: 1 Divine Orb ≈ 3.7")
        );
        for amount in [
            None,
            Some(0.0),
            Some(f64::from_bits(1)),
            Some(1.0),
            Some(2.0),
        ] {
            rate.amount = amount;
            assert!(rate.inverse_label(Locale::En).is_none());
        }
    }

    #[test]
    fn currency_footer_labels_source_and_trend_separately() {
        for (source, ja, en) in [
            (
                ReferenceSource::PoeNinja,
                "出典: poe.ninja",
                "Source: poe.ninja",
            ),
            (
                ReferenceSource::OfficialExchange,
                "出典: 公式 Exchange",
                "Source: Official Exchange",
            ),
            (
                ReferenceSource::CustomRate,
                "出典: カスタムレート",
                "Source: Custom rate",
            ),
        ] {
            assert_eq!(currency_source_label(source, Locale::Ja), ja);
            assert_eq!(currency_source_label(source, Locale::En), en);
        }
        for (unit, ja, en) in [
            (Some(CHAOS.en), "過去7日(カオス建て)", "7d (Chaos)"),
            (Some(EXALTED.en), "過去7日(高貴建て)", "7d (Exalted)"),
            (Some(DIVINE.en), "過去7日(神建て)", "7d (Divine)"),
            (None, "過去7日推移", "7d trend"),
        ] {
            assert_eq!(currency_trend_label(unit, Locale::Ja), ja);
            assert_eq!(currency_trend_label(unit, Locale::En), en);
        }
        for (value, label) in [(4.2, "+4.2%"), (-3.505, "−3.51%"), (-0.0, "±0%")] {
            assert_eq!(currency_change_label(value), label);
        }
    }

    #[test]
    fn price_filter_choices_and_estimate_use_the_localized_labels() {
        for (value, ja, en) in [
            (
                TradeStatus::Instant,
                "インスタントバイアウトのみ",
                "Instant Buyout",
            ),
            (
                TradeStatus::Available,
                "インスタントバイアウトおよび対面トレード",
                "Instant Buyout and In Person",
            ),
            (
                TradeStatus::Online,
                "対面トレード (オンライン)",
                "In Person (Online)",
            ),
            (TradeStatus::Any, "指定なし", "Any"),
        ] {
            assert_eq!(trade_status_label(value, Locale::Ja), ja);
            assert_eq!(trade_status_label(value, Locale::En), en);
        }
        for (value, ja, en) in [
            (
                CorruptedFilter::Any,
                "コラプト: 指定なし",
                "Corruption: Any",
            ),
            (CorruptedFilter::No, "非コラプト", "Not corrupted"),
            (CorruptedFilter::Yes, "コラプトのみ", "Corrupted only"),
        ] {
            assert_eq!(corruption_label(value, Locale::Ja), ja);
            assert_eq!(corruption_label(value, Locale::En), en);
        }
        assert_eq!(
            MOD_MARGINS.map(|value| margin_label(value, Locale::Ja)),
            [
                "下限 ±0%",
                "下限 −5%",
                "下限 −10%",
                "下限 −15%",
                "下限 −20%",
            ]
        );
        assert_eq!(margin_label(10, Locale::En), "Min −10%");
        assert_eq!(estimate_label(Locale::Ja), "相場目安");
        assert_eq!(estimate_label(Locale::En), "Estimate");
    }

    #[test]
    fn currency_choices_follow_the_game_order_and_official_labels() {
        let any = (None, "すべての通貨", "Any currency");
        let chaos = (Some("chaos"), "カオスオーブ", "Chaos Orb");
        let divine = (Some("divine"), "神のオーブ", "Divine Orb");
        let exalted = (Some("exalted"), "高貴なオーブ", "Exalted Orb");
        for (game, expected) in [
            (
                GameVersion::Poe1,
                [
                    any,
                    (
                        Some("chaos_divine"),
                        "カオスまたは神のオーブ",
                        "Chaos or Divine Orbs",
                    ),
                    chaos,
                    divine,
                    exalted,
                ],
            ),
            (
                GameVersion::Poe2,
                [
                    any,
                    (
                        Some("exalted_divine"),
                        "高貴なまたは神のオーブ",
                        "Exalted or Divine Orbs",
                    ),
                    exalted,
                    divine,
                    chaos,
                ],
            ),
        ] {
            for locale in [Locale::Ja, Locale::En] {
                assert_eq!(
                    price_currency_choices(game, locale),
                    expected.map(|(id, ja, en)| (id.map(str::to_owned), tr(locale, ja, en)))
                );
            }
        }
    }

    #[test]
    fn modifier_details_hide_the_affix_and_keep_other_annotations() {
        let item = faustx_core::parse_item_text(
            "レアリティ: レア\n嵐の弓\n弓\n--------\n{ プレフィックスモッド「雷の」 }\n10から20の雷ダメージを追加する",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        let mut modifier = item.modifiers[0].clone();
        assert_eq!(modifier.affix.as_deref(), Some("雷の"));
        assert_eq!(
            mod_details(&modifier, Locale::Ja, Locale::Ja, None),
            "辞書未照合"
        );

        modifier.stat_id = Some("explicit.test_lightning".into());
        modifier.is_local = true;
        modifier.matched_template = Some(faustx_data::LocalizedText::new(
            "雷ダメージを追加する",
            "Adds Lightning Damage",
        ));
        assert_eq!(
            mod_details(&modifier, Locale::Ja, Locale::Ja, None),
            "Local"
        );
        assert_eq!(
            mod_details(&modifier, Locale::Ja, Locale::En, None),
            "Adds Lightning Damage · Local"
        );
    }

    #[test]
    fn shows_only_available_equipment_values_and_q20_estimates() {
        let metrics = EquipmentMetrics {
            physical_dps: Some(480.0),
            total_dps: Some(512.4),
            total_dps_at_q20: Some(518.4),
            energy_shield: Some(640.0),
            energy_shield_at_q20: Some(685.0),
            ward: Some(120.0),
            ..EquipmentMetrics::default()
        };
        assert_eq!(
            equipment_labels(&metrics),
            [
                "DPS 512.4 (pDPS 480.0 / Q20 518.4)",
                "ES 640 (Q20 685)",
                "Ward 120"
            ]
        );
        assert!(equipment_labels(&EquipmentMetrics::default()).is_empty());
    }
}
