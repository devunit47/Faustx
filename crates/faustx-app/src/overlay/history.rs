use faustx_core::{Locale, SearchHistoryEntry, official_trade_url};
#[cfg(test)]
use faustx_data::Catalog;
use faustx_data::CatalogView;
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{button::ButtonVariants, tooltip::Tooltip},
    div, px, rems, rgb,
};

use super::{
    Overlay, SelectionButton, active_palette, game_tag, guide, heading, hint, section_body,
    section_card, section_header, segment, striped_row, table_header_row, tr,
};
use crate::{
    model::{Message, Model},
    theme::category_text,
    worker::{HistoryAction, Job, Search},
};

impl Overlay {
    pub(super) fn history_panel(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let entries = model
            .local
            .history
            .iter()
            .filter(|entry| !model.pinned_only || entry.pinned);
        let palette = active_palette(model);
        if model.local.history.is_empty() {
            return section_body()
                .gap_3()
                .child(guide(
                    palette,
                    IconName::Clock,
                    tr(locale, "検索履歴はまだありません", "No searches yet"),
                    tr(locale, "検索条件と結果がここに残ります。星印でお気に入りに追加できます。", "Run a price search to see it here. Select the star to keep a search in your favorites."),
                ))
                .child(div().flex().ml_12().child(
                    Self::price_check_button("history-open-price", locale, cx).icon(IconName::Scale),
                ));
        }
        let header = section_header(palette)
            .child(heading(tr(locale, "検索履歴", "Search history")))
            .child(
                segment(cx).ml_auto().children(
                    [
                        (false, "history-all", tr(locale, "すべて", "All")),
                        (
                            true,
                            "history-favorites",
                            tr(locale, "お気に入り", "Favorites"),
                        ),
                    ]
                    .map(|(pinned, id, label)| {
                        Self::model_button(cx, id, label, move |model| model.pinned_only = pinned)
                            .ghost()
                            .tooltip(label)
                            .highlight_selected(model.pinned_only == pinned)
                    }),
                ),
            )
            .children(
                (!model.pinned_only && model.local.history.iter().any(|entry| !entry.pinned)).then(
                    || {
                        Self::model_button(
                            cx,
                            "clear-unpinned",
                            tr(locale, "お気に入り以外を削除", "Clear non-favorites"),
                            |model| submit(model, HistoryAction::ClearUnpinned),
                        )
                        .tooltip(tr(
                            locale,
                            "お気に入り以外の履歴を削除",
                            "Remove history entries outside favorites",
                        ))
                        .ghost()
                        .disabled(!model.can_submit())
                    },
                ),
            );
        let panel = section_card(palette).child(header);
        if entries.clone().next().is_none() {
            return panel.child(section_body().child(guide(
                palette,
                IconName::Bookmark,
                tr(locale, "お気に入りはまだありません", "No favorites yet"),
                tr(
                    locale,
                    "「すべて」に戻り、残したい検索の星印を選んでください。",
                    "Select All and choose the star next to a search to keep it here.",
                ),
            )));
        }
        panel
            .child(history_columns(
                table_header_row(palette),
                div().text_center().child("★"),
                div().child(tr(locale, "アイテム / リーグ", "Item / League")),
                div().child(tr(locale, "候補 / 価格", "Matches / Price")),
                div().text_right().child(tr(locale, "操作", "Actions")),
            ))
            .children(
                entries
                    .enumerate()
                    .map(|(index, entry)| history_row(model, index, entry, cx)),
            )
    }
}

fn history_columns(row: Div, pin: Div, item: Div, price: Div, actions: Div) -> Div {
    row.flex()
        .items_center()
        .gap_2()
        .child(pin.w(rems(2.)).flex_shrink_0())
        .child(item.flex_1().min_w_0())
        .child(price.flex_1().min_w_0())
        .child(actions.w(rems(7.75)).min_w(px(112.)).flex_shrink_0())
}

fn history_row(
    model: &Model,
    index: usize,
    entry: &SearchHistoryEntry,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let title = model.history_title(entry);
    let total = entry
        .total_matches
        .map_or_else(|| "—".into(), |count| count.to_string());
    let palette = active_palette(model);
    let pin_id = entry.id.clone();
    let pin = div().flex().justify_center().child(
        Overlay::model_button(
            cx,
            ("history-pin", index),
            if entry.pinned { "★" } else { "☆" },
            move |model| submit(model, HistoryAction::Pin(pin_id.clone())),
        )
        .tooltip(if entry.pinned {
            tr(locale, "お気に入りから外す", "Remove from favorites")
        } else {
            tr(locale, "お気に入りに追加", "Add to favorites")
        })
        .highlight_selected(entry.pinned)
        .disabled(!model.can_submit()),
    );
    let item = div()
        .child(div().font_semibold().child(title.clone()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(game_tag(entry.game, palette).flex_shrink_0())
                .child(
                    hint(cx, entry.league.clone())
                        .text_xs()
                        .min_w_0()
                        .truncate(),
                ),
        );
    let price = div()
        .child(
            hint(
                cx,
                format!("{} {total}", tr(locale, "検索総数", "Total matches")),
            )
            .text_xs()
            .truncate(),
        )
        .children(entry.summary_label.as_ref().map(|summary| {
            let details = format!("{} {summary}", tr(locale, "価格付き", "Priced"));
            let tooltip = details.clone();
            div()
                .id(("history-summary", index))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .font_semibold()
                .text_xs()
                .line_clamp(2)
                .text_color(rgb(category_text(
                    palette.categories().currency,
                    palette.panel,
                )))
                .child(details)
        }));
    history_columns(
        striped_row(palette, entry.pinned.then_some(palette.highlight)),
        pin,
        item,
        price,
        history_actions(model, index, entry, title, cx),
    )
}

fn history_actions(
    model: &Model,
    index: usize,
    entry: &SearchHistoryEntry,
    title: String,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let delete_id = entry.id.clone();
    let search = Search {
        query: entry.query.clone(),
        league: entry.league.clone(),
        title,
        appraisal: entry.appraisal.clone(),
    };
    let catalog = model
        .dictionary
        .as_ref()
        .map(|catalog| catalog.as_ref() as &dyn CatalogView);
    div()
        .flex()
        .justify_end()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(
            Overlay::replay_button(cx, ("history-replay", index), search, None, model)
                .primary()
                .outline(),
        )
        .children(trade_url(entry, catalog, locale).map(|url| {
            Overlay::trade_button(cx, ("history-browser", index), "", move |_| url.clone())
                .icon(IconName::ExternalLink)
                .accessibility_label(tr(locale, "公式トレードで開く", "Open Official Trade"))
                .tooltip(tr(
                    locale,
                    "公式トレードをブラウザで開く",
                    "Open Official Trade in the browser",
                ))
        }))
        .child(
            Overlay::model_button(cx, ("history-delete", index), "", move |model| {
                submit(model, HistoryAction::Delete(delete_id.clone()));
            })
            .ghost()
            .icon(IconName::Trash)
            .accessibility_label(tr(locale, "この検索履歴を削除", "Delete search"))
            .tooltip(tr(
                locale,
                "この検索履歴を削除",
                "Delete this search history entry",
            ))
            .disabled(!model.can_submit()),
        )
}

fn trade_url(
    entry: &SearchHistoryEntry,
    catalog: Option<&dyn CatalogView>,
    locale: Locale,
) -> Option<String> {
    let url = entry.official_trade_url.as_ref()?;
    for host_locale in [Locale::En, Locale::Ja] {
        let prefix = official_trade_url(entry.game, host_locale, &entry.league, "");
        if url.strip_prefix(&prefix).is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }) {
            if host_locale == Locale::Ja
                && let Some(catalog) = catalog
            {
                return Some(entry.query.official_browser_url(
                    catalog,
                    locale,
                    &entry.league,
                    None,
                ));
            }
            return Some(url.clone());
        }
        if url
            .strip_prefix(prefix.trim_end_matches('/'))
            .and_then(|suffix| suffix.strip_prefix("?q="))
            .is_some_and(|payload| {
                payload.starts_with("%7B")
                    && payload.ends_with("%7D")
                    && payload.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'%')
                    })
            })
        {
            return Some(url.clone());
        }
    }
    None
}

fn submit(model: &mut Model, action: HistoryAction) {
    model.submit(
        Job::History(action),
        Message::new("検索履歴を更新中…", "Updating search history…"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::{GameVersion, QueryOptions, build_trade_query, parse_item_text};

    #[test]
    fn rebuilds_only_legacy_japanese_search_ids_when_catalog_is_available() {
        let catalog = Catalog::builtin_seed();
        let game = GameVersion::Poe1;
        let item = parse_item_text(
            "Rarity: Unique\nHeadhunter\nLeather Belt",
            &catalog,
            Some(game),
        )
        .unwrap();
        let query = build_trade_query(&item, &QueryOptions::default());
        let league = "Standard";
        let old_url = official_trade_url(game, Locale::Ja, league, "legacy_ID");
        let mut entry = SearchHistoryEntry {
            id: "history".into(),
            title: "Headhunter".into(),
            game,
            league: league.into(),
            query,
            pinned: false,
            appraisal: None,
            searched_at_unix_secs: 0,
            total_matches: None,
            summary_label: None,
            official_trade_url: Some(old_url.clone()),
        };

        assert_eq!(trade_url(&entry, None, Locale::Ja), Some(old_url));
        for locale in [Locale::Ja, Locale::En] {
            let rebuilt = entry
                .query
                .official_browser_url(&catalog, locale, league, None);
            assert!(rebuilt.contains("?q="));
            assert_eq!(trade_url(&entry, Some(&catalog), locale), Some(rebuilt));
        }

        entry.official_trade_url = Some(entry.query.official_browser_url(
            &catalog,
            Locale::Ja,
            league,
            None,
        ));
        assert_eq!(
            trade_url(&entry, Some(&catalog), Locale::En),
            entry.official_trade_url
        );
        entry.official_trade_url = Some(official_trade_url(game, Locale::En, league, "valid_ID"));
        assert_eq!(
            trade_url(&entry, Some(&catalog), Locale::Ja),
            entry.official_trade_url
        );
        entry.official_trade_url =
            Some("https://jp.pathofexile.com.evil/trade/search/Standard/abc".into());
        assert_eq!(trade_url(&entry, Some(&catalog), Locale::Ja), None);
    }
}
