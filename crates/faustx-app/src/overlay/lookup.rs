use std::sync::{Arc, Weak};

use faustx_data::{
    CatalogView, CompiledCatalog, GameVersion, Locale, LookupHit, LookupKind, LookupRequest,
};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rems, rgb,
};

use crate::{
    model::{Message, Model},
    theme,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, command_card, guide, hint, kind_tag,
    main_fixture, pill_badge, section_body, section_card, segment, striped_row, table_header_row,
    tr,
};

pub(super) struct Examples {
    dictionary: Weak<CompiledCatalog>,
    game: GameVersion,
    kind: Option<LookupKind>,
    terms: Vec<&'static str>,
}

impl Examples {
    // Limit this check to changes of game, filter or dictionary. An empty query
    // should never rerun searches on every frame.
    fn terms<'a>(
        cache: &'a mut Option<Self>,
        dictionary: &Arc<CompiledCatalog>,
        game: GameVersion,
        kind: Option<LookupKind>,
    ) -> &'a [&'static str] {
        if let Some(previous) = cache.as_ref()
            && (previous.game != game
                || previous.kind != kind
                || previous.dictionary.as_ptr() != Arc::as_ptr(dictionary))
        {
            *cache = None;
        }
        &cache
            .get_or_insert_with(|| {
                let candidates = match kind {
                    Some(LookupKind::Item) => ["指輪", "Headhunter", "ベルト"],
                    Some(LookupKind::Stat) => ["最大ライフ", "Resistance", "混沌耐性"],
                    Some(LookupKind::Currency) => ["神のオーブ", "Chaos Orb", "高貴なオーブ"],
                    None => ["指輪", "maximum Life", "オーブ"],
                };
                let terms = candidates
                    .into_iter()
                    .filter(|term| {
                        !dictionary
                            .lookup(&LookupRequest {
                                query: (*term).into(),
                                game: Some(game),
                                kind,
                                limit: Some(1),
                            })
                            .is_empty()
                    })
                    .collect();
                Self {
                    dictionary: Arc::downgrade(dictionary),
                    game,
                    kind,
                    terms,
                }
            })
            .terms
    }
}

impl Overlay {
    pub(super) fn lookup_placeholder(locale: Locale) -> &'static str {
        tr(
            locale,
            "アイテム名・Mod・通貨名を検索",
            "Search items, mods or currencies",
        )
    }

    fn lookup_filters(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
        segment(cx).children(
            [
                (None, "all", tr(locale, "すべて", "All")),
                (
                    Some(LookupKind::Item),
                    "item",
                    tr(locale, "アイテム", "Items"),
                ),
                (Some(LookupKind::Stat), "stat", "Mod"),
                (
                    Some(LookupKind::Currency),
                    "currency",
                    tr(locale, "通貨", "Currencies"),
                ),
            ]
            .map(|(kind, id, label)| {
                Button::new(id)
                    .small()
                    .ghost()
                    .children(kind.map(|kind| {
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(rgb(lookup_color(kind, palette)))
                    }))
                    .label(label)
                    .highlight_selected(self.lookup_kind == kind)
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.lookup_kind = kind;
                        overlay.scroll_to_top();
                        cx.notify();
                    }))
            }),
        )
    }

    pub(super) fn lookup_panel(&mut self, model: &Model, compact: bool, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::Lookup).trim();
        let palette = active_palette(model);
        let results = model
            .dictionary
            .as_ref()
            .filter(|_| !query.is_empty())
            .map(|catalog| {
                let (hits, count) = catalog.lookup_with_count(&LookupRequest {
                    query: query.to_string(),
                    game: Some(model.market.game),
                    kind: self.lookup_kind,
                    limit: Some(40),
                });
                (catalog, hits, count)
            });
        let controls = command_card(palette)
            .relative()
            .children(
                self.main_fixture
                    .as_ref()
                    .map(main_fixture::MainLayout::lookup_probe),
            )
            .child(
                section_body()
                    .py_3()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_32().child(
                                    Input::new(self.input(Field::Lookup))
                                        .prefix(Icon::new(IconName::Search).small())
                                        .cleanable(!self.is_composing(Field::Lookup))
                                        .bg(rgb(palette.surface))
                                        .aria_label(tr(
                                            locale,
                                            "日英辞書を検索",
                                            "Search English/Japanese dictionary",
                                        )),
                                ),
                            )
                            .children(results.as_ref().map(|(_, hits, count)| {
                                let shown = hits.len();
                                pill_badge(
                                    match locale {
                                        Locale::Ja if shown < *count => {
                                            format!("{count} 件中 {shown} 件")
                                        }
                                        Locale::En if shown < *count => {
                                            format!("Showing {shown} of {count} matches")
                                        }
                                        Locale::Ja => format!("{count} 件"),
                                        Locale::En => format!("{count} matches"),
                                    },
                                    palette.accent,
                                    palette,
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(self.lookup_filters(locale, palette, cx))
                            .child(
                                Self::dictionary_sync(model, "lookup-sync-catalog", cx).ml_auto(),
                            ),
                    ),
            );
        let content = match results {
            Some((catalog, hits, count)) => {
                self.lookup_results(catalog, hits, count, model, compact, cx)
            }
            None => self.lookup_guide(model, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(controls)
            .child(content)
    }

    fn lookup_guide(&mut self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let Some(dictionary) = &model.dictionary else {
            return section_body().child(hint(
                cx,
                tr(locale, "辞書を読み込んでいます…", "Loading dictionary…"),
            ));
        };
        let composing = self.is_composing(Field::Lookup);
        let examples = Examples::terms(
            &mut self.lookup_examples,
            dictionary,
            model.market.game,
            self.lookup_kind,
        );
        section_body().gap_3()
            .child(guide(
                active_palette(model),
                IconName::BookOpen,
                tr(locale, "日本語と英語で検索", "Search in either language"),
                tr(locale, "名前や Mod の一部を入力すると、対訳とトレード検索へのリンクが表示されます。", "Enter part of a name or mod to find its translation and open the trade search."),
            ))
            .children((!examples.is_empty()).then(||
                div().flex().flex_wrap().items_center().gap_2().ml_12()
                    .child(hint(cx, tr(locale, "検索例", "Examples")).text_xs())
                    .children(examples.iter().copied().enumerate().map(|(index, term)| {
                        Button::new(("lookup-example", index)).small().label(term)
                            .disabled(composing)
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                if !overlay.is_composing(Field::Lookup) {
                                    overlay.input(Field::Lookup).update(cx, |state, cx| {
                                        state.set_value(term, window, cx);
                                    });
                                    overlay.scroll_to_top();
                                }
                            }))
                    }))
            ))
    }

    fn lookup_results(
        &self,
        catalog: &dyn CatalogView,
        hits: Vec<LookupHit>,
        count: usize,
        model: &Model,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let remaining = count.saturating_sub(hits.len());
        let palette = active_palette(model);
        let card = section_card(palette);
        if hits.is_empty() {
            return card.child(section_body().py_4().child(guide(
                palette,
                IconName::SearchX,
                tr(locale, "該当する項目がありません", "No matches"),
                tr(
                    locale,
                    "名前の一部で検索するか、ゲームと種別を確認してください。",
                    "Try a shorter name or check the selected game and type.",
                ),
            )));
        }
        let composing = self.is_composing(Field::Lookup);
        let save_disabled = !model.can_submit() || composing;
        let [kind, japanese, english, category, actions] = lookup_heading_labels(locale);
        let names = if compact {
            div().child(format!("{japanese} / {english}"))
        } else {
            bilingual_names(div().child(japanese), div().child(english), false)
        };
        card.child(lookup_columns(
            table_header_row(palette),
            compact,
            div().child(format!("{kind} / {category}")),
            names,
            div().text_right().child(actions),
        ))
        .children(hits.into_iter().enumerate().map(|(index, hit)| {
            let trade_hit = hit.clone();
            let save_hit = hit.clone();
            let actions = div()
                .flex()
                .justify_end()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new(("lookup-trade", index))
                        .small()
                        .label(if compact { tr(locale, "公式", "Trade") } else { tr(locale, "公式トレード", "Official Trade") })
                        .accessibility_label(tr(locale, "公式トレードを開く", "Open Official Trade"))
                        .child(Icon::new(IconName::ExternalLink).small())
                        .tooltip(tr(
                            locale,
                            "公式トレードをブラウザで開く",
                            "Open Official Trade in the browser",
                        ))
                        .disabled(composing)
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            let Some(url) = overlay.model.read(cx).lookup_browser_url(&trade_hit)
                            else {
                                overlay.model.update(cx, |model, cx| {
                                    model.status = Message::new(
                                        "この項目の公式トレード検索条件がありません。",
                                        "No Official Trade search filter is available for this entry.",
                                    );
                                    cx.notify();
                                });
                                return;
                            };
                            overlay.preserve_on_next_blur();
                            let model = overlay.model.downgrade();
                            cx.spawn(async move |_, cx| {
                                Model::open_trade_url(model, url, cx).await;
                            })
                            .detach();
                        })),
                )
                .child(
                    Self::model_button(
                        cx,
                        ("lookup-save", index),
                        tr(locale, "保存", "Save"),
                        move |model| model.save_lookup(save_hit.clone()),
                    )
                    .ghost()
                    .tooltip(tr(locale, "保存トレードに追加", "Add to Saved trades"))
                    .disabled(save_disabled),
                );
            lookup_row(catalog, &hit, locale, palette, index, compact, actions)
        }))
        .children((remaining > 0).then(|| {
            let message = match locale {
                Locale::Ja => format!(
                    "ほか {remaining} 件は表示していません。さらに詳しく入力するか種別で絞り込んでください。"
                ),
                Locale::En => format!(
                    "{remaining} more matches are not shown. Type more or filter by type to narrow results."
                ),
            };
            section_body().child(hint(cx, message).text_xs())
        }))
    }
}

fn lookup_color(kind: LookupKind, palette: theme::Palette) -> u32 {
    let categories = palette.categories();
    match kind {
        LookupKind::Item => categories.dict_item,
        LookupKind::Stat => categories.dict_mod,
        LookupKind::Currency => categories.dict_currency,
    }
}

pub(super) fn lookup_heading_labels(locale: Locale) -> [&'static str; 5] {
    [
        tr(locale, "種別", "Type"),
        tr(locale, "日本語", "Japanese"),
        tr(locale, "英語", "English"),
        tr(locale, "区分", "Category"),
        tr(locale, "操作", "Actions"),
    ]
}

fn lookup_columns(row: Div, compact: bool, kind: Div, names: Div, actions: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(kind.w(rems(6.25)).min_w_0().flex_shrink_0())
        .child(names.flex_1().min_w_0())
        .child(
            actions
                .w(rems(if compact { 8.75 } else { 12.5 }))
                .flex_shrink_0(),
        )
}

fn bilingual_names(ja: Div, en: Div, compact: bool) -> Div {
    div()
        .flex()
        .gap_2()
        .when(compact, |names| names.flex_col().gap_0p5())
        .child(ja.min_w_0().when(!compact, Styled::flex_1))
        .child(en.min_w_0().when(!compact, Styled::flex_1))
}

fn lookup_category(game: GameVersion, kind: LookupKind, code: &str, locale: Locale) -> &str {
    match kind {
        LookupKind::Item => faustx_core::trade_category_names(game, code)
            .map_or(code, |(ja, en)| tr(locale, ja, en)),
        LookupKind::Stat if locale == Locale::Ja => match code {
            "explicit" => "明示",
            "implicit" => "暗黙",
            "pseudo" => "疑似",
            "crafted" => "クラフト",
            "fractured" => "フラクチャー",
            "enchant" => "エンチャント",
            "rune" => "ルーン",
            _ => code,
        },
        _ => code,
    }
}

fn lookup_row(
    catalog: &dyn CatalogView,
    hit: &LookupHit,
    locale: Locale,
    palette: theme::Palette,
    index: usize,
    compact: bool,
    actions: Div,
) -> Div {
    let color = lookup_color(hit.kind, palette);
    let (kind, detail) = match hit.kind {
        LookupKind::Item => (
            tr(locale, "アイテム", "Item"),
            catalog
                .items()
                .find(|entry| entry.game == hit.game && entry.id == hit.id)
                .map(|entry| entry.category),
        ),
        LookupKind::Stat => ("Mod", hit.id.split_once('.').map(|(kind, _)| kind)),
        LookupKind::Currency => (tr(locale, "通貨", "Currency"), Some(hit.id.as_str())),
    };
    let ja = if hit.text.ja.is_empty() {
        "—"
    } else {
        &hit.text.ja
    };
    let code = detail.unwrap_or("");
    let detail = lookup_category(hit.game, hit.kind, code, locale).to_owned();
    let tooltip = if detail == code {
        detail.clone()
    } else {
        format!("{detail} · {code}")
    };
    lookup_columns(
        striped_row(palette, Some(color))
            .py_1p5()
            .hover(move |row| row.bg(rgb(palette.surface))),
        compact,
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_0p5()
            .child(kind_tag(kind, color, palette))
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .max_w_full()
                    .text_color(rgb(theme::readable_text(palette.secondary, palette.panel)))
                    .child(detail)
                    .id(("lookup-category", index))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
            ),
        bilingual_names(
            div().font_semibold().child(ja.to_owned()),
            div()
                .text_color(rgb(theme::readable_text(palette.text_soft, palette.panel)))
                .when(compact, Styled::text_xs)
                .child(hit.text.en.clone()),
            compact,
        ),
        actions,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::CoreService;
    use faustx_data::Catalog;

    #[test]
    fn lookup_uses_translated_categories_and_retains_unknown_codes() {
        let game = GameVersion::Poe2;
        assert_eq!(
            lookup_category(game, LookupKind::Item, "map", Locale::Ja),
            "エンドゲームアイテム"
        );
        assert_eq!(
            lookup_category(game, LookupKind::Stat, "implicit", Locale::Ja),
            "暗黙"
        );
        assert_eq!(
            lookup_category(game, LookupKind::Stat, "implicit", Locale::En),
            "implicit"
        );
        assert_eq!(
            lookup_category(game, LookupKind::Item, "unknown", Locale::Ja),
            "unknown"
        );
    }

    #[test]
    fn examples_follow_the_current_dictionary_game_and_filter() {
        let mut cache = None;
        let complete = CoreService::default().dictionary();
        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            for kind in [
                None,
                Some(LookupKind::Item),
                Some(LookupKind::Stat),
                Some(LookupKind::Currency),
            ] {
                let examples = Examples::terms(&mut cache, &complete, game, kind);
                assert_eq!(examples.len(), 3, "{game:?} {kind:?}");
            }
        }
        let mut partial = Catalog::builtin_seed();
        partial
            .currencies
            .retain(|currency| currency.game == GameVersion::Poe1 && currency.id == "divine");
        let partial = CoreService::new(partial).dictionary();
        let currencies = Some(LookupKind::Currency);
        assert_eq!(
            Examples::terms(&mut cache, &partial, GameVersion::Poe2, currencies),
            &[] as &[&str]
        );
        assert_eq!(
            Examples::terms(&mut cache, &partial, GameVersion::Poe1, currencies),
            ["神のオーブ"]
        );
    }
}
