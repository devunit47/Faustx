use faustx_core::{ReferencePrice, ReferenceSource, exchange::PriceTrend};
use faustx_data::{CurrencyRef, GameVersion, Locale, LookupKind, LookupRequest};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, command_card,
    freshness::{Freshness, Stage},
    hint, pill_badge,
    price::{
        currency_icon_sized, currency_number, currency_trend_label, major_currency_names,
        reference_source_label,
    },
    section_body, section_card, section_header, segment, striped_row, table_header_row, tr,
};
use crate::{
    model::{Model, WatchPairError},
    settings::{MajorCurrency, WatchedCurrencyRate},
    theme::{Palette, category_text, readable_text},
    worker::TREND_HOURS,
};

pub(super) struct CurrencyRegistration {
    game: GameVersion,
    open: bool,
    pub(super) selected: Option<String>,
    to: MajorCurrency,
}

impl CurrencyRegistration {
    pub(super) fn new(game: GameVersion) -> Self {
        Self {
            game,
            open: false,
            selected: None,
            to: MajorCurrency::Base,
        }
    }
}

fn watched_rates_cooldown(
    empty: bool,
    missing: bool,
    oldest: Option<&Freshness>,
) -> Option<&Freshness> {
    oldest.filter(|age| !empty && !missing && !age.can_refresh())
}

impl Overlay {
    pub(super) fn watch_currency_placeholder(locale: Locale) -> &'static str {
        tr(locale, "通貨名を入力してください", "Enter a currency name")
    }

    pub(super) fn sync_currency_registration(
        &mut self,
        game: GameVersion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.currency_registration.game != game {
            self.currency_registration = CurrencyRegistration::new(game);
            self.clear_currency_input(window, cx);
        }
    }

    fn clear_currency_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = Field::WatchCurrency;
        self.preedit[field as usize] = None;
        self.values[field as usize] = SharedString::default();
        self.input(field).update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
    }

    fn watched_rates_refresh(model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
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
        div().flex().flex_col().gap_2().child(controls).child(list)
    }

    fn currency_registration_form(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let palette = active_palette(model);
        let composing = self.is_composing(Field::WatchCurrency);
        let selected = self.currency_registration.selected.as_deref();
        let pair = selected.map(|from_id| WatchedCurrencyRate {
            from_id: from_id.into(),
            to: self.currency_registration.to,
        });
        let error = pair
            .as_ref()
            .and_then(|pair| model.validate_watch_pair(pair).err());
        let search = Input::new(self.input(Field::WatchCurrency))
            .small()
            .bg(rgb(palette.surface))
            .aria_label(tr(
                locale,
                "対象通貨を日英で検索",
                "Search for a currency in English or Japanese",
            ));
        let query = self.value(Field::WatchCurrency).trim();
        let candidates =
            (!composing && !query.is_empty()).then(|| currency_candidates(model, query));
        section_body()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(154.)).child(search))
                    .children(
                        selected
                            .and_then(|id| model.watch_currency_entry(id))
                            .map(|entry| {
                                pill_badge(
                                    currency_name(entry, locale).to_owned(),
                                    palette.categories().currency,
                                    palette,
                                )
                            }),
                    )
                    .child(self.currency_destinations(game, locale, cx))
                    .child(
                        Button::new("register-watched-currency")
                            .small()
                            .primary()
                            .label(tr(locale, "登録", "Add"))
                            .disabled(pair.is_none() || error.is_some() || composing)
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                if !overlay.is_composing(Field::WatchCurrency)
                                    && overlay.model.read(cx).market.game == game
                                {
                                    overlay.register_watched_currency(window, cx);
                                }
                            })),
                    ),
            )
            .children(error.map(|error| hint(cx, watch_pair_error(error, locale)).text_xs()))
            .children(candidates.map(|(entries, count)| {
                let remaining = count.saturating_sub(entries.len());
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(entries.is_empty().then(|| {
                        hint(
                            cx,
                            tr(
                                locale,
                                "一致する通貨がありません。",
                                "No matching currencies.",
                            ),
                        )
                        .text_xs()
                    }))
                    .child(
                        div().flex().flex_wrap().items_center().gap_1().children(
                            entries
                                .into_iter()
                                .map(|entry| self.currency_candidate(model, entry, cx)),
                        ),
                    )
                    .children((remaining > 0).then(|| {
                        let message = match locale {
                            Locale::Ja => format!(
                                "ほか {remaining} 件あります。さらに詳しく入力して絞り込んでください。"
                            ),
                            Locale::En => format!(
                                "{remaining} more matches. Type more to narrow results."
                            ),
                        };
                        hint(cx, message).text_xs()
                    }))
            }))
    }

    fn currency_destinations(&self, game: GameVersion, locale: Locale, cx: &Context<Self>) -> Div {
        segment(cx).children(
            [MajorCurrency::Base, MajorCurrency::Divine]
                .into_iter()
                .enumerate()
                .map(|(index, to)| {
                    let (ja, en) = major_currency_names(game, to);
                    Button::new(("watched-rate-to", index))
                        .small()
                        .label(tr(locale, ja, en))
                        .highlight_selected(self.currency_registration.to == to)
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            overlay.currency_registration.to = to;
                            cx.notify();
                        }))
                }),
        )
    }

    fn currency_candidate(
        &self,
        model: &Model,
        entry: CurrencyRef<'_>,
        cx: &Context<Self>,
    ) -> Button {
        let id: SharedString = entry.id.to_owned().into();
        let game = entry.game;
        let names = if entry.name.ja == entry.name.en || entry.name.ja.is_empty() {
            entry.name.en.to_owned()
        } else {
            format!("{} / {}", entry.name.ja, entry.name.en)
        };
        Button::new(SharedString::from(format!("watch-currency-candidate-{id}")))
            .small()
            .accessibility_label(names.clone())
            .highlight_selected(self.currency_registration.selected.as_deref() == Some(id.as_ref()))
            .child(currency_icon_sized(model, game, entry.name.en, None, 18.))
            .child(div().min_w_0().truncate().child(names))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                if !overlay.is_composing(Field::WatchCurrency)
                    && overlay.model.read(cx).market.game == game
                {
                    overlay.currency_registration.selected = Some(id.to_string());
                    cx.notify();
                }
            }))
    }

    fn register_watched_currency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from_id) = self.currency_registration.selected.clone() else {
            return;
        };
        let pair = WatchedCurrencyRate {
            from_id,
            to: self.currency_registration.to,
        };
        let added = self.model.update(cx, |model, cx| {
            let added = model.add_watched_rate(pair).is_ok();
            cx.notify();
            added
        });
        if added {
            self.currency_registration.open = false;
            self.currency_registration.selected = None;
            self.clear_currency_input(window, cx);
            cx.notify();
        }
    }
}

fn watch_pair_error(error: WatchPairError, locale: Locale) -> &'static str {
    match error {
        WatchPairError::UnknownCurrency => tr(
            locale,
            "対象通貨を選び直してください。",
            "Choose the source currency again.",
        ),
        WatchPairError::SameCurrency => tr(
            locale,
            "同じ通貨への換算は登録できません。",
            "Choose a different destination currency.",
        ),
        WatchPairError::Duplicate => tr(
            locale,
            "この通貨ペアは登録済みです。",
            "This currency pair is already registered.",
        ),
    }
}

fn currency_candidates<'a>(model: &'a Model, query: &str) -> (Vec<CurrencyRef<'a>>, usize) {
    let query = query.trim();
    if query.is_empty() {
        return (Vec::new(), 0);
    }
    let game = model.market.game;
    let Some(index) = &model.dictionary else {
        return (Vec::new(), 0);
    };
    let (hits, count) = index.lookup_with_count(&LookupRequest {
        query: query.into(),
        game: Some(game),
        kind: Some(LookupKind::Currency),
        limit: Some(20),
    });
    let entries = hits
        .into_iter()
        .filter_map(|hit| model.watch_currency_entry(&hit.id))
        .collect();
    (entries, count)
}

fn currency_name(entry: CurrencyRef<'_>, locale: Locale) -> &str {
    let label = entry.name.get(locale);
    if label.is_empty() {
        entry.name.en
    } else {
        label
    }
}

fn rate_columns(row: Div, currency: Div, rate: Div, source: Div, action: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(currency.flex_1().min_w_0())
        .child(rate.flex_1().min_w_0())
        .child(source.w(px(218.)).flex_shrink_0())
        .child(action.w(px(54.)).flex_shrink_0().flex().justify_end())
}

fn rate_row(model: &Model, pair: &WatchedCurrencyRate, index: usize, cx: &Context<Overlay>) -> Div {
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
        ReferenceSource::CustomRate => None,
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

struct RateTrend {
    points: Vec<Option<f64>>,
    first: f64,
    last: f64,
    min: f64,
    max: f64,
}

impl RateTrend {
    fn new(mut points: Vec<Option<f64>>) -> Option<Self> {
        for point in &mut points {
            *point = point.filter(|value| value.is_finite());
        }
        let mut valid = points.iter().flatten().copied();
        let first = valid.next()?;
        let second = valid.next()?;
        let (min, max, last) = valid.fold(
            (first.min(second), first.max(second), second),
            |(min, max, _), point| (min.min(point), max.max(point), point),
        );
        Some(Self {
            points,
            first,
            last,
            min,
            max,
        })
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "Chart heights fit in 22 pixels."
    )]
    fn render(&self, palette: Palette) -> Div {
        let color = if self.last > self.first {
            palette.success
        } else if self.last < self.first {
            palette.danger
        } else {
            palette.highlight
        };
        let scale = self.min.abs().max(self.max.abs()).max(f64::MIN_POSITIVE);
        let minimum = self.min / scale;
        let span = self.max / scale - minimum;
        div()
            .flex()
            .flex_shrink_0()
            .items_end()
            .gap(px(1.))
            .w(px(84.))
            .h(px(22.))
            .children(self.points.iter().map(|point| {
                let Some(value) = point else {
                    return div()
                        .flex_1()
                        .h(px(1.))
                        .bg(rgb(palette.secondary).opacity(0.35));
                };
                let height = if span > 0.0 {
                    3.0 + 19.0 * ((value / scale - minimum) / span)
                } else {
                    11.0
                };
                div().flex_1().h(px(height as f32)).bg(rgb(color))
            }))
    }
}

fn hourly_grid(trend: Option<&PriceTrend>, latest_hour: u64) -> Vec<Option<f64>> {
    const HOUR: u64 = 3600;
    let mut slots = vec![None; usize::from(TREND_HOURS)];
    for point in trend.into_iter().flat_map(|trend| &trend.points) {
        if let Some(age) = latest_hour.checked_sub(point.hour_unix_secs)
            && age % HOUR == 0
            && let Ok(offset) = u8::try_from(age / HOUR)
            && offset < TREND_HOURS
            && point.price.is_finite()
            && point.price > 0.0
        {
            slots[usize::from(TREND_HOURS - 1 - offset)] = Some(point.price);
        }
    }
    slots
}

fn official_trend(
    pair: &WatchedCurrencyRate,
    game: GameVersion,
    latest_hour: u64,
    from: Option<&PriceTrend>,
    divine: Option<&PriceTrend>,
) -> Option<(RateTrend, MajorCurrency)> {
    let base = hourly_grid(from, latest_hour);
    if pair.to == MajorCurrency::Divine {
        let divine = hourly_grid(divine, latest_hour);
        let points = if pair.from_id == MajorCurrency::Base.id(game) {
            return RateTrend::new(
                divine
                    .into_iter()
                    .map(|point| point.map(f64::recip))
                    .collect(),
            )
            .map(|chart| (chart, MajorCurrency::Divine));
        } else {
            base.iter()
                .zip(divine)
                .map(|(from, divine)| from.zip(divine).map(|(from, divine)| from / divine))
                .collect()
        };
        if let Some(chart) = RateTrend::new(points) {
            return Some((chart, MajorCurrency::Divine));
        }
    }
    RateTrend::new(base).map(|chart| (chart, MajorCurrency::Base))
}

fn ninja_trend(price: &ReferencePrice) -> Option<RateTrend> {
    let points = &price.sparkline_7d;
    RateTrend::new(points[points.len().saturating_sub(7)..].to_vec())
}

#[cfg(test)]
mod tests {
    use faustx_core::{CoreService, exchange::PricePoint};

    use super::*;
    use crate::worker::{Event, LocalData};

    const LATEST: u64 = 100 * 3600;

    #[test]
    fn watched_rates_only_block_refresh_when_every_rate_is_fresh() {
        let at = |age| {
            super::super::freshness::freshness(
                LATEST,
                LATEST + 3600 + age,
                Locale::En,
                ReferenceSource::OfficialExchange,
            )
        };
        let fresh = at(3599);
        assert!(watched_rates_cooldown(false, false, Some(&fresh)).is_some());
        assert!(watched_rates_cooldown(false, true, Some(&fresh)).is_none());
        assert!(watched_rates_cooldown(false, false, None).is_none());
        assert!(watched_rates_cooldown(false, false, Some(&at(3600))).is_none());
        assert!(watched_rates_cooldown(false, false, Some(&at(4200))).is_none());
    }

    fn trend(samples: &[(u64, f64)]) -> PriceTrend {
        PriceTrend {
            currency_id: String::new(),
            quote_currency: "Chaos Orb".into(),
            points: samples
                .iter()
                .map(|&(hours_ago, price)| PricePoint {
                    hour_unix_secs: LATEST - 3600 * hours_ago,
                    price,
                    volume: 1,
                })
                .collect(),
            min_price: 0.0,
            max_price: 0.0,
            latest_price: 0.0,
            change_percent: None,
        }
    }

    #[test]
    fn empty_search_has_no_candidates_and_uses_localized_placeholder() {
        let mut model = Model::new(None, None);
        model.receive(Event::Ready {
            dictionary: CoreService::default().dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        for query in ["", " \t　"] {
            let (entries, count) = currency_candidates(&model, query);
            assert!(entries.is_empty());
            assert_eq!(count, 0);
        }
        assert!(
            currency_candidates(&model, " divine ")
                .0
                .iter()
                .any(|entry| entry.id == "divine")
        );
        assert_eq!(
            Overlay::watch_currency_placeholder(Locale::Ja),
            "通貨名を入力してください"
        );
        assert_eq!(
            Overlay::watch_currency_placeholder(Locale::En),
            "Enter a currency name"
        );
    }

    #[test]
    fn exchange_items_are_searchable_and_can_be_registered() {
        use faustx_data::{Catalog, TradeData};
        use serde_json::json;

        let orbs = (1..=21)
            .map(|number| {
                json!({
                    "id": format!("orb-{number}"),
                    "text": format!("Test {number} Delirium Orb"),
                })
            })
            .collect::<Vec<_>>();
        let static_data = json!({"result": [
            {"id": "Cards", "entries": [{"id": "doctor", "text": "The Doctor"}]},
            {"id": "Fragments", "entries": [
                {"id": "thread", "text": "Crimson Thread"},
                {"id": "fragment", "text": "Fragment of the Hydra"}
            ]},
            {"id": "DeliriumOrbs", "entries": orbs},
        ]})
        .to_string();
        let data = TradeData {
            items: r#"{"result":[]}"#,
            stats: r#"{"result":[]}"#,
            static_data: &static_data,
        };
        let mut catalog = Catalog::builtin_seed();
        catalog
            .merge_trade_data(GameVersion::Poe1, data, data)
            .unwrap();
        let mut model = Model::new(None, None);
        model.receive(Event::Ready {
            dictionary: CoreService::new(catalog).dictionary(),
            catalog_file_modified_at: None,
            catalog_syncing: Vec::new(),
            local: LocalData::default(),
            warnings: Vec::new(),
        });
        let (entries, count) = currency_candidates(&model, "Delirium Orb");
        assert_eq!(entries.len(), 20);
        assert_eq!(count, 21);
        for (query, id) in [
            ("The Doctor", "doctor"),
            ("Fragment of the Hydra", "fragment"),
            ("Crimson Thread", "thread"),
            ("Test 21 Delirium Orb", "orb-21"),
        ] {
            let (entries, count) = currency_candidates(&model, query);
            assert_eq!(count, 1);
            assert_eq!(entries[0].id, id);
            let pair = WatchedCurrencyRate {
                from_id: id.into(),
                to: MajorCurrency::Base,
            };
            assert_eq!(model.add_watched_rate(pair.clone()), Ok(()));
            assert!(model.watched_rates().contains(&pair));
        }
    }

    #[test]
    fn official_charts_align_hours_and_fall_back_to_base_when_divine_has_gaps() {
        let game = GameVersion::Poe1;
        let mut pair = WatchedCurrencyRate {
            from_id: "mirror".into(),
            to: MajorCurrency::Base,
        };
        let from = trend(&[(24, 2048.0), (23, 128.0), (2, 256.0), (0, 512.0)]);
        let divine = trend(&[(23, 64.0), (1, 32.0), (0, 128.0)]);
        let (base, unit) = official_trend(&pair, game, LATEST, Some(&from), Some(&divine)).unwrap();
        assert_eq!(unit, MajorCurrency::Base);
        let mut expected = vec![None; 24];
        expected[0] = Some(128.0);
        expected[21] = Some(256.0);
        expected[23] = Some(512.0);
        assert_eq!(base.points, expected);

        pair.to = MajorCurrency::Divine;
        let (chart, unit) =
            official_trend(&pair, game, LATEST, Some(&from), Some(&divine)).unwrap();
        assert_eq!(unit, MajorCurrency::Divine);
        let mut expected = vec![None; 24];
        expected[0] = Some(2.0);
        expected[23] = Some(4.0);
        assert_eq!(chart.points, expected);

        let sparse = trend(&[(1, 32.0), (0, 128.0)]);
        let (fallback, unit) =
            official_trend(&pair, game, LATEST, Some(&from), Some(&sparse)).unwrap();
        assert_eq!(unit, MajorCurrency::Base);
        assert_eq!(fallback.points, base.points);

        pair.from_id = MajorCurrency::Base.id(game).into();
        let (inverse, unit) = official_trend(&pair, game, LATEST, None, Some(&divine)).unwrap();
        assert_eq!(unit, MajorCurrency::Divine);
        let mut expected = vec![None; 24];
        expected[0] = Some(1.0 / 64.0);
        expected[22] = Some(1.0 / 32.0);
        expected[23] = Some(1.0 / 128.0);
        assert_eq!(inverse.points, expected);
        assert!(official_trend(&pair, game, LATEST, None, Some(&trend(&[(0, 128.0)]))).is_none());
    }

    #[test]
    fn ninja_chart_keeps_the_last_seven_slots_and_requires_two_finite_points() {
        let mut price = ReferencePrice {
            fetched_at_unix_secs: None,
            name: "Mirror".into(),
            source: ReferenceSource::PoeNinja,
            base_amount: 512.0,
            base_currency: "Chaos Orb".into(),
            divine_amount: None,
            change_7d_percent: Some(-5.0),
            trend_currency: Some("Divine Orb".into()),
            listing_count: None,
            note: None,
            icon_url: None,
            sparkline_7d: vec![
                Some(99.0),
                None,
                Some(0.0),
                None,
                Some(f64::NAN),
                None,
                None,
                Some(-5.0),
            ],
            related: Vec::new(),
        };
        assert_eq!(
            ninja_trend(&price).unwrap().points,
            vec![None, Some(0.0), None, None, None, None, Some(-5.0)]
        );
        price.sparkline_7d[7] = None;
        assert!(ninja_trend(&price).is_none());
    }
}
