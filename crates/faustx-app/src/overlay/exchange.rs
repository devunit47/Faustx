use faustx_core::{
    ConvertCurrencyRequest, CustomRateEntry, GameVersion, Locale, MarketCurrency,
    exchange::{DIVINE_METADATA, ExchangeSnapshot, PriceTrend, RouteDecision, base_metadata},
};
use faustx_data::Catalog;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, StyledExt},
    component::theme::ActiveTheme,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div, px, rgb,
};

use super::{
    CONVERSION_FIELDS, ExchangeView, Field, Overlay, SelectionButton, active_palette, badge,
    command_card, heading, hint, section_body, section_header, segment, titled_card, tr,
};
use crate::{
    model::{Message, Model},
    theme::{Palette, category_text},
    worker::{Job, RateAction, TREND_HOURS},
};

impl Overlay {
    pub(super) fn exchange_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let tabs = segment(cx).children(
            [
                (
                    ExchangeView::Trend,
                    "trend",
                    tr(locale, "相場・推移", "Rates & trend"),
                ),
                (
                    ExchangeView::Conversion,
                    "conversion",
                    tr(locale, "換算・カスタム", "Conversion & custom rates"),
                ),
                (
                    ExchangeView::Bulk,
                    "bulk",
                    tr(locale, "バルク査定", "Bulk appraisal"),
                ),
            ]
            .map(|(view, id, label)| {
                Button::new(id)
                    .small()
                    .ghost()
                    .label(label)
                    .highlight_selected(self.exchange_view == view)
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.exchange_view = view;
                        overlay.scroll_to_top();
                        cx.notify();
                    }))
            }),
        );
        let content = match self.exchange_view {
            ExchangeView::Trend => self.trend_panel(model, cx),
            ExchangeView::Conversion => self.conversion_panel(model, cx),
            ExchangeView::Bulk => self.bulk_panel(model, cx),
        };
        div().flex().flex_col().gap_2().child(tabs).child(content)
    }

    fn trend_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let snapshot = model.snapshot();
        let catalog = model
            .dictionary
            .as_ref()
            .map(|(catalog, _)| catalog.as_ref());
        let base = base_metadata(model.market.game);
        let unit = currency_name(catalog, model.market.game, base, locale);
        let controls = command_card(palette).child(
            section_header(palette)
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
        );
        let Some(snapshot) = snapshot else {
            return controls.child(section_body().child(hint(
                cx,
                tr(
                    locale,
                    "相場を更新すると、このリーグのレートを表示します。",
                    "Refresh rates to view this league’s exchange market.",
                ),
            )));
        };
        let selected = self
            .trend_currency
            .as_deref()
            .filter(|id| {
                snapshot.quotes.contains_key(*id)
                    || catalog.is_some_and(|catalog| {
                        catalog.currencies.iter().any(|currency| {
                            currency.game == snapshot.game && currency.metadata_id == *id
                        })
                    })
            })
            .unwrap_or(DIVINE_METADATA);
        let name = currency_name(catalog, snapshot.game, selected, locale);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(controls)
            .child(trend_chart(
                snapshot, selected, name, unit, locale, palette, cx,
            ))
            .child(rates(
                snapshot, catalog, locale, unit, selected, palette, cx,
            ))
    }

    fn conversion_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let snapshot = model.snapshot();
        let catalog = model
            .dictionary
            .as_ref()
            .map(|(catalog, _)| catalog.as_ref());
        let unit = currency_name(
            catalog,
            model.market.game,
            base_metadata(model.market.game),
            locale,
        );
        let mut form = section_body().child(self.conversion_form(model, cx));
        if let Some(conversion) = &model.conversion {
            let game = model.market.game;
            let from = currency_name(catalog, game, &conversion.from_metadata_id, locale);
            let to = currency_name(catalog, game, &conversion.to_metadata_id, locale);
            let mut result = div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(heading(format!(
                    "{} {to}  ·  1 {from} = {} {to}",
                    display_amount(conversion.amount),
                    display_amount(conversion.rate),
                )));
            if conversion.used_custom_rate {
                result = result.child(badge(
                    tr(locale, "カスタム適用", "Custom rate applied"),
                    cx.theme().success,
                ));
            } else if let Some(snapshot) = snapshot {
                result = result.child(hint(
                    cx,
                    conversion_route(
                        snapshot,
                        &conversion.from_metadata_id,
                        &conversion.to_metadata_id,
                    ),
                ));
            }
            form = form.child(result.justify_end());
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                command_card(palette)
                    .child(section_header(palette).child(heading(tr(
                        locale,
                        "通貨換算",
                        "Currency conversion",
                    ))))
                    .child(form),
            )
            .child(self.custom_rate_form(model, catalog, unit, cx))
    }

    fn conversion_form(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let rates = model
            .local
            .rates
            .list_for_market(model.market.game, &model.market.league);
        div()
            .flex()
            .items_end()
            .gap_2()
            .child(self.labeled_input(cx, Field::From, tr(locale, "元通貨", "From")))
            .child(self.labeled_input(cx, Field::To, tr(locale, "換算先の通貨", "To")))
            .child(div().w(px(92.)).child(self.labeled_input(
                cx,
                Field::Amount,
                tr(locale, "数量", "Amount"),
            )))
            .child(
                Button::new("convert")
                    .small()
                    .label(tr(locale, "換算", "Convert"))
                    .disabled(
                        !model.can_submit()
                            || (model.snapshot().is_none() && rates.is_empty())
                            || CONVERSION_FIELDS.into_iter().any(|field| {
                                self.is_composing(field) || self.value(field).trim().is_empty()
                            }),
                    )
                    .on_click(cx.listener(|overlay, _, _, cx| overlay.convert(cx))),
            )
    }

    fn convert(&self, cx: &mut Context<Self>) {
        self.update_model(cx, |model| {
            let Ok(amount) = self.value(Field::Amount).trim().parse::<f64>() else {
                model.status =
                    Message::new("数量は半角数字で入力してください", "Enter a numeric amount");
                return;
            };
            model.submit(
                Job::Convert(ConvertCurrencyRequest {
                    market: model.market.clone(),
                    from: self.value(Field::From).trim().to_owned(),
                    to: self.value(Field::To).trim().to_owned(),
                    amount,
                }),
                Message::new("換算中…", "Converting…"),
            );
        });
    }

    fn custom_rate_form(
        &self,
        model: &Model,
        catalog: Option<&Catalog>,
        unit: &str,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let submit = Button::new("set-custom-rate")
            .small()
            .label(tr(locale, "設定", "Set"))
            .disabled(
                !model.can_submit()
                    || [Field::RateCurrency, Field::RateAmount, Field::RateNote]
                        .into_iter()
                        .any(|field| self.is_composing(field))
                    || self.value(Field::RateCurrency).trim().is_empty()
                    || self.value(Field::RateAmount).trim().is_empty(),
            )
            .on_click(cx.listener(|overlay, _, _, cx| overlay.set_rate(cx)));
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(self.labeled_input(
                        cx,
                        Field::RateCurrency,
                        tr(locale, "通貨名 / ID", "Currency name / ID"),
                    ))
                    .child(self.labeled_input(
                        cx,
                        Field::RateAmount,
                        format!("{} ({unit})", tr(locale, "1 個あたり", "Rate per unit")),
                    ))
                    .child(self.labeled_input(cx, Field::RateNote, tr(locale, "メモ", "Note")))
                    .child(submit),
            )
            .children(
                model
                    .local
                    .rates
                    .list_for_market(model.market.game, &model.market.league)
                    .into_iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let name = currency_name(catalog, entry.game, &entry.currency_id, locale);
                        let request = MarketCurrency {
                            market: model.market.clone(),
                            currency_id: entry.currency_id.clone(),
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().flex_1().child(name.to_owned()).children(
                                (!entry.note.is_empty()).then(|| hint(cx, entry.note.clone())),
                            ))
                            .child(rate_value(
                                format!("{} {unit}", display_amount(entry.base_amount)),
                                palette,
                            ))
                            .child(
                                Self::model_button(
                                    cx,
                                    ("remove-rate", index),
                                    tr(locale, "解除", "Remove"),
                                    move |model| {
                                        submit_rate(model, RateAction::Remove(request.clone()));
                                    },
                                )
                                .disabled(!model.can_submit()),
                            )
                    }),
            );
        titled_card(
            palette,
            tr(locale, "カスタムレート設定", "Custom rates"),
            body,
        )
    }

    fn set_rate(&self, cx: &mut Context<Self>) {
        self.update_model(cx, |model| {
            let Ok(base_amount) = self.value(Field::RateAmount).trim().parse::<f64>() else {
                model.status =
                    Message::new("レートは半角数字で入力してください", "Enter a numeric rate");
                return;
            };
            submit_rate(
                model,
                RateAction::Set(CustomRateEntry {
                    game: model.market.game,
                    league: model.market.league.clone(),
                    currency_id: self.value(Field::RateCurrency).trim().to_owned(),
                    base_amount,
                    note: self.value(Field::RateNote).trim().to_owned(),
                }),
            );
        });
    }
}

fn submit_rate(model: &mut Model, action: RateAction) {
    model.submit(
        Job::Rates(action),
        Message::new("カスタムレートを更新中…", "Updating custom rates…"),
    );
}

fn rates(
    snapshot: &ExchangeSnapshot,
    catalog: Option<&Catalog>,
    locale: Locale,
    unit: &str,
    selected: &str,
    palette: Palette,
    cx: &Context<Overlay>,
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
    let title = format!(
        "{}  ·  {}/{} {}",
        tr(locale, "通貨レート", "Currency rates"),
        snapshot.hours_available,
        snapshot.hours_requested,
        tr(locale, "時間", "hours")
    );
    let rows = div()
        .flex()
        .flex_col()
        .children(ids.into_iter().enumerate().map(|(index, id)| {
            let name = currency_name(catalog, snapshot.game, id, locale);
            let quote = snapshot.quotes.get(id);
            let amount = quote.and_then(|quote| quote.rate_in_base).map_or_else(
                || "—".to_owned(),
                |amount| format!("{} {unit}", display_amount(amount)),
            );
            let route = quote.map_or("—", |quote| route_label(quote.route));
            let currency_id = id.to_owned();
            div()
                .flex()
                .items_center()
                .gap_2()
                .py_0p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div().flex_1().min_w_0().child(
                        Button::new(("trend-currency", index))
                            .small()
                            .label(name.to_owned())
                            .highlight_selected(selected == id)
                            .disabled(id == base)
                            .on_click(cx.listener(move |overlay, _, _, cx| {
                                overlay.trend_currency = Some(currency_id.clone());
                                overlay.scroll_to_top();
                                cx.notify();
                            })),
                    ),
                )
                .child(rate_value(amount, palette).w(px(140.)))
                .child(hint(cx, route).w(px(55.)).text_xs())
        }));
    titled_card(palette, title, rows)
}

fn rate_value(value: String, palette: Palette) -> Div {
    div()
        .text_right()
        .font_semibold()
        .text_color(rgb(category_text(
            palette.categories().currency,
            palette.panel,
        )))
        .child(value)
}

fn trend_chart(
    snapshot: &ExchangeSnapshot,
    id: &str,
    name: &str,
    unit: &str,
    locale: Locale,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let trend = snapshot.price_trend(id);
    let title = format!(
        "{name} · {}",
        tr(locale, "24 時間価格推移", "24-hour price trend")
    );
    let mut panel =
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_end().gap_1().h(px(54.)).children(
                (0..TREND_HOURS).rev().map(|offset| {
                    let hour = snapshot.latest_hour.checked_sub(u64::from(offset) * 3600);
                    let price = hour
                        .and_then(|hour| {
                            trend
                                .as_ref()?
                                .points
                                .iter()
                                .find(|point| point.hour_unix_secs == hour)
                        })
                        .map(|point| point.price);
                    let height = trend
                        .as_ref()
                        .zip(price)
                        .map_or(3., |(trend, price)| bar_height(trend, price));
                    div()
                        .flex_1()
                        .h(px(height))
                        .rounded_sm()
                        .bg(if price.is_some() {
                            cx.theme().primary
                        } else {
                            cx.theme().border
                        })
                }),
            ))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .child(hint(cx, tr(locale, "23 時間前", "23 hours earlier")))
                    .child(hint(
                        cx,
                        tr(
                            locale,
                            "短い灰色の線は欠損",
                            "Gray ticks indicate missing hours",
                        ),
                    ))
                    .child(hint(
                        cx,
                        tr(locale, "直近の完了時間", "Latest completed hour"),
                    )),
            );
    if let Some(trend) = &trend {
        let mut summary = format!(
            "{} {} / {} {} / {} {} {unit}",
            tr(locale, "最安", "Low"),
            display_amount(trend.min_price),
            tr(locale, "最高", "High"),
            display_amount(trend.max_price),
            tr(locale, "最新観測", "Latest"),
            display_amount(trend.latest_price)
        );
        if let Some(change) = trend.change_percent {
            summary = format!("{summary}  ·  {change:+.2}%");
        }
        panel = panel.child(hint(cx, summary));
    } else {
        panel = panel.child(hint(
            cx,
            tr(locale, "観測データがありません。", "No observations."),
        ));
    }
    titled_card(palette, title, panel)
}

#[allow(clippy::cast_possible_truncation)]
fn bar_height(trend: &PriceTrend, price: f64) -> f32 {
    // Only the bounded, normalized display height needs f32 precision.
    let range = trend.max_price - trend.min_price;
    if range > 0. {
        (12. + 42. * ((price - trend.min_price) / range).clamp(0., 1.)) as f32
    } else {
        54.
    }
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
                .find(|entry| entry.game == game && (entry.metadata_id == id || entry.id == id))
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
