use faustx_data::{CatalogView, Locale, LookupHit, LookupKind, LookupRequest};
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, px, rgb,
};

use crate::{
    model::{Message, Model},
    theme,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, command_card, hint, kind_tag, main_fixture,
    pill_badge, section_body, section_card, striped_row, table_header_row, tr,
};

impl Overlay {
    fn lookup_filters(&self, locale: Locale, palette: theme::Palette, cx: &Context<Self>) -> Div {
        div().flex().items_center().flex_wrap().gap_1().children(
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

    pub(super) fn lookup_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::Lookup);
        let palette = active_palette(model);
        let results = model.dictionary.as_ref().map(|catalog| {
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
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_32().child(
                                    Input::new(self.input(Field::Lookup))
                                        .small()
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
                                            format!("表示 {shown} / 一致 {count}件")
                                        }
                                        Locale::En if shown < *count => {
                                            format!("Showing {shown} of {count} matches")
                                        }
                                        Locale::Ja => format!("一致 {count}件"),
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
        div().flex().flex_col().gap_2().child(controls).children(
            results
                .map(|(catalog, hits, count)| self.lookup_results(catalog, hits, count, model, cx)),
        )
    }

    fn lookup_results(
        &self,
        catalog: &dyn CatalogView,
        hits: Vec<LookupHit>,
        count: usize,
        model: &Model,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let remaining = count.saturating_sub(hits.len());
        let palette = active_palette(model);
        let card = section_card(palette);
        if hits.is_empty() {
            let empty = if self.value(Field::Lookup).trim().is_empty() {
                tr(
                    locale,
                    "アイテム名・Mod・通貨名を入力してください。",
                    "Enter an item, modifier or currency name.",
                )
            } else {
                tr(locale, "一致する項目がありません。", "No matches.")
            };
            return card.child(section_body().child(hint(cx, empty)));
        }
        let composing = self.is_composing(Field::Lookup);
        let save_disabled = !model.can_submit() || composing;
        let [kind, japanese, english, category, actions] = lookup_heading_labels(locale);
        card.child(lookup_columns(
            table_header_row(palette),
            div().child(kind),
            div().child(japanese),
            div().child(english),
            div().child(category),
            div().text_right().child(actions),
        ))
        .children(hits.into_iter().enumerate().map(|(index, hit)| {
            let trade_hit = hit.clone();
            let save_hit = hit.clone();
            let actions = div()
                .flex()
                .justify_end()
                .gap_1()
                .child(
                    Button::new(("lookup-trade", index))
                        .small()
                        .primary()
                        .outline()
                        .label(tr(locale, "公式トレード", "Official Trade"))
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
                    .disabled(save_disabled),
                );
            lookup_row(catalog, &hit, locale, palette, actions)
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

fn lookup_columns(row: Div, kind: Div, ja: Div, en: Div, detail: Div, actions: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(kind.w(px(64.)).flex_shrink_0())
        .child(ja.flex_1().min_w_0().truncate())
        .child(en.flex_1().min_w_0().truncate())
        .child(detail.w(px(72.)).flex_shrink_0().truncate())
        .child(actions.w(px(196.)).flex_shrink_0())
}

fn lookup_row(
    catalog: &dyn CatalogView,
    hit: &LookupHit,
    locale: Locale,
    palette: theme::Palette,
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
    lookup_columns(
        striped_row(palette, Some(color)),
        div().flex().child(kind_tag(kind, color, palette)),
        div().font_semibold().child(ja.to_owned()),
        div()
            .text_color(rgb(theme::readable_text(palette.text_soft, palette.panel)))
            .child(hit.text.en.clone()),
        div()
            .text_xs()
            .text_color(rgb(theme::readable_text(palette.secondary, palette.panel)))
            .child(detail.unwrap_or("").to_owned()),
        actions,
    )
}
