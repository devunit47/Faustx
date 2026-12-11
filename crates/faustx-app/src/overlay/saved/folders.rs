use faustx_core::{SavedTradeBookmark, SavedTradeFolder};
use faustx_data::normalize;
use gpui_kit::{
    Context, Div, Focusable, InteractiveElement, ParentElement, SharedString, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, px, rems, rgb,
};

use crate::{
    model::Model,
    overlay::{
        Field, Overlay, SelectionButton, active_palette, hint, pill_badge, section_header,
        sub_card, tr,
    },
    worker::SavedAction,
};

impl Overlay {
    pub(super) fn folder_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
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

    pub(super) fn folder_row(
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
        let renaming = self.renaming_folder.as_ref() == Some(&key);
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
            .min_w(rems(12.))
            .tooltip(format!("{toggle_label} · {}", folder.title))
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
            .children(renaming.then(|| self.folder_rename_form(model, folder, cx)))
            .children(expanded.then(|| self.folder_children(model, folder, bookmarks, cx)))
    }

    fn folder_rename_form(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let id = folder.id.clone();
        let field = Field::FolderRename;
        let title = self.value(field).trim().to_owned();
        let disabled = !model.can_submit()
            || title.is_empty()
            || title == folder.title
            || self.is_composing(field);
        sub_card(active_palette(model))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w(px(180.)).child(
                Input::new(self.input(field)).small().aria_label(tr(
                    locale,
                    "フォルダ名",
                    "Folder name",
                )),
            ))
            .child(
                Button::new("save-folder-rename")
                    .small()
                    .primary()
                    .label(tr(locale, "保存", "Save"))
                    .disabled(disabled)
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.renaming_folder = None;
                        overlay.update_model(cx, |model| {
                            model.save_action(SavedAction::RenameFolder(
                                game,
                                id.clone(),
                                title.clone(),
                            ));
                        });
                    })),
            )
            .child(
                Button::new("cancel-folder-rename")
                    .small()
                    .ghost()
                    .label(tr(locale, "キャンセル", "Cancel"))
                    .on_click(cx.listener(|overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.renaming_folder = None;
                        cx.notify();
                    })),
            )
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

    fn folder_rename_button(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        cx: &Context<Self>,
    ) -> Button {
        let locale = model.locale;
        let rename_key = (model.market.game, folder.id.clone());
        let current_title = folder.title.clone();
        Button::new("rename-folder")
            .small()
            .ghost()
            .label(tr(locale, "名前変更", "Rename"))
            .highlight_selected(self.renaming_folder.as_ref() == Some(&rename_key))
            .disabled(!model.can_submit())
            .on_click(cx.listener(move |overlay, _, window, cx| {
                if overlay.renaming_folder.as_ref() == Some(&rename_key) {
                    return;
                }
                overlay.renaming_folder = Some(rename_key.clone());
                overlay.confirming_folder = None;
                let field = Field::FolderRename;
                let value = overlay.input(field).update(cx, |state, cx| {
                    state.set_value(current_title.clone(), window, cx);
                    state.value()
                });
                overlay.values[field as usize] = value;
                overlay.preedit[field as usize] = None;
                overlay
                    .input(field)
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                cx.notify();
            }))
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
            .child(self.folder_rename_button(model, folder, cx))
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
                    .on_click(cx.listener(move |overlay, _, window, cx| {
                        if overlay.renaming_folder.take().is_some() {
                            overlay.focus_overlay(window, cx);
                        }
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
}

pub(super) fn folder_bookmarks<'a>(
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

pub(super) fn folder_forced_open(
    folder: &SavedTradeFolder,
    searching: bool,
    editing: Option<&str>,
) -> bool {
    searching || editing.is_some_and(|id| folder.bookmarks.iter().any(|bookmark| bookmark.id == id))
}
