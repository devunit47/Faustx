use faustx_core::{SavedTradeBookmark, SavedTradeFolder};
use faustx_data::normalize;
use gpui_kit::{
    Anchor, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::folders::folder_bookmarks;
use crate::{
    model::Model,
    overlay::{
        Field, Overlay, SelectionButton, active_palette, command_card, game_color, game_tag, hint,
        kind_tag, pill_badge, section_body, section_card, striped_row, sub_card, tr,
    },
    theme::{category_text, readable_text, tint},
    worker::{SavedAction, Search},
};

impl Overlay {
    pub(super) fn saved_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let query = self.value(Field::BookmarkFilter).trim();
        let searching = !query.is_empty();
        let game = model.market.game;
        let folders = &model.local.saved.get(game).folders;
        let palette = active_palette(model);
        let controls = section_body()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(game_tag(game, palette).flex_shrink_0())
                    .child(
                        div().flex_1().min_w(px(180.)).child(
                            Input::new(self.input(Field::BookmarkFilter))
                                .small()
                                .aria_label(Self::bookmark_filter_label(locale)),
                        ),
                    )
                    .child(
                        Button::new("manage-folders")
                            .small()
                            .ghost()
                            .label(tr(locale, "+ フォルダ", "+ Folder"))
                            .highlight_selected(self.collapsible.folder_manager_open)
                            .on_click(cx.listener(|overlay, _, window, cx| {
                                overlay.focus_overlay(window, cx);
                                overlay.collapsible.folder_manager_open =
                                    !overlay.collapsible.folder_manager_open;
                                cx.notify();
                            })),
                    )
                    .child(Self::official_import_button(model, cx))
                    .child(Self::backup_menu(model, cx)),
            )
            .children(
                self.collapsible
                    .folder_manager_open
                    .then(|| self.folder_controls(model, cx)),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(command_card(palette).child(controls));
        if model.trade_retry_wait().is_some()
            || model.workflow.live_status.is_some()
            || !model.workflow.notifications.is_empty()
        {
            panel = panel.child(Self::live_notifications(model, cx));
        }
        let normalized_query = normalize(query);
        let mut rows = folders
            .iter()
            .filter_map(|folder| {
                let bookmarks = folder_bookmarks(model, folder, &normalized_query, searching)?;
                Some(self.folder_row(model, folder, &bookmarks, searching, cx))
            })
            .peekable();
        let empty = rows.peek().is_none().then(|| {
            section_body().child(hint(
                cx,
                if searching {
                    tr(
                        locale,
                        "条件に一致する保存トレードがありません。",
                        "No matching saved trades.",
                    )
                } else {
                    tr(locale, "フォルダがありません。", "No folders yet.")
                },
            ))
        });
        panel.child(section_card(palette).children(empty).children(rows))
    }

    fn official_import_button(model: &Model, cx: &Context<Self>) -> Button {
        let locale = model.locale;
        Self::clipboard_button(
            cx,
            "import-official-trade",
            tr(locale, "公式トレードを追加", "Add Official Trade"),
            Model::import_official_clipboard,
        )
        .tooltip(tr(
            locale,
            "クリップボードの公式 Trade の検索 URL（検索条件付き）または検索 JSON を、\n保存トレードとして 1 件追加します。\n保存先は選択中のフォルダ（未選択なら「取込」フォルダ）です。\n検索 ID だけの URL は条件を復元できません。",
            "Add one saved trade from an official Trade search URL (with filters)\nor search JSON in the clipboard.\nIt goes to the selected folder, or the \"Imported\" folder if none is selected.\nURLs with only a search ID cannot be restored.",
        ))
        .disabled(!model.can_submit())
    }

    fn backup_menu(model: &Model, cx: &Context<Self>) -> impl IntoElement {
        let locale = model.locale;
        let game = model.market.game;
        let trigger = Button::new("saved-trade-backup")
            .small()
            .ghost()
            .label(tr(locale, "入出力", "Import / export"))
            .dropdown_caret(true)
            .tooltip(tr(
                locale,
                "保存トレードの JSON をクリップボードから取り込むか、コピーします",
                "Merge saved-trades JSON from the clipboard or copy it there",
            ));
        if !model.can_submit() {
            return trigger.disabled(true).into_any_element();
        }
        let overlay = cx.weak_entity();
        trigger
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let import = overlay.clone();
                let export = overlay.clone();
                menu.item(
                    PopupMenuItem::new(tr(
                        locale,
                        "バックアップを取り込む（既存データに追加）",
                        "Merge backup from clipboard",
                    ))
                    .on_click(move |_, _, cx| {
                        drop(import.update(cx, |overlay, cx| {
                            overlay.import_clipboard(Model::import_clipboard, cx);
                        }));
                    }),
                )
                .item(
                    PopupMenuItem::new(tr(
                        locale,
                        "バックアップをクリップボードにコピー",
                        "Copy backup to clipboard",
                    ))
                    .on_click(move |_, _, cx| {
                        drop(export.update(cx, |overlay, cx| {
                            overlay.update_model(cx, |model| {
                                if model.can_submit() {
                                    model.save_action(SavedAction::Export(game, None));
                                }
                            });
                        }));
                    }),
                )
            })
            .into_any_element()
    }

    pub(super) fn bookmark_row(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        bookmark: &SavedTradeBookmark,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let locale = model.locale;
        let palette = active_palette(model);
        let colors = palette.categories();
        let key = (bookmark.game, bookmark.id.clone());
        let watched = model.workflow.watched.contains(&key);
        let target_hit = model.workflow.notifications.iter().any(|entry| {
            entry.notice.game == bookmark.game
                && entry.notice.bookmark_id == bookmark.id
                && entry.notice.matched_target_count > 0
        });
        let background = if target_hit {
            tint(palette.panel, colors.live_search, 6)
        } else {
            palette.panel
        };
        let editing = model
            .editing_bookmark
            .as_ref()
            .is_some_and(|(game, id)| *game == bookmark.game && *id == bookmark.id);
        let title = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(if watched {
                        colors.live_search
                    } else {
                        palette.muted
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .font_semibold()
                    .truncate()
                    .child(model.saved_bookmark_title(bookmark)),
            )
            .children(target_hit.then(|| {
                pill_badge(
                    tr(locale, "目標以下", "Target hit"),
                    colors.live_search,
                    palette,
                )
            }))
            .children(bookmark.target_price.as_ref().map(|price| {
                pill_badge(
                    format!("≤ {} {}", price.max_amount, price.currency),
                    colors.currency,
                    palette,
                )
            }))
            .children((!bookmark.tags.is_empty()).then(|| Self::bookmark_tags(model, bookmark)));
        striped_row(palette, Some(game_color(bookmark.game, palette)))
            .id(SharedString::from(bookmark.id.clone()))
            .bg(rgb(background))
            .text_color(rgb(readable_text(palette.text, background)))
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(title.flex_1().min_w(px(180.)))
                    .children(
                        (!editing)
                            .then(|| Self::bookmark_actions(model, folder, bookmark, watched, cx)),
                    ),
            )
            .children(
                (!bookmark.note.is_empty() || !bookmark.target_price_note.is_empty())
                    .then(|| Self::bookmark_notes(model, bookmark, background)),
            )
            .children(model.workflow.stopped_bookmarks.get(&key).map(|message| {
                div()
                    .text_xs()
                    .text_color(rgb(category_text(palette.warning, background)))
                    .child(message.text(locale).to_owned())
            }))
            .children(
                editing.then(|| sub_card(palette).child(self.bookmark_editor(model, bookmark, cx))),
            )
    }

    fn watch_bookmark_button(
        model: &Model,
        bookmark: &SavedTradeBookmark,
        watched: bool,
        cx: &Context<Self>,
    ) -> Button {
        let locale = model.locale;
        let watch_id = (bookmark.game, bookmark.id.clone());
        Self::model_button(
            cx,
            "watch-bookmark",
            if watched {
                tr(locale, "監視中", "Watching")
            } else {
                tr(locale, "監視", "Watch")
            },
            move |model| model.watch_bookmark(watch_id.clone()),
        )
        .when(watched, |button| button.success().outline())
        .tooltip(if watched {
            tr(
                locale,
                "この保存トレードを定期巡回と「今すぐ確認」の対象から外します。",
                "Remove this saved trade from periodic polling and Check now.",
            )
        } else {
            tr(
                locale,
                "選択中のリーグで定期巡回と「今すぐ確認」の対象に追加します。",
                "Add this saved trade to periodic polling and Check now\nfor the selected league.",
            )
        })
        .disabled(
            !(if watched {
                model.can_stop_live()
            } else {
                model.can_submit()
            }),
        )
    }

    fn bookmark_actions(
        model: &Model,
        folder: &SavedTradeFolder,
        bookmark: &SavedTradeBookmark,
        watched: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let game = bookmark.game;
        let delete_id = bookmark.id.clone();
        let search = Search {
            query: bookmark.query.clone(),
            league: model.active_league(game).to_owned(),
            title: model.saved_bookmark_title(bookmark),
            appraisal: bookmark.appraisal.clone(),
        };
        let trade_query = bookmark.query.clone();
        let edit = bookmark.clone();
        let folder_id = folder.id.clone();
        div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(Self::watch_bookmark_button(model, bookmark, watched, cx))
            .child(
                Self::replay_button(
                    cx,
                    "search-bookmark",
                    search,
                    Some(bookmark.id.clone()),
                    model,
                )
                .primary()
                .outline(),
            )
            .children(model.dictionary.is_some().then(|| {
                Self::trade_button(
                    cx,
                    "open-bookmark-trade",
                    tr(locale, "公式", "Official"),
                    move |model| {
                        model
                            .dictionary
                            .as_ref()
                            .map_or_else(String::new, |catalog| {
                                trade_query.official_browser_url(
                                    catalog,
                                    model.locale,
                                    model.active_league(game),
                                    None,
                                )
                            })
                    },
                )
                .tooltip(tr(
                    locale,
                    "選択中のリーグで公式トレードをブラウザで開く",
                    "Open Official Trade in the browser for the selected league",
                ))
            }))
            .child(
                Button::new("edit-bookmark")
                    .small()
                    .label(tr(locale, "編集", "Edit"))
                    .disabled(!model.can_submit())
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        overlay.start_bookmark_edit(&edit, &folder_id, window, cx);
                    })),
            )
            .child(
                Self::model_button(
                    cx,
                    "delete-bookmark",
                    tr(locale, "削除", "Delete"),
                    move |model| model.save_action(SavedAction::Delete(game, delete_id.clone())),
                )
                .ghost()
                .disabled(!model.can_submit()),
            )
    }

    fn bookmark_tags(model: &Model, bookmark: &SavedTradeBookmark) -> Div {
        let palette = active_palette(model);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .children(
                bookmark.tags.iter().map(|tag| {
                    kind_tag(format!("#{tag}"), palette.categories().equipment, palette)
                }),
            )
    }

    fn bookmark_notes(model: &Model, bookmark: &SavedTradeBookmark, background: u32) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_wrap()
            .gap_x_2()
            .text_xs()
            .text_color(rgb(readable_text(
                active_palette(model).secondary,
                background,
            )))
            .children(
                [
                    (tr(locale, "メモ", "Note"), &bookmark.note),
                    (
                        tr(locale, "目標価格メモ", "Target price note"),
                        &bookmark.target_price_note,
                    ),
                ]
                .into_iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(label, value)| div().min_w_0().child(format!("{label} · {value}"))),
            )
    }
}
