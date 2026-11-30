use faustx_data::Locale;
use faustx_win32::{ChatShortcutIssue, Command, CopyMode, validate_chat_hotkey_spec};
use gpui_kit::{
    Context, Div, IntoElement, ParentElement, SharedString, Styled, Window,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        switch::Switch,
        theme::ActiveTheme,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, game_label, hint, localized_memory,
    pill_badge, section_body, section_card, sub_card, titled_card, tr,
};
use crate::{
    desktop::resize_overlay,
    model::{Message, Model, valid_chat_template},
    settings::{
        ChatMode, ChatShortcut, MinimizeBehavior, OverlayPositionMode, PriceWindowHeight,
        PriceWindowSizePreset, ToastCorner, WindowSizePreset,
    },
    theme,
};

mod diagnostics;
mod sound;
pub(super) use sound::SoundControls;

fn setting_row(
    label: impl Into<SharedString>,
    detail: Option<Div>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .child(
            div()
                .flex_1()
                .min_w_32()
                .text_sm()
                .child(label.into())
                .children(detail),
        )
        .child(div().ml_auto().min_w_0().max_w_full().child(control))
}

fn setting_hint(cx: &Context<Overlay>, text: impl Into<SharedString>) -> Div {
    hint(cx, text).text_xs()
}

fn setting_group(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1p5()
        .child(div().text_sm().font_semibold().child(title.into()))
}

fn setting_toggle(label: &'static str, detail: Option<Div>, switch: Switch) -> Div {
    setting_row(label, detail, switch.accessibility_label(label))
}

impl Overlay {
    pub(super) fn settings_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let card = |ja, en, body| titled_card(palette, tr(locale, ja, en), body);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(card(
                "一般",
                "General",
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Self::language_controls(model, cx))
                    .child(self.window_size_controls(model, cx))
                    .child(Self::minimize_behavior_controls(model, cx))
                    .child(Self::window_position_controls(model, cx))
                    .child(Self::reset_position_control(locale, cx)),
            ))
            .child(card(
                "ホットキー",
                "Hotkeys",
                self.hotkey_controls(model, cx),
            ))
            .child(card(
                "チャット操作",
                "Chat actions",
                self.chat_controls(model, cx),
            ))
            .child(card(
                "査定",
                "Price Check",
                Self::appraisal_controls(model, cx),
            ))
            .child(card(
                "通知と音声",
                "Notifications and sound",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Self::toast_controls(model, cx))
                    .child(
                        setting_group(tr(locale, "通知音", "Alert sounds"))
                            .child(Self::sound_switches(model, cx))
                            .children(
                                self.sound_controls.as_ref().map(|controls| {
                                    controls.render(model, self.native.is_some(), cx)
                                }),
                            ),
                    ),
            ))
            .child(card(
                "外観・テーマ",
                "Appearance & themes",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Self::theme_controls(model, cx))
                    .child(
                        setting_group(tr(locale, "文字", "Text"))
                            .child(Self::font_size_controls(model, cx))
                            .child(self.font_family_controls(model, cx))
                            .child(sub_card(palette).child(setting_row(
                                tr(locale, "文字プレビュー", "Text preview"),
                                None,
                                div().text_base().child("日本語 English 123,456"),
                            ))),
                    ),
            ))
            .child(card(
                "データ・辞書",
                "Data & dictionary",
                Self::data_settings(model, cx),
            ))
            .child(card(
                "診断",
                "Diagnostics",
                Self::diagnostic_controls(model, cx),
            ))
            .child(card(
                "危険 Mod の登録",
                "Registered dangerous mods",
                Self::danger_mod_controls(model, cx),
            ))
            .child(card(
                "更新",
                "Updates",
                Self::update_card_content(model, cx),
            ))
            .child(card(
                "システム情報",
                "System information",
                self.system_info(model, cx),
            ))
            .child(Self::quit_control(palette, locale, cx))
    }

    fn quit_control(palette: theme::Palette, locale: Locale, cx: &Context<Self>) -> Div {
        section_card(palette).child(
            section_body().items_start().child(
                Button::new("quit-faustx")
                    .small()
                    .label(tr(locale, "Faustx を終了", "Quit Faustx"))
                    .on_click(cx.listener(|overlay, _, _, _| {
                        drop(overlay.commands.unbounded_send(Command::Quit));
                    })),
            ),
        )
    }

    fn update_card_content(model: &Model, cx: &Context<Self>) -> Div {
        let version = crate::diagnostics::VERSION;
        let commit = crate::diagnostics::COMMIT;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_hint(cx, format!("Faustx {version} · {commit}")))
            .children(Self::update_controls(model, cx))
    }

    fn update_controls(model: &Model, cx: &Context<Self>) -> Option<Div> {
        model.settings.updates.release_repository()?;
        let locale = model.locale;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(setting_toggle(
                    tr(locale, "起動時に更新を確認", "Check for updates at startup"),
                    None,
                    Switch::new("updates-on-startup")
                        .small()
                        .checked(model.settings.updates.check_on_startup)
                        .on_change(cx.listener(|overlay, checked, _, cx| {
                            overlay.update_model(cx, |model| {
                                model.settings.updates.check_on_startup = *checked;
                            });
                        })),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("check-for-update")
                                .small()
                                .secondary()
                                .label(if model.update_check.checking {
                                    tr(locale, "確認中…", "Checking…")
                                } else {
                                    tr(locale, "今すぐ確認", "Check now")
                                })
                                .disabled(model.update_check.checking)
                                .on_click(cx.listener(|overlay, _, _, cx| {
                                    overlay
                                        .model
                                        .update(cx, |model, cx| model.check_for_update(true, cx));
                                })),
                        )
                        .children(model.available_release().map(|release| {
                            Self::release_button("settings-release", release, locale, cx)
                        })),
                )
                .children(
                    model
                        .update_check
                        .status
                        .as_ref()
                        .map(|status| setting_hint(cx, status.text(locale).to_owned())),
                ),
        )
    }

    pub(super) fn release_button(
        id: &'static str,
        release: &faustx_core::releases::Release,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Button {
        let url = release.html_url.clone();
        let label = tr(locale, "更新あり", "Update available");
        Button::new(id)
            .small()
            .ghost()
            .label(format!("{label} · {}", release.tag_name))
            .tooltip(tr(
                locale,
                "GitHub のリリースを開く",
                "Open the GitHub release",
            ))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay
                    .model
                    .update(cx, |_, cx| Model::open_release_page(url.clone(), cx));
            }))
    }

    fn danger_mod_controls(model: &Model, cx: &Context<Self>) -> Div {
        use faustx_data::GameVersion::{Poe1, Poe2};

        let locale = model.locale;
        let palette = active_palette(model);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_hint(
                cx,
                tr(
                    locale,
                    "登録済みの Mod です。登録機能は今後別の画面で提供予定です。",
                    "These mods are registered. Registration will be available on another screen in the future.",
                ),
            ))
            .children([Poe1, Poe2].map(|game| {
                let entries = model.settings.danger_mods.for_game(game);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(setting_row(
                        game_label(game),
                        None,
                        pill_badge(
                            if entries.is_empty() {
                                tr(locale, "登録なし", "No entries").to_owned()
                            } else {
                                entries.len().to_string()
                            },
                            palette.text_soft,
                            palette,
                        ),
                    ))
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .child(entry.label.clone()),
                            )
                            .child(
                                Button::new((game_label(game), index))
                                    .small()
                                    .danger()
                                    .outline()
                                    .label(tr(locale, "警告登録を解除", "Remove warning"))
                                    .on_click(cx.listener(move |overlay, _, _, cx| {
                                        overlay.update_model(cx, |model| {
                                            let entries =
                                                model.settings.danger_mods.for_game_mut(game);
                                            if index < entries.len() {
                                                entries.remove(index);
                                            }
                                        });
                                    })),
                            )
                    }))
            }))
    }

    fn chat_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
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
                div().flex().flex_wrap().gap_2().children(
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
                        .highlight_selected(model.settings.chat_mode == mode)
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
                        |(index, shortcut)| Self::chat_shortcut_row(index, shortcut, model, cx),
                    ))
                    .child(
                        sub_card(active_palette(model))
                            .child(self.chat_shortcut_editor(locale, cx)),
                    ),
            )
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
                    "査定ホットキーと重複しています",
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
                                overlay.set_chat_editor(Some(index), Some(&draft), window, cx);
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
                                if let Some(editing) = overlay.chat_shortcut_edit {
                                    if index == editing {
                                        overlay.set_chat_editor(None, None, window, cx);
                                    } else if index < editing {
                                        overlay.chat_shortcut_edit = Some(editing - 1);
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
        let editing = self.chat_shortcut_edit.is_some();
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
                div().flex().flex_wrap().gap_2().children(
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
                    .when(editing, |row| {
                        row.child(
                            Button::new("cancel-chat-shortcut")
                                .small()
                                .label(tr(locale, "キャンセル", "Cancel"))
                                .on_click(cx.listener(|overlay, _, window, cx| {
                                    overlay.set_chat_editor(None, None, window, cx);
                                })),
                        )
                    }),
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
        self.update_model(cx, |model| {
            if let Some(index) = self.chat_shortcut_edit {
                if let Some(shortcut) = model.settings.chat_shortcuts.get_mut(index) {
                    *shortcut = draft;
                }
            } else {
                model.settings.chat_shortcuts.push(draft);
            }
        });
        self.set_chat_editor(None, None, window, cx);
        drop(self.commands.unbounded_send(Command::SyncChatShortcuts));
    }

    fn set_chat_editor(
        &mut self,
        index: Option<usize>,
        shortcut: Option<&ChatShortcut>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_shortcut_edit = index;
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

    fn toast_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "ミニ通知バー", "Mini notification bar"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().min_w_32().child(setting_toggle(
                            tr(locale, "通知バーを表示", "Show the notification bar"),
                            None,
                            Switch::new("toast-notifications")
                                .small()
                                .checked(model.settings.toast_notifications)
                                .on_change(cx.listener(|overlay, enabled, _, cx| {
                                    overlay.update_model(cx, |model| {
                                        model.set_toast_notifications(*enabled);
                                    });
                                })),
                        )),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "test-toast",
                            tr(locale, "テスト通知", "Test notification"),
                            Model::show_test_toast,
                        )
                        .disabled(!model.settings.toast_notifications),
                    ),
            )
            .child(setting_toggle(
                tr(
                    locale,
                    "コピーした公式 Trade URL の保存を提案",
                    "Offer to save copied official Trade URLs",
                ),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "ミニ通知バーに保存の提案を表示します。",
                        "Shows a save prompt in the mini notification bar.",
                    ),
                )),
                Switch::new("offer-copied-trade-urls")
                    .small()
                    .checked(model.settings.offer_copied_trade_urls)
                    .disabled(!model.settings.toast_notifications)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.set_offer_copied_trade_urls(*enabled));
                    })),
            ))
            .child(setting_row(
                tr(locale, "通知バーの位置", "Notification bar position"),
                None,
                div().flex().flex_wrap().gap_2().children(
                    [
                        (
                            ToastCorner::BottomRight,
                            "toast-br",
                            tr(locale, "右下", "Bottom right"),
                        ),
                        (
                            ToastCorner::TopRight,
                            "toast-tr",
                            tr(locale, "右上", "Top right"),
                        ),
                        (
                            ToastCorner::BottomLeft,
                            "toast-bl",
                            tr(locale, "左下", "Bottom left"),
                        ),
                        (
                            ToastCorner::TopLeft,
                            "toast-tl",
                            tr(locale, "左上", "Top left"),
                        ),
                    ]
                    .map(|(corner, id, label)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.settings.toast_corner = corner;
                        })
                        .highlight_selected(model.settings.toast_corner == corner)
                    }),
                ),
            ))
    }

    fn sound_switches(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(setting_toggle(
                tr(
                    locale,
                    "ライブサーチで通知音を鳴らす",
                    "Play sounds for live search",
                ),
                None,
                Switch::new("live-alert-sound")
                    .small()
                    .checked(model.settings.live_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.settings.live_alert_sound = *enabled);
                    })),
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "ウィスパー受信時に通知音を鳴らす",
                    "Play sounds for incoming whispers",
                ),
                None,
                Switch::new("whisper-alert-sound")
                    .small()
                    .checked(model.settings.whisper_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.whisper_alert_sound = *enabled;
                        });
                    })),
            ))
    }

    fn hotkey_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let pinned = model.active_hotkey.as_deref();
        let unpinned = model.unpinned_hotkey.as_deref();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.hotkey_field(Field::Hotkey, pinned, locale, cx))
            .child(self.hotkey_field(Field::UnpinnedHotkey, unpinned, locale, cx))
            .child(self.hotkey_field(
                Field::MainWindowHotkey,
                model.main_window_hotkey.as_deref(),
                locale,
                cx,
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "PoE が前面のときだけ査定キーを有効にする",
                    "Enable appraisal hotkeys only while PoE is focused",
                ),
                None,
                Switch::new("poe-only")
                    .small()
                    .checked(model.settings.poe_only_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| model.settings.poe_only_hotkey = *enabled);
                        drop(
                            overlay
                                .commands
                                .unbounded_send(Command::SetPoeOnly(*enabled)),
                        );
                    })),
            ))
            .children(
                model
                    .hotkey_status
                    .as_ref()
                    .map(|message| setting_hint(cx, message.text(locale).to_owned())),
            )
    }

    fn hotkey_field(
        &self,
        field: Field,
        active: Option<&str>,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Div {
        let main_window = matches!(field, Field::MainWindowHotkey);
        let (label, command): (_, fn(Option<String>) -> Command) = match field {
            Field::Hotkey => (
                tr(locale, "査定をピン留めで開く", "Open Price Check pinned"),
                Command::SetHotkey,
            ),
            Field::UnpinnedHotkey => (
                tr(
                    locale,
                    "査定をピン留めなしで開く",
                    "Open Price Check unpinned",
                ),
                Command::SetUnpinnedHotkey,
            ),
            Field::MainWindowHotkey => (
                tr(
                    locale,
                    "メイン画面をアクティブにする",
                    "Activate main window",
                ),
                Command::SetMainWindowHotkey,
            ),
            _ => unreachable!("expected a hotkey field"),
        };
        let draft = self.value(field).trim();
        let unchanged = active == Some(draft);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(setting_row(
                label,
                Some(setting_hint(
                    cx,
                    format!(
                        "{} {}",
                        tr(locale, "現在", "Current"),
                        active.unwrap_or(tr(locale, "未登録", "Unassigned")),
                    ),
                )),
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(160.))
                            .max_w_full()
                            .child(Input::new(self.input(field)).small().aria_label(label)),
                    )
                    .child(
                        Button::new(("apply-hotkey", field as usize))
                            .small()
                            .label(tr(locale, "適用", "Apply"))
                            .disabled(draft.is_empty() || unchanged || self.is_composing(field))
                            .on_click(cx.listener(move |overlay, _, _, _| {
                                let spec = overlay.value(field).to_owned();
                                drop(overlay.commands.unbounded_send(command(Some(spec))));
                            })),
                    )
                    .child(
                        Button::new(("reset-hotkey", field as usize))
                            .small()
                            .label(if main_window {
                                tr(locale, "クリア", "Clear")
                            } else {
                                tr(locale, "既定に戻す", "Restore default")
                            })
                            .on_click(cx.listener(move |overlay, _, _, _| {
                                drop(overlay.commands.unbounded_send(command(None)));
                            })),
                    ),
            ))
            .children((!main_window).then(|| {
                div().flex().flex_wrap().justify_end().gap_1().children(
                    ["Alt+D", "Ctrl+Alt+D", "Ctrl+D", "Ctrl+Alt+Space"].map(|spec| {
                        Button::new((spec, field as usize))
                            .small()
                            .label(spec)
                            .highlight_selected(active == Some(spec))
                            .on_click(cx.listener(move |overlay, _, _, _| {
                                drop(overlay.commands.unbounded_send(command(Some(spec.into()))));
                            }))
                    }),
                )
            }))
    }

    fn appraisal_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Self::appraisal_search_controls(model, cx))
            .child(
                setting_group(tr(locale, "査定画面と結果", "Window and results"))
                    .child(Self::price_window_size_controls(model, cx))
                    .child(Self::price_window_height_controls(model, cx))
                    .child(Self::seller_name_control(model, cx))
                    .child(Self::initial_pin_control(model, cx)),
            )
    }

    fn window_position_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "ウィンドウを開く位置", "Window placement"),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "メイン画面と査定画面に適用",
                    "Applies to the main and Price Check windows",
                ),
            )),
            div().flex().flex_wrap().gap_2().children(
                [
                    (
                        OverlayPositionMode::Remembered,
                        "position-remembered",
                        tr(locale, "前回の位置", "Last position"),
                    ),
                    (
                        OverlayPositionMode::NearCursor,
                        "position-cursor",
                        tr(locale, "カーソル付近", "Near cursor"),
                    ),
                ]
                .map(|(mode, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.position_mode = mode;
                    })
                    .highlight_selected(model.settings.position_mode == mode)
                }),
            ),
        )
    }

    fn reset_position_control(locale: Locale, cx: &Context<Self>) -> Div {
        setting_row(
            tr(locale, "メイン画面の位置", "Main window position"),
            None,
            Button::new("reset-position")
                .label(tr(locale, "中央に戻す", "Center on primary monitor"))
                .small()
                .on_click(cx.listener(|overlay, _, _, _| {
                    drop(
                        overlay
                            .commands
                            .unbounded_send(Command::ResetOverlayPosition),
                    );
                })),
        )
    }

    fn minimize_behavior_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "最小化したとき", "When minimized"),
            None,
            div().flex().flex_wrap().items_center().gap_2().children(
                [
                    (
                        MinimizeBehavior::Taskbar,
                        "minimize-taskbar",
                        tr(locale, "タスクバーに残す", "Keep on taskbar"),
                    ),
                    (
                        MinimizeBehavior::Tray,
                        "minimize-tray",
                        tr(locale, "タスクトレイに格納", "Minimize to system tray"),
                    ),
                ]
                .map(|(behavior, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.minimize_behavior = behavior;
                    })
                    .highlight_selected(model.settings.minimize_behavior == behavior)
                }),
            ),
        )
    }

    fn window_size_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let settings = &model.settings;
        setting_row(
            tr(locale, "メイン画面のサイズ", "Main window size"),
            None,
            div().flex().flex_wrap().items_center().gap_2().children(
                [
                    (
                        WindowSizePreset::Compact,
                        "window-compact",
                        tr(locale, "コンパクト", "Compact"),
                    ),
                    (
                        WindowSizePreset::Standard,
                        "window-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        WindowSizePreset::Wide,
                        "window-wide",
                        tr(locale, "ワイド", "Wide"),
                    ),
                ]
                .map(|(preset, id, name)| {
                    let (width, height) = preset.dimensions();
                    Button::new(id)
                        .small()
                        .label(format!("{name} ({width}×{height})"))
                        .highlight_selected(settings.window_size.unwrap_or_default() == preset)
                        .disabled(self.native.is_none())
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            let Some(native) = overlay.native else { return };
                            let model = overlay.model.clone();
                            cx.spawn(async move |overlay, cx| {
                                if overlay.upgrade().is_some() {
                                    resize_overlay(&model, native, preset, cx);
                                }
                            })
                            .detach();
                        }))
                }),
            ),
        )
    }

    fn price_window_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "査定画面の幅", "Price Check window width"),
            None,
            div().flex().flex_wrap().items_center().gap_2().children(
                [
                    (
                        PriceWindowSizePreset::Compact,
                        "price-window-compact",
                        tr(locale, "小", "Compact"),
                    ),
                    (
                        PriceWindowSizePreset::Standard,
                        "price-window-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        PriceWindowSizePreset::Wide,
                        "price-window-wide",
                        tr(locale, "大", "Wide"),
                    ),
                ]
                .map(|(preset, id, name)| {
                    let (width, _) = preset.dimensions(PriceWindowHeight::Standard);
                    Self::model_button(cx, id, format!("{name} ({width})"), move |model| {
                        model.settings.price_window_size = Some(preset);
                    })
                    .highlight_selected(
                        model.settings.price_window_size.unwrap_or_default() == preset,
                    )
                }),
            ),
        )
    }

    fn price_window_height_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "査定画面の高さ", "Price Check window height"),
            None,
            div().flex().flex_wrap().items_center().gap_2().children(
                [
                    (
                        PriceWindowHeight::Standard,
                        "price-window-height-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        PriceWindowHeight::Tall,
                        "price-window-height-tall",
                        tr(locale, "高め", "Tall"),
                    ),
                    (
                        PriceWindowHeight::Taller,
                        "price-window-height-taller",
                        tr(locale, "さらに高め", "Taller"),
                    ),
                ]
                .map(|(height, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.price_window_height = height;
                    })
                    .highlight_selected(model.settings.price_window_height == height)
                }),
            ),
        )
    }

    fn appraisal_search_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "取り込みと検索条件", "Item capture and search"))
            .child(setting_row(
                tr(locale, "アイテム情報のコピー方法", "Item copy method"),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "査定キーを押したときのコピー操作です。",
                        "Controls how the appraisal hotkeys copy item details.",
                    ),
                )),
                div().flex().flex_wrap().gap_2().children(
                    [
                        (
                            CopyMode::AdvancedWithFallback,
                            "copy-advanced",
                            tr(locale, "Ctrl+Alt+C 優先", "Prefer Ctrl+Alt+C"),
                        ),
                        (CopyMode::Normal, "copy-normal", "Ctrl+C"),
                        (
                            CopyMode::ManualOnly,
                            "copy-manual",
                            tr(locale, "手動コピー", "Copy manually"),
                        ),
                    ]
                    .map(|(mode, id, label)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.settings.copy_mode = mode;
                        })
                        .highlight_selected(model.settings.copy_mode == mode)
                    }),
                ),
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "レア・マジックの主要 Mod を条件に追加",
                    "Preselect key mods for rare and magic items",
                ),
                None,
                Switch::new("auto-select-key-mods")
                    .small()
                    .checked(model.settings.auto_select_key_mods)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_select_key_mods = *enabled;
                        });
                    })),
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "査定キーで自動検索",
                    "Search automatically on appraisal hotkey",
                ),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "オフにすると条件を確認してから検索できます。",
                        "Turn off to review the filters before searching.",
                    ),
                )),
                Switch::new("auto-search")
                    .small()
                    .checked(model.settings.auto_search_on_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_search_on_hotkey = *enabled;
                        });
                    })),
            ))
            .child(
                div().pl_3().child(setting_toggle(
                    tr(
                        locale,
                        "レア・マジックも自動検索",
                        "Include rare and magic items in automatic searches",
                    ),
                    None,
                    Switch::new("auto-search-rare")
                        .small()
                        .checked(model.settings.auto_search_rare_on_hotkey)
                        .disabled(!model.settings.auto_search_on_hotkey)
                        .on_change(cx.listener(|overlay, enabled, _, cx| {
                            overlay.update_model(cx, |model| {
                                model.settings.auto_search_rare_on_hotkey = *enabled;
                            });
                        })),
                )),
            )
    }

    fn seller_name_control(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_toggle(
            tr(locale, "出品者名を伏せる", "Mask seller names"),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "価格一覧で ****#1234 の形式で表示します。",
                    "Shows names as ****#1234 in price listings.",
                ),
            )),
            Switch::new("hide-seller-names")
                .small()
                .checked(model.settings.hide_seller_names)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.update_model(cx, |model| model.settings.hide_seller_names = *enabled);
                })),
        )
    }

    fn initial_pin_control(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_toggle(
            tr(
                locale,
                "メニューや起動オプションから開く査定をピン留めしない",
                "Open Price Check unpinned from menus or startup",
            ),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "別のウィンドウに切り替えると査定画面を閉じます。",
                    "Price Check closes when you switch to another window.",
                ),
            )),
            Switch::new("auto-hide")
                .small()
                .checked(model.settings.auto_hide_on_blur)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.update_model(cx, |model| model.settings.auto_hide_on_blur = *enabled);
                })),
        )
    }

    fn language_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "表示言語", "Display language"),
            None,
            div().flex().flex_wrap().gap_2().children(
                [(Locale::Ja, "JA", "日本語"), (Locale::En, "EN", "English")].map(
                    |(choice, id, label)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.select_locale(choice);
                        })
                        .highlight_selected(locale == choice)
                    },
                ),
            ),
        )
    }

    fn theme_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "配色テーマ", "Color theme"))
            .child(Self::theme_cards(model, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("reload-themes")
                            .label(tr(locale, "テーマ再読込", "Reload themes"))
                            .small()
                            .disabled(model.data_dir.is_none())
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.update_model(cx, |model| {
                                    model.reload_themes();
                                    model.status =
                                        Message::new("テーマを再読込しました", "Themes reloaded");
                                });
                            })),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "write-theme",
                            tr(
                                locale,
                                "カスタムテーマのひな形を作成",
                                "Create custom theme template",
                            ),
                            |model| {
                                if let Some(directory) = &model.data_dir {
                                    model.status = match theme::write_template(directory) {
                                        Ok(()) => {
                                            model.reload_themes();
                                            Message::new(
                                                "themes/custom-example.json を作成しました",
                                                "Created themes/custom-example.json",
                                            )
                                        }
                                        Err(error)
                                            if error.kind()
                                                == std::io::ErrorKind::AlreadyExists =>
                                        {
                                            Message::new(
                                                "themes/custom-example.json は作成済みです",
                                                "themes/custom-example.json already exists",
                                            )
                                        }
                                        Err(error) => Message::new(
                                            format!("テンプレートを書き出せませんでした · {error}"),
                                            format!("Could not write theme template · {error}"),
                                        ),
                                    };
                                }
                            },
                        )
                        .disabled(model.data_dir.is_none()),
                    ),
            )
    }

    fn font_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let size = model.resolved_font_size();
        let size_button = |id, label, value| {
            Self::model_button(cx, id, label, move |model| model.select_font_size(value))
        };
        setting_row(
            tr(locale, "文字サイズ", "Font size"),
            Some(setting_hint(cx, format!("{size}px"))),
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    [
                        ("font-small", "小", "Small", 14),
                        ("font-normal", "標準", "Normal", 16),
                        ("font-large", "大", "Large", 18),
                        ("font-extra-large", "特大", "Extra large", 20),
                    ]
                    .into_iter()
                    .map(|(id, ja, en, value)| {
                        size_button(id, tr(locale, ja, en), Some(value))
                            .highlight_selected(size == value)
                    }),
                )
                .child(
                    size_button("font-decrease", "−", Some(size - 1))
                        .disabled(size == theme::MIN_FONT_SIZE),
                )
                .child(
                    size_button("font-increase", "+", Some(size + 1))
                        .disabled(size == theme::MAX_FONT_SIZE),
                )
                .child(
                    size_button(
                        "font-size-reset",
                        tr(locale, "既定に戻す", "Restore default"),
                        None,
                    )
                    .disabled(model.settings.font_size.is_none()),
                ),
        )
    }

    fn font_family_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        const QUICK_FONTS: [&str; 7] = [
            theme::DEFAULT_FONT_FAMILY,
            "Meiryo UI",
            "Meiryo",
            "BIZ UDPGothic",
            "MS UI Gothic",
            "Noto Sans JP",
            "Segoe UI",
        ];
        let locale = model.locale;
        let resolved = model.resolved_font_family();
        let query = self.value(Field::FontFamily).trim().to_lowercase();
        let composing = self.is_composing(Field::FontFamily);
        let choose = |prefix, family: &str| {
            let id = SharedString::from(format!("{prefix}-{family}"));
            let label = SharedString::from(family.to_owned());
            let value = family.to_owned();
            Self::model_button(cx, id, label, move |model| {
                model.select_font_family(Some(value.clone()));
            })
            .highlight_selected(resolved == family)
        };
        let reset =
            |id, label| Self::model_button(cx, id, label, |model| model.select_font_family(None));
        setting_group(format!(
            "{} · {resolved}",
            tr(locale, "フォント", "Font family")
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(
                    reset("font-default", tr(locale, "既定", "Default"))
                        .highlight_selected(model.settings.font_family.is_none()),
                )
                .children(QUICK_FONTS.into_iter().filter_map(|family| {
                    let family = if model.available_fonts().is_empty() {
                        family
                    } else {
                        model.installed_font_family(family)?
                    };
                    Some(choose("font-quick", family))
                })),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div().flex_1().min_w_32().child(
                        Input::new(self.input(Field::FontFamily))
                            .small()
                            .aria_label(tr(locale, "フォント名", "Font family")),
                    ),
                )
                .child(
                    Button::new("font-apply")
                        .label(tr(locale, "適用", "Apply"))
                        .small()
                        .disabled(query.is_empty() || composing)
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            if !overlay.is_composing(Field::FontFamily) {
                                let family = overlay.value(Field::FontFamily).trim();
                                if !family.is_empty() {
                                    overlay.update_model(cx, |model| {
                                        model.select_font_family(Some(family.to_owned()));
                                    });
                                }
                            }
                        })),
                )
                .child(
                    reset(
                        "font-family-reset",
                        tr(locale, "既定に戻す", "Restore default"),
                    )
                    .disabled(model.settings.font_family.is_none()),
                ),
        )
        .when(!query.is_empty() && !composing, |panel| {
            panel.child(
                div().flex().flex_wrap().gap_1().children(
                    model
                        .available_fonts()
                        .iter()
                        .filter(|family| family.to_lowercase().contains(&query))
                        .take(12)
                        .map(|family| choose("font-match", family)),
                ),
            )
        })
    }

    fn theme_cards(model: &Model, cx: &Context<Self>) -> Div {
        let selected = model.selected_theme_id();
        let palette = cx.theme();

        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(model.themes.choices.iter().map(|choice| {
                let active = selected == choice.id;
                let id = choice.id.clone();
                Button::new(SharedString::from(format!("theme-{id}")))
                    .ghost()
                    .highlight_selected(active)
                    .accessibility_label(choice.name.clone())
                    .h_auto()
                    .min_w(px(160.))
                    .border_1()
                    .border_color(if active {
                        palette.button_primary
                    } else {
                        palette.border
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_1()
                            .py_1()
                            .child(div().font_semibold().child(choice.name.clone()))
                            .child(
                                div().flex().gap_1().children(
                                    [
                                        choice.palette.canvas,
                                        choice.palette.panel,
                                        choice.palette.surface,
                                        choice.palette.text,
                                        choice.palette.accent,
                                        choice.palette.success,
                                    ]
                                    .map(|color| {
                                        div()
                                            .size(px(12.))
                                            .rounded_sm()
                                            .border_1()
                                            .border_color(palette.input)
                                            .bg(rgb(color))
                                    }),
                                ),
                            ),
                    )
                    .on_click(cx.listener(move |overlay, _, _, cx| {
                        overlay.update_model(cx, |model| model.select_theme(&id));
                    }))
            }))
    }

    fn data_settings(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let selected = model.selected_theme_id();
        let palette = cx.theme();
        let warnings = model
            .settings_save_warning
            .iter()
            .chain(&model.themes.warnings)
            .chain(&model.warnings);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_row(
                tr(locale, "公式日英辞書", "Official bilingual dictionary"),
                Some(setting_hint(cx, game_label(model.market.game))),
                Self::dictionary_sync(model, "sync-catalog", cx),
            ))
            .children(model.data_dir.as_ref().map(|path| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .child(tr(locale, "データ保存先", "Data directory")),
                    )
                    .child(setting_hint(cx, path.display().to_string()))
            }))
            .when(selected != model.settings.theme_id, |panel| {
                panel.child(div().text_color(palette.warning).child(format!(
                    "{} · {}",
                    tr(locale, "テーマが見つかりません", "Theme unavailable"),
                    model.settings.theme_id
                )))
            })
            .children(model.unavailable_font_family().map(|family| {
                div().text_color(palette.warning).child(format!(
                    "{} · {family}",
                    tr(locale, "フォントが見つかりません", "Font unavailable"),
                ))
            }))
            .children(
                model
                    .settings_warning
                    .as_ref()
                    .map(|detail| Self::settings_recovery(locale, detail, cx)),
            )
            .children(
                warnings.map(|warning| div().text_color(palette.warning).child(warning.clone())),
            )
    }

    fn settings_recovery(locale: Locale, detail: &str, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(div().text_color(cx.theme().warning).child(tr(
                locale,
                "設定を読み込めなかったため、保存を一時停止しています。",
                "Saving is paused because settings could not be loaded.",
            )))
            .child(setting_hint(cx, detail.to_owned()))
            .child(setting_hint(
                cx,
                tr(
                    locale,
                    "設定ファイルを復元して再起動するか、下のボタンで元のファイルを退避して保存を再開できます。",
                    "Restore the settings file and restart Faustx, or back up the original and resume saving below.",
                ),
            ))
            .child(Self::model_button(
                cx,
                "resume-settings-saving",
                tr(locale, "既定値で保存を再開", "Resume saving with defaults"),
                Model::resume_settings_saving,
            ))
    }

    fn system_info(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let count = model.local.saved.all_bookmarks().count();
        div().flex().flex_col().items_start().gap_1().children(
            [
                (
                    tr(locale, "保存トレード", "Saved trades"),
                    count.to_string(),
                ),
                (
                    tr(locale, "待機時メモリ", "Idle memory"),
                    localized_memory(self.info.idle_memory, locale),
                ),
                (
                    tr(locale, "表示時メモリ", "Visible memory"),
                    localized_memory(self.visible_memory, locale),
                ),
            ]
            .map(|(label, value)| {
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().w(px(148.)).flex_shrink_0().child(label))
                    .child(setting_hint(cx, value))
            }),
        )
    }
}
