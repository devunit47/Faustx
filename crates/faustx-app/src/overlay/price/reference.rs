use faustx_core::{
    Locale, ParsedItem, ReferenceError, ReferencePrice, ReferencePriceResult, ReferenceSource,
    UnidentifiedCandidate, supports_reference_price,
};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    base::Disableable,
    component::{button::ButtonVariants, theme::ActiveTheme, tooltip::Tooltip},
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::compact_number;
use crate::{
    model::Model,
    overlay::{
        Overlay, badge,
        freshness::{Freshness, Stage},
        heading, hint, tr,
    },
    theme::{Palette, readable_text},
};

pub(super) fn reference_control(
    item: &ParsedItem,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Option<Div> {
    if let Some(price) = &model.reference_price {
        return Some(reference_chip(price, model, palette, cx));
    }
    let label = initial_estimate_label(item, model.locale)?;
    Some(
        div().child(
            Overlay::model_button(cx, "reference-price", label, Model::search_reference_price)
                .outline()
                .disabled(!model.can_submit())
                .tooltip(tr(
                    model.locale,
                    "poe.ninja 等から相場目安を取得",
                    "Fetch a market estimate from poe.ninja",
                )),
        ),
    )
}

fn initial_estimate_label(item: &ParsedItem, locale: Locale) -> Option<&'static str> {
    supports_reference_price(item).then(|| tr(locale, "相場目安を取得", "Get market estimate"))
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
    let trend = price.change_7d_percent.map_or_else(String::new, |change| {
        let period = tr(locale, "7日", "7d");
        format!(" · {period} {change:+.1}%")
    });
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
                .child(reference_refresh(Some(price), model, palette, cx)),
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
        .child(
            Overlay::model_button(
                cx,
                "retry-reference-price",
                tr(locale, "再試行", "Retry"),
                Model::refresh_reference_price,
            )
            .disabled(!model.can_submit())
            .tooltip(message),
        )
}

pub(in crate::overlay) fn reference_source_label(
    source: ReferenceSource,
    locale: Locale,
) -> &'static str {
    match source {
        ReferenceSource::OfficialExchange => tr(locale, "公式 Exchange", "Official Exchange"),
        ReferenceSource::PoeNinja => "poe.ninja",
    }
}

pub(super) fn reference_refresh(
    price: Option<&ReferencePrice>,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let freshness = price.and_then(|price| Freshness::for_price(price, model.locale));
    if let Some(age) = freshness.as_ref().filter(|age| age.stage == Stage::Fresh) {
        return age.confirmed_label("reference-price-age", palette, cx);
    }
    let (disabled, label) = refresh_state(freshness.as_ref(), model.can_submit(), model.locale);
    let button = Overlay::model_button(
        cx,
        "refresh-reference-price",
        label,
        Model::refresh_reference_price,
    )
    .disabled(disabled);
    let button = match freshness.as_ref().map(|age| age.stage) {
        Some(Stage::Stale) => button.primary(),
        _ => button.outline(),
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(
            freshness
                .as_ref()
                .map(|age| age.label("reference-price-age", palette, cx)),
        )
        .child(if let Some(age) = freshness {
            button.tooltip(age.tooltip)
        } else {
            button
        })
}

fn refresh_state(
    freshness: Option<&Freshness>,
    can_submit: bool,
    locale: Locale,
) -> (bool, &'static str) {
    (
        !can_submit || freshness.is_some_and(|age| !age.can_refresh()),
        freshness.map_or(tr(locale, "更新", "Refresh"), |age| {
            age.refresh_label(locale)
        }),
    )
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
        .child(reference_refresh(oldest, model, palette, cx))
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
pub(super) fn reference_sparkline(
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

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use faustx_data::Catalog;

    use super::*;

    #[test]
    fn initial_estimate_is_only_offered_for_supported_items() {
        use faustx_core::GameVersion;

        let catalog = Catalog::default();
        let parse =
            |game, header| faustx_core::parse_item_text(header, &catalog, Some(game)).unwrap();
        let gem = parse(GameVersion::Poe1, "Rarity: Gem\nFireball");
        let rare = parse(GameVersion::Poe1, "Rarity: Rare\nDoom Cord\nLeather Belt");
        let unique = parse(GameVersion::Poe2, "Rarity: Unique\nIngenuity\nUtility Belt");
        for (locale, label) in [
            (Locale::Ja, "相場目安を取得"),
            (Locale::En, "Get market estimate"),
        ] {
            assert_eq!(initial_estimate_label(&gem, locale), Some(label));
            assert_eq!(initial_estimate_label(&rare, locale), None);
            assert_eq!(initial_estimate_label(&unique, locale), None);
        }
    }

    #[test]
    fn reference_price_button_blocks_refresh_for_a_fresh_quote()
    -> Result<(), Box<dyn std::error::Error>> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let quote = |fetched_at_unix_secs| ReferencePrice {
            name: "Fireball".into(),
            source: ReferenceSource::PoeNinja,
            fetched_at_unix_secs,
            base_amount: 1.0,
            base_currency: "chaos".into(),
            divine_amount: None,
            change_7d_percent: None,
            trend_currency: None,
            listing_count: None,
            icon_url: None,
            sparkline_7d: Vec::new(),
            related: Vec::new(),
        };
        for (locale, label) in [(Locale::Ja, "更新不要"), (Locale::En, "Up to date")] {
            let freshness = Freshness::for_price(&quote(Some(now)), locale);
            assert_eq!(
                refresh_state(freshness.as_ref(), true, locale),
                (true, label)
            );
        }
        for fetched_at in [None, Some(now - 900), Some(now - 3600)] {
            let freshness = Freshness::for_price(&quote(fetched_at), Locale::En);
            assert!(!refresh_state(freshness.as_ref(), true, Locale::En).0);
            assert!(refresh_state(freshness.as_ref(), false, Locale::En).0);
        }
        assert_eq!(refresh_state(None, true, Locale::En), (false, "Refresh"));
        Ok(())
    }
}
