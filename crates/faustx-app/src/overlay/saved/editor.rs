use faustx_core::{
    BookmarkPatch, GameVersion, SavedTradeBookmark, TargetPrice, TargetPricePatch,
    trade_conditions::ConditionEdits,
};
use faustx_data::CatalogView;
use gpui_kit::{
    Context, Div, Focusable, ParentElement, SharedString, Styled, Window,
    base::Disableable,
    component::{Sizable, button::Button, input::Input, switch::Switch},
    div,
};

use crate::{
    model::Model,
    overlay::{
        Field, Overlay, SelectionButton, active_palette,
        conditions::{ConditionDraft, ConditionEditor},
        game_tag, hint, preview, tr,
    },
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
pub(in crate::overlay) struct BookmarkEdit {
    original_fields: [SharedString; EDIT_FIELDS.len()],
    folder: Option<String>,
    alert_only_under_target: bool,
    pub(in crate::overlay) conditions: Option<ConditionDraft>,
    condition_error: Option<&'static str>,
}

impl Overlay {
    pub(super) fn start_bookmark_edit(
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

    pub(super) fn bookmark_editor(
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
                .label(tr(locale, "定期巡回（疑似ライブ）で目標価格以下のみ通知", "Periodic search: only alert at or below target"))
                .checked(self.bookmark_edit.alert_only_under_target)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.bookmark_edit.alert_only_under_target = *enabled;
                    cx.notify();
                })))
    }

    pub(in crate::overlay) fn labeled_input(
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
