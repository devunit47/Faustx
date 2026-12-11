use std::rc::Rc;

use faustx_core::{AffixKind, Locale, ParsedModifier, StatKind};
use gpui_kit::{
    Anchor, Context, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Sizable, button::ButtonVariants, checkbox::Checkbox, input::Input, theme::ActiveTheme,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rems, rgb,
};

use super::{
    TABLE_INSET,
    bounds::Bound,
    condition_text::{
        ConditionText, condition_checkbox_label, condition_value, format_equipment_label,
        format_modifier_label, format_pseudo_label, localized_modifier_label,
    },
    filters::trade_choice,
    roll, table_row,
};
use crate::{
    model::{HiddenModReason, ItemSelection, ModRow, Model},
    overlay::{Overlay, heading, hint, kind_tag, pill_badge, section_card, section_header, tr},
    theme::{Palette, category_text, readable_text, tint},
};

const BOUND_WIDTH: f32 = 3.5;
const KIND_WIDTH: f32 = 56.;
const TIER_WIDTH: f32 = 40.;

impl Overlay {
    pub(super) fn modifiers(
        &self,
        selection: &ItemSelection,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let total = selection.candidate_filter_count();
        let mut section = section_card(palette).child(condition_toolbar(
            selection,
            self.roll_layout_check.as_ref(),
            locale,
            palette,
            cx,
        ));
        if selection.conditions_collapsed {
            return section;
        }
        if total == 0 {
            return section.child(
                hint(cx, tr(locale, "Mod がありません。", "No modifiers."))
                    .px_2()
                    .py_1p5(),
            );
        }
        let hidden_count = selection.hidden_filter_count();
        if !selection.show_hidden_mods && hidden_count == total {
            let message = match locale {
                Locale::Ja => format!("採用されにくい条件が {hidden_count} 件非表示です"),
                Locale::En => format!("{hidden_count} low-priority filters hidden"),
            };
            return section.child(hint(cx, message).text_xs().px_2().py_1p5());
        }
        section = section.child(condition_header(
            selection,
            self.roll_layout_check.as_ref(),
            locale,
            cx,
        ));
        let modifiers = selection.item.modifiers.iter().enumerate();
        for row in (0..selection.equipment.len())
            .map(ModRow::Equipment)
            .chain(
                modifiers
                    .clone()
                    .filter(|(_, modifier)| modifier.kind == StatKind::Implicit)
                    .map(|(index, _)| ModRow::Modifier(index)),
            )
            .chain((0..selection.pseudos.len()).map(ModRow::Pseudo))
            .chain(
                modifiers
                    .filter(|(_, modifier)| modifier.kind != StatKind::Implicit)
                    .map(|(index, _)| ModRow::Modifier(index)),
            )
            .filter(|&row| selection.is_row_visible(row))
        {
            section = section.child(self.condition_row(selection, row, locale, palette, cx));
        }
        section
    }

    fn condition_row(
        &self,
        selection: &ItemSelection,
        row: ModRow,
        locale: Locale,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let reason = selection
            .hidden_reason(row)
            .filter(|_| selection.show_hidden_mods)
            .map(|reason| hidden_reason_text(reason, locale));
        let selected = selection.row_selected(row);
        let row_bg = if selected {
            tint(palette.panel, palette.accent, 11)
        } else {
            palette.panel
        };
        let source = selection.item.source_locale;
        let legacy_count = selection.mage_legacy_count(row);
        let (matched, kind, tier, text, details) = match row {
            ModRow::Modifier(index) => {
                let modifier = &selection.item.modifiers[index];
                let (mut text, details) = modifier_condition_text(
                    modifier,
                    source,
                    locale,
                    selection.roll_range(row).is_some(),
                    reason,
                );
                if let Some(count) = legacy_count.filter(|&count| count > 1) {
                    text.label = format!("{} ×{count}", text.label);
                }
                (
                    modifier.is_matched(),
                    mod_kind(modifier, index, locale, palette).into_any_element(),
                    modifier.tier,
                    text,
                    details,
                )
            }
            ModRow::Pseudo(index) => {
                let pseudo = &selection.item.pseudos[index];
                (
                    true,
                    kind_tag(
                        tr(locale, "合計", "Sum"),
                        palette.categories().pseudo,
                        palette,
                    )
                    .max_w_full()
                    .px(px(2.))
                    .whitespace_nowrap()
                    .id(("condition-kind-pseudo", index))
                    .tooltip(move |window, cx| {
                        Tooltip::new(tr(locale, "疑似 Mod（合計）", "Pseudo (total)"))
                            .build(window, cx)
                    })
                    .into_any_element(),
                    None,
                    format_pseudo_label(pseudo.label.get(locale), selection.row_roll(row).0),
                    reason.unwrap_or_default().to_owned(),
                )
            }
            ModRow::Equipment(index) => {
                let metric = &selection.equipment[index];
                let (kind, full) = if metric.weapon {
                    (tr(locale, "武器", "Wpn."), tr(locale, "武器", "Weapon"))
                } else {
                    (tr(locale, "防具", "Arm."), tr(locale, "防具", "Armour"))
                };
                (
                    true,
                    kind_tag(kind, palette.categories().equipment, palette)
                        .max_w_full()
                        .px(px(2.))
                        .whitespace_nowrap()
                        .id(("condition-kind-equipment", index))
                        .tooltip(move |window, cx| Tooltip::new(full).build(window, cx))
                        .into_any_element(),
                    None,
                    format_equipment_label(metric.label(locale), metric.value),
                    reason.unwrap_or_default().to_owned(),
                )
            }
        };
        let check = condition_checkbox(row, &text.label, selected, matched, locale, cx);
        table_row(cx)
            .gap(px(6.))
            .when(selected, |row| row.bg(rgb(row_bg)))
            .child(div().w(px(20.)).flex_shrink_0().child(check))
            .child(div().flex().w(px(KIND_WIDTH)).flex_shrink_0().child(kind))
            .child(tier_cell(tier, palette, row_bg, cx))
            .child(
                condition_value(text, details, category_text(palette.highlight, row_bg), cx)
                    .flex_1()
                    .min_w_0()
                    .children(self.roll_slider(selection, row, locale, cx)),
            )
            .when(
                !selection.is_temple_room(row) && legacy_count.is_none(),
                |line| line.child(self.mod_bounds_controls(row, matched, locale)),
            )
    }

    fn mod_bounds_controls(&self, row: ModRow, matched: bool, locale: Locale) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .children([Bound::Min, Bound::Max].map(|bound| {
                div()
                    .w(rems(BOUND_WIDTH))
                    .children(self.bound_inputs.state(row, bound).map(|input| {
                        Input::new(input)
                            .small()
                            .disabled(!matched)
                            .aria_label(bound.caption(locale))
                    }))
            }))
    }
}

fn condition_checkbox(
    row: ModRow,
    label: &str,
    selected: bool,
    matched: bool,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Checkbox {
    let (id, name) = condition_checkbox_label(row, label);
    Checkbox::new(id)
        .tooltip(tr(locale, "この条件を検索に使う", "Use this search filter"))
        .accessibility_label(name)
        .checked(selected)
        .disabled(!matched)
        .on_click(cx.listener(move |overlay, checked, _, cx| {
            overlay.update_model(cx, |model| {
                model.update_trade_filters(|item| item.set_row_selected(row, *checked));
            });
        }))
}

fn mod_kind(
    modifier: &ParsedModifier,
    index: usize,
    locale: Locale,
    palette: Palette,
) -> impl IntoElement {
    let colors = palette.categories();
    let (label, full, color) = match (modifier.kind, modifier.affix_kind) {
        (StatKind::Implicit, _) => (
            tr(locale, "暗黙", "Impl."),
            tr(locale, "暗黙 Mod", "Implicit"),
            colors.implicit,
        ),
        (StatKind::Crafted, _) => (
            tr(locale, "クラフト", "Craft"),
            tr(locale, "クラフト", "Crafted"),
            colors.crafted,
        ),
        (StatKind::Fractured, _) => (
            tr(locale, "フラク", "Fract."),
            tr(locale, "フラクチャー", "Fractured"),
            colors.fractured,
        ),
        (StatKind::Enchant, _) => (
            tr(locale, "エンチャ", "Ench."),
            tr(locale, "エンチャント", "Enchant"),
            colors.enchant,
        ),
        (StatKind::Rune, _) => (
            tr(locale, "ルーン", "Rune"),
            tr(locale, "ルーン", "Rune"),
            colors.rune,
        ),
        (StatKind::Pseudo, _) if modifier.temple_room_priority().is_some() => (
            tr(locale, "部屋", "Room"),
            tr(locale, "アッツォアトルの部屋", "Temple room"),
            colors.pseudo,
        ),
        (_, Some(AffixKind::Prefix)) => {
            ("P", tr(locale, "プレフィックス", "Prefix"), colors.prefix)
        }
        (_, Some(AffixKind::Suffix)) => ("S", tr(locale, "サフィックス", "Suffix"), colors.suffix),
        _ => ("Mod", "Mod", colors.equipment),
    };
    kind_tag(label, color, palette)
        .max_w_full()
        .px(px(2.))
        .truncate()
        .when(modifier.kind == StatKind::Crafted, |tag| {
            tag.border_1()
                .border_color(rgb(tint(palette.panel, color, 50)))
        })
        .id(("condition-kind", index))
        .tooltip(move |window, cx| Tooltip::new(full).build(window, cx))
}

fn modifier_condition_text(
    modifier: &ParsedModifier,
    source: Locale,
    locale: Locale,
    hide_roll_ranges: bool,
    reason: Option<&str>,
) -> (ConditionText, String) {
    let localized = localized_modifier_label(modifier, source, locale, hide_roll_ranges);
    let translation = modifier.matched_template.as_ref().and_then(|template| {
        let text = template.get(locale).trim();
        (localized.is_none() && source != locale && !text.is_empty()).then_some(text)
    });
    let text =
        localized.unwrap_or_else(|| format_modifier_label(modifier, source, hide_roll_ranges));
    let details = [
        translation,
        modifier
            .rare_only
            .then_some(tr(locale, "レアのみ", "Rare-only")),
        modifier.is_local.then_some("Local"),
        (!modifier.is_matched()).then_some(tr(locale, "辞書未照合", "Unmatched")),
        (!modifier.ambiguous_stat_ids.is_empty()).then_some(tr(
            locale,
            "複数候補（OR 検索）",
            "Multiple matches (OR search)",
        )),
        reason,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    (text, details)
}

fn hidden_reason_text(reason: HiddenModReason, locale: Locale) -> &'static str {
    match reason {
        HiddenModReason::UniqueFixed => tr(locale, "ユニーク固定値", "Fixed unique"),
        HiddenModReason::AggregatedByPseudo => tr(locale, "合計に集約済み", "In pseudo"),
        HiddenModReason::FlaskUtilityEnchant => {
            tr(locale, "自動発動エンチャント", "Utility enchant")
        }
        HiddenModReason::MapRoll => tr(locale, "マップ通常Mod", "Map mod"),
        HiddenModReason::ReflectedInEquipment => {
            tr(locale, "装備性能に反映済み", "In equipment stats")
        }
        HiddenModReason::RedundantMetric => tr(locale, "合計 DPS と同じ", "Same as Total DPS"),
        HiddenModReason::TempleRoom => tr(locale, "低優先の部屋", "Low-priority room"),
    }
}

fn tier_cell(tier: Option<u32>, palette: Palette, row_bg: u32, cx: &Context<Overlay>) -> Div {
    div()
        .w(px(TIER_WIDTH))
        .flex_shrink_0()
        .children(tier.map(|tier| {
            let badge = div()
                .min_w(px(29.))
                .text_center()
                .rounded_sm()
                .border_1()
                .text_xs()
                .child(format!("T{tier}"));
            match tier {
                1 => badge
                    .font_semibold()
                    .bg(rgb(palette.warning))
                    .border_color(rgb(palette.warning))
                    .text_color(rgb(readable_text(palette.canvas, palette.warning))),
                2 => {
                    let color = rgb(category_text(palette.warning, row_bg));
                    badge.font_semibold().border_color(color).text_color(color)
                }
                _ => badge
                    .border_color(rgb(palette.border_strong))
                    .text_color(cx.theme().muted_foreground),
            }
        }))
}

pub(super) const MOD_MARGINS: [u8; 5] = [0, 5, 10, 15, 20];

pub(super) fn margin_label(margin: u8, locale: Locale) -> String {
    let caption = tr(locale, "下限", "Min");
    if margin == 0 {
        format!("{caption} ±0%")
    } else {
        format!("{caption} −{margin}%")
    }
}

fn condition_toolbar(
    selection: &ItemSelection,
    layout_check: Option<&Rc<roll::LayoutCheck>>,
    locale: Locale,
    palette: Palette,
    cx: &Context<Overlay>,
) -> Div {
    let active = selection
        .rows()
        .filter(|&row| selection.row_selected(row))
        .count();
    let low_priority_count = selection.hidden_filter_count();
    // Existing settings may have a selected value outside the offered presets.
    let margin = selection.margin;
    let choices = MOD_MARGINS
        .into_iter()
        .chain((!MOD_MARGINS.contains(&margin)).then_some(margin))
        .map(|value| (value, margin_label(value, locale)));
    // Match the horizontal padding of table_row for the select-all column.
    section_header(palette)
        .px(px(TABLE_INSET))
        .py_0p5()
        .min_w_0()
        .child(
            heading(tr(locale, "検索条件一覧", "Filters"))
                .flex_shrink_0()
                .relative()
                .children(layout_check.map(|check| check.probe(|check| &check.heading))),
        )
        .child(pill_badge(
            format!("{active} / {}", selection.candidate_filter_count()),
            palette.highlight,
            palette,
        ))
        .child(div().ml_auto().child(trade_choice(
            cx,
            (
                "mod-margin",
                tr(
                    locale,
                    "自動下限のマージンを選択",
                    "Choose a margin for automatic minimums",
                ),
            ),
            margin,
            choices,
            false,
            Anchor::TopRight,
            |item, value| item.margin = value,
        )))
        .children((low_priority_count > 0).then(|| {
            let label = match (locale, selection.show_hidden_mods) {
                (Locale::Ja, false) => format!("他 {low_priority_count} 件"),
                (Locale::Ja, true) => format!("他 {low_priority_count} 件を隠す"),
                (Locale::En, false) => format!("Show {low_priority_count} hidden"),
                (Locale::En, true) => format!("Hide {low_priority_count}"),
            };
            Overlay::model_button(cx, "toggle-hidden-conditions", label, |model| {
                if let Some(item) = &mut model.item {
                    item.show_hidden_mods = !item.show_hidden_mods;
                }
            })
            .ghost()
            .tooltip(if selection.show_hidden_mods {
                tr(
                    locale,
                    "未選択の低優先条件を隠す",
                    "Hide unchecked low-priority filters",
                )
            } else {
                tr(locale, "低優先条件を表示", "Show low-priority filters")
            })
        }))
        .child(
            Overlay::model_button(cx, "collapse-conditions", "", |model| {
                if let Some(item) = &mut model.item {
                    item.conditions_collapsed = !item.conditions_collapsed;
                }
            })
            .ghost()
            .accessibility_label(if selection.conditions_collapsed {
                tr(locale, "条件を開く", "Expand conditions")
            } else {
                tr(locale, "条件をたたむ", "Collapse conditions")
            })
            .aria_expanded(!selection.conditions_collapsed)
            .tooltip(if selection.conditions_collapsed {
                tr(locale, "検索条件一覧を表示", "Show the modifier filters")
            } else {
                tr(
                    locale,
                    "検索条件一覧をたたむ",
                    "Collapse the modifier filters",
                )
            })
            .icon(if selection.conditions_collapsed {
                IconName::ChevronDown
            } else {
                IconName::ChevronUp
            }),
        )
}

fn condition_header(
    selection: &ItemSelection,
    layout_check: Option<&Rc<roll::LayoutCheck>>,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let tooltip = tr(
        locale,
        "表示中の条件を一括で選択／すべて解除",
        "Select visible filters or clear all filters",
    );
    let toggle = Checkbox::new("all-conditions")
        .accessibility_label(tooltip)
        .tooltip(tooltip)
        .checked(selection.all_filters_selected())
        .disabled(selection.selectable_filter_count() == 0)
        .on_click(cx.listener(|overlay, checked, _, cx| {
            overlay.update_model(cx, |model| {
                model.update_trade_filters(|item| item.set_all_filters(*checked));
            });
        }));
    table_row(cx)
        .gap(px(6.))
        .bg(cx.theme().secondary)
        .text_xs()
        .child(
            div()
                .w(px(20.))
                .flex_shrink_0()
                .relative()
                .child(toggle)
                .children(layout_check.map(|check| check.probe(|check| &check.checkbox))),
        )
        .child(
            hint(cx, tr(locale, "種別", "Type"))
                .w(px(KIND_WIDTH))
                .flex_shrink_0(),
        )
        .child(hint(cx, "Tier").w(px(TIER_WIDTH)).flex_shrink_0())
        .child(hint(cx, tr(locale, "条件", "Filter")).flex_1().min_w_0())
        .child(
            div()
                .flex()
                .gap_1()
                .children([Bound::Min, Bound::Max].map(|bound| {
                    hint(cx, bound.caption(locale))
                        .w(rems(BOUND_WIDTH))
                        .text_center()
                        .flex_shrink_0()
                })),
        )
}

#[cfg(test)]
mod tests {
    use faustx_core::{GameVersion, StatKind, parse_item_text};
    use faustx_data::{Catalog, LocalizedText, StatEntry};

    use super::{Locale, modifier_condition_text};

    #[test]
    fn modifier_row_uses_only_the_ui_language_for_a_matched_modifier() {
        let catalog = Catalog {
            stats: vec![StatEntry {
                game: GameVersion::Poe1,
                stat_id: "explicit.test_life".into(),
                template: LocalizedText::new("最大ライフ +#", "+# to maximum Life"),
                kind: StatKind::Explicit,
                local_categories: Vec::new(),
            }],
            ..Catalog::default()
        };
        for (clipboard, locale, expected) in [
            (
                "レアリティ: レア\n嵐の兜\n兜\n--------\n最大ライフ +128(115-129)",
                Locale::En,
                "+128 to maximum Life",
            ),
            (
                "Rarity: Rare\nStorm Visage\nHelmet\n--------\n+128(115-129) to maximum Life",
                Locale::Ja,
                "最大ライフ +128",
            ),
        ] {
            let item = parse_item_text(clipboard, &catalog, Some(GameVersion::Poe1)).unwrap();
            let modifier = &item.modifiers[0];
            assert!(modifier.is_matched());
            let (text, details) =
                modifier_condition_text(modifier, item.source_locale, locale, true, None);
            assert_eq!(text.label, expected);
            assert_eq!(details, "");
        }
    }

    #[test]
    fn modifier_details_hide_the_affix_and_keep_other_annotations() {
        let item = parse_item_text(
            "レアリティ: レア\n嵐の弓\n弓\n--------\n{ プレフィックスモッド「雷の」 }\n10から20の雷ダメージを追加する",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        let mut modifier = item.modifiers[0].clone();
        assert_eq!(modifier.affix.as_deref(), Some("雷の"));
        let (text, details) =
            modifier_condition_text(&modifier, Locale::Ja, Locale::En, false, None);
        assert_eq!(text.label, modifier.raw_text);
        assert_eq!(details, "Unmatched");

        modifier.stat_id = Some("explicit.test_lightning".into());
        modifier.is_local = true;
        modifier.matched_template = Some(LocalizedText::new(
            "雷ダメージを追加する",
            "Adds Lightning Damage",
        ));
        assert_eq!(
            modifier_condition_text(&modifier, Locale::Ja, Locale::Ja, false, None).1,
            "Local"
        );
        let (text, details) =
            modifier_condition_text(&modifier, Locale::Ja, Locale::En, false, None);
        assert_eq!(text.label, modifier.raw_text);
        assert_eq!(details, "Adds Lightning Damage · Local");

        modifier.matched_template = Some(LocalizedText::new(
            "#から#の雷ダメージを追加する",
            "Adds # to # Lightning Damage",
        ));
        let (text, details) =
            modifier_condition_text(&modifier, Locale::Ja, Locale::En, false, Some("In pseudo"));
        assert_eq!(text.label, "Adds 10 to 20 Lightning Damage");
        assert_eq!(details, "Local · In pseudo");
    }

    #[test]
    fn rare_only_modifier_details_follow_the_ui_language() {
        let item = parse_item_text(
            "Item Class: Maps\nRarity: Rare\nTest\nStrand Map\n--------\n{ Rare-only }\nRare effect",
            &Catalog::default(),
            Some(GameVersion::Poe1),
        )
        .unwrap();
        let modifier = &item.modifiers[0];
        assert_eq!(
            modifier_condition_text(modifier, Locale::En, Locale::Ja, false, None).1,
            "レアのみ · 辞書未照合"
        );
        assert_eq!(
            modifier_condition_text(modifier, Locale::En, Locale::En, false, None).1,
            "Rare-only · Unmatched"
        );
    }
}
