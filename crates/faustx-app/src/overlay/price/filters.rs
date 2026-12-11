use std::rc::Rc;

use faustx_core::{
    CorruptedFilter, FracturedFilter, GameVersion, ItemRarity, Locale, SanctifiedFilter,
    TradeStatus,
};
use gpui_kit::{
    Anchor, AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rems,
};

use super::{
    bounds::{Bound, BoundInputs, FilterInput},
    roll::LayoutCheck,
};
use crate::{
    model::{ItemSelection, MinimumFilter, Model},
    overlay::{Overlay, SelectionButton, hint, tr},
};

#[cfg(test)]
mod tests;

pub(super) fn minimum_input_hint(locale: Locale) -> &'static str {
    tr(
        locale,
        "下限を半角の整数で入力してください",
        "Enter the minimum as a whole number using digits 0–9",
    )
}

fn minimum_labels(filter: MinimumFilter, locale: Locale) -> (&'static str, &'static str, f32) {
    match filter {
        MinimumFilter::ItemLevel => (
            "ilvl",
            tr(locale, "アイテムレベルの下限", "Minimum item level"),
            50.,
        ),
        MinimumFilter::GemLevel => (
            "Gem Lv",
            tr(locale, "ジェムレベルの下限", "Minimum gem level"),
            46.,
        ),
        MinimumFilter::Quality => ("Q", tr(locale, "品質の下限", "Minimum quality"), 46.),
        MinimumFilter::Sockets => (
            tr(locale, "ソケット", "Sockets"),
            tr(locale, "ソケット数の下限", "Minimum sockets"),
            46.,
        ),
        MinimumFilter::Links => (
            tr(locale, "リンク", "Links"),
            tr(locale, "リンク数の下限", "Minimum links"),
            46.,
        ),
        MinimumFilter::RuneSockets => (
            tr(locale, "ルーンソケット", "Rune Sockets"),
            tr(locale, "ルーンソケット数の下限", "Minimum rune sockets"),
            46.,
        ),
        MinimumFilter::MemoryStrands => (
            tr(locale, "メモリーストランド", "Memory Strands"),
            tr(
                locale,
                "メモリーストランド数の下限",
                "Minimum Memory Strands",
            ),
            50.,
        ),
        MinimumFilter::EmptyPrefixes => (
            tr(locale, "空きP", "Open P"),
            tr(
                locale,
                "空きプレフィックス数の下限",
                "Minimum empty prefixes",
            ),
            46.,
        ),
        MinimumFilter::EmptySuffixes => (
            tr(locale, "空きS", "Open S"),
            tr(locale, "空きサフィックス数の下限", "Minimum empty suffixes"),
            46.,
        ),
        MinimumFilter::UnidentifiedTier => (
            tr(locale, "未鑑定 Tier", "Unidentified Tier"),
            tr(locale, "未鑑定アイテムの Tier", "Unidentified item tier"),
            50.,
        ),
        MinimumFilter::AreaLevel => (
            tr(locale, "エリア Lv", "Area Lv"),
            tr(locale, "エリアレベルの下限", "Minimum area level"),
            50.,
        ),
        MinimumFilter::StoredExperience => (
            tr(locale, "蓄積経験値 (百万)", "Stored XP (M)"),
            tr(
                locale,
                "蓄積経験値の下限（百万単位）",
                "Minimum stored experience (millions)",
            ),
            72.,
        ),
    }
}

fn minimum_controls(
    selection: &ItemSelection,
    filter: MinimumFilter,
    input: &FilterInput,
    locale: Locale,
    layout_check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    let invalid = selection.invalid_minimum(filter);
    let (name, label, width) = minimum_labels(filter, locale);
    div()
        .flex()
        .items_center()
        .gap_1()
        .when(
            matches!(
                filter,
                MinimumFilter::AreaLevel | MinimumFilter::StoredExperience
            ),
            |control| {
                control
                    .relative()
                    .children(layout_check.map(|check| check.probe(|check| &check.special_minimum)))
            },
        )
        .child(
            Checkbox::new(("minimum-toggle", filter as usize))
                .label(format!("{name}:"))
                .tooltip(label)
                .accessibility_label(label)
                .checked(filter.minimum(&selection.options).is_some())
                .disabled(
                    matches!(filter, MinimumFilter::ItemLevel)
                        && selection.item.item_level.is_none()
                        && selection
                            .minimum_text(filter)
                            .is_none_or(|text| text.trim().is_empty()),
                )
                .on_click(cx.listener(move |overlay, checked, _, cx| {
                    overlay.update_model(cx, |model| {
                        model.update_trade_filters(|item| {
                            item.set_minimum_enabled(filter, *checked);
                        });
                    });
                })),
        )
        .child(
            div()
                .id(("minimum-input", filter as usize))
                .w(px(width))
                .when(invalid, |field| {
                    field.tooltip(move |window, cx| {
                        Tooltip::new(if matches!(filter, MinimumFilter::UnidentifiedTier) {
                            tr(
                                locale,
                                "Tier を 1 以上の半角整数で入力してください",
                                "Enter a tier of 1 or higher using digits 0–9",
                            )
                        } else {
                            minimum_input_hint(locale)
                        })
                        .build(window, cx)
                    })
                })
                .child(
                    Input::new(&input.state)
                        .small()
                        .aria_label(label)
                        .when(invalid, |input| input.border_color(cx.theme().danger)),
                ),
        )
}

pub(super) fn property_controls(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    let controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1p5()
        .children(MinimumFilter::ALL.into_iter().filter_map(|filter| {
            let input = inputs.minimum(filter)?;
            Some(minimum_controls(
                selection, filter, input, locale, check, cx,
            ))
        }));
    if selection.item.is_viscera() {
        return controls;
    }
    controls
        .when(selection.item.is_unidentified_unique(), |row| {
            row.children(unidentified_unique_controls(selection, locale, check, cx))
        })
        .when(!selection.other_mage_legacies.is_empty(), |row| {
            row.child(legacy_exclusion_control(selection, locale, check, cx))
        })
        .children(not_catalysed_control(selection, locale, check, cx))
        .when(selection.item.game == GameVersion::Poe1, |row| {
            row.children(selection.item.flags.influences.iter().enumerate().map(
                |(index, influence)| {
                    Checkbox::new(("influence", index))
                        .label(format!("{influence:?}"))
                        .tooltip(tr(
                            locale,
                            "このインフルエンスを必須にする",
                            "Require this influence",
                        ))
                        .checked(selection.influences[index])
                        .on_click(cx.listener(move |overlay, checked, _, cx| {
                            overlay.update_model(cx, |model| {
                                model
                                    .update_trade_filters(|item| item.influences[index] = *checked);
                            });
                        }))
                },
            ))
        })
        .child(item_state_controls(selection, locale, check, cx))
}

fn unidentified_unique_controls(
    selection: &ItemSelection,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> [Div; 2] {
    let all = tr(locale, "すべての候補", "All uniques");
    let selected = selection.options.selected_unique_identity.clone();
    let choices = std::iter::once((None, all.to_owned())).chain(
        selection.unique_candidates.iter().map(|(id, name)| {
            let translated = name.get(locale);
            let label = if translated.is_empty() {
                &name.en
            } else {
                translated
            };
            (Some(id.clone()), label.to_owned())
        }),
    );
    let fallback = selected.clone().filter(|id| {
        !selection
            .unique_candidates
            .iter()
            .any(|(candidate, _)| candidate == id)
    });
    let unique = trade_choice(
        cx,
        (
            "unique-identity",
            tr(locale, "ユニークの候補を選択", "Choose a unique"),
        ),
        selected,
        choices.chain(fallback.map(|id| (Some(id.clone()), id))),
        false,
        Anchor::TopLeft,
        ItemSelection::select_unique,
    );
    let identified = trade_choice(
        cx,
        (
            "identified",
            tr(locale, "鑑定状態を選択", "Choose an identification state"),
        ),
        selection.options.identified,
        [
            (Some(false), tr(locale, "未鑑定のみ", "Unidentified only")),
            (
                None,
                tr(locale, "鑑定状態: 指定なし", "Identification: Any"),
            ),
            (Some(true), tr(locale, "鑑定済みのみ", "Identified only")),
        ],
        false,
        Anchor::TopLeft,
        ItemSelection::set_identification_filter,
    );
    [
        div()
            .relative()
            .min_w_0()
            .max_w_full()
            .child(unique)
            .children(check.map(|check| check.probe(|check| &check.unique_picker))),
        div()
            .relative()
            .min_w_0()
            .max_w_full()
            .child(identified)
            .children(check.map(|check| check.probe(|check| &check.identified))),
    ]
}

fn legacy_exclusion_control(
    selection: &ItemSelection,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    let label = tr(
        locale,
        "他の Mage's Legacy を除外",
        "No other Mage's Legacies",
    );
    div()
        .relative()
        .max_w_full()
        .child(
            Checkbox::new("exclude-mage-legacies")
                .label(label)
                .accessibility_label(label)
                .checked(!selection.options.excluded_stats.is_empty())
                .on_click(cx.listener(|overlay, checked, _, cx| {
                    overlay.update_model(cx, |model| {
                        model.update_trade_filters(|item| {
                            if *checked {
                                item.options
                                    .excluded_stats
                                    .clone_from(&item.other_mage_legacies);
                            } else {
                                item.options.excluded_stats.clear();
                            }
                        });
                    });
                })),
        )
        .children(check.map(|check| check.probe(|check| &check.legacy_exclusion)))
}

fn item_state_controls(
    selection: &ItemSelection,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    let game = selection.item.game;
    let twice = selection.options.twice_corrupted.filter(|_| {
        game == GameVersion::Poe1 && selection.options.corrupted == CorruptedFilter::Yes
    });
    let has_item_states = !matches!(
        selection.item.rarity,
        ItemRarity::Currency | ItemRarity::Gem | ItemRarity::DivinationCard | ItemRarity::Quest
    );
    div()
        .flex()
        .flex_wrap()
        .max_w_full()
        .items_center()
        .gap_1p5()
        .child(trade_choice(
            cx,
            (
                "corruption",
                tr(
                    locale,
                    "コラプトの検索条件を選択",
                    "Choose a corruption filter",
                ),
            ),
            (selection.options.corrupted, twice),
            corruption_choices(game, locale),
            false,
            Anchor::TopRight,
            ItemSelection::set_corruption_filter,
        ))
        .when(has_item_states, |row| {
            row.child(trade_choice(
                cx,
                (
                    "fractured",
                    tr(
                        locale,
                        "フラクチャーの検索条件を選択",
                        "Choose a fractured state filter",
                    ),
                ),
                selection.options.fractured,
                [
                    FracturedFilter::Any,
                    FracturedFilter::No,
                    FracturedFilter::Yes,
                ]
                .map(|value| (value, fractured_label(value, locale))),
                false,
                Anchor::TopRight,
                |item, value| item.options.fractured = value,
            ))
        })
        .when(
            game == GameVersion::Poe2 && (has_item_states || selection.item.flags.sanctified),
            |row| row.child(sanctified_control(selection, locale, check, cx)),
        )
        .when(
            game == GameVersion::Poe2
                && (selection.options.mutated.is_some()
                    || selection.item.rarity == ItemRarity::Unique),
            |row| row.child(mutated_control(selection, locale, check, cx)),
        )
}

fn sanctified_control(
    selection: &ItemSelection,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .max_w_full()
        .child(trade_choice(
            cx,
            (
                "sanctified",
                tr(
                    locale,
                    "聖別の検索条件を選択",
                    "Choose a sanctified state filter",
                ),
            ),
            selection.options.sanctified,
            [
                (
                    SanctifiedFilter::Any,
                    tr(locale, "聖別: 指定なし", "Sanctified: Any"),
                ),
                (SanctifiedFilter::No, tr(locale, "非聖別", "Not sanctified")),
                (
                    SanctifiedFilter::Yes,
                    tr(locale, "聖別のみ", "Sanctified only"),
                ),
            ],
            false,
            Anchor::TopRight,
            |item, value| item.options.sanctified = value,
        ))
        .children(check.map(|check| check.probe(|check| &check.sanctified)))
}

fn mutated_control(
    selection: &ItemSelection,
    locale: Locale,
    check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .max_w_full()
        .child(trade_choice(
            cx,
            (
                "mutated",
                tr(
                    locale,
                    "ヴァール変異の検索条件を選択",
                    "Choose a mutation filter",
                ),
            ),
            selection.options.mutated,
            [
                (None, tr(locale, "変異: 指定なし", "Mutation: Any")),
                (Some(false), tr(locale, "通常ユニーク", "Non-mutated")),
                (Some(true), tr(locale, "ヴァール変異のみ", "Mutated only")),
            ],
            false,
            Anchor::TopRight,
            |item, value| item.options.mutated = value,
        ))
        .children(check.map(|check| check.probe(|check| &check.mutated)))
}

fn not_catalysed_control(
    selection: &ItemSelection,
    locale: Locale,
    layout_check: Option<&Rc<LayoutCheck>>,
    cx: &Context<Overlay>,
) -> Option<Div> {
    if !selection.item.can_filter_not_catalysed() {
        return None;
    }
    let label = tr(locale, "触媒なし", "Not Catalysed");
    Some(
        div()
            .relative()
            .flex_shrink_0()
            .child(
                Checkbox::new("not-catalysed")
                    .label(label)
                    .accessibility_label(label)
                    .checked(selection.options.not_catalysed)
                    .on_click(cx.listener(|overlay, checked, _, cx| {
                        overlay.update_model(cx, |model| {
                            model
                                .update_trade_filters(|item| item.options.not_catalysed = *checked);
                        });
                    })),
            )
            .children(layout_check.map(|check| check.probe(|check| &check.not_catalysed))),
    )
}

fn corruption_choices(
    game: GameVersion,
    locale: Locale,
) -> impl Iterator<Item = ((CorruptedFilter, Option<bool>), &'static str)> {
    use CorruptedFilter::{Any, No, Yes};

    let poe1 = game == GameVersion::Poe1;
    [
        (
            (Any, None),
            tr(locale, "コラプト: 指定なし", "Corruption: Any"),
        ),
        ((No, None), tr(locale, "非コラプト", "Not corrupted")),
        (
            (Yes, None),
            if poe1 {
                tr(locale, "コラプト全般", "Any corrupted")
            } else {
                tr(locale, "コラプトのみ", "Corrupted only")
            },
        ),
        (
            (Yes, Some(false)),
            tr(locale, "コラプトのみ", "Corrupted only"),
        ),
        (
            (Yes, Some(true)),
            tr(locale, "二重コラプト", "Twice corrupted"),
        ),
    ]
    .into_iter()
    .filter(move |((_, twice), _)| poe1 || twice.is_none())
}

fn fractured_label(value: FracturedFilter, locale: Locale) -> &'static str {
    match value {
        FracturedFilter::Any => tr(locale, "フラクチャー: 指定なし", "Fractured: Any"),
        FracturedFilter::No => tr(locale, "非フラクチャー", "Not fractured"),
        FracturedFilter::Yes => tr(locale, "フラクチャーのみ", "Fractured only"),
    }
}

pub(super) fn segment_button(
    cx: &Context<Overlay>,
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    apply: impl Fn(&mut Model) + 'static,
) -> Button {
    Overlay::model_button(cx, id, label, move |model| {
        if !selected {
            apply(model);
        }
    })
    .ghost()
    .highlight_selected(selected)
}

pub(super) fn trade_filters(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let status = trade_choice(
        cx,
        (
            "trade-status",
            tr(locale, "取引ステータスを選択", "Choose a trade status"),
        ),
        selection.options.status,
        TradeStatus::ALL.map(|value| {
            let label = if locale == Locale::Ja
                && value == TradeStatus::Available
                && cx.theme().font_size > px(18.)
            {
                "インスタントバイアウト・対面"
            } else {
                trade_status_label(value, locale)
            };
            (value, label)
        }),
        false,
        Anchor::TopLeft,
        |item, value| item.options.status = value,
    );
    let currency = trade_choice(
        cx,
        (
            "price-currency",
            tr(locale, "出品価格の通貨を選択", "Choose a listing currency"),
        ),
        selection.price_currency.clone(),
        price_currency_choices(selection.item.game, locale),
        false,
        Anchor::TopLeft,
        |item, value| item.price_currency = value,
    );
    div()
        .flex()
        .flex_col()
        .items_start()
        .min_w_0()
        .gap_1p5()
        .child(div().max_w_full().child(status))
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w_0()
                .max_w_full()
                .items_center()
                .gap_2()
                .child(div().min_w_0().max_w_full().child(currency))
                .child(price_range_controls(selection, inputs, locale, cx)),
        )
}

pub(super) fn price_range_hint(locale: Locale) -> &'static str {
    tr(
        locale,
        "価格範囲は 0 以上の数値（最小 ≤ 最大）で入力してください",
        "Enter non-negative price bounds (Min ≤ Max)",
    )
}

fn price_range_controls(
    selection: &ItemSelection,
    inputs: &BoundInputs,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let field = |bound: Bound, label| {
        let input = inputs.price(bound)?;
        let invalid = selection.invalid_price_range() || input.composing;
        Some(
            div()
                .id(("price-bound", bound as usize))
                .w(rems(2.75))
                .min_w(px(54.))
                .when(invalid, |field| {
                    field.tooltip(move |window, cx| {
                        Tooltip::new(price_range_hint(locale)).build(window, cx)
                    })
                })
                .child(
                    Input::new(&input.state)
                        .small()
                        .aria_label(label)
                        .when(invalid, |input| input.border_color(cx.theme().danger)),
                ),
        )
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .children(field(Bound::Min, tr(locale, "価格の最小", "Minimum price")))
        .child(hint(cx, "–"))
        .children(field(Bound::Max, tr(locale, "価格の最大", "Maximum price")))
}

pub(in crate::overlay) fn trade_status_label(value: TradeStatus, locale: Locale) -> &'static str {
    match value {
        TradeStatus::Instant => tr(locale, "インスタントバイアウトのみ", "Instant Buyout"),
        TradeStatus::Available => tr(
            locale,
            "インスタントバイアウトおよび対面トレード",
            "Instant Buyout and In Person",
        ),
        TradeStatus::Online => tr(locale, "対面トレード (オンライン)", "In Person (Online)"),
        TradeStatus::Any => tr(locale, "指定なし", "Any"),
    }
}

pub(in crate::overlay) fn price_currency_choices(
    game: GameVersion,
    locale: Locale,
) -> [(Option<String>, &'static str); 5] {
    let any = (None, tr(locale, "すべての通貨", "Any currency"));
    let chaos = (
        Some("chaos".into()),
        tr(locale, "カオスオーブ", "Chaos Orb"),
    );
    let divine = (
        Some("divine".into()),
        tr(locale, "神のオーブ", "Divine Orb"),
    );
    let exalted = (
        Some("exalted".into()),
        tr(locale, "高貴なオーブ", "Exalted Orb"),
    );
    match game {
        GameVersion::Poe1 => [
            any,
            (
                Some("chaos_divine".into()),
                tr(locale, "カオスまたは神のオーブ", "Chaos or Divine Orbs"),
            ),
            chaos,
            divine,
            exalted,
        ],
        GameVersion::Poe2 => [
            any,
            (
                Some("exalted_divine".into()),
                tr(locale, "高貴なまたは神のオーブ", "Exalted or Divine Orbs"),
            ),
            exalted,
            divine,
            chaos,
        ],
    }
}

pub(super) fn trade_choice<T: Clone + Eq + 'static, L: Into<SharedString>>(
    cx: &Context<Overlay>,
    (id, tooltip): (&'static str, &'static str),
    selected: T,
    choices: impl IntoIterator<Item = (T, L)>,
    disabled: bool,
    anchor: Anchor,
    apply: fn(&mut ItemSelection, T),
) -> AnyElement {
    filter_choice(
        cx,
        (id, tooltip),
        selected,
        choices,
        disabled,
        anchor,
        move |overlay, value, cx| {
            overlay.update_model(cx, |model| {
                model.update_trade_filters(|item| apply(item, value));
            });
        },
    )
}

pub(in crate::overlay) fn filter_choice<T: Clone + Eq + 'static, L: Into<SharedString>>(
    cx: &Context<Overlay>,
    (id, tooltip): (&'static str, &'static str),
    selected: T,
    choices: impl IntoIterator<Item = (T, L)>,
    disabled: bool,
    anchor: Anchor,
    apply: impl Fn(&mut Overlay, T, &mut Context<Overlay>) + Clone + 'static,
) -> AnyElement {
    let choices: Vec<_> = choices
        .into_iter()
        .map(|(value, label)| (value, label.into()))
        .collect();
    let label = choices
        .iter()
        .find(|(value, _)| *value == selected)
        .map_or_else(|| id.into(), |(_, label)| label.clone());
    let trigger = Button::new(id)
        .small()
        .max_w_full()
        .label(label.clone())
        .tooltip(format!("{tooltip} · {label}"))
        .dropdown_caret(true);
    if disabled {
        // The popover handles clicks independently of its trigger button.
        return trigger.disabled(true).into_any_element();
    }
    let overlay = cx.weak_entity();
    trigger
        .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
            choices.iter().cloned().fold(menu, |menu, (value, label)| {
                let current = value == selected;
                let overlay = overlay.clone();
                let apply = apply.clone();
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(current)
                        .on_click(move |_, _, cx| {
                            if !current {
                                let _updated = overlay.update(cx, |overlay, cx| {
                                    apply(overlay, value.clone(), cx);
                                });
                            }
                        }),
                )
            })
        })
        .into_any_element()
}
