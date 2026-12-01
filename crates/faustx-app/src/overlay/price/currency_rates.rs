use faustx_core::{
    GameVersion, Locale, ParsedItem, ReferenceError, ReferencePrice, ReferencePriceResult,
    ReferenceSource, icon_cache::official_icon_url,
};
use faustx_data::{CatalogView, builtin_currency_icon};
use gpui_kit::{
    Context, Div, ParentElement, Styled, base::StyledExt, component::theme::ActiveTheme, div,
    prelude::FluentBuilder, px, rgb,
};

use super::{
    currency_icon,
    reference::{reference_chip, reference_refresh, reference_source_label, reference_sparkline},
};
use crate::{
    model::Model,
    overlay::{Overlay, heading, hint, pill_badge, section_body, section_card, section_header, tr},
    theme::{Palette, readable_text},
};

#[cfg(test)]
mod tests;

impl Overlay {
    pub(super) fn currency_panel(
        item: &ParsedItem,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let quote = model
            .reference_price
            .as_ref()
            .and_then(|result| match result {
                Ok(ReferencePriceResult::Quote(price)) => Some(price),
                _ => None,
            });
        let names = item.localized_name.as_ref();
        let english = names
            .map(|name| name.en.as_str())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| quote.map(|price| price.name.as_str()));
        let label = names
            .map(|name| name.get(locale))
            .filter(|name| !name.trim().is_empty())
            .or_else(|| (locale == Locale::En).then_some(english).flatten())
            .unwrap_or(&item.name);
        let stack = item.stack_size().filter(|&count| count > 1);
        let target_icon = |size| {
            currency_icon_sized(
                model,
                item.game,
                english.unwrap_or(label),
                quote.and_then(|price| price.icon_url.as_deref()),
                size,
            )
        };
        let header = section_header(palette)
            .child(target_icon(28.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(heading(label.to_owned()).truncate())
                    .children(
                        english
                            .filter(|name| locale == Locale::Ja && *name != label)
                            .map(|name| hint(cx, name.to_owned()).text_xs().truncate()),
                    ),
            )
            .children(stack.map(|count| {
                let count = match locale {
                    Locale::Ja => format!("所持 {count}個"),
                    Locale::En => format!("Stack {count}"),
                };
                pill_badge(count, palette.categories().currency, palette)
            }));
        let panel = section_card(palette).child(header);
        let Some(quote) = quote else {
            return panel.child(
                section_body()
                    .children(
                        model
                            .reference_price
                            .as_ref()
                            .map(|price| reference_chip(price, model, palette, cx)),
                    )
                    .when(model.can_submit() && !matches!(&model.reference_price, Some(Err(error)) if !matches!(error, ReferenceError::Unavailable)), |panel| {
                        panel.child(div().child(Self::model_button(
                            cx,
                            "load-currency-rate",
                            tr(locale, "参考価格を取得", "Load reference price"),
                            Model::search_reference_price,
                        )))
                    }),
            );
        };
        panel.child(
            section_body()
                .children(currency_rate_rows(item.game, quote, stack).map(|rate| {
                    currency_rate_card(&rate, item.game, model, palette, &target_icon, cx)
                }))
                .child(currency_footer(quote, model, palette, cx)),
        )
    }
}

struct CurrencyUnit {
    id: &'static str,
    en: &'static str,
    ja: &'static str,
}

const CHAOS: CurrencyUnit = CurrencyUnit {
    id: "chaos",
    en: "Chaos Orb",
    ja: "カオスオーブ",
};
const EXALTED: CurrencyUnit = CurrencyUnit {
    id: "exalted",
    en: "Exalted Orb",
    ja: "高貴なオーブ",
};
const DIVINE: CurrencyUnit = CurrencyUnit {
    id: "divine",
    en: "Divine Orb",
    ja: "神のオーブ",
};

pub(in crate::overlay) fn major_currency_names(
    game: GameVersion,
    to: crate::settings::MajorCurrency,
) -> (&'static str, &'static str) {
    use crate::settings::MajorCurrency;
    let unit = match (game, to) {
        (_, MajorCurrency::Divine) => DIVINE,
        (GameVersion::Poe1, MajorCurrency::Base) => CHAOS,
        (GameVersion::Poe2, MajorCurrency::Base) => EXALTED,
    };
    (unit.ja, unit.en)
}

struct CurrencyRate {
    unit: CurrencyUnit,
    amount: Option<f64>,
    stack: Option<(u32, Option<f64>)>,
}

impl CurrencyRate {
    fn inverse_label(&self, locale: Locale) -> Option<String> {
        let inverse = self
            .amount
            .filter(|&amount| 0.0 < amount && amount < 1.0)?
            .recip();
        let value = currency_number(inverse.is_finite().then_some(inverse)?);
        let unit = &self.unit;
        Some(match locale {
            Locale::Ja => format!("参考: 1 {} ≒ {value} 個", unit.ja),
            Locale::En => format!("Ref: 1 {} ≈ {value}", unit.en),
        })
    }
}

fn currency_rate_card(
    rate: &CurrencyRate,
    game: GameVersion,
    model: &Model,
    palette: Palette,
    target_icon: &impl Fn(f32) -> Div,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let unit = tr(locale, rate.unit.ja, rate.unit.en);
    let line = |count, amount, color| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(target_icon(16.))
            .child(div().child(currency_quantity(count, locale)))
            .child(hint(cx, "→"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .font_bold()
                    .text_color(color)
                    .child(currency_amount(amount)),
            )
            .child(currency_icon_sized(model, game, rate.unit.en, None, 20.))
            .child(div().w(px(96.)).flex_shrink_0().child(unit))
    };
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .px_3()
        .py_2()
        .child(line(1, rate.amount, cx.theme().foreground))
        .children(rate.stack.map(|(count, total)| {
            line(
                count,
                total,
                rgb(readable_text(palette.highlight, palette.surface)).into(),
            )
        }))
        .children(rate.inverse_label(locale).map(|label| {
            hint(cx, label)
                .text_xs()
                .text_right()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_1()
        }))
}

fn currency_rate_rows(
    game: GameVersion,
    price: &ReferencePrice,
    count: Option<u32>,
) -> impl Iterator<Item = CurrencyRate> {
    let base = match game {
        GameVersion::Poe1 => CHAOS,
        GameVersion::Poe2 => EXALTED,
    };
    [
        (base, Some(price.base_amount)),
        (DIVINE, price.divine_amount),
    ]
    .into_iter()
    .filter(|(unit, _)| !price.name.eq_ignore_ascii_case(unit.en))
    .map(move |(unit, amount)| {
        let amount = amount.filter(|amount| amount.is_finite() && *amount > 0.0);
        let stack = count.filter(|&count| count > 1).map(|count| {
            let total = amount
                .map(|amount| amount * f64::from(count))
                .filter(|total| total.is_finite());
            (count, total)
        });
        CurrencyRate {
            unit,
            amount,
            stack,
        }
    })
}

pub(in crate::overlay) fn currency_number(value: f64) -> String {
    if 0.0 < value && value < 0.01 {
        return "<0.01".into();
    }
    let rounded = if value < 1e14 {
        // Account for a half-cent represented one float below the exact midpoint.
        (value * 100.0).next_up().round() / 100.0
    } else {
        value
    };
    format!("{rounded:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn currency_quantity(count: u32, locale: Locale) -> String {
    match locale {
        Locale::Ja => format!("{count}個"),
        Locale::En => count.to_string(),
    }
}

fn currency_amount(amount: Option<f64>) -> String {
    amount.map_or_else(|| "—".into(), currency_number)
}

fn currency_source_label(source: ReferenceSource, locale: Locale) -> String {
    let source = reference_source_label(source, locale);
    format!("{}: {source}", tr(locale, "出典", "Source"))
}

pub(in crate::overlay) fn currency_trend_label(unit: Option<&str>, locale: Locale) -> String {
    let name = match unit {
        Some("Chaos Orb") => tr(locale, "カオス", "Chaos"),
        Some("Exalted Orb") => tr(locale, "高貴", "Exalted"),
        Some("Divine Orb") => tr(locale, "神", "Divine"),
        Some(name) => name,
        None => return tr(locale, "過去7日推移", "7d trend").into(),
    };
    match locale {
        Locale::Ja => format!("過去7日({name}建て)"),
        Locale::En => format!("7d ({name})"),
    }
}

fn currency_change_label(change: f64) -> String {
    let sign = if change < 0.0 {
        "−"
    } else if change > 0.0 {
        "+"
    } else {
        "±"
    };
    format!("{sign}{}%", currency_number(change.abs()))
}

fn currency_footer(
    quote: &ReferencePrice,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let change = quote.change_7d_percent.filter(|change| change.is_finite());
    let sparkline = reference_sparkline(&quote.sparkline_7d, palette, cx);
    div()
        .border_t_1()
        .border_color(cx.theme().border)
        .pt_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(hint(cx, currency_source_label(quote.source, locale)).text_xs())
                .children(reference_refresh(Some(quote), model, palette, cx)),
        )
        .when(change.is_some() || sparkline.is_some(), |footer| {
            footer.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(hint(
                        cx,
                        currency_trend_label(quote.trend_currency.as_deref(), locale),
                    ))
                    .children(change.map(|change| {
                        let color = if change > 0.0 {
                            rgb(readable_text(palette.success, palette.surface)).into()
                        } else if change < 0.0 {
                            rgb(readable_text(palette.danger, palette.surface)).into()
                        } else {
                            cx.theme().muted_foreground
                        };
                        div().text_color(color).child(currency_change_label(change))
                    }))
                    .children(sparkline),
            )
        })
}

pub(in crate::overlay) fn currency_icon_sized(
    model: &Model,
    game: GameVersion,
    name: &str,
    quote_icon: Option<&str>,
    size: f32,
) -> Div {
    let slot = div().size(px(size)).flex_shrink_0();
    let Some(directory) = model.data_dir.as_deref() else {
        return slot;
    };
    let entry = model.dictionary.as_ref().and_then(|catalog| {
        catalog
            .currencies()
            .find(|entry| entry.game == game && (entry.name.en == name || entry.name.ja == name))
    });
    let url = entry
        .and_then(|entry| entry.icon_path)
        .and_then(official_icon_url)
        .or_else(|| {
            let unit = [CHAOS, EXALTED, DIVINE]
                .into_iter()
                .find(|unit| name == unit.en || name == unit.ja)?;
            builtin_currency_icon(game, unit.id).and_then(official_icon_url)
        })
        .or_else(|| quote_icon.and_then(official_icon_url));
    slot.children(url.map(|url| currency_icon::image(directory, url)))
}

pub(super) fn display_listing_currency<'a>(
    catalog: Option<&'a dyn CatalogView>,
    game: GameVersion,
    id: &'a str,
    locale: Locale,
) -> &'a str {
    let name = catalog
        .and_then(|catalog| {
            catalog
                .currencies()
                .find(|entry| entry.game == game && entry.id.eq_ignore_ascii_case(id))
        })
        .map(|entry| entry.name.get(locale))
        .filter(|name| !name.trim().is_empty());
    name.unwrap_or_else(|| {
        [CHAOS, DIVINE, EXALTED]
            .iter()
            .find(|unit| unit.id.eq_ignore_ascii_case(id))
            .map_or(id, |unit| tr(locale, unit.ja, unit.en))
    })
}
