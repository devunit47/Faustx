use faustx_core::{
    BookmarkPatch, SavedTradeBookmark, SavedTradeFolder, TargetPrice, TargetPricePatch,
};
use gpui_kit::{
    Context, Div, Focusable, ParentElement, Styled, Window,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    Field, Overlay, SavedView, SelectionButton, active_palette, command_card, game_label, hint,
    kind_tag, pill_badge, preview, section_body, section_card, segment, striped_row, sub_card, tr,
};
use crate::{
    model::Model,
    theme::{readable_text, tint},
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
    original_fields: [gpui_kit::SharedString; EDIT_FIELDS.len()],
    folder: Option<String>,
    follow_league: bool,
    alert_only_under_target: bool,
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
        let matches: Vec<_> = model
            .saved_bookmarks(self.value(Field::BookmarkFilter))
            .collect();
        let palette = active_palette(model);
        let filter_label = Self::bookmark_filter_label(locale);
        let controls = section_body()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(Self::folder_filter(model, cx))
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
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .ml_auto()
                            .child(
                                Self::clipboard_button(
                                    cx,
                                    "import-official-trade",
                                    tr(locale, "URL / JSON 取込", "Import URL / JSON"),
                                    Model::import_official_clipboard,
                                )
                                .disabled(!model.can_submit()),
                            )
                            .child(
                                Self::clipboard_button(
                                    cx,
                                    "import-bookmarks",
                                    tr(locale, "インポート", "Import"),
                                    Model::import_clipboard,
                                )
                                .disabled(!model.can_submit()),
                            )
                            .child(
                                Self::model_button(
                                    cx,
                                    "export-bookmarks",
                                    tr(locale, "JSON コピー", "Copy JSON"),
                                    |model| {
                                        model.save_action(SavedAction::Export(
                                            model.saved_folder.clone(),
                                        ));
                                    },
                                )
                                .disabled(!model.can_submit()),
                            ),
                    ),
            )
            .children(
                (self.collapsible.folder_manager_open || self.confirming_folder.is_some())
                    .then(|| self.folder_controls(model, cx)),
            )
            .child(
                Input::new(self.input(Field::BookmarkFilter))
                    .small()
                    .aria_label(filter_label),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(command_card(palette).child(controls));
        if model.workflow.live_status.is_some() || !model.workflow.notifications.is_empty() {
            panel = panel.child(Self::live_notifications(model, cx));
        }
        let mut bookmarks = section_card(palette);
        if matches.is_empty() {
            bookmarks = bookmarks.child(section_body().child(hint(
                cx,
                tr(
                    locale,
                    "対象のブックマークがありません。",
                    "No matching bookmarks.",
                ),
            )));
        }
        panel.child(bookmarks.children(matches.into_iter().enumerate().map(
            |(index, (folder, bookmark))| self.bookmark_row(model, folder, bookmark, index, cx),
        )))
    }

    pub(super) fn bookmark_filter_label(locale: faustx_core::Locale) -> &'static str {
        tr(locale, "ブックマークを絞り込み", "Filter bookmarks")
    }

    fn bookmark_count(model: &Model) -> usize {
        model
            .local
            .saved
            .folders
            .iter()
            .map(|folder| folder.bookmarks.len())
            .sum()
    }

    fn folder_filter(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let all = format!(
            "{} ({})",
            tr(locale, "すべて", "All"),
            Self::bookmark_count(model)
        );
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Self::model_button(cx, "all-folders", all, |model| {
                    model.saved_folder = None;
                })
                .highlight_selected(model.saved_folder.is_none()),
            )
            .children(
                model
                    .local
                    .saved
                    .folders
                    .iter()
                    .enumerate()
                    .map(|(index, folder)| {
                        let id = folder.id.clone();
                        let selected = model.saved_folder.as_ref() == Some(&id);
                        Self::model_button(
                            cx,
                            ("filter-folder", index),
                            format!(
                                "{} ({})",
                                preview(&folder.title, 30),
                                folder.bookmarks.len()
                            ),
                            move |model| model.saved_folder = Some(id.clone()),
                        )
                        .highlight_selected(selected)
                    }),
            )
    }

    fn folder_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let title = self.value(Field::FolderTitle).trim().to_owned();
        let create = Button::new("create-folder")
            .small()
            .label(tr(locale, "作成", "Create"))
            .disabled(
                !model.can_submit() || title.is_empty() || self.is_composing(Field::FolderTitle),
            )
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.update_model(cx, |model| {
                    model.save_action(SavedAction::CreateFolder(title.clone()));
                });
            }));
        let mut controls = sub_card(active_palette(model))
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
            );
        if let Some(folder) = model
            .local
            .saved
            .folders
            .iter()
            .find(|folder| Some(&folder.id) == model.saved_folder.as_ref())
        {
            let id = folder.id.clone();
            let confirmation = self.confirming_folder.as_ref() == Some(&id);
            let delete = Button::new("delete-folder")
                .small()
                .label(if confirmation {
                    tr(locale, "配下も含めて削除", "Delete with bookmarks")
                } else {
                    tr(locale, "選択フォルダを削除", "Delete selected folder")
                })
                .disabled(!model.can_submit())
                .on_click(cx.listener(move |overlay, _, _, cx| {
                    if overlay.confirming_folder.as_ref() == Some(&id) {
                        overlay.update_model(cx, |model| {
                            model.save_action(SavedAction::DeleteFolder(id.clone()));
                        });
                        overlay.confirming_folder = None;
                    } else {
                        overlay.confirming_folder = Some(id.clone());
                    }
                    cx.notify();
                }));
            controls = controls.child(div().flex().gap_2().items_center().child(delete).children(
                confirmation.then(|| {
                    Button::new("cancel-folder-delete")
                        .small()
                        .label(tr(locale, "キャンセル", "Cancel"))
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            overlay.confirming_folder = None;
                            cx.notify();
                        }))
                }),
            ));
        }
        controls
    }

    fn bookmark_row(
        &self,
        model: &Model,
        folder: &SavedTradeFolder,
        bookmark: &SavedTradeBookmark,
        index: usize,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let league = bookmark.effective_league(model.active_league(bookmark.game));
        let palette = active_palette(model);
        let colors = palette.categories();
        let watched = model.workflow.watched.contains(&bookmark.id);
        let target_hit = model.workflow.notifications.iter().any(|entry| {
            entry.notice.bookmark_id == bookmark.id && entry.notice.matched_target_count > 0
        });
        let background = if target_hit {
            tint(palette.panel, colors.live_search, 6)
        } else {
            palette.panel
        };
        let editing = model.editing_bookmark.as_ref() == Some(&bookmark.id);
        let title = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .font_semibold()
                    .truncate()
                    .child(bookmark.title.clone()),
            )
            .children(
                [
                    (
                        watched,
                        tr(locale, "監視中", "Watching"),
                        colors.live_search,
                    ),
                    (
                        target_hit,
                        tr(locale, "目標価格以下", "Target hit"),
                        colors.live_search,
                    ),
                    (
                        bookmark.follow_active_league,
                        tr(locale, "リーグ追従", "Follows active league"),
                        palette.highlight,
                    ),
                ]
                .into_iter()
                .filter(|(show, _, _)| *show)
                .map(|(_, label, color)| pill_badge(label, color, palette)),
            )
            .children(bookmark.target_price.as_ref().map(|price| {
                pill_badge(
                    format!(
                        "{} ≤ {} {}",
                        tr(locale, "目標", "Target"),
                        price.max_amount,
                        price.currency
                    ),
                    colors.currency,
                    palette,
                )
            }))
            .children(
                (!editing)
                    .then(|| Self::bookmark_actions(model, folder, bookmark, index, watched, cx)),
            );
        striped_row(
            palette,
            (watched || target_hit).then_some(colors.live_search),
        )
        .bg(rgb(background))
        .text_color(rgb(readable_text(palette.text, background)))
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .child(title)
        .child(Self::bookmark_metadata(
            model, folder, bookmark, league, background,
        ))
        .children(
            editing.then(|| sub_card(palette).child(self.bookmark_editor(model, bookmark, cx))),
        )
    }

    fn bookmark_actions(
        model: &Model,
        folder: &SavedTradeFolder,
        bookmark: &SavedTradeBookmark,
        index: usize,
        watched: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let delete_id = bookmark.id.clone();
        let league = bookmark.effective_league(model.active_league(bookmark.game));
        let search = Search {
            query: bookmark.query.clone(),
            league: league.to_owned(),
            title: bookmark.title.clone(),
            appraisal: bookmark.appraisal.clone(),
        };
        let watch_id = bookmark.id.clone();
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
                    ("watch-bookmark", index),
                    if watched {
                        tr(locale, "監視 ON", "Watch ON")
                    } else {
                        tr(locale, "監視 OFF", "Watch OFF")
                    },
                    move |model| model.watch_bookmark(watch_id.clone()),
                )
                .when(watched, |button| button.success().outline())
                .disabled(!model.can_submit()),
            )
            .child(
                Self::replay_button(cx, ("search-bookmark", index), search, model)
                    .primary()
                    .outline(),
            )
            .child(
                Button::new(("edit-bookmark", index))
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
                    ("delete-bookmark", index),
                    tr(locale, "削除", "Delete"),
                    move |model| model.save_action(SavedAction::Delete(delete_id.clone())),
                )
                .ghost()
                .disabled(!model.can_submit()),
            )
    }

    fn bookmark_metadata(
        model: &Model,
        folder: &SavedTradeFolder,
        bookmark: &SavedTradeBookmark,
        league: &str,
        background: u32,
    ) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let colors = palette.categories();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(rgb(readable_text(palette.secondary, background)))
            .child(format!(
                "{} · {league} · {}",
                game_label(bookmark.game),
                folder.title
            ))
            .children(
                bookmark
                    .tags
                    .iter()
                    .map(|tag| kind_tag(tag.clone(), colors.equipment, palette)),
            )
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
        self.bookmark_edit.follow_league = bookmark.follow_active_league;
        self.bookmark_edit.alert_only_under_target = bookmark.alert_only_under_target;
        self.update_model(cx, |model| {
            model.editing_bookmark = Some(bookmark.id.clone());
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
            .children(
                EDIT_FIELDS
                    .into_iter()
                    .zip([
                        tr(locale, "タイトル", "Title"),
                        tr(locale, "タグ（カンマ区切り）", "Tags (comma-separated)"),
                        tr(locale, "メモ", "Note"),
                        tr(locale, "目標価格メモ", "Target price note"),
                        tr(locale, "目標価格の上限", "Target amount"),
                        tr(locale, "目標価格の通貨", "Target currency"),
                    ])
                    .map(|(field, label)| self.labeled_input(cx, field, label)),
            )
            .child(self.bookmark_options(model, price.is_some(), cx))
            .child(hint(cx, tr(locale, "保存先フォルダ", "Destination folder")))
            .child(
                div().flex().flex_wrap().gap_2().children(
                    model
                        .local
                        .saved
                        .folders
                        .iter()
                        .enumerate()
                        .map(|(index, folder)| {
                            let id = folder.id.clone();
                            Button::new(("move-bookmark-to", index))
                                .small()
                                .label(preview(&folder.title, 30))
                                .highlight_selected(self.bookmark_edit.folder.as_ref() == Some(&id))
                                .on_click(cx.listener(move |overlay, _, _, cx| {
                                    overlay.bookmark_edit.folder = Some(id.clone());
                                    cx.notify();
                                }))
                        }),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Self::model_button(
                            cx,
                            "apply-bookmark",
                            tr(locale, "変更を保存", "Save changes"),
                            move |model| {
                                model.save_action(SavedAction::Edit(id.clone(), patch.clone()));
                            },
                        )
                        .disabled(
                            !model.can_submit()
                                || price.is_none()
                                || self.value(Field::BookmarkTitle).trim().is_empty()
                                || EDIT_FIELDS
                                    .into_iter()
                                    .any(|field| self.is_composing(field)),
                        ),
                    )
                    .child(Self::model_button(
                        cx,
                        "cancel-bookmark",
                        tr(locale, "キャンセル", "Cancel"),
                        |model| model.editing_bookmark = None,
                    )),
            )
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
            follow_active_league: Some(self.bookmark_edit.follow_league),
            alert_only_under_target: Some(self.bookmark_edit.alert_only_under_target),
            folder_id: self.bookmark_edit.folder.clone(),
            ..BookmarkPatch::default()
        }
    }

    fn bookmark_options(&self, model: &Model, valid_price: bool, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div().flex().flex_col().gap_2()
            .children((!valid_price).then(|| hint(cx, tr(locale,
                "目標価格を設定するには正の数値と通貨を入力してください。両方を空にすると解除します。",
                "Enter a positive amount and a currency. Clear both fields to remove the target."
            ))))
            .child(Switch::new("follow-active-league").small()
                .label(tr(locale, "現在のリーグに追従", "Follow active league"))
                .checked(self.bookmark_edit.follow_league)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.bookmark_edit.follow_league = *enabled;
                    cx.notify();
                })))
            .child(Switch::new("alert-only-under-target").small()
                .label(tr(locale, "目標価格以下のみ通知", "Notify only at or below target"))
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
        label: impl Into<gpui_kit::SharedString>,
    ) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .child(hint(cx, label))
            .child(Input::new(self.input(field)).small())
    }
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
