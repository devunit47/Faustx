use faustx_core::{EquipmentMetrics, GameVersion, ItemRarity, Locale, ParsedItem};
use faustx_win32::CopyMode;
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName,
    base::Disableable,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px,
};

use super::{filters::segment_button, reference::reference_chip};
use crate::{
    model::{
        AppraisalPreset, ItemSelection, Model, display_base_type, display_item_name,
        unknown_base_type,
    },
    overlay::{Overlay, PriceView, SelectionButton, badge, heading, hint, pill_badge, segment, tr},
    settings::SECONDS_PER_DAY,
    theme::Palette,
    worker::now,
};

impl Overlay {
    pub(super) fn catalog_hint(
        item: &ParsedItem,
        model: &Model,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !has_unmatched_lines(item) {
            return None;
        }
        let locale = model.locale;
        let game = item.game;
        if model.catalog_syncing(game) {
            return Some(hint(
                cx,
                tr(locale, "公式辞書を同期中…", "Syncing official dictionary…"),
            ));
        }
        if !model.can_sync_catalog(game) {
            return None;
        }
        let (message, button) = if model.catalog_needs_sync(game) {
            (
                tr(
                    locale,
                    "公式辞書が未同期です",
                    "Official dictionary unavailable",
                )
                .to_owned(),
                tr(locale, "辞書を同期", "Sync dictionary"),
            )
        } else {
            let days = dictionary_update_age_days(item, model, now().ok()?)?;
            (
                match locale {
                    Locale::Ja => format!("未照合の項目があります（辞書更新: {days}日前）"),
                    Locale::En => {
                        format!("Some lines are unmatched (dictionary updated {days}d ago)")
                    }
                },
                tr(locale, "辞書を更新", "Update dictionary"),
            )
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(hint(cx, message))
                .child(Self::model_button(
                    cx,
                    "price-sync-catalog",
                    button,
                    move |model| model.sync_catalog(game),
                )),
        )
    }

    pub(super) fn price_actions(model: &Model, view: PriceView, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let has_search = model.item.is_some() || model.external_search.is_some();
        let save = tr(
            locale,
            "現在の検索条件を保存トレードに追加",
            "Save current filters to Saved Trades",
        );
        let count = model.local.history.len();
        let history = match locale {
            Locale::Ja => format!("履歴 ({count}件)"),
            Locale::En => format!("History ({count})"),
        };
        let history_target = if view == PriceView::History {
            PriceView::Appraisal
        } else {
            PriceView::History
        };
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1p5()
            .ml_auto()
            .when(view == PriceView::History, |row| {
                row.child(
                    Self::price_view_button("back-to-appraisal", PriceView::Appraisal, cx)
                        .label(tr(locale, "査定に戻る", "Back to appraisal")),
                )
            })
            .child(Self::reload_item_button(locale, cx))
            .child(
                utility_button(Button::new("save-trade"), IconName::BookmarkPlus)
                    .tooltip(save)
                    .accessibility_label(save)
                    .disabled(!has_search || !model.can_submit())
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.update_model(cx, Model::save_prices);
                    })),
            )
            .child(
                utility_button(
                    Self::price_view_button("history", history_target, cx),
                    IconName::Clock,
                )
                .tooltip(history.clone())
                .accessibility_label(history)
                .highlight_selected(view == PriceView::History),
            )
    }

    fn reload_item_button(locale: Locale, cx: &Context<Self>) -> Button {
        let label = tr(
            locale,
            "クリップボードから再読込",
            "Read item from clipboard",
        );
        utility_button(Button::new("clipboard"), IconName::ClipboardPaste)
            .tooltip(label)
            .accessibility_label(label)
            .on_click(cx.listener(|_, _, window, cx| {
                cx.spawn_in(window, async move |overlay, cx| {
                    let started = std::time::Instant::now();
                    let result =
                        faustx_win32::read_clipboard_text().map_err(|error| error.to_string());
                    crate::desktop::log_copy_result(
                        &result,
                        CopyMode::ManualOnly,
                        started.elapsed(),
                    );
                    drop(cx.update(|window, cx| {
                        overlay.update(cx, |overlay, cx| {
                            overlay.update_model(cx, |model| model.load_manual_clipboard(result));
                            overlay.show_appraisal(window, cx);
                        })
                    }));
                })
                .detach();
            }))
    }

    fn price_view_button(id: &'static str, view: PriceView, cx: &Context<Self>) -> Button {
        Button::new(id)
            .small()
            .ghost()
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.focus_overlay(window, cx);
                overlay.clear_listing_hover();
                overlay.price_view = view;
                overlay.scroll_to_top();
                cx.notify();
            }))
    }
}

pub(super) fn item_heading(
    selection: &ItemSelection,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let item = &selection.item;
    let locale = model.locale;
    let categories = palette.categories();
    let rarity_color = match item.rarity {
        ItemRarity::Rare => categories.rare,
        ItemRarity::Unique => categories.unique,
        ItemRarity::Magic => categories.magic,
        ItemRarity::Currency => categories.currency,
        ItemRarity::Gem => categories.gem,
        ItemRarity::DivinationCard => categories.divination,
        _ => categories.equipment,
    };
    let exact_label =
        if item.rarity == ItemRarity::Unique && selection.preset == AppraisalPreset::Finished {
            display_item_name(item, locale)
        } else {
            display_base_type(item, locale)
        };
    let name = if let Some(category) = item.category.as_deref() {
        let category = category_label(item.game, category, locale);
        let exact_hint = tr(
            locale,
            "同じベースタイプまたは固有名で検索",
            "Match the base type or unique name",
        );
        let category_hint = tr(locale, "カテゴリ全体を検索", "Search the entire category");
        segment(cx)
            .flex_nowrap()
            .min_w_0()
            .max_w_full()
            .child(
                segment_button(
                    cx,
                    "scope-base",
                    exact_label.clone(),
                    selection.scope_base,
                    |model| {
                        model.update_trade_filters(|item| item.scope_base = true);
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .max_w(px(272.))
                .tooltip(format!("{exact_label}\n{exact_hint}")),
            )
            .child(
                segment_button(
                    cx,
                    "scope-category",
                    category.clone(),
                    !selection.scope_base,
                    |model| {
                        model.update_trade_filters(|item| item.scope_base = false);
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .tooltip(format!("{category}\n{category_hint}")),
            )
    } else {
        div().min_w_0().max_w_full().child(
            heading(exact_label.clone())
                .truncate()
                .id("appraised-item-name")
                .tooltip(move |window, cx| Tooltip::new(exact_label.clone()).build(window, cx)),
        )
    };
    div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(name)
        .child(pill_badge(
            rarity_name(item.rarity, locale),
            rarity_color,
            palette,
        ))
        .children(
            item_flags(item, locale)
                .into_iter()
                .map(|flag| badge(flag, cx.theme().muted_foreground)),
        )
        .children(
            item.metrics
                .as_ref()
                .and_then(|metrics| equipment_badges(metrics, palette)),
        )
        .children(
            model
                .reference_price
                .as_ref()
                .map(|price| reference_chip(price, model, palette, cx)),
        )
}

fn equipment_badges(metrics: &EquipmentMetrics, palette: Palette) -> Option<Div> {
    let labels = equipment_labels(metrics);
    (!labels.is_empty()).then(|| {
        div().flex().flex_wrap().items_center().gap_1().children(
            labels
                .into_iter()
                .map(|label| pill_badge(label, palette.categories().equipment, palette)),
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

fn category_label(game: GameVersion, category: &str, locale: Locale) -> String {
    let names = faustx_core::trade_category_names(game, category);
    let Some((ja, en)) = names else {
        return tr(locale, "カテゴリ全体", "Entire category").into();
    };
    match locale {
        Locale::Ja => format!("すべての{ja}"),
        Locale::En => format!("All {en}"),
    }
}

#[cfg(test)]
mod category_label_tests {
    use faustx_core::parse_item_text;
    use faustx_data::Catalog;

    use super::*;

    #[test]
    fn flask_labels_follow_the_trade_category_in_both_locales() {
        for (game, class, category, ja, en) in [
            (
                GameVersion::Poe1,
                "ライフフラスコ",
                "flask",
                "すべてのフラスコ",
                "All flasks",
            ),
            (
                GameVersion::Poe2,
                "ライフフラスコ",
                "flask.life",
                "すべてのライフフラスコ",
                "All life flasks",
            ),
            (
                GameVersion::Poe2,
                "マナフラスコ",
                "flask.mana",
                "すべてのマナフラスコ",
                "All mana flasks",
            ),
            (
                GameVersion::Poe2,
                "チャーム",
                "flask.charm",
                "すべてのチャーム",
                "All charms",
            ),
        ] {
            let text = format!("アイテムクラス: {class}\nレアリティ: ノーマル\nテストベース");
            let item = parse_item_text(&text, &Catalog::default(), Some(game)).unwrap();
            let actual_category = item.category.as_deref().unwrap();
            assert_eq!(actual_category, category);
            assert_eq!(category_label(game, actual_category, Locale::Ja), ja);
            assert_eq!(category_label(game, actual_category, Locale::En), en);
        }
    }
}

fn utility_button(button: Button, icon: IconName) -> Button {
    button
        .secondary()
        .outline()
        .with_size(px(28.))
        .icon(Icon::new(icon).size(px(16.)))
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

fn has_unmatched_lines(item: &ParsedItem) -> bool {
    unknown_base_type(item) || item.modifiers.iter().any(|modifier| !modifier.is_matched())
}

fn dictionary_update_age_days(item: &ParsedItem, model: &Model, now: u64) -> Option<u64> {
    if !has_unmatched_lines(item) || !model.catalog_update_recommended(item.game, now) {
        return None;
    }
    model
        .catalog_synced_at(item.game)
        .map(|synced_at| now.saturating_sub(synced_at) / SECONDS_PER_DAY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_data::Catalog;

    #[test]
    fn unmatched_modifier_recommends_sync_after_seven_days() {
        use faustx_core::CoreService;
        use faustx_data::TradeData;

        let game = GameVersion::Poe1;
        let mut catalog = Catalog::builtin_seed();
        let mut item = faustx_core::parse_item_text(
            "Rarity: Rare\nDoom Cord\nLeather Belt\n--------\n+30 to maximum Life",
            &catalog,
            Some(game),
        )
        .unwrap();
        assert!(!has_unmatched_lines(&item));
        let seen_item = catalog
            .items
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        let stat = catalog
            .stats
            .iter()
            .find(|entry| entry.game == game)
            .unwrap()
            .clone();
        catalog.items.extend(vec![seen_item; 100]);
        catalog.stats.extend(vec![stat; 100]);
        let data = TradeData {
            items: r#"{"result":[]}"#,
            stats: r#"{"result":[]}"#,
            static_data: r#"{"result":[{"id":"Currency","entries":[{"id":"divine","text":"Divine Orb"}]}]}"#,
        };
        catalog.merge_trade_data(game, data, data).unwrap();
        let synced_at = 1_000;
        let deadline = synced_at + 7 * SECONDS_PER_DAY;
        let mut model = Model::new(None, None);
        model.receive(crate::worker::Event::Ready {
            dictionary: CoreService::new(catalog).dictionary(),
            catalog_file_modified_at: Some(synced_at),
            catalog_syncing: Vec::new(),
            local: crate::worker::LocalData::default(),
            warnings: Vec::new(),
        });
        assert_eq!(model.catalog_synced_at(game), Some(synced_at));
        assert_eq!(model.catalog_synced_at(GameVersion::Poe2), None);
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), None);
        item.modifiers[0].stat_id = None;
        assert_eq!(
            dictionary_update_age_days(&item, &model, deadline - 1),
            None
        );
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), Some(7));
        model
            .settings
            .catalog_synced_at
            .insert("poe1".into(), deadline);
        assert_eq!(dictionary_update_age_days(&item, &model, deadline), None);
    }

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
