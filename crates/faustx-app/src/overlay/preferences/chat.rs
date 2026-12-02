use faustx_data::Locale;
use faustx_win32::{ChatShortcutIssue, Command, validate_chat_hotkey_spec};
use gpui_kit::{
    Context, Div, ParentElement, Styled, Window,
    assets::IconName,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div,
    prelude::FluentBuilder,
    px,
};

use super::{Model, Overlay, setting_group, setting_hint, setting_row, tr};
use crate::{
    model::valid_chat_template,
    overlay::{ChatEditor, Field, SelectionButton, active_palette, segment, sub_card},
    settings::{ChatMode, ChatShortcut},
};

impl Overlay {
    pub(super) fn chat_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_row(
                tr(locale, "チャットの送信方法", "Chat delivery"),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "直接送信はチャット欄が空のときに使ってください。コピーした文は手動で貼り付けます。",
                        "Use direct send with an empty chat box. Paste copied messages manually.",
                    ),
                )),
                segment(cx).children(
                    [
                        (ChatMode::Direct, tr(locale, "直接送信", "Send directly")),
                        (ChatMode::CopyOnly, tr(locale, "コピーのみ", "Copy only")),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, (mode, label))| {
                        Self::model_button(cx, ("chat-mode", index), label, move |model| {
                            model.settings.chat_mode = mode;
                        })
                        .ghost().highlight_selected(model.settings.chat_mode == mode)
                    }),
                ),
            ))
            .child(
                setting_group(tr(locale, "チャットコマンド", "Chat commands"))
                    .child(setting_hint(
                        cx,
                        tr(
                            locale,
                            "ホットキーは PoE が前面のときだけ使えます。",
                            "Command hotkeys work while PoE is focused.",
                        ),
                    ))
                    .children(model.settings.chat_shortcuts.iter().enumerate().map(
                        |(index, shortcut)| {
                            Self::chat_shortcut_row(index, shortcut, model, cx).when(
                                self.chat_editor == ChatEditor::Edit(index),
                                |row| row.child(self.chat_editor_card(model, cx)),
                            )
                        },
                    ))
                    .when(self.chat_editor == ChatEditor::Add, |list| {
                        list.child(self.chat_editor_card(model, cx))
                    })
                    .when(self.chat_editor == ChatEditor::Closed, |list| {
                        list.child(div().child(
                            Button::new("add-chat-shortcut")
                                .small()
                                .ghost()
                                .icon(IconName::Plus)
                                .label(tr(locale, "コマンドを追加", "Add command"))
                                .aria_expanded(false)
                                .on_click(cx.listener(|overlay, _, window, cx| {
                                    overlay.set_chat_editor(ChatEditor::Add, None, window, cx);
                                })),
                        ))
                    }),
            )
    }

    fn chat_editor_card(&self, model: &Model, cx: &Context<Self>) -> Div {
        sub_card(active_palette(model)).child(self.chat_shortcut_editor(model.locale, cx))
    }

    fn chat_shortcut_row(
        index: usize,
        shortcut: &ChatShortcut,
        model: &Model,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let draft = shortcut.clone();
        let warning = model
            .workflow
            .chat_shortcut_warnings
            .iter()
            .find(|(slot, _)| *slot == index)
            .map(|(_, issue)| match issue {
                ChatShortcutIssue::AppraisalConflict => tr(
                    locale,
                    "価格チェックのホットキーと重複しています",
                    "Conflicts with an appraisal hotkey",
                )
                .to_owned(),
                ChatShortcutIssue::MainWindowConflict => tr(
                    locale,
                    "メイン画面のホットキーと重複しています",
                    "Conflicts with the main window hotkey",
                )
                .to_owned(),
                ChatShortcutIssue::ChatConflict => tr(
                    locale,
                    "別のチャットホットキーと重複しています",
                    "Conflicts with another chat hotkey",
                )
                .to_owned(),
                ChatShortcutIssue::Invalid(error) => format!(
                    "{} · {error}",
                    tr(locale, "無効なホットキー", "Invalid hotkey")
                ),
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(div().truncate().child(shortcut.name.clone()))
                            .child(setting_hint(cx, shortcut.command.clone()).truncate()),
                    )
                    .child(setting_hint(
                        cx,
                        shortcut.hotkey.clone().unwrap_or_else(|| {
                            tr(locale, "キー未割り当て", "No hotkey").to_owned()
                        }),
                    ))
                    .child(
                        Button::new(("edit-chat-shortcut", index))
                            .small()
                            .label(tr(locale, "編集", "Edit"))
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                overlay.set_chat_editor(
                                    ChatEditor::Edit(index),
                                    Some(&draft),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(("delete-chat-shortcut", index))
                            .small()
                            .danger()
                            .outline()
                            .label(tr(locale, "削除", "Delete"))
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                overlay.update_model(cx, |model| {
                                    if index < model.settings.chat_shortcuts.len() {
                                        model.settings.chat_shortcuts.remove(index);
                                    }
                                });
                                if let ChatEditor::Edit(editing) = overlay.chat_editor {
                                    if index == editing {
                                        overlay.set_chat_editor(
                                            ChatEditor::Closed,
                                            None,
                                            window,
                                            cx,
                                        );
                                    } else if index < editing {
                                        overlay.chat_editor = ChatEditor::Edit(editing - 1);
                                    }
                                }
                                drop(overlay.commands.unbounded_send(Command::SyncChatShortcuts));
                            })),
                    ),
            )
            .children(warning.map(|warning| setting_hint(cx, warning)))
    }

    fn chat_shortcut_editor(&self, locale: Locale, cx: &Context<Self>) -> Div {
        let fields = [
            Field::ChatShortcutName,
            Field::ChatShortcutCommand,
            Field::ChatShortcutKey,
        ];
        let [name, command, key] = fields.map(|field| self.value(field).trim());
        let key = (!key.is_empty())
            .then(|| validate_chat_hotkey_spec(key))
            .transpose();
        let valid_command = valid_chat_template(command);
        let editing = matches!(self.chat_editor, ChatEditor::Edit(_));
        let enabled = !name.is_empty()
            && valid_command
            && key.is_ok()
            && fields.iter().all(|&field| !self.is_composing(field));
        setting_group(if editing {
            tr(locale, "コマンドを編集", "Edit command")
        } else {
            tr(locale, "コマンドを追加", "Add a command")
        })
            .child(
                segment(cx).children(
                    [
                        (fields[0], tr(locale, "表示名", "Display name"), 130.),
                        (fields[1], tr(locale, "コマンド文", "Command"), 230.),
                        (
                            fields[2],
                            tr(locale, "ホットキー（任意）", "Hotkey (optional)"),
                            145.,
                        ),
                    ]
                    .map(|(field, label, width)| {
                        div()
                            .w(px(width))
                            .max_w_full()
                            .child(div().text_sm().child(label))
                            .child(Input::new(self.input(field)).small().aria_label(label))
                    }),
                ),
            )
            .child(setting_hint(cx, tr(locale,
                    "宛先に {last_whisper}（直近の取引ウィスパーの送信者）や {last_incoming}（直近の受信ウィスパーの送信者）を使えます。",
                    "Use {last_whisper} for the latest incoming trade whisper sender or {last_incoming} for the latest incoming whisper sender.",
            )))
            .children(key.as_ref().err().map(|error| {
                setting_hint(
                    cx,
                    format!(
                        "{} · {error}",
                        tr(locale, "無効なホットキー", "Invalid hotkey")
                    ),
                )
            }))
            .when(!command.is_empty() && !valid_command, |editor| {
                editor.child(setting_hint(
                    cx,
                    tr(
                        locale,
                        "コマンドを有効なプレースホルダを使った 1 行で入力してください。",
                        "Enter a single command with valid placeholders.",
                    ),
                ))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("save-chat-shortcut")
                            .small()
                            .disabled(!enabled)
                            .label(if editing {
                                tr(locale, "保存", "Save")
                            } else {
                                tr(locale, "追加", "Add")
                            })
                            .on_click(cx.listener(|overlay, _, window, cx| {
                                overlay.save_chat_shortcut(window, cx);
                            })),
                    )
                    .child(
                        Button::new("cancel-chat-shortcut")
                            .small()
                            .ghost()
                            .label(tr(locale, "キャンセル", "Cancel"))
                            .on_click(cx.listener(|overlay, _, window, cx| {
                                overlay.set_chat_editor(ChatEditor::Closed, None, window, cx);
                            })),
                    ),
            )
    }

    fn save_chat_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = {
            let name = self.value(Field::ChatShortcutName).trim();
            let command = self.value(Field::ChatShortcutCommand).trim();
            let key = self.value(Field::ChatShortcutKey).trim();
            let Ok(hotkey) = (!key.is_empty())
                .then(|| validate_chat_hotkey_spec(key))
                .transpose()
            else {
                return;
            };
            if name.is_empty() || !valid_chat_template(command) {
                return;
            }
            ChatShortcut {
                name: name.to_owned(),
                command: command.to_owned(),
                hotkey,
            }
        };
        self.update_model(cx, |model| match self.chat_editor {
            ChatEditor::Edit(index) => {
                if let Some(shortcut) = model.settings.chat_shortcuts.get_mut(index) {
                    *shortcut = draft;
                }
            }
            ChatEditor::Add => model.settings.chat_shortcuts.push(draft),
            ChatEditor::Closed => {}
        });
        self.set_chat_editor(ChatEditor::Closed, None, window, cx);
        drop(self.commands.unbounded_send(Command::SyncChatShortcuts));
    }

    fn set_chat_editor(
        &mut self,
        editor: ChatEditor,
        shortcut: Option<&ChatShortcut>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_editor = editor;
        let [name, command, key] = shortcut.map_or([""; 3], |shortcut| {
            [
                shortcut.name.as_str(),
                shortcut.command.as_str(),
                shortcut.hotkey.as_deref().unwrap_or_default(),
            ]
        });
        for (field, value) in [
            (Field::ChatShortcutName, name),
            (Field::ChatShortcutCommand, command),
            (Field::ChatShortcutKey, key),
        ] {
            self.values[field as usize] = value.to_owned().into();
            self.preedit[field as usize] = None;
            self.input(field).update(cx, |input, cx| {
                input.set_value(value.to_owned(), window, cx);
            });
        }
        cx.notify();
    }
}
