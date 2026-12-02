use faustx_data::Locale;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{Sizable, button::Button},
    div,
};

use super::{
    Overlay, active_palette, command_card, hint, pill_badge, section_body, section_card,
    section_header, table_header_row, tr,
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
    pub(super) fn exchange_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let pairs = model.watched_rates();
        let empty = pairs.is_empty();
        let open = empty || self.currency_registration.open;
        let label = tr(locale, "+ 通貨を登録", "+ Add currency");
        let controls = command_card(palette)
            .child(
                section_header(palette)
                    .child(
                        Button::new("toggle-currency-registration")
                            .small()
                            .label(label)
                            .aria_expanded(open)
                            .disabled(empty)
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.currency_registration.open =
                                    !overlay.currency_registration.open;
                                cx.notify();
                            })),
                    )
                    .child(pill_badge(
                        match locale {
                            Locale::Ja => format!("登録 {} 件", pairs.len()),
                            Locale::En => format!("{} registered", pairs.len()),
                        },
                        palette.categories().currency,
                        palette,
                    ))
                    .child(Self::watched_rates_refresh(model, palette, cx)),
            )
            .children(open.then(|| self.currency_registration_form(model, cx)));

        let list = section_card(palette);
        let list = if empty {
            list.child(section_body().child(hint(
                cx,
                tr(
                    locale,
                    "登録済みの通貨はありません。対象通貨と換算先を選んで登録してください。",
                    "Choose a currency and a destination above to show its rate here.",
                ),
            )))
        } else {
            list.child(rate_columns(
                table_header_row(palette),
                div().child(tr(locale, "通貨", "Currency")),
                div().child(tr(locale, "レート", "Rate")),
                div().child(tr(locale, "出典・推移", "Source & trend")),
                div().child(tr(locale, "操作", "Actions")),
            ))
            .children(
                pairs
                    .iter()
                    .enumerate()
                    .map(|(index, pair)| rate_row(model, pair, index, cx)),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(controls)
            .child(list)
    }
}
