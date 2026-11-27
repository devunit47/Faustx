use faustx_core::{Locale, SearchHistoryEntry, official_trade_url};
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, StyledExt},
    component::theme::ActiveTheme,
    div,
};

use super::{Overlay, SelectionButton, heading, hint, tr};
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
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(tr(
                locale,
                "検索履歴・お気に入り",
                "Search history & favorites",
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(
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
                            .highlight_selected(model.pinned_only == pinned)
                        }),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "clear-unpinned",
                            tr(locale, "非ピン留めをクリア", "Clear unpinned"),
                            |model| submit(model, HistoryAction::ClearUnpinned),
                        )
                        .disabled(
                            !model.can_submit()
                                || !model.local.history.iter().any(|entry| !entry.pinned),
                        ),
                    ),
            );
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
    let pin_id = entry.id.clone();
    let delete_id = entry.id.clone();
    let search = Search {
        query: entry.query.clone(),
        league: entry.league.clone(),
        title: entry.title.clone(),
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
            .disabled(!model.can_submit()),
        );
    let actions = if let Some(url) = trade_url(entry) {
        actions.child(Overlay::model_button(
            cx,
            ("history-browser", index),
            tr(locale, "ブラウザで開く", "Open in browser"),
            move |model| model.open_trade_url(&url),
        ))
    } else {
        actions
    };
    let total = entry
        .total_matches
        .map_or_else(|| "—".into(), |count| count.to_string());
    div()
        .flex()
        .flex_col()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().font_semibold().child(entry.title.clone()))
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
        .child(actions)
}

fn trade_url(entry: &SearchHistoryEntry) -> Option<String> {
    let url = entry.official_trade_url.as_ref()?;
    [Locale::En, Locale::Ja]
        .into_iter()
        .any(|locale| {
            let prefix = official_trade_url(entry.game, locale, &entry.league, "");
            url.strip_prefix(&prefix).is_some_and(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            })
        })
        .then(|| url.clone())
}

fn submit(model: &mut Model, action: HistoryAction) {
    model.submit(
        Job::History(action),
        Message::new("検索履歴を更新中…", "Updating search history…"),
    );
}
