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

use faustx_core::Locale;
use faustx_win32::CopyMode;
use gpui_kit::{
    Context, Div, Entity, ParentElement, Pixels, Point, SharedString, Styled, assets::IconName,
    component::theme::ActiveTheme, div, prelude::FluentBuilder, px, rgb,
};

use super::{Overlay, guide, heading, hint, section_body, section_card, section_header, tr};
use crate::{
    model::{Message, Model},
    theme::Palette,
};
use filters::property_controls;
use item_card::ListingItemCard;
use overview::{item_heading, item_metadata};

pub(super) use currency_rates::{
    currency_icon_sized, currency_number, currency_trend_label, major_currency_names,
};
pub(super) use filters::{filter_choice, price_currency_choices, trade_status_label};
pub(super) use reference::reference_source_label;
pub(super) use search::ExternalConditions;

impl Overlay {
    pub(super) fn price_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        if let Some(selection) = &model.item
            && selection.uses_currency_panel()
        {
            return self.currency_panel(&selection.item, model, palette, cx);
        }
        if model.item.is_none() && model.external_search.is_none() && model.prices.is_none() {
            return Self::price_start(model, palette, cx);
        }
        let overview = section_card(palette)
            .child(
                section_header(palette)
                    .flex_nowrap()
                    .py_1()
                    .when(model.item.is_none(), |header| {
                        header.border_color(rgb(palette.surface))
                    })
                    .children(
                        model
                            .item
                            .as_ref()
                            .map(|selection| item_heading(selection, model, palette, cx).flex_1()),
                    )
                    .child(self.price_actions(model, cx)),
            )
            .children(model.item.as_ref().map(|selection| {
                section_body()
                    .children(item_metadata(selection, model, palette, cx))
                    .children(Self::catalog_hint(&selection.item, model, cx))
                    .child(property_controls(
                        selection,
                        &self.bound_inputs,
                        model.locale,
                        self.roll_layout_check.as_ref(),
                        cx,
                    ))
            }));
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(overview)
            .child(self.appraisal_panel(model, palette, cx))
    }

    pub(super) fn price_guide(model: &Model, palette: Palette) -> Div {
        let locale = model.locale;
        let key = model
            .active_hotkey
            .as_deref()
            .or(model.unpinned_hotkey.as_deref());
        let instruction = match (model.settings.copy_mode, key) {
            (CopyMode::ManualOnly, _) | (_, None) => tr(
                locale,
                "PoE でアイテムにカーソルを合わせ、Ctrl+C でコピーします。",
                "Hover over an item in PoE and press Ctrl+C to copy it.",
            )
            .to_owned(),
            (_, Some(key)) => match locale {
                Locale::Ja => format!("PoE でアイテムにカーソルを合わせ、{key} を押します。"),
                Locale::En => format!("Hover over an item in PoE and press {key}."),
            },
        };
        guide(
            palette,
            IconName::Keyboard,
            tr(locale, "ゲーム内で価格を調べる", "Check a price in game"),
            instruction,
        )
    }

    fn price_start(model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        section_card(palette)
            .child(
                section_header(palette)
                    .child(IconName::Scale)
                    .child(heading(tr(locale, "価格チェック", "Price Check")))
                    .child(search::official_trade_button(locale, cx).ml_auto()),
            )
            .child(
                section_body()
                    .p_4()
                    .gap_4()
                    .child(Self::price_guide(model, palette))
                    .child(
                        div()
                            .border_t_1()
                            .border_color(rgb(palette.border))
                            .pt_4()
                            .child(guide(
                                palette,
                                IconName::ClipboardPaste,
                                tr(locale, "コピー済みのアイテムを使う", "Use a copied item"),
                                tr(
                                    locale,
                                    "読み込んだあと、検索条件を選んで出品価格を確認できます。",
                                    "Load the item, then choose your filters and search listings.",
                                ),
                            )),
                    )
                    .child(Self::reload_item_button(locale, true, cx).w_full()),
            )
    }

    fn appraisal_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .children(
                model
                    .external_search
                    .as_ref()
                    .filter(|_| model.item.is_none())
                    .map(|search| heading(search.title.clone())),
            )
            .children(
                model
                    .item
                    .as_ref()
                    .map(|selection| self.modifiers(selection, model, palette, cx)),
            )
            .child(self.search_bar(model, cx))
            .children(
                model
                    .prices
                    .as_ref()
                    .map(|prices| self.price_results(prices, model, palette, cx)),
            )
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

// The condition heading and select-all checkbox share this inset.
const TABLE_INSET: f32 = 12.;

fn table_row(cx: &Context<Overlay>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px(px(TABLE_INSET))
        .py_0p5()
        .border_b_1()
        .border_color(cx.theme().border)
}
