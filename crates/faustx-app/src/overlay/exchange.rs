use faustx_data::Locale;
use gpui_kit::{
    Context, Div, Focusable, ParentElement, Styled,
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::FluentBuilder,
    rgb,
};

use super::{
    Field, Overlay, active_palette, game_tag, heading, pill_badge, preferences::SettingsSection,
    section_body, section_card, section_header, table_header_row, tr,
};
use crate::model::Model;

mod rates;
mod registration;
#[cfg(test)]
mod tests;
mod trend;

use rates::{rate_columns, rate_row};
pub(super) use registration::CurrencyRegistration;

impl Overlay {
    pub(super) fn exchange_panel(&self, model: &Model, compact: bool, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let pairs = model.watched_rates();
        let stack = div().flex().flex_col().min_w_0().gap_3();
        if pairs.is_empty() {
            return stack
                .child(
                    section_card(palette)
                        .child(
                            section_header(palette)
                                .child(IconName::Coins)
                                .child(heading(tr(locale, "通貨ペアを登録", "Add a currency pair")))
                                .child(game_tag(model.market.game, palette).ml_auto()),
                        )
                        .child(self.currency_registration_form(model, compact, cx)),
                )
                .child(
                    section_body()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(Self::price_guide(model, palette).flex_1().min_w_56())
                        .child(
                            Button::new("price-hotkey-settings")
                                .small()
                                .ghost()
                                .label(tr(locale, "キー設定", "Hotkey settings"))
                                .child(IconName::ChevronRight)
                                .on_click(cx.listener(|overlay, _, window, cx| {
                                    overlay.settings_section = SettingsSection::Controls;
                                    overlay.open_settings(window, cx);
                                })),
                        ),
                );
        }

        let open = self.currency_registration.open;
        let header = section_header(palette)
            .child(heading(tr(locale, "登録通貨", "Watchlist")))
            .child(pill_badge(
                match locale {
                    Locale::Ja => format!("{} 件", pairs.len()),
                    Locale::En => pairs.len().to_string(),
                },
                palette.categories().currency,
                palette,
            ))
            .child(
                Button::new("toggle-currency-registration")
                    .small()
                    .icon(if open {
                        IconName::Close
                    } else {
                        IconName::Plus
                    })
                    .label(if open {
                        tr(locale, "閉じる", "Close")
                    } else {
                        tr(locale, "通貨を追加", "Add currency")
                    })
                    .aria_expanded(open)
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.currency_registration.open = !overlay.currency_registration.open;
                        if overlay.currency_registration.open {
                            overlay
                                .input(Field::WatchCurrency)
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(Self::watched_rates_refresh(model, palette, cx));
        let list = section_card(palette)
            .child(header)
            .when(open, |list| {
                list.child(
                    self.currency_registration_form(model, compact, cx)
                        .border_b_1()
                        .border_color(rgb(palette.border)),
                )
            })
            .child(rate_columns(
                table_header_row(palette),
                compact,
                div().child(tr(locale, "通貨", "Currency")),
                div().child(tr(locale, "1 個あたり", "Per unit")),
                div().child(tr(locale, "出典・推移", "Source & trend")),
                div(),
            ))
            .children(
                pairs
                    .iter()
                    .enumerate()
                    .map(|(index, pair)| rate_row(model, pair, index, compact, cx)),
            );
        stack.child(list)
    }
}
