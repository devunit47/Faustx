use faustx_core::{
    ConvertCurrencyRequest, GameVersion, Locale,
    exchange::{DIVINE_METADATA, ExchangeSnapshot, RouteDecision, base_metadata},
};
use faustx_data::Catalog;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, px, rgb,
};

use super::{LINE, Overlay, heading, hint, tr};
use crate::{
    model::{Message, Model},
    worker::Job,
};

impl Overlay {
    pub(super) fn exchange_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let snapshot = model.snapshot();
        let catalog = model
            .dictionary
            .as_ref()
            .map(|(catalog, _)| catalog.as_ref());
        let base = base_metadata(model.market.game);
        let unit = currency_name(catalog, model.market.game, base, locale);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(format!(
                        "{}  ·  {unit}",
                        tr(locale, "相場の基準通貨", "Exchange base")
                    )))
                    .child(
                        Self::model_button(
                            cx,
                            "refresh-exchange",
                            tr(locale, "相場を更新", "Refresh rates"),
                            |model| {
                                model.submit(
                                    Job::Exchange(model.market.clone()),
                                    Message::new(
                                        "Currency Exchange 相場を取得中…",
                                        "Fetching Currency Exchange rates…",
                                    ),
                                );
                            },
                        )
                        .primary()
                        .disabled(!model.can_submit()),
                    ),
            )
            .child(self.conversion_form(model, cx));
        let Some(snapshot) = snapshot else {
            return panel.child(hint(tr(
                locale,
                "相場を更新すると、このリーグのレートを表示します。",
                "Refresh rates to view this league’s exchange market.",
            )));
        };
        if let Some(conversion) = &model.conversion {
            let from = currency_name(catalog, snapshot.game, &conversion.from_metadata_id, locale);
            let to = currency_name(catalog, snapshot.game, &conversion.to_metadata_id, locale);
            let route = conversion_route(
                snapshot,
                &conversion.from_metadata_id,
                &conversion.to_metadata_id,
            );
            panel = panel.child(heading(format!(
                "{} {to}  ·  1 {from} = {} {to}  ·  {route}",
                display_amount(conversion.amount),
                display_amount(conversion.rate),
            )));
        }
        panel.child(rates(snapshot, catalog, locale, unit))
    }

    fn conversion_form(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let in_progress = self.preedit[1..].iter().any(Option::is_some);
        div()
            .flex()
            .items_end()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(hint(tr(locale, "元通貨", "From")))
                    .child(Input::new(&self.inputs[1]).small()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(hint(tr(locale, "換算先の通貨", "To")))
                    .child(Input::new(&self.inputs[2]).small()),
            )
            .child(
                div()
                    .w(px(92.))
                    .child(hint(tr(locale, "数量", "Amount")))
                    .child(Input::new(&self.inputs[3]).small()),
            )
            .child(
                Button::new("convert")
                    .small()
                    .label(tr(locale, "換算", "Convert"))
                    .disabled(
                        !model.can_submit()
                            || model.snapshot().is_none()
                            || in_progress
                            || self.values[1..].iter().any(|value| value.trim().is_empty()),
                    )
                    .on_click(cx.listener(|overlay, _, _, cx| overlay.convert(cx))),
            )
    }

    fn convert(&self, cx: &mut Context<Self>) {
        self.update_model(cx, |model| {
            let Ok(amount) = self.values[3].trim().parse::<f64>() else {
                model.status =
                    Message::new("数量は半角数字で入力してください", "Enter a numeric amount");
                return;
            };
            model.submit(
                Job::Convert(ConvertCurrencyRequest {
                    market: model.market.clone(),
                    from: self.values[1].trim().to_owned(),
                    to: self.values[2].trim().to_owned(),
                    amount,
                }),
                Message::new("換算中…", "Converting…"),
            );
        });
    }
}

fn rates(
    snapshot: &ExchangeSnapshot,
    catalog: Option<&Catalog>,
    locale: Locale,
    unit: &str,
) -> Div {
    let base = base_metadata(snapshot.game);
    let major = catalog
        .into_iter()
        .flat_map(|catalog| &catalog.currencies)
        .filter(|entry| {
            entry.game == snapshot.game
                && !entry.metadata_id.is_empty()
                && ![base, DIVINE_METADATA].contains(&entry.metadata_id.as_str())
        })
        .map(|entry| entry.metadata_id.as_str());
    let mut ids: Vec<_> = [base, DIVINE_METADATA].into_iter().collect();
    let priced = snapshot
        .quotes
        .iter()
        .filter(|(_, quote)| quote.rate_in_base.is_some())
        .map(|(id, _)| id.as_str());
    for id in major.chain(priced) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(heading(format!(
            "{}  ·  {}/{} {}",
            tr(locale, "通貨レート", "Currency rates"),
            snapshot.hours_available,
            snapshot.hours_requested,
            tr(locale, "時間", "hours")
        )))
        .children(ids.into_iter().map(|id| {
            let name = currency_name(catalog, snapshot.game, id, locale);
            let quote = snapshot.quotes.get(id);
            let amount = quote.and_then(|quote| quote.rate_in_base).map_or_else(
                || "—".to_owned(),
                |amount| format!("{} {unit}", display_amount(amount)),
            );
            let route = quote.map_or("—", |quote| route_label(quote.route));
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(rgb(LINE))
                .child(div().flex_1().min_w_0().child(name.to_owned()))
                .child(div().w(px(170.)).child(amount))
                .child(hint(route).w(px(55.)).text_xs())
        }))
}

fn currency_name<'a>(
    catalog: Option<&'a Catalog>,
    game: GameVersion,
    id: &'a str,
    locale: Locale,
) -> &'a str {
    catalog
        .and_then(|catalog| {
            catalog
                .currencies
                .iter()
                .find(|entry| entry.game == game && entry.metadata_id == id)
        })
        .map_or_else(
            || id.rsplit('/').next().unwrap_or(id),
            |entry| {
                let name = entry.name.get(locale);
                if name.is_empty() {
                    &entry.name.en
                } else {
                    name
                }
            },
        )
}

fn route_label(route: RouteDecision) -> &'static str {
    match route {
        RouteDecision::Base => "Base",
        RouteDecision::Direct => "Direct",
        RouteDecision::ViaDivine => "Divine",
        RouteDecision::Unavailable => "—",
    }
}

fn conversion_route(snapshot: &ExchangeSnapshot, from: &str, to: &str) -> &'static str {
    if from == to {
        return "1:1";
    }
    let via_divine = [from, to].into_iter().any(|id| {
        snapshot
            .quotes
            .get(id)
            .is_some_and(|quote| quote.route == RouteDecision::ViaDivine)
    });
    route_label(if via_divine {
        RouteDecision::ViaDivine
    } else {
        RouteDecision::Direct
    })
}

fn display_amount(value: f64) -> String {
    if value > 0.0 && value < 0.000_001 {
        format!("{value:.3e}")
    } else {
        let decimal = format!("{value:.6}");
        decimal
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}
