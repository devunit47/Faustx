use faustx_core::{
    BookmarkPatch, GameVersion, SavedTradeBookmark, SavedTradeFolder, TargetPrice,
    TargetPricePatch, trade_conditions::ConditionEdits,
};
use faustx_data::{CatalogView, normalize};
use gpui_kit::{
    Context, Div, Focusable, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    Field, Overlay, SavedView, SelectionButton, active_palette, command_card,
    conditions::{ConditionDraft, ConditionEditor},
    game_color, game_tag, hint, kind_tag, pill_badge, preview, section_body, section_card,
    section_header, segment, striped_row, sub_card, tr,
};
use crate::{
    model::Model,
    theme::{category_text, readable_text, tint},
    worker::{SavedAction, Search},
};

const EDIT_FIELDS: [Field; 6] = [
    Field::BookmarkTitle,
    Field::BookmarkTags,
    Field::BookmarkNote,
    Field::BookmarkTarget,
    Field::BookmarkTargetAmount,
    Field::BookmarkTargetCurrency,
];

#[derive(Default)]
pub(super) struct BookmarkEdit {
    original_fields: [SharedString; EDIT_FIELDS.len()],
    folder: Option<String>,
    alert_only_under_target: bool,
    pub(super) conditions: Option<ConditionDraft>,
    condition_error: Option<&'static str>,
}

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
                                        overlay.scroll_to_top();
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(Self::live_controls(model, cx).ml_auto()),
            )
            .child(if self.saved_view == SavedView::History {
                Self::history_panel(model, cx)
            } else {
                self.saved_panel(model, cx)
            })
    }

    fn saved_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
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
                    .children(Self::transfer_buttons(model, cx)),
            )
            .children(
                self.collapsible
                    .folder_manager_open
                    .then(|| self.folder_controls(model, cx)),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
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

    fn transfer_buttons(model: &Model, cx: &Context<Self>) -> Vec<Button> {
        let locale = model.locale;
        let game = model.market.game;
        vec![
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
            .disabled(!model.can_submit()),
            Self::clipboard_button(
                cx,
                "import-bookmarks",
                tr(locale, "バックアップを取込", "Merge Backup"),
                Model::import_clipboard,
            )
            .tooltip(tr(
                locale,
                "「バックアップをコピー」やフォルダの「JSON」でコピーした保存トレードの JSON を\nクリップボードから読み込み、今の保存トレードに追加（マージ）します。\n既存の保存トレードは消えません。",
                "Read saved-trades JSON copied with \"Copy Backup\" or a folder's \"JSON\" button\nfrom the clipboard and merge it into your saved trades.\nExisting saved trades are kept.",
            ))
            .disabled(!model.can_submit()),
            Self::model_button(
                cx,
                "export-bookmarks",
                tr(locale, "バックアップをコピー", "Copy Backup"),
                move |model| model.save_action(SavedAction::Export(game, None)),
            )
            .tooltip(tr(
                locale,
                "表示中のゲームの保存トレード（全フォルダ）を JSON でクリップボードにコピーします。\nバックアップや別 PC への移行に使い、「バックアップを取込」で読み込めます。",
                "Copy all saved trades (every folder) for the current game to the clipboard as JSON.\nUse it for backups or moving to another PC; load it with \"Merge Backup\".",
            ))
            .disabled(!model.can_submit()),
        ]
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

    fn folder_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let title = self.value(Field::FolderTitle).trim().to_owned();
        let create = Button::new("create-folder")
            .small()
            .label(tr(locale, "作成", "Create"))
            .disabled(
                !model.can_submit() || title.is_empty() || self.is_composing(Field::FolderTitle),
            )
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.update_model(cx, |model| {
                    model.save_action(SavedAction::CreateFolder(game, title.clone()));
                });
            }));
        sub_card(active_palette(model))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w(px(220.))
                    .gap_2()
                    .child(hint(cx, tr(locale, "新規フォルダ名", "New folder name")).text_xs())
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(self.input(Field::FolderTitle))
                                .small()
                                .aria_label(tr(locale, "新規フォルダ名", "New folder name")),
                        ),
                    )
                    .child(create),
            )
    }

    fn folder_row(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        bookmarks: &[&SavedTradeBookmark],
        searching: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let game = model.market.game;
        let editing = model
            .editing_bookmark
            .as_ref()
            .filter(|(editing_game, _)| *editing_game == game)
            .map(|(_, id)| id.as_str());
        let forced_open = folder_forced_open(folder, searching, editing);
        let key = (game, folder.id.clone());
        let expanded = forced_open || !self.collapsed_folders.contains(&key);
        let count = if searching {
            format!("{}/{}", bookmarks.len(), folder.bookmarks.len())
        } else {
            folder.bookmarks.len().to_string()
        };
        let watched = folder
            .bookmarks
            .iter()
            .filter(|bookmark| {
                model
                    .workflow
                    .watched
                    .contains(&(bookmark.game, bookmark.id.clone()))
            })
            .count();
        let toggle_label = if expanded {
            tr(locale, "フォルダを折りたたむ", "Collapse folder")
        } else {
            tr(locale, "フォルダを展開", "Expand folder")
        };
        let toggle = Button::new("toggle-folder")
            .small()
            .ghost()
            .flex_1()
            .min_w(px(150.))
            .tooltip(toggle_label)
            .accessibility_label(format!("{toggle_label} · {}", folder.title))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .child(
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall(),
                    )
                    .child(
                        Icon::new(if expanded {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .xsmall(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .font_semibold()
                            .truncate()
                            .child(folder.title.clone()),
                    )
                    .child(div().flex_shrink_0().child(pill_badge(
                        count,
                        palette.secondary,
                        palette,
                    )))
                    .children((watched > 0).then(|| {
                        div().flex_shrink_0().child(pill_badge(
                            format!("● {watched}"),
                            palette.categories().live_search,
                            palette,
                        ))
                    })),
            )
            .disabled(forced_open)
            .on_click(cx.listener(move |overlay, _, _, cx| {
                if !overlay.collapsed_folders.remove(&key) {
                    overlay.collapsed_folders.insert(key.clone());
                }
                cx.notify();
            }));
        div()
            .child(
                section_header(palette)
                    .id(SharedString::from(folder.id.clone()))
                    .gap_1()
                    .child(toggle)
                    .child(self.folder_actions(model, folder, cx)),
            )
            .children(expanded.then(|| self.folder_children(model, folder, bookmarks, cx)))
    }

    fn folder_children(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        bookmarks: &[&SavedTradeBookmark],
        cx: &Context<Self>,
    ) -> Div {
        div()
            .ml_4()
            .border_l_1()
            .border_color(rgb(active_palette(model).border))
            .children(bookmarks.is_empty().then(|| {
                div().px_2().py_1().child(
                    hint(
                        cx,
                        tr(
                            model.locale,
                            "このフォルダに保存トレードはありません。",
                            "No saved trades in this folder.",
                        ),
                    )
                    .text_xs(),
                )
            }))
            .children(
                bookmarks
                    .iter()
                    .map(|bookmark| self.bookmark_row(model, folder, bookmark, cx)),
            )
    }

    fn folder_actions(&self, model: &Model, folder: &SavedTradeFolder, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let destination_id = folder.id.clone();
        let destination = model.saved_folder(game) == Some(folder.id.as_str());
        let export_id = folder.id.clone();
        let delete_key = (game, folder.id.clone());
        let confirming = self.confirming_folder.as_ref() == Some(&delete_key);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .ml_auto()
            .child(
                Self::model_button(
                    cx,
                    "save-to-folder",
                    tr(locale, "保存先", "Save here"),
                    move |model| {
                        let next = (model.saved_folder(game) != Some(destination_id.as_str()))
                            .then(|| destination_id.clone());
                        model.set_saved_folder(game, next);
                    },
                )
                .ghost()
                .highlight_selected(destination)
                .tooltip(if destination {
                    tr(
                        locale,
                        "保存先フォルダの指定を解除",
                        "Clear the save destination",
                    )
                } else {
                    tr(
                        locale,
                        "新規保存と「公式トレードを追加」の保存先に指定",
                        "Set as destination for new saves and \"Add Official Trade\"",
                    )
                })
                .disabled(!model.can_submit()),
            )
            .child(
                Self::model_button(cx, "export-folder", "JSON", move |model| {
                    model.save_action(SavedAction::Export(game, Some(export_id.clone())));
                })
                .ghost()
                .tooltip(tr(
                    locale,
                    "このフォルダだけを JSON でコピー（「バックアップを取込」で読み込めます）",
                    "Copy only this folder as JSON (load it with \"Merge Backup\")",
                ))
                .disabled(!model.can_submit()),
            )
            .child(
                Button::new("delete-folder")
                    .small()
                    .ghost()
                    .label(if confirming {
                        tr(locale, "配下も削除", "Delete with bookmarks")
                    } else {
                        tr(locale, "削除", "Delete")
                    })
                    .disabled(!model.can_submit())
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        if overlay.confirming_folder.as_ref() == Some(&delete_key) {
                            overlay.update_model(cx, |model| {
                                model.save_action(SavedAction::DeleteFolder(
                                    game,
                                    delete_key.1.clone(),
                                ));
                            });
                            overlay.confirming_folder = None;
                        } else {
                            overlay.confirming_folder = Some(delete_key.clone());
                        }
                        cx.notify();
                    })),
            )
            .children(confirming.then(|| {
                Button::new("cancel-folder-delete")
                    .small()
                    .ghost()
                    .label(tr(locale, "キャンセル", "Cancel"))
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.confirming_folder = None;
                        cx.notify();
                    }))
            }))
    }

    fn bookmark_row(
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
        let watch_id = (game, bookmark.id.clone());
        let trade_query = bookmark.query.clone();
        let edit = bookmark.clone();
        let folder_id = folder.id.clone();
        div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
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
                .disabled(
                    !(if watched {
                        model.can_stop_live()
                    } else {
                        model.can_submit()
                    }),
                ),
            )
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

    fn start_bookmark_edit(
        &mut self,
        bookmark: &SavedTradeBookmark,
        folder_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let values = [
            bookmark.title.clone(),
            bookmark.tags.join(", "),
            bookmark.note.clone(),
            bookmark.target_price_note.clone(),
            bookmark
                .target_price
                .as_ref()
                .map_or_else(String::new, |price| price.max_amount.to_string()),
            bookmark
                .target_price
                .as_ref()
                .map_or_else(String::new, |price| price.currency.clone()),
        ];
        for (index, (field, value)) in EDIT_FIELDS.into_iter().zip(values).enumerate() {
            let original = self.input(field).update(cx, |state, cx| {
                state.set_value(value, window, cx);
                state.value()
            });
            self.bookmark_edit.original_fields[index] = original.clone();
            self.values[field as usize] = original;
            self.preedit[field as usize] = None;
        }
        self.bookmark_edit.folder = Some(folder_id.to_owned());
        self.bookmark_edit.alert_only_under_target = bookmark.alert_only_under_target;
        self.bookmark_edit.conditions = if bookmark.query.raw_official_payload.is_some() {
            let catalog = self.model.read(cx).dictionary.clone();
            ConditionDraft::for_official_query(
                &bookmark.query,
                catalog
                    .as_deref()
                    .map(|catalog| catalog as &dyn CatalogView),
                window,
                cx,
            )
        } else {
            Some(ConditionDraft::for_query(&bookmark.query, window, cx))
        };
        self.bookmark_edit.condition_error = None;
        self.update_model(cx, |model| {
            model.editing_bookmark = Some((bookmark.game, bookmark.id.clone()));
        });
        self.input(Field::BookmarkTitle)
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }

    fn bookmark_editor(
        &self,
        model: &Model,
        bookmark: &SavedTradeBookmark,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let game = bookmark.game;
        let id = bookmark.id.clone();
        let price = target_price_input(
            self.value(Field::BookmarkTargetAmount),
            self.value(Field::BookmarkTargetCurrency),
        );
        let patch = self.bookmark_patch(price.clone());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(game_tag(bookmark.game, active_palette(model))))
            .children(
                EDIT_FIELDS
                    .into_iter()
                    .zip([
                        tr(locale, "タイトル", "Title"),
                        tr(locale, "タグ（カンマ区切り）", "Tags (comma-separated)"),
                        tr(locale, "メモ", "Note"),
                        tr(locale, "目標価格メモ", "Target price note"),
                        tr(locale, "通知の目標価格（上限）", "Alert target price (max)"),
                        tr(locale, "通知の目標価格の通貨", "Alert target currency"),
                    ])
                    .map(|(field, label)| self.labeled_input(cx, field, label)),
            )
            .child(self.bookmark_options(model, price.is_some(), cx))
            .child(hint(cx, tr(locale, "保存先フォルダ", "Destination folder")))
            .child(
                div().flex().flex_wrap().gap_2().children(
                    model.local.saved.get(game).folders.iter().enumerate().map(
                        |(index, folder)| {
                            let id = folder.id.clone();
                            Button::new(("move-bookmark-to", index))
                                .small()
                                .label(preview(&folder.title, 30))
                                .highlight_selected(self.bookmark_edit.folder.as_ref() == Some(&id))
                                .on_click(cx.listener(move |overlay, _, _, cx| {
                                    overlay.bookmark_edit.folder = Some(id.clone());
                                    cx.notify();
                                }))
                        },
                    ),
                ),
            )
            .children(
                self.bookmark_edit
                    .conditions
                    .as_ref()
                    .map(|draft| draft.render(ConditionEditor::Bookmark, bookmark.game, model, cx)),
            )
            .children(
                self.bookmark_edit
                    .condition_error
                    .map(|error| hint(cx, error)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("apply-bookmark")
                            .small()
                            .label(tr(locale, "変更を保存", "Save changes"))
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                overlay.save_bookmark_edit(game, &id, patch.clone(), window, cx);
                            }))
                            .disabled(
                                !model.can_submit()
                                    || price.is_none()
                                    || self.value(Field::BookmarkTitle).trim().is_empty()
                                    || EDIT_FIELDS
                                        .into_iter()
                                        .any(|field| self.is_composing(field)),
                            ),
                    )
                    .child(
                        Button::new("cancel-bookmark")
                            .small()
                            .label(tr(locale, "キャンセル", "Cancel"))
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.bookmark_edit = BookmarkEdit::default();
                                overlay.update_model(cx, |model| model.editing_bookmark = None);
                            })),
                    ),
            )
    }

    fn save_bookmark_edit(
        &mut self,
        game: GameVersion,
        id: &str,
        patch: BookmarkPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edits = match &self.bookmark_edit.conditions {
            Some(draft) => {
                let Some(edits) = draft.edits(window, cx) else {
                    return;
                };
                edits
            }
            None => ConditionEdits::default(),
        };
        let mut result = Ok(());
        self.update_model(cx, |model| {
            result = model.save_bookmark_edit(game, id, patch, &edits);
        });
        self.bookmark_edit.condition_error = result.err();
        cx.notify();
    }

    fn bookmark_patch(&self, price: Option<TargetPricePatch>) -> BookmarkPatch {
        let [title, tags, note, target, amount_changed, currency_changed] =
            std::array::from_fn(|index| {
                let value = self.value(EDIT_FIELDS[index]);
                (value != self.bookmark_edit.original_fields[index].as_ref()).then_some(value)
            });
        BookmarkPatch {
            title: title.map(|title| title.trim().to_owned()),
            tags: tags.map(|tags| {
                tags.split([',', '、'])
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_owned)
                    .collect()
            }),
            note: note.map(str::to_owned),
            target_price_note: target.map(str::to_owned),
            target_price: if amount_changed.is_some() || currency_changed.is_some() {
                price.unwrap_or_default()
            } else {
                TargetPricePatch::Unchanged
            },
            alert_only_under_target: Some(self.bookmark_edit.alert_only_under_target),
            folder_id: self.bookmark_edit.folder.clone(),
            ..BookmarkPatch::default()
        }
    }

    fn bookmark_options(&self, model: &Model, valid_price: bool, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div().flex().flex_col().gap_2()
            .child(hint(cx, tr(locale,
                "通知の目標価格は検索条件には影響しません。",
                "The alert target price does not affect the search query."
            )))
            .children((!valid_price).then(|| hint(cx, tr(locale,
                "目標価格を設定するには正の数値と通貨を入力してください。両方を空にすると解除します。",
                "Enter a positive amount and a currency. Clear both fields to remove the target."
            ))))
            .child(Switch::new("alert-only-under-target").small()
                .label(tr(locale, "ライブサーチで目標価格以下のみ通知", "Live search alerts only at or below target"))
                .checked(self.bookmark_edit.alert_only_under_target)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.bookmark_edit.alert_only_under_target = *enabled;
                    cx.notify();
                })))
    }

    pub(super) fn labeled_input(
        &self,
        cx: &Context<Self>,
        field: Field,
        label: impl Into<SharedString>,
    ) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .child(hint(cx, label))
            .child(Input::new(self.input(field)).small())
    }
}

fn folder_bookmarks<'a>(
    model: &Model,
    folder: &'a SavedTradeFolder,
    normalized_query: &str,
    searching: bool,
) -> Option<Vec<&'a SavedTradeBookmark>> {
    let folder_matches = normalize(&folder.title).contains(normalized_query);
    let bookmarks: Vec<_> = folder
        .bookmarks
        .iter()
        .filter(|bookmark| {
            folder_matches
                || [&bookmark.title, &bookmark.note]
                    .into_iter()
                    .chain(&bookmark.tags)
                    .any(|field| normalize(field).contains(normalized_query))
                || model.saved_item_name_matches(&bookmark.query, normalized_query)
        })
        .collect();
    (!searching || !bookmarks.is_empty()).then_some(bookmarks)
}

fn folder_forced_open(folder: &SavedTradeFolder, searching: bool, editing: Option<&str>) -> bool {
    searching || editing.is_some_and(|id| folder.bookmarks.iter().any(|bookmark| bookmark.id == id))
}

fn target_price_input(amount: &str, currency: &str) -> Option<TargetPricePatch> {
    let amount = amount.trim();
    let currency = currency.trim();
    if amount.is_empty() && currency.is_empty() {
        return Some(TargetPricePatch::Clear);
    }
    let target = TargetPrice {
        max_amount: amount.parse().ok()?,
        currency: currency.to_owned(),
    };
    target.is_valid().then_some(TargetPricePatch::Set(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::SavedTradeStore;

    fn folder() -> SavedTradeFolder {
        serde_json::from_value(serde_json::json!({
            "id": "gear",
            "title": "Ｇｅａｒ",
            "bookmarks": [
                {
                    "id": "ring",
                    "title": "Ruby Ring",
                    "game": "poe1",
                    "league": "Mirage",
                    "query": {"game": "poe1", "status": "available", "stats": []},
                    "note": "カオス耐性",
                    "tags": ["Upgrade"],
                    "target_price_note": "Budget"
                },
                {
                    "id": "boots",
                    "title": "Boots",
                    "game": "poe2",
                    "league": "Mirage",
                    "query": {"game": "poe2", "status": "available", "stats": []}
                }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn folder_filter_matches_the_saved_trade_store() {
        let model = Model::new(None, None);
        let store = SavedTradeStore {
            folders: vec![folder()],
            ..SavedTradeStore::default()
        };
        let folder = &store.folders[0];
        for (query, expected) in [
            ("  ", vec!["ring", "boots"]),
            (" gear ", vec!["ring", "boots"]),
            ("ＲＩＮＧ", vec!["ring"]),
            ("ｶｵｽ耐性", vec!["ring"]),
            ("upgrade", vec!["ring"]),
            ("budget", vec![]),
            ("Mirage", vec![]),
        ] {
            let query = query.trim();
            let visible = folder_bookmarks(&model, folder, &normalize(query), !query.is_empty());
            let actual: Vec<_> = visible
                .into_iter()
                .flatten()
                .map(|bookmark| bookmark.id.as_str())
                .collect();
            let store_matches: Vec<_> = store
                .filter_bookmarks(None, query)
                .into_iter()
                .map(|(_, bookmark)| bookmark.id.as_str())
                .collect();
            assert_eq!(actual, expected, "query: {query}");
            assert_eq!(actual, store_matches, "query: {query}");
        }
    }

    #[test]
    fn folder_filter_matches_lookup_item_names_in_both_languages() {
        use faustx_core::CoreService;
        use faustx_data::{LookupKind, LookupRequest};

        let service = CoreService::default();
        let hit = service
            .lookup_cross_locale(&LookupRequest {
                query: "Two-Stone Ring".into(),
                game: Some(GameVersion::Poe1),
                kind: Some(LookupKind::Item),
                limit: Some(1),
            })
            .remove(0);
        assert_eq!(hit.text.en, "Two-Stone Ring");
        assert!(!hit.text.ja.is_empty());
        let trade_query = service.query_from_lookup_hit(&hit).unwrap();
        assert!(trade_query.item_identity.is_some());

        let mut model = Model::new(None, None);
        model.dictionary = Some(service.dictionary());
        let mut folder = folder();
        folder.bookmarks[0].query = trade_query;
        for (title, other_name) in [(&hit.text.ja, &hit.text.en), (&hit.text.en, &hit.text.ja)] {
            let query = normalize(other_name);
            assert!(!normalize(title).contains(&query));
            folder.bookmarks[0].title = title.clone();
            let visible = folder_bookmarks(&model, &folder, &query, true).unwrap();
            assert_eq!(visible, vec![&folder.bookmarks[0]]);
            assert_eq!(&visible[0].title, title);
            assert_eq!(
                model.saved_bookmark_title(visible[0]),
                format!("{} / {}", hit.text.ja, hit.text.en)
            );
        }
        folder.bookmarks[0].title = "My ring".into();
        assert_eq!(model.saved_bookmark_title(&folder.bookmarks[0]), "My ring");
    }

    #[test]
    fn tree_shows_empty_folders_only_without_a_filter() {
        let model = Model::new(None, None);
        let mut folder = folder();
        assert!(folder_bookmarks(&model, &folder, "missing", true).is_none());
        folder.bookmarks.clear();
        assert_eq!(folder_bookmarks(&model, &folder, "", false), Some(vec![]));
        assert!(folder_bookmarks(&model, &folder, "gear", true).is_none());
    }

    #[test]
    fn filters_and_editing_force_the_folder_open() {
        let folder = folder();
        assert!(folder_forced_open(&folder, true, None));
        assert!(folder_forced_open(&folder, false, Some("ring")));
        assert!(!folder_forced_open(&folder, false, Some("other")));
        assert!(!folder_forced_open(&folder, false, None));
    }
}
