use std::{cell::Cell, rc::Rc, time::Duration};

use faustx_core::{
    EquipmentMetrics, GameVersion, ItemRarity, Locale, MapBlight, ParsedItem, VisceraSlot,
};
use faustx_win32::CopyMode;
use gpui_kit::{
    AsyncApp, Context, Div, Entity, InteractiveElement, ParentElement, StatefulInteractiveElement,
    Styled,
    assets::IconName,
    base::Disableable,
    canvas,
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px,
};

use super::{filters::segment_button, reference::reference_control};
use crate::{
    model::{
        ItemSelection, Model, display_base_type, display_item_name, unknown_base_type,
        viscera_grade_label,
    },
    overlay::{Overlay, heading, hint, pill_badge, segment, tr},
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

    pub(super) fn price_actions(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let bookmark_title = model.price_bookmark_title();
        let input_pending = model.item.is_some()
            && self
                .pending_search_inputs(model)
                .into_iter()
                .any(|pending| pending);
        let save = if bookmark_title.is_some() {
            tr(
                locale,
                "新しい保存トレードとして追加",
                "Save as a new Saved Trade",
            )
        } else {
            tr(
                locale,
                "現在の検索条件を保存トレードに追加",
                "Save current filters to Saved Trades",
            )
        };
        let official = model.official_external_search().is_some();
        let fit = self
            .price_bookmark_actions_fit
            .clone()
            .filter(|_| bookmark_title.is_some());
        div()
            .relative()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_1p5()
            .ml_auto()
            .child(Self::reload_item_button(locale, false, cx))
            .children(bookmark_title.map(|title| {
                let label = match locale {
                    Locale::Ja => format!("「{title}」に上書き保存"),
                    Locale::En => format!("Overwrite \"{title}\""),
                };
                utility_button(Button::new("overwrite-trade"), IconName::BookmarkCheck)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .disabled(!model.can_overwrite_prices() || input_pending)
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        if official {
                            overlay.submit_external_conditions(
                                window,
                                cx,
                                Model::save_external_bookmark,
                            );
                        } else {
                            overlay.update_model(cx, Model::overwrite_prices);
                        }
                    }))
            }))
            .child(
                utility_button(Button::new("save-trade"), IconName::BookmarkPlus)
                    .tooltip(save)
                    .accessibility_label(save)
                    .disabled(!model.can_save_prices() || input_pending)
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.update_model(cx, Model::save_prices);
                    })),
            )
            .children(fit.map(|fit| {
                canvas(
                    move |bounds, window, _| {
                        let clip = window.content_mask().bounds;
                        fit.set(
                            window.rem_size() == px(f32::from(crate::theme::MAX_FONT_SIZE))
                                && bounds.left() >= clip.left()
                                && bounds.right() <= clip.right()
                                && bounds.top() >= clip.top()
                                && bounds.bottom() <= clip.bottom(),
                        );
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0()
            }))
    }

    pub(crate) async fn verify_price_bookmark_actions(
        view: &Entity<Self>,
        cx: &mut AsyncApp,
    ) -> bool {
        let fit = Rc::new(Cell::new(false));
        view.update(cx, |view, cx| {
            view.price_bookmark_actions_fit = Some(fit.clone());
            view.update_model(cx, |model| {
                model.select_font_size(Some(crate::theme::MAX_FONT_SIZE));
            });
        });
        let mut fits = true;
        for locale in [Locale::Ja, Locale::En] {
            fit.set(false);
            view.update(cx, |view, cx| {
                view.update_model(cx, |model| model.select_locale(locale));
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            fits &= fit.get();
        }
        view.update(cx, |view, cx| {
            view.price_bookmark_actions_fit = None;
            cx.notify();
        });
        fits
    }

    pub(super) fn reload_item_button(
        locale: Locale,
        show_label: bool,
        cx: &Context<Self>,
    ) -> Button {
        let label = tr(
            locale,
            "クリップボードから読み込む",
            "Read item from clipboard",
        );
        let button = Button::new("clipboard");
        let button = if show_label {
            button.primary().icon(IconName::ClipboardPaste).label(label)
        } else {
            utility_button(button, IconName::ClipboardPaste)
        };
        button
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
}

pub(super) fn item_heading(
    selection: &ItemSelection,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let item = &selection.item;
    let locale = model.locale;
    let exact_label = if item.rarity == ItemRarity::Unique || item.is_viscera() {
        display_item_name(item, locale)
    } else {
        display_base_type(item, locale)
    };
    let name = if let Some(category) = item.category.as_deref() {
        let category = category_label(item.game, category, locale);
        let large = model.resolved_font_size() > 18;
        let base_text = if large && !item.is_viscera() {
            exact_label
                .split_once(" / ")
                .map_or(exact_label.as_str(), |(first, _)| first)
        } else {
            exact_label.as_str()
        };
        let category_text = if large && locale == Locale::Ja {
            category
                .strip_prefix("すべての")
                .map(|name| format!("{name}全般"))
        } else {
            None
        };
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
            .flex_1()
            .child(
                segment_button(
                    cx,
                    "scope-base",
                    base_text.to_owned(),
                    selection.scope_base(),
                    |model| {
                        model.update_trade_filters(|item| item.set_scope_base(true));
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .max_w(px(272.))
                .when(large, Styled::px_1)
                .accessibility_label(exact_label.clone())
                .tooltip(format!("{exact_label}\n{exact_hint}")),
            )
            .child(
                segment_button(
                    cx,
                    "scope-category",
                    category_text.unwrap_or_else(|| category.clone()),
                    !selection.scope_base(),
                    |model| {
                        model.update_trade_filters(|item| item.set_scope_base(false));
                    },
                )
                .min_w_0()
                .flex_shrink_1()
                .when(large, Styled::px_1)
                .accessibility_label(category.clone())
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
        .flex_nowrap()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(name)
        .child(rarity_badge(item, locale, palette))
}

fn rarity_badge(item: &ParsedItem, locale: Locale, palette: Palette) -> Div {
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
    pill_badge(
        if item.is_viscera() {
            tr(locale, "臓器", "Viscera")
        } else {
            rarity_name(item.rarity, locale)
        },
        rarity_color,
        palette,
    )
}

pub(super) fn item_metadata(
    selection: &ItemSelection,
    model: &Model,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Option<Div> {
    let item = &selection.item;
    let flags = item_flags(item, model.locale);
    let metrics = item
        .metrics
        .as_ref()
        .and_then(|metrics| equipment_badges(metrics, palette));
    let reference = reference_control(item, model, palette, cx);
    if flags.is_empty() && metrics.is_none() && reference.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .when(!flags.is_empty() || metrics.is_some(), |meta| {
                meta.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(
                            flags
                                .into_iter()
                                .map(|flag| pill_badge(flag, palette.text_soft, palette)),
                        )
                        .children(metrics),
                )
            })
            .children(reference),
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
    fn map_area_and_blight_state_are_in_the_overview_metadata() {
        let item = parse_item_text(
            "アイテムクラス: マップ\nレアリティ: ノーマル\nブライト荒廃マップ\n--------\nマップエリア: 浜辺",
            &Catalog::default(),
            None,
        )
        .unwrap();
        assert_eq!(
            item_flags(&item, Locale::Ja),
            ["ブライト荒廃マップ", "エリア 浜辺"]
        );
        assert_eq!(
            item_flags(&item, Locale::En),
            ["Blight-ravaged Map", "Area 浜辺"]
        );
    }

    #[test]
    fn viscera_metadata_uses_localized_slot_and_grade() {
        let catalog = Catalog::default();
        for (slot, ja, en) in [
            ("Head", "頭部", "Head"),
            ("Upper Limb", "腕", "Upper Limb"),
            ("Torso", "胴体", "Torso"),
            ("Lower Limb", "脚", "Lower Limb"),
        ] {
            let text = format!("Item Class: Viscera\nGreater Templar Banner\n--------\n{slot}");
            let item = parse_item_text(&text, &catalog, None).unwrap();
            assert_eq!(item_flags(&item, Locale::Ja), [ja, "上級"]);
            assert_eq!(item_flags(&item, Locale::En), [en, "Greater"]);
        }
    }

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
        (
            flags.corrupted && !flags.twice_corrupted,
            "コラプト状態",
            "Corrupted",
        ),
        (flags.twice_corrupted, "二重コラプト", "Twice corrupted"),
        (flags.unmodifiable, "変更不可", "Unmodifiable"),
        (flags.mirrored, "ミラー済み", "Mirrored"),
        (
            flags.unidentified && item.unidentified_tier.is_none(),
            "未鑑定",
            "Unidentified",
        ),
        (flags.fractured, "フラクチャー", "Fractured"),
        (flags.synthesised, "シンセサイズ", "Synthesised"),
        (flags.split, "分割済み", "Split"),
    ];
    states
        .into_iter()
        .filter(|(flag, _, _)| *flag)
        .map(|(_, ja, en)| tr(locale, ja, en).to_owned())
        .chain(item.unidentified_tier.map(|tier| match locale {
            Locale::Ja => format!("未鑑定 (Tier {tier})"),
            Locale::En => format!("Unidentified (Tier {tier})"),
        }))
        .chain(item.map_blight.map(|state| match state {
            MapBlight::Blighted => tr(locale, "ブライトマップ", "Blighted Map").to_owned(),
            MapBlight::Uberblighted => {
                tr(locale, "ブライト荒廃マップ", "Blight-ravaged Map").to_owned()
            }
        }))
        .chain(
            item.properties
                .get("map_area")
                .filter(|area| item.is_poe1_map() && !area.is_empty())
                .map(|area| format!("{} {area}", tr(locale, "エリア", "Area"))),
        )
        .chain(item.viscera_slot().map(|slot| {
            match slot {
                VisceraSlot::Head => tr(locale, "頭部", "Head"),
                VisceraSlot::Arm => tr(locale, "腕", "Upper Limb"),
                VisceraSlot::Body => tr(locale, "胴体", "Torso"),
                VisceraSlot::Leg => tr(locale, "脚", "Lower Limb"),
            }
            .to_owned()
        }))
        .chain(
            item.viscera_grade
                .map(|grade| viscera_grade_label(grade, locale).to_owned()),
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
    fn item_state_badges_show_the_copied_states_in_both_locales() {
        let item = faustx_core::parse_item_text(
            "Rarity: Rare\nStorm Coil\nRuby Ring\n--------\nUnidentified (Tier: 3)\nTwice Corrupted\nUnmodifiable",
            &Catalog::builtin_seed(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        assert_eq!(
            item_flags(&item, Locale::Ja),
            ["二重コラプト", "変更不可", "未鑑定 (Tier 3)"]
        );
        assert_eq!(
            item_flags(&item, Locale::En),
            ["Twice corrupted", "Unmodifiable", "Unidentified (Tier 3)"]
        );
    }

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
        assert_eq!(
            equipment_labels(&EquipmentMetrics::default()),
            [] as [String; 0]
        );
    }
}
