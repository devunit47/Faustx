use faustx_core::ReferenceSource;
use faustx_data::{GameVersion, Locale};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    base::{Disableable, StyledExt},
    component::{button::ButtonVariants, tooltip::Tooltip},
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    registration::currency_name,
    trend::{ninja_trend, official_trend},
};
use crate::{
    model::Model,
    overlay::{
        Overlay, active_palette,
        freshness::{Freshness, Stage},
        hint,
        price::{
            currency_icon_sized, currency_number, currency_trend_label, major_currency_names,
            reference_source_label,
        },
        section_body, striped_row, tr,
    },
    settings::{MajorCurrency, WatchedCurrencyRate},
    theme::{Palette, category_text, readable_text},
};

pub(super) fn watched_rates_cooldown(
    empty: bool,
    missing: bool,
    oldest: Option<&Freshness>,
) -> Option<&Freshness> {
    oldest.filter(|age| !empty && !missing && !age.can_refresh())
}

impl Overlay {
    pub(super) fn watched_rates_refresh(
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let pairs = model.watched_rates();
        let empty = pairs.is_empty();
        let oldest = Freshness::most_urgent(
            pairs
                .iter()
                .filter_map(|pair| model.watched_rate_price(&pair.from_id)),
            locale,
        );
        let missing = pairs
            .iter()
            .any(|pair| model.watched_rate_price(&pair.from_id).is_none());
        let cooldown = watched_rates_cooldown(empty, missing, oldest.as_ref());
        let label = cooldown.map_or_else(
            || tr(locale, "相場を更新", "Refresh rates"),
            |age| age.refresh_label(locale),
        );
        let update = Self::model_button(
            cx,
            "refresh-watched-rates",
            label,
            Model::refresh_watched_rates,
        )
        .disabled(empty || !model.can_submit() || cooldown.is_some());
        let update = if oldest.as_ref().is_none_or(|age| age.stage == Stage::Stale) {
            update.primary()
        } else {
            update
        };
        let mut button = div().id("refresh-watched-rates-tooltip");
        if let Some(age) = cooldown.or(oldest.as_ref().filter(|age| age.can_refresh())) {
            let tooltip = age.tooltip.clone();
            button =
                button.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx));
        }
        div()
            .ml_auto()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(
                        oldest
                            .as_ref()
                            .map(|age| age.label("watched-rates-age", palette, cx)),
                    )
                    .child(button.child(update)),
            )
            .when(missing, |card| {
                card.child(
                    section_body().child(
                        hint(
                            cx,
                            tr(
                                locale,
                                "未取得のレートは「相場を更新」で確認できます",
                                "Select Refresh rates to load missing prices.",
                            ),
                        )
                        .text_xs(),
                    ),
                )
            })
    }
}

pub(super) fn rate_columns(row: Div, currency: Div, rate: Div, source: Div, action: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(currency.flex_1().min_w_0())
        .child(rate.flex_1().min_w_0())
        .child(source.w(px(218.)).flex_shrink_0())
        .child(action.w(px(54.)).flex_shrink_0().flex().justify_end())
}

pub(super) fn rate_row(
    model: &Model,
    pair: &WatchedCurrencyRate,
    index: usize,
    cx: &Context<Overlay>,
) -> Div {
    let palette = active_palette(model);
    let game = model.market.game;
    let locale = model.locale;
    let entry = model.watch_currency_entry(&pair.from_id);
    let price = model.watched_rate_price(&pair.from_id);
    let en = entry.map_or(pair.from_id.as_str(), |entry| entry.name.en);
    let name = entry.map_or(en, |entry| currency_name(entry, locale));
    let label = tr(locale, "登録を削除", "Remove currency pair");
    let delete = pair.clone();
    rate_columns(
        striped_row(palette, Some(palette.categories().currency)),
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(currency_icon_sized(
                model,
                game,
                en,
                price.and_then(|price| price.icon_url.as_deref()),
                28.,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().font_semibold().truncate().child(name.to_owned()))
                    .children((locale == Locale::Ja && en != name).then(|| {
                        hint(cx, en.to_owned())
                            .text_xs()
                            .truncate()
                            .text_color(rgb(readable_text(palette.secondary, palette.panel)))
                    })),
            ),
        rate_cell(model, pair, cx),
        source_cell(model, pair, index),
        div().child(
            Overlay::model_button(cx, ("remove-watched-rate", index), "×", move |model| {
                if model.market.game == game {
                    model.remove_watched_rate(&delete);
                }
            })
            .ghost()
            .accessibility_label(label)
            .tooltip(label),
        ),
    )
}

fn rate_cell(model: &Model, pair: &WatchedCurrencyRate, cx: &Context<Overlay>) -> Div {
    let locale = model.locale;
    let palette = active_palette(model);
    let game = model.market.game;
    let (ja, en) = major_currency_names(game, pair.to);
    let target = tr(locale, ja, en);
    let price = model.watched_rate_price(&pair.from_id);
    let amount = price.and_then(|price| match pair.to {
        MajorCurrency::Base => Some(price.base_amount),
        MajorCurrency::Divine => price.divine_amount,
    });
    let inverse = amount
        .filter(|&value| 0.0 < value && value < 1.0)
        .map(f64::recip)
        .filter(|value| value.is_finite())
        .map(|value| match locale {
            Locale::Ja => format!("参考 1 {target} ≒ {} 個", currency_number(value)),
            Locale::En => format!("Ref. 1 {target} ≈ {}", currency_number(value)),
        });
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(amount.map(|_| div().flex_shrink_0().child("1 →")))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .text_color(rgb(category_text(
                            palette.categories().currency,
                            palette.panel,
                        )))
                        .child(amount.map_or_else(|| "—".to_owned(), currency_number)),
                )
                .child(currency_icon_sized(model, game, en, None, 22.))
                .child(div().min_w_0().truncate().child(target)),
        )
        .children(inverse.map(|text| {
            hint(cx, text)
                .text_xs()
                .truncate()
                .text_color(rgb(readable_text(palette.secondary, palette.panel)))
        }))
}

fn source_cell(model: &Model, pair: &WatchedCurrencyRate, index: usize) -> Div {
    let Some(price) = model.watched_rate_price(&pair.from_id) else {
        return div().child("—");
    };
    let locale = model.locale;
    let palette = active_palette(model);
    let source = reference_source_label(price.source, locale);
    let mut labels = div()
        .min_w_0()
        .flex_1()
        .child(div().truncate().child(source));
    let chart = match price.source {
        ReferenceSource::OfficialExchange => model.watched_rates_latest_hour().and_then(|hour| {
            official_trend(
                pair,
                model.market.game,
                hour,
                model.watched_rate_trend(&pair.from_id),
                model.watched_rate_trend(MajorCurrency::Divine.id(model.market.game)),
            )
            .map(|(chart, unit)| {
                let name = match (unit, model.market.game) {
                    (MajorCurrency::Divine, _) => tr(locale, "神", "Divine"),
                    (MajorCurrency::Base, GameVersion::Poe1) => tr(locale, "カオス", "Chaos"),
                    (MajorCurrency::Base, GameVersion::Poe2) => tr(locale, "高貴", "Exalted"),
                };
                let period = match locale {
                    Locale::Ja => format!("24時間 ({name}建て)"),
                    Locale::En => format!("24h ({name})"),
                };
                let change = (chart.last / chart.first - 1.0) * 100.0;
                (chart, period, change.is_finite().then_some(change))
            })
        }),
        ReferenceSource::PoeNinja => ninja_trend(price).map(|chart| {
            let period = currency_trend_label(price.trend_currency.as_deref(), locale);
            (
                chart,
                period,
                price.change_7d_percent.filter(|value| value.is_finite()),
            )
        }),
    };
    let mut cell = div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(rgb(readable_text(palette.secondary, palette.panel)));
    if let Some((chart, period, change)) = chart {
        let change = change.map(|change| format!("{change:+.1}%"));
        let mut details = format!("{source} · {period}");
        if let Some(change) = &change {
            details.push(' ');
            details.push_str(change);
        }
        let details = if price.source == ReferenceSource::OfficialExchange {
            let low = currency_number(chart.min);
            let high = currency_number(chart.max);
            let last = currency_number(chart.last);
            match locale {
                Locale::Ja => format!("{details} · 最安 {low} / 最高 {high} / 最新 {last}"),
                Locale::En => format!("{details} · Low {low} / High {high} / Latest {last}"),
            }
        } else {
            details
        };
        labels = labels.child(
            div()
                .flex()
                .gap_1()
                .child(div().min_w_0().truncate().child(period))
                .children(change.map(|change| div().flex_shrink_0().child(change))),
        );
        cell = cell.child(labels).child(
            chart
                .render(palette)
                .id(("watched-rate-trend", index))
                .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx)),
        );
    } else {
        cell = cell.child(labels);
    }
    cell
}
