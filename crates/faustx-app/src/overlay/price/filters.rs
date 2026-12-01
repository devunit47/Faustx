use faustx_core::{
    CorruptedFilter, FracturedFilter, GameVersion, ItemRarity, ListedWithin, Locale, TradeStatus,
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
    px,
};

use super::bounds::{Bound, BoundInputs, FilterInput};
use crate::{
    model::{AppraisalPreset, ItemSelection, MinimumFilter, Model},
    overlay::{Overlay, SelectionButton, hint, segment, tr},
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

fn minimum_controls(
    selection: &ItemSelection,
    filter: MinimumFilter,
    input: &FilterInput,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    let invalid = selection.invalid_minimum(filter);
    let (name, label, width) = match filter {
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
    };
    div()
        .flex()
        .items_center()
        .gap_1()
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
                        Tooltip::new(minimum_input_hint(locale)).build(window, cx)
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
    cx: &Context<Overlay>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(preset_controls(selection, locale, cx))
        .children(MinimumFilter::ALL.into_iter().filter_map(|filter| {
            let input = inputs.minimum(filter)?;
            Some(minimum_controls(selection, filter, input, locale, cx))
        }))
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
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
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
                    selection.options.corrupted,
                    [
                        CorruptedFilter::Any,
                        CorruptedFilter::No,
                        CorruptedFilter::Yes,
                    ]
                    .map(|value| (value, corruption_label(value, locale))),
                    false,
                    Anchor::TopRight,
                    |item, value| item.options.corrupted = value,
                ))
                .when(
                    !matches!(
                        selection.item.rarity,
                        ItemRarity::Currency
                            | ItemRarity::Gem
                            | ItemRarity::DivinationCard
                            | ItemRarity::Quest
                    ),
                    |row| {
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
                    },
                ),
        )
}

fn corruption_label(value: CorruptedFilter, locale: Locale) -> &'static str {
    match value {
        CorruptedFilter::Any => tr(locale, "コラプト: 指定なし", "Corruption: Any"),
        CorruptedFilter::No => tr(locale, "非コラプト", "Not corrupted"),
        CorruptedFilter::Yes => tr(locale, "コラプトのみ", "Corrupted only"),
    }
}

fn fractured_label(value: FracturedFilter, locale: Locale) -> &'static str {
    match value {
        FracturedFilter::Any => tr(locale, "フラクチャー: 指定なし", "Fractured: Any"),
        FracturedFilter::No => tr(locale, "非フラクチャー", "Not fractured"),
        FracturedFilter::Yes => tr(locale, "フラクチャーのみ", "Fractured only"),
    }
}

fn preset_controls(selection: &ItemSelection, locale: Locale, cx: &Context<Overlay>) -> Div {
    segment(cx).children(
        [
            (
                AppraisalPreset::Finished,
                "preset-finished",
                tr(locale, "完成品", "Finished"),
            ),
            (
                AppraisalPreset::BaseItem,
                "preset-base",
                tr(locale, "ベース", "Base"),
            ),
        ]
        .map(|(preset, id, label)| {
            segment_button(cx, id, label, selection.preset == preset, move |model| {
                model.update_trade_filters(|item| item.preset = preset);
            })
            .tooltip(match preset {
                AppraisalPreset::Finished => tr(
                    locale,
                    "選択中の Mod 条件で完成品を検索",
                    "Search finished items using selected modifiers",
                ),
                AppraisalPreset::BaseItem => tr(
                    locale,
                    "Mod 条件を外してベースアイテムを検索",
                    "Search base items without modifier filters",
                ),
            })
        }),
    )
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
) -> [AnyElement; 4] {
    [
        trade_choice(
            cx,
            (
                "trade-status",
                tr(locale, "取引ステータスを選択", "Choose a trade status"),
            ),
            selection.options.status,
            TradeStatus::ALL.map(|value| (value, trade_status_label(value, locale))),
            false,
            Anchor::TopLeft,
            |item, value| item.options.status = value,
        ),
        trade_choice(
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
        ),
        price_range_controls(selection, inputs, locale, cx).into_any_element(),
        trade_choice(
            cx,
            (
                "listed-within",
                tr(
                    locale,
                    "出品期間を選択",
                    "Choose how recently listings were posted",
                ),
            ),
            selection.options.listed_within,
            [
                (ListedWithin::Any, tr(locale, "期間指定なし", "Any date")),
                (ListedWithin::OneDay, tr(locale, "1日", "1 day")),
                (ListedWithin::ThreeDays, tr(locale, "3日", "3 days")),
                (ListedWithin::OneWeek, tr(locale, "1週", "1 week")),
                (ListedWithin::TwoWeeks, tr(locale, "2週", "2 weeks")),
            ],
            false,
            Anchor::TopLeft,
            |item, value| item.options.listed_within = value,
        ),
    ]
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
                .w(px(54.))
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
        .label(label)
        .tooltip(tooltip)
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
