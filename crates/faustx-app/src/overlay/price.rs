pub(super) mod bounds;
mod condition_text;
mod conditions;
mod currency_icon;
mod currency_rates;
mod filters;
pub(super) mod hover_fixture;
mod item_card;
mod listing_hover;
mod listing_results;
mod listings;
mod overview;
mod reference;
pub(super) mod roll;
mod search;

use std::{rc::Rc, time::Duration};

use faustx_core::{
    ItemRarity, Locale,
    stash_search::{stash_search, stash_search_limit},
};
use faustx_win32::CopyMode;
use gpui_kit::{
    Context, Div, Entity, ParentElement, Pixels, Point, SharedString, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        theme::ActiveTheme,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{Overlay, PriceView, heading, hint, section_body, section_card, section_header, tr};
use crate::{
    model::{AppraisalPreset, ItemSelection, Message, ModRow, Model},
    theme::Palette,
};
use filters::property_controls;
use item_card::ListingItemCard;
use overview::item_heading;

pub(super) use currency_rates::{
    currency_icon_sized, currency_number, currency_trend_label, major_currency_names,
};
pub(super) use filters::{filter_choice, price_currency_choices, trade_status_label};
pub(super) use reference::reference_source_label;
pub(super) use search::ExternalConditions;

impl Overlay {
    pub(super) fn price_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        if let Some(selection) = &model.item
            && selection.item.rarity == ItemRarity::Currency
        {
            return Self::currency_panel(&selection.item, model, palette, cx);
        }
        let view = self.price_view;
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
                        selection.margin_fraction(),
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

fn compact_number(value: f64) -> String {
    if value.abs() < 0.01 {
        return value.to_string();
    }
    format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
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
