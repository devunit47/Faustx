use faustx_core::{Locale, SearchHistoryEntry, official_trade_url};
use faustx_data::Catalog;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, StyledExt},
    component::button::ButtonVariants,
    div,
};

use super::{
    Overlay, SelectionButton, active_palette, command_card, heading, hint, pill_badge,
    section_body, section_card, section_header, segment, tr,
};
use crate::{
    model::{Message, Model},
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
        let controls = command_card(palette)
            .child(section_header(palette).child(heading(tr(
                locale,
                "検索履歴・お気に入り",
                "Search history & favorites",
            ))))
            .child(
                section_body().child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            segment(cx).children(
                                [
                                    (false, "history-all", tr(locale, "すべて", "All")),
                                    (
                                        true,
                                        "history-favorites",
                                        tr(locale, "お気に入り", "Favorites"),
                                    ),
                                ]
                                .map(|(pinned, id, label)| {
                                    Self::model_button(cx, id, label, move |model| {
                                        model.pinned_only = pinned;
                                    })
                                    .ghost()
                                    .tooltip(label)
                                    .highlight_selected(model.pinned_only == pinned)
                                }),
                            ),
                        )
                        .child(
                            Self::model_button(
                                cx,
                                "clear-unpinned",
                                tr(locale, "非ピン留めをクリア", "Clear unpinned"),
                                |model| submit(model, HistoryAction::ClearUnpinned),
                            )
                            .tooltip(tr(
                                locale,
                                "お気に入り以外の履歴を削除",
                                "Remove history entries outside favorites",
                            ))
                            .disabled(
                                !model.can_submit()
                                    || !model.local.history.iter().any(|entry| !entry.pinned),
                            ),
                        ),
                ),
            );
        let mut panel = div().flex().flex_col().gap_2().child(controls);
        if entries.clone().next().is_none() {
            panel = panel.child(hint(
                cx,
                tr(
                    locale,
                    "表示する履歴がありません。",
                    "No history to display.",
                ),
            ));
        }
        panel.children(
            entries
                .enumerate()
                .map(|(index, entry)| history_row(model, index, entry, cx)),
        )
    }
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
    section_card(palette)
        .child(
            section_header(palette)
                .child(div().font_semibold().child(title.clone()))
                .children(entry.pinned.then(|| {
                    pill_badge(
                        tr(locale, "お気に入り", "Favorite"),
                        palette.highlight,
                        palette,
                    )
                })),
        )
        .child(
            section_body()
                .gap_1()
                .child(hint(
                    cx,
                    format!(
                        "{} · {} · {} {total}",
                        super::game_label(entry.game),
                        entry.league,
                        tr(locale, "検索総数", "Total matches")
                    ),
                ))
                .children(entry.summary_label.as_ref().map(|summary| {
                    hint(
                        cx,
                        format!("{} {summary}", tr(locale, "価格付き", "Priced")),
                    )
                }))
                .child(history_actions(model, index, entry, &title, cx)),
        )
}

fn history_actions(
    model: &Model,
    index: usize,
    entry: &SearchHistoryEntry,
    title: &str,
    cx: &Context<Overlay>,
) -> Div {
    let locale = model.locale;
    let pin_id = entry.id.clone();
    let delete_id = entry.id.clone();
    let search = Search {
        query: entry.query.clone(),
        league: entry.league.clone(),
        title: title.to_owned(),
    };
    let actions = div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(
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
        )
        .child(Overlay::replay_button(
            cx,
            ("history-replay", index),
            search,
            model,
        ))
        .child(
            Overlay::model_button(
                cx,
                ("history-delete", index),
                tr(locale, "削除", "Delete"),
                move |model| submit(model, HistoryAction::Delete(delete_id.clone())),
            )
            .tooltip(tr(
                locale,
                "この検索履歴を削除",
                "Delete this search history entry",
            ))
            .disabled(!model.can_submit()),
        );
    let catalog = model
        .dictionary
        .as_ref()
        .map(|(catalog, _)| catalog.as_ref());
    if let Some(url) = trade_url(entry, catalog, locale) {
        actions.child(
            Overlay::trade_button(
                cx,
                ("history-browser", index),
                tr(locale, "ブラウザで開く", "Open in browser"),
                move |_| url.clone(),
            )
            .tooltip(tr(
                locale,
                "公式トレードをブラウザで開く",
                "Open Official Trade in the browser",
            )),
        )
    } else {
        actions
    }
}

fn trade_url(
    entry: &SearchHistoryEntry,
    catalog: Option<&Catalog>,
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
