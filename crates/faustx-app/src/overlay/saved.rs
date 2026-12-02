use gpui_kit::{
    Context, Div, ParentElement, Styled,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
};

use super::{Overlay, SavedView, SelectionButton, segment, tr};
use crate::model::Model;

mod editor;
mod folders;
mod list;
#[cfg(test)]
mod tests;

pub(super) use editor::BookmarkEdit;

impl Overlay {
    pub(super) fn saved_and_history(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let saved = format!(
            "{} ({})",
            tr(locale, "保存", "Saved"),
            Self::bookmark_count(model),
        );
        let history = format!(
            "{} ({})",
            tr(locale, "履歴", "History"),
            model.local.history.len()
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        segment(cx).children(
                            [
                                (SavedView::Bookmarks, "saved-bookmarks", saved),
                                (SavedView::History, "saved-history", history),
                            ]
                            .map(|(view, id, label)| {
                                Button::new(id)
                                    .small()
                                    .ghost()
                                    .tooltip(label.clone())
                                    .label(label)
                                    .highlight_selected(self.saved_view == view)
                                    .on_click(cx.listener(move |overlay, _, window, cx| {
                                        overlay.focus_overlay(window, cx);
                                        overlay.saved_view = view;
                                        overlay.renaming_folder = None;
                                        overlay.confirming_folder = None;
                                        overlay.scroll_to_top();
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(self.live_controls(model, cx).ml_auto()),
            )
            .children(self.collapsible.live_help_open.then(|| {
                Self::live_help(model).relative().children(
                    self.main_fixture
                        .as_ref()
                        .map(super::main_fixture::MainLayout::live_help_probe),
                )
            }))
            .child(if self.saved_view == SavedView::History {
                Self::history_panel(model, cx)
            } else {
                self.saved_panel(model, cx)
            })
    }

    pub(super) fn bookmark_filter_label(locale: faustx_core::Locale) -> &'static str {
        tr(
            locale,
            "全フォルダ横断で検索…",
            "Search across all folders…",
        )
    }

    fn bookmark_count(model: &Model) -> usize {
        model
            .local
            .saved
            .get(model.market.game)
            .folders
            .iter()
            .map(|folder| folder.bookmarks.len())
            .sum()
    }
}
