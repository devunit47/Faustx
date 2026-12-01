use faustx_core::{
    GameVersion, Locale, ParsedItem, ReferenceError, ReferencePrice, ReferencePriceResult,
    ReferenceSource, UnidentifiedCandidate, supports_reference_price,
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

pub(super) fn reference_chip(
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

pub(super) fn reference_price_button_state(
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

pub(super) fn estimate_label(locale: Locale) -> &'static str {
    tr(locale, "相場目安", "Estimate")
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use faustx_data::Catalog;

    use super::*;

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
}
