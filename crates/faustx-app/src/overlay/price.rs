use faustx_core::{ItemRarity, Locale, ParsedItem, trade_client::PriceCheckResult};
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, Selectable, StyledExt},
    component::button::ButtonVariants,
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{LINE, Overlay, heading, hint, tr};
use crate::model::{ItemSelection, Model};

impl Overlay {
    pub(super) fn price_panel(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Self::price_actions(model, cx));
        let Some(selection) = &model.item else {
            if let Some(search) = &model.external_search {
                panel = panel.child(heading(search.title.clone()));
            } else if !model.busy {
                panel = panel.child(hint(tr(
                    locale,
                    "PoE でアイテムを手動コピーし、クリップボードを読み込んでください。",
                    "Copy an item manually in PoE, then read the clipboard.",
                )));
            }
            return panel
                .children(
                    model
                        .prices
                        .as_ref()
                        .map(|prices| price_results(prices, locale)),
                )
                .child(Self::history_panel(model, cx));
        };
        let item = &selection.item;
        let base_or_name = item.localized_name.as_ref().map_or_else(
            || item.name.clone(),
            |name| {
                if name.ja.is_empty() || name.ja == name.en {
                    name.en.clone()
                } else {
                    format!(
                        "{}  /  {}",
                        name.get(locale),
                        name.get(if locale == Locale::Ja {
                            Locale::En
                        } else {
                            Locale::Ja
                        })
                    )
                }
            },
        );
        let name = match &item.localized_name {
            Some(name) if item.name != name.ja && item.name != name.en => {
                format!("{}  ·  {base_or_name}", item.name)
            }
            _ => base_or_name,
        };
        let level = item
            .item_level
            .map_or_else(|| "—".to_owned(), |level| level.to_string());
        let flags = item_flags(item, locale);
        let panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading(name))
                .child(hint(format!(
                    "{}    {} {level}    {}",
                    rarity_name(item.rarity, locale),
                    tr(locale, "アイテムレベル", "Item level"),
                    flags.join(" / "),
                ))),
        );
        // Keep the results near the search action even when the clipboard has many modifiers.
        let panel = if let Some(prices) = &model.prices {
            panel.child(price_results(prices, locale))
        } else {
            panel
        };
        panel
            .child(Self::modifiers(selection, locale, cx))
            .child(Self::history_panel(model, cx))
    }

    fn price_actions(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let has_search = model.item.is_some() || model.external_search.is_some();
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(Self::model_button(
                cx,
                "clipboard",
                tr(locale, "クリップボード読込", "Read clipboard"),
                |model| {
                    model.read_clipboard(false);
                },
            ))
            .child(
                Self::model_button(
                    cx,
                    "search-prices",
                    tr(locale, "公式 Trade 検索", "Search official Trade"),
                    Model::search_prices,
                )
                .primary()
                .disabled(!has_search || !model.can_submit()),
            )
            .child(Self::model_button(
                cx,
                "browser",
                tr(locale, "ブラウザで開く", "Open in browser"),
                Model::open_prices,
            ))
            .child(
                Self::model_button(
                    cx,
                    "save-trade",
                    tr(locale, "条件を保存", "Save conditions"),
                    Model::save_prices,
                )
                .disabled(!has_search || !model.can_submit()),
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
                .border_color(rgb(LINE))
                .pb_2()
                .child(heading(tr(locale, "Mod 条件", "Modifier filters")))
                .child(div().flex_1())
                .child(hint(format!(
                    "{} {margin}%",
                    tr(locale, "下限マージン", "Minimum margin")
                )))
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
            section = section.child(hint(tr(locale, "Mod がありません。", "No modifiers.")).py_2());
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
                Self::model_button(
                    cx,
                    ("modifier", index),
                    if enabled { "ON" } else { "OFF" },
                    move |model| toggle(model, index, false),
                )
                .selected(enabled)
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
                Self::model_button(
                    cx,
                    ("pseudo", index),
                    if enabled { "ON" } else { "OFF" },
                    move |model| toggle(model, index, true),
                )
                .selected(enabled),
                format!("{}  ·  {}", pseudo.label.get(locale), pseudo.value),
                min_label(enabled.then_some(pseudo.stat_id.as_str())),
            ));
        }
        section
    }
}

fn mod_row(button: gpui_kit::component::button::Button, text: String, suffix: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(32.))
        .py_1()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(div().w(px(48.)).flex_shrink_0().child(button))
        .child(div().flex_1().min_w_0().child(text))
        .child(hint(suffix).flex_shrink_0().text_xs())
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

fn price_results(prices: &PriceCheckResult, locale: Locale) -> Div {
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
        .children(prices.summary.by_currency.iter().map(|(currency, stats)| {
            hint(format!(
                "{currency}    {} {}    {} {}    {} {}",
                tr(locale, "件数", "Count"),
                stats.count,
                tr(locale, "最安", "Min"),
                stats.minimum,
                tr(locale, "中央値", "Median"),
                stats.median
            ))
        }))
        .children(prices.listings.iter().map(|listing| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(rgb(LINE))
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
                .child(hint(listing.indexed_at.clone().unwrap_or_else(|| "—".into())).text_xs())
        }))
        .when(prices.listings.is_empty(), |section| {
            section.child(hint(tr(
                locale,
                "価格付きの出品はありません。",
                "No priced listings.",
            )))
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
