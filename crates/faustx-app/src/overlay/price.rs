use faustx_core::{
    EquipmentMetrics, ItemRarity, Locale, ParsedItem, ReferenceError, ReferencePrice,
    ReferenceSource, trade_client::PriceCheckResult,
};
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, StyledExt},
    component::theme::ActiveTheme,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::FluentBuilder,
    px,
};

use super::{Overlay, PriceView, SelectionButton, badge, heading, hint, tr};
use crate::model::{ItemSelection, Model};
use crate::theme::{Palette, readable_text};

impl Overlay {
    pub(super) fn price_panel(&self, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let view = if self.price_view == PriceView::Comparison && model.comparison.is_none() {
            PriceView::Appraisal
        } else {
            self.price_view
        };
        let views = div().flex().items_center().gap_1().children(
            [
                (
                    PriceView::Appraisal,
                    "appraisal",
                    tr(locale, "査定", "Appraisal").to_owned(),
                ),
                (
                    PriceView::Comparison,
                    "comparison",
                    tr(locale, "比較", "Compare").to_owned(),
                ),
                (
                    PriceView::History,
                    "history",
                    format!(
                        "{} ({})",
                        tr(locale, "履歴", "History"),
                        model.local.history.len()
                    ),
                ),
            ]
            .into_iter()
            .filter(|(tab, _, _)| *tab != PriceView::Comparison || model.comparison.is_some())
            .map(|(tab, id, label)| {
                Button::new(id)
                    .small()
                    .ghost()
                    .label(label)
                    .highlight_selected(view == tab)
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.price_view = tab;
                        overlay.scroll_to_top();
                        cx.notify();
                    }))
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Self::price_actions(model, cx)
                    .child(div().flex_1())
                    .child(views),
            )
            .child(match view {
                PriceView::History => Self::history_panel(model, cx),
                PriceView::Appraisal => Self::appraisal_panel(model, palette, cx),
                PriceView::Comparison => comparison_panel(model, palette, cx),
            })
    }

    fn appraisal_panel(model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let mut panel = div().flex().flex_col().gap_3();
        let Some(selection) = &model.item else {
            if let Some(search) = &model.external_search {
                panel = panel.child(heading(search.title.clone()));
            } else if !model.busy {
                panel = panel.child(hint(
                    cx,
                    tr(
                        locale,
                        "PoE でアイテムを手動コピーし、クリップボードを読み込んでください。",
                        "Copy an item manually in PoE, then read the clipboard.",
                    ),
                ));
            }
            return panel.children(
                model
                    .prices
                    .as_ref()
                    .map(|prices| price_results(prices, locale, cx)),
            );
        };
        let item = &selection.item;
        let level = item
            .item_level
            .map_or_else(|| "—".to_owned(), |level| level.to_string());
        let flags = item_flags(item, locale);
        let panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .child(heading(display_item_name(item, locale)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(badge(
                            rarity_name(item.rarity, locale),
                            match item.rarity {
                                ItemRarity::Rare => cx.theme().warning,
                                ItemRarity::Unique => cx.theme().danger,
                                ItemRarity::Magic => cx.theme().accent_foreground,
                                _ => cx.theme().muted_foreground,
                            },
                        ))
                        .child(hint(cx, format!("iLvl {level}")).text_xs())
                        .children(
                            flags
                                .into_iter()
                                .map(|flag| badge(flag, cx.theme().muted_foreground)),
                        ),
                )
                .children(
                    item.metrics
                        .as_ref()
                        .and_then(|metrics| equipment_badges(metrics, cx)),
                )
                .children(
                    model
                        .reference_price
                        .as_ref()
                        .map(|price| reference_chip(price, locale, palette, cx)),
                ),
        );
        // Keep the results near the search action even when the clipboard has many modifiers.
        panel
            .children(
                model
                    .prices
                    .as_ref()
                    .map(|prices| price_results(prices, locale, cx)),
            )
            .child(Self::modifiers(selection, locale, cx))
    }

    fn price_actions(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let has_search = model.item.is_some() || model.external_search.is_some();
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("clipboard")
                    .small()
                    .label(tr(locale, "クリップボード読込", "Read clipboard"))
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.update_model(cx, |model| {
                            model.read_clipboard(false);
                        });
                        overlay.show_appraisal(window, cx);
                    })),
            )
            .child(
                Button::new("search-prices")
                    .small()
                    .primary()
                    .label(tr(locale, "公式 Trade 検索", "Search official Trade"))
                    .disabled(!has_search || !model.can_submit())
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.update_model(cx, Model::search_prices);
                        overlay.show_appraisal(window, cx);
                    })),
            )
            .child(Self::model_button(
                cx,
                "browser",
                tr(locale, "ブラウザ", "Browser"),
                Model::open_prices,
            ))
            .child(
                Self::model_button(
                    cx,
                    "save-trade",
                    tr(locale, "保存", "Save"),
                    Model::save_prices,
                )
                .disabled(!has_search || !model.can_submit()),
            )
            .child(
                Button::new("reference-price")
                    .small()
                    .label(tr(locale, "参考価格", "Reference price"))
                    .disabled(model.item.is_none() || !model.can_submit())
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.update_model(cx, Model::search_reference_price);
                        overlay.show_appraisal(window, cx);
                    })),
            )
            .child(
                Self::model_button(
                    cx,
                    "comparison-baseline",
                    if model.comparison_baseline.is_some() {
                        tr(locale, "比較解除", "Clear comparison")
                    } else {
                        tr(locale, "比較元に固定", "Pin baseline")
                    },
                    Model::toggle_comparison_baseline,
                )
                .highlight_selected(model.comparison_baseline.is_some())
                .disabled(model.item.is_none() && model.comparison_baseline.is_none()),
            )
    }

    fn modifiers(selection: &ItemSelection, locale: Locale, cx: &Context<Self>) -> Div {
        let margin = selection.margin;
        let query = selection.query();
        let mut section = div().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .pb_2()
                .child(heading(tr(locale, "Mod 条件", "Modifier filters")))
                .child(div().flex_1())
                .child(hint(
                    cx,
                    format!("{} {margin}%", tr(locale, "下限マージン", "Minimum margin")),
                ))
                .child(
                    Self::model_button(cx, "margin-down", "−5%", |model| {
                        adjust_margin(model, false);
                    })
                    .disabled(margin == 0),
                )
                .child(
                    Self::model_button(cx, "margin-up", "+5%", |model| adjust_margin(model, true))
                        .disabled(margin == 100),
                ),
        );
        if selection.item.modifiers.is_empty() && selection.item.pseudos.is_empty() {
            section =
                section.child(hint(cx, tr(locale, "Mod がありません。", "No modifiers.")).py_2());
        }
        let min_label = |id: Option<&str>| {
            if let Some(min) = query
                .stats
                .iter()
                .find(|filter| Some(filter.stat_id.as_str()) == id)
                .and_then(|filter| filter.min)
            {
                format!("min {min:.2}")
            } else {
                String::new()
            }
        };
        for (index, modifier) in selection.item.modifiers.iter().enumerate() {
            let enabled = selection.mods[index];
            let matched = modifier.stat_id.is_some();
            let text = modifier.matched_template.as_ref().map_or_else(
                || modifier.raw_text.clone(),
                |template| {
                    let translated = template.get(locale);
                    if locale == selection.item.source_locale || translated.is_empty() {
                        modifier.raw_text.clone()
                    } else {
                        format!("{}  ·  {translated}", modifier.raw_text)
                    }
                },
            );
            let suffix = if matched {
                min_label(modifier.stat_id.as_deref().filter(|_| enabled))
            } else {
                tr(locale, "辞書未照合", "Unmatched").to_owned()
            };
            section = section.child(mod_row(
                cx,
                Self::model_button(
                    cx,
                    ("modifier", index),
                    if enabled { "ON" } else { "OFF" },
                    move |model| toggle(model, index, false),
                )
                .highlight_selected(enabled)
                .disabled(!matched),
                text,
                suffix,
            ));
        }
        if !selection.item.pseudos.is_empty() {
            section = section.child(heading(tr(locale, "Pseudo 集計", "Pseudo totals")).mt_3());
        }
        for (index, pseudo) in selection.item.pseudos.iter().enumerate() {
            let enabled = selection.pseudos[index];
            section = section.child(mod_row(
                cx,
                Self::model_button(
                    cx,
                    ("pseudo", index),
                    if enabled { "ON" } else { "OFF" },
                    move |model| toggle(model, index, true),
                )
                .highlight_selected(enabled),
                format!("{}  ·  {}", pseudo.label.get(locale), pseudo.value),
                min_label(enabled.then_some(pseudo.stat_id.as_str())),
            ));
        }
        section
    }
}

fn display_item_name(item: &ParsedItem, locale: Locale) -> String {
    let Some(name) = &item.localized_name else {
        return item.name.clone();
    };
    let base_or_name = if name.ja.is_empty() || name.ja == name.en {
        name.en.clone()
    } else {
        let other = if locale == Locale::Ja {
            Locale::En
        } else {
            Locale::Ja
        };
        format!("{}  /  {}", name.get(locale), name.get(other))
    };
    if item.name == name.ja || item.name == name.en {
        base_or_name
    } else {
        format!("{}  ·  {base_or_name}", item.name)
    }
}

fn reference_chip(
    price: &Result<ReferencePrice, ReferenceError>,
    locale: Locale,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let price = match price {
        Ok(price) => price,
        Err(ReferenceError::Unavailable) => {
            return hint(
                cx,
                tr(
                    locale,
                    "このアイテム・リーグの参考価格はありません",
                    "No reference price for this item or league",
                ),
            )
            .text_xs();
        }
        Err(error) => return hint(cx, error.to_string()).text_xs(),
    };
    let source = match price.source {
        ReferenceSource::CustomRate => tr(locale, "カスタムレート", "Custom rate"),
        ReferenceSource::OfficialExchange => tr(locale, "公式 Exchange", "Official Exchange"),
        ReferenceSource::PoeNinja => "poe.ninja",
    };
    let unit = match price.base_currency.as_str() {
        "Chaos Orb" => "c",
        "Exalted Orb" => "ex",
        unit => unit,
    };
    let divine = price.divine_amount.map_or_else(String::new, |value| {
        format!(" ({} div)", compact_number(value))
    });
    let trend = price
        .change_7d_percent
        .map_or_else(String::new, |change| format!(" · 7d {change:+.1}%"));
    let text = format!(
        "{source} · {} {unit}{divine}{trend}",
        compact_number(price.base_amount)
    );
    let color = gpui_kit::rgb(readable_text(palette.highlight, palette.surface));
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .child(badge(text, color.into()))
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

fn comparison_panel(model: &Model, palette: Palette, cx: &Context<Overlay>) -> Div {
    let (Some(baseline), Some(candidate), Some(comparison)) =
        (&model.comparison_baseline, &model.item, &model.comparison)
    else {
        return div();
    };
    let locale = model.locale;
    let readable = |color| gpui_kit::rgb(readable_text(color, palette.panel)).into();
    let colors = [
        readable(palette.success),
        readable(palette.danger),
        readable(palette.secondary),
    ];
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(heading(format!(
            "{} → {}",
            baseline.name, candidate.item.name
        )))
        .child(comparison_columns(
            tr(locale, "項目", "Stat").into(),
            [
                tr(locale, "比較元", "Baseline").into(),
                tr(locale, "比較対象", "Candidate").into(),
                tr(locale, "増減", "Change").into(),
            ],
            colors[2],
            cx,
        ));
    if comparison.metrics.is_empty() && comparison.stats.is_empty() {
        panel = panel.child(hint(
            cx,
            tr(
                locale,
                "比較できる装備値・Mod はありません",
                "No comparable equipment metrics or modifiers",
            ),
        ));
    }
    panel
        .children(comparison.metrics.iter().map(|row| {
            comparison_row(
                metric_label(&row.metric, locale),
                row.baseline,
                row.candidate,
                row.delta,
                colors,
                cx,
            )
        }))
        .children(comparison.stats.iter().map(|row| {
            let label = row.label.get(locale);
            let label = if label.is_empty() {
                &row.stat_id
            } else {
                label
            };
            comparison_row(
                label.into(),
                row.baseline_value,
                row.candidate_value,
                Some(row.delta),
                colors,
                cx,
            )
        }))
}

fn comparison_row(
    label: String,
    baseline: Option<f64>,
    candidate: Option<f64>,
    delta: Option<f64>,
    [success, danger, muted]: [gpui_kit::Hsla; 3],
    cx: &Context<Overlay>,
) -> Div {
    let number = |value: Option<f64>| value.map_or_else(|| "—".to_owned(), compact_number);
    let (change, color) = match delta {
        Some(delta) if delta > 0.0 => (format!("+{}", compact_number(delta)), success),
        Some(delta) if delta < 0.0 => (compact_number(delta), danger),
        Some(_) => ("0".to_owned(), muted),
        None => ("—".to_owned(), muted),
    };
    comparison_columns(
        label,
        [number(baseline), number(candidate), change],
        color,
        cx,
    )
}

fn comparison_columns(
    label: String,
    [baseline, candidate, delta]: [String; 3],
    delta_color: gpui_kit::Hsla,
    cx: &Context<Overlay>,
) -> Div {
    let value = |text: String| div().w(px(72.)).flex_shrink_0().text_right().child(text);
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .text_sm()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_1().min_w_0().child(label))
        .child(value(baseline))
        .child(value(candidate))
        .child(value(delta).text_color(delta_color))
}

fn metric_label(metric: &str, locale: Locale) -> String {
    let base = metric.trim_end_matches("_at_q20");
    let label = match base {
        "physical_dps" => tr(locale, "物理 DPS", "Physical DPS"),
        "total_dps" => tr(locale, "総 DPS", "Total DPS"),
        "armour" => tr(locale, "アーマー", "Armour"),
        "evasion" => tr(locale, "回避力", "Evasion"),
        "energy_shield" => tr(locale, "エナジーシールド", "Energy Shield"),
        "ward" => tr(locale, "ウォード", "Ward"),
        _ => base,
    };
    if metric.ends_with("_at_q20") {
        format!("{label} Q20")
    } else {
        label.into()
    }
}

fn equipment_badges(metrics: &EquipmentMetrics, cx: &Context<Overlay>) -> Option<Div> {
    let labels = equipment_labels(metrics);
    (!labels.is_empty()).then(|| {
        div().flex().flex_wrap().items_center().gap_1().children(
            labels
                .into_iter()
                .map(|label| badge(label, cx.theme().muted_foreground)),
        )
    })
}

fn equipment_labels(metrics: &EquipmentMetrics) -> Vec<String> {
    let mut labels = Vec::new();
    if let Some(total) = metrics.total_dps {
        let mut detail = Vec::new();
        if let Some(physical) = metrics.physical_dps {
            detail.push(format!("pDPS {physical:.1}"));
        }
        if let Some(q20) = metrics.total_dps_at_q20 {
            detail.push(format!("Q20 {q20:.1}"));
        }
        let label = if detail.is_empty() {
            format!("DPS {total:.1}")
        } else {
            format!("DPS {total:.1} ({})", detail.join(" / "))
        };
        labels.push(label);
    }
    for (label, value, q20) in [
        ("AR", metrics.armour, metrics.armour_at_q20),
        ("EV", metrics.evasion, metrics.evasion_at_q20),
        ("ES", metrics.energy_shield, metrics.energy_shield_at_q20),
        ("Ward", metrics.ward, metrics.ward_at_q20),
    ] {
        if let Some(value) = value {
            labels.push(q20.map_or_else(
                || format!("{label} {value:.0}"),
                |q20| format!("{label} {value:.0} (Q20 {q20:.0})"),
            ));
        }
    }
    labels
}

fn mod_row(cx: &Context<Overlay>, button: Button, text: String, suffix: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(32.))
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().w(px(48.)).flex_shrink_0().child(button))
        .child(div().flex_1().min_w_0().child(text))
        .child(hint(cx, suffix).flex_shrink_0().text_xs())
}

fn toggle(model: &mut Model, index: usize, pseudo: bool) {
    if let Some(selection) = &mut model.item {
        let filters = if pseudo {
            &mut selection.pseudos
        } else {
            &mut selection.mods
        };
        if let Some(enabled) = filters.get_mut(index) {
            *enabled = !*enabled;
            model.clear_prices();
        }
    }
}

fn adjust_margin(model: &mut Model, increase: bool) {
    if let Some(selection) = &mut model.item {
        selection.margin = if increase {
            selection.margin.saturating_add(5).min(100)
        } else {
            selection.margin.saturating_sub(5)
        };
        model.clear_prices();
    }
}

fn price_results(prices: &PriceCheckResult, locale: Locale, cx: &Context<Overlay>) -> Div {
    let total = prices
        .total
        .map_or_else(|| "—".to_owned(), |total| total.to_string());
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(heading(format!(
            "{}  {} / {total}",
            tr(
                locale,
                "価格付き出品 / 検索総数",
                "Priced listings / total matches"
            ),
            prices.summary.count
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(prices.summary.by_currency.iter().map(|(currency, stats)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .child(div().font_semibold().child(format!(
                            "{currency} · {} {}",
                            stats.count,
                            tr(locale, "件", "listings")
                        )))
                        .child(
                            hint(
                                cx,
                                format!(
                                    "{} {}    {} {}",
                                    tr(locale, "最安", "Min"),
                                    stats.minimum,
                                    tr(locale, "中央値", "Median"),
                                    stats.median
                                ),
                            )
                            .text_xs(),
                        )
                })),
        )
        .children(prices.listings.iter().map(|listing| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .w(px(140.))
                        .flex_shrink_0()
                        .font_semibold()
                        .child(format!("{} {}", listing.amount, listing.currency)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(listing.account_name.clone().unwrap_or_else(|| "—".into())),
                )
                .child(hint(cx, listing.indexed_at.clone().unwrap_or_else(|| "—".into())).text_xs())
        }))
        .when(prices.listings.is_empty(), |section| {
            section.child(hint(
                cx,
                tr(
                    locale,
                    "価格付きの出品はありません。",
                    "No priced listings.",
                ),
            ))
        })
}

fn item_flags(item: &ParsedItem, locale: Locale) -> Vec<String> {
    let flags = &item.flags;
    let states = [
        (flags.corrupted, "コラプト状態", "Corrupted"),
        (flags.mirrored, "ミラー済み", "Mirrored"),
        (flags.unidentified, "未鑑定", "Unidentified"),
        (flags.fractured, "フラクチャー", "Fractured"),
        (flags.synthesised, "シンセサイズ", "Synthesised"),
        (flags.split, "分割済み", "Split"),
    ];
    states
        .into_iter()
        .filter(|(flag, _, _)| *flag)
        .map(|(_, ja, en)| tr(locale, ja, en).to_owned())
        .chain(
            flags
                .influences
                .iter()
                .map(|influence| format!("{influence:?}")),
        )
        .collect()
}

fn rarity_name(rarity: ItemRarity, locale: Locale) -> &'static str {
    match rarity {
        ItemRarity::Normal => tr(locale, "ノーマル", "Normal"),
        ItemRarity::Magic => tr(locale, "マジック", "Magic"),
        ItemRarity::Rare => tr(locale, "レア", "Rare"),
        ItemRarity::Unique => tr(locale, "ユニーク", "Unique"),
        ItemRarity::Currency => tr(locale, "通貨", "Currency"),
        ItemRarity::Gem => tr(locale, "ジェム", "Gem"),
        ItemRarity::DivinationCard => tr(locale, "占いカード", "Divination card"),
        ItemRarity::Quest => tr(locale, "クエストアイテム", "Quest item"),
        ItemRarity::Unknown => tr(locale, "レアリティ不明", "Unknown rarity"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_available_equipment_values_and_q20_estimates() {
        let metrics = EquipmentMetrics {
            physical_dps: Some(480.0),
            total_dps: Some(512.4),
            total_dps_at_q20: Some(518.4),
            energy_shield: Some(640.0),
            energy_shield_at_q20: Some(685.0),
            ward: Some(120.0),
            ..EquipmentMetrics::default()
        };
        assert_eq!(
            equipment_labels(&metrics),
            [
                "DPS 512.4 (pDPS 480.0 / Q20 518.4)",
                "ES 640 (Q20 685)",
                "Ward 120"
            ]
        );
        assert!(equipment_labels(&EquipmentMetrics::default()).is_empty());
    }
}
