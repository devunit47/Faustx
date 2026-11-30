use faustx_data::Locale;
use faustx_win32::{ChatShortcutIssue, Command, CopyMode, validate_chat_hotkey_spec};
use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled, Window,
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
    titled_card, tr,
};
use crate::{
    desktop::resize_overlay,
    model::{Message, Model, valid_chat_template},
    settings::{
        ChatMode, ChatShortcut, MinimizeBehavior, OverlayPositionMode, PriceWindowSizePreset,
        ToastCorner, WindowSizePreset,
    },
    theme,
};

mod sound;
pub(super) use sound::SoundControls;

impl Overlay {
    pub(super) fn settings_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let card = |ja, en, body| titled_card(palette, tr(locale, ja, en), body);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(card("言語", "Language", Self::language_controls(model, cx)))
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
                "査定と表示",
                "Appraisal and display",
                self.appraisal_controls(model, cx),
            ))
            .child(card(
                "通知と音声",
                "Notifications and sound",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Self::toast_controls(model, cx))
                    .child(Self::sound_switches(model, cx))
                    .children(
                        self.sound_controls
                            .as_ref()
                            .map(|controls| controls.render(model, self.native.is_some(), cx)),
                    ),
            ))
            .child(card(
                "外観・テーマ",
                "Appearance & themes",
                Self::theme_controls(model, cx)
                    .child(Self::font_size_controls(model, cx))
                    .child(self.font_family_controls(model, cx))
                    .child(div().text_base().child("日本語 English 123,456")),
            ))
            .child(card(
                "データ・辞書",
                "Data & dictionary",
                Self::data_settings(model, cx),
            ))
            .child(card(
                "危険 Mod",
                "Dangerous mods",
                Self::danger_mod_controls(model, cx),
            ))
            .children(Self::update_controls(model, cx).map(|body| card("更新", "Updates", body)))
            .child(card(
                "システム情報",
                "System information",
                self.system_info(model, cx),
            ))
    }

    fn update_controls(model: &Model, cx: &Context<Self>) -> Option<Div> {
        model.settings.updates.release_repository()?;
        let locale = model.locale;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    Switch::new("updates-on-startup")
                        .small()
                        .label(tr(
                            locale,
                            "起動時に更新を確認",
                            "Check for updates at startup",
                        ))
                        .checked(model.settings.updates.check_on_startup)
                        .on_change(cx.listener(|overlay, checked, _, cx| {
                            overlay.update_model(cx, |model| {
                                model.settings.updates.check_on_startup = *checked;
                            });
                        })),
                )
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
                        .map(|status| hint(cx, status.text(locale).to_owned())),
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
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children([Poe1, Poe2].map(|game| {
                let entries = model.settings.danger_mods.for_game(game);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().child(game_label(game)))
                    .when(entries.is_empty(), |group| {
                        group.child(hint(cx, tr(locale, "登録なし", "No entries")))
                    })
                    .children(entries.iter().enumerate().map(|(index, entry)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(entry.label.clone()))
                            .child(
                                Button::new((game_label(game), index))
                                    .small()
                                    .secondary()
                                    .label(tr(locale, "削除", "Remove"))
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
            .child(div().flex().gap_2().children([
                (ChatMode::Direct, tr(locale, "直接送信", "Send directly")),
                (ChatMode::CopyOnly, tr(locale, "コピーのみ", "Copy only")),
            ].into_iter().enumerate().map(|(index, (mode, label))| {
                Self::model_button(cx, ("chat-mode", index), label, move |model| {
                    model.settings.chat_mode = mode;
                }).highlight_selected(model.settings.chat_mode == mode)
            })))
            .child(div().font_semibold().child(tr(locale, "チャットコマンドのホットキー", "Chat command hotkeys")))
            .child(hint(cx, tr(locale,
                "PoE が前面のときだけ反応します。{last_whisper} は直近の取引ウィスパー、{last_incoming} は直近の全ウィスパーの受信相手です。",
                "Active only while PoE is focused. {last_whisper} is the last incoming trade whisper sender. {last_incoming} is the last incoming whisper sender.")))
            .children(model.settings.chat_shortcuts.iter().enumerate().map(|(index, shortcut)| {
                Self::chat_shortcut_row(index, shortcut, model, cx)
            }))
            .child(self.chat_shortcut_editor(locale, cx))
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
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} · {} · {}",
                        shortcut.name,
                        shortcut.command,
                        shortcut.hotkey.as_deref().unwrap_or(tr(
                            locale,
                            "未割り当て",
                            "Unassigned"
                        ))
                    )))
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
            .children(warning.map(|warning| hint(cx, warning)))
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
        div()
            .flex()
            .flex_col()
            .gap_1()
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
                            .child(hint(cx, label))
                            .child(Input::new(self.input(field)).small().aria_label(label))
                    }),
                ),
            )
            .children(key.as_ref().err().map(|error| {
                hint(
                    cx,
                    format!(
                        "{} · {error}",
                        tr(locale, "無効なホットキー", "Invalid hotkey")
                    ),
                )
            }))
            .when(!command.is_empty() && !valid_command, |editor| {
                editor.child(hint(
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
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        Switch::new("toast-notifications")
                            .small()
                            .label(tr(locale, "ミニ通知バー", "Mini notification bar"))
                            .checked(model.settings.toast_notifications)
                            .on_change(cx.listener(|overlay, enabled, _, cx| {
                                overlay.update_model(cx, |model| {
                                    model.set_toast_notifications(*enabled);
                                });
                            })),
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
            .child(
                Switch::new("offer-copied-trade-urls")
                    .small()
                    .label(tr(
                        locale,
                        "公式 Trade URL をコピーしたら保存を提案する",
                        "Offer to save copied official Trade URLs",
                    ))
                    .checked(model.settings.offer_copied_trade_urls)
                    .disabled(!model.settings.toast_notifications)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.set_offer_copied_trade_urls(*enabled));
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(hint(cx, tr(locale, "表示位置", "Position")))
                    .children(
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
            )
    }

    fn sound_switches(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Switch::new("live-alert-sound")
                    .small()
                    .label(tr(locale, "ライブサーチ通知音", "Live search sound"))
                    .checked(model.settings.live_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.settings.live_alert_sound = *enabled);
                    })),
            )
            .child(
                Switch::new("whisper-alert-sound")
                    .small()
                    .label(tr(locale, "ウィスパー通知音", "Whisper sound"))
                    .checked(model.settings.whisper_alert_sound)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.whisper_alert_sound = *enabled;
                        });
                    })),
            )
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
            .children(
                model
                    .hotkey_status
                    .as_ref()
                    .map(|message| hint(cx, message.text(locale).to_owned())),
            )
    }

    fn hotkey_field(
        &self,
        field: Field,
        active: Option<&str>,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Div {
        let (label, command): (_, fn(Option<String>) -> Command) = if matches!(field, Field::Hotkey)
        {
            (
                tr(locale, "ピン留め起動キー", "Pinned launch hotkey"),
                Command::SetHotkey,
            )
        } else {
            (
                tr(locale, "ピン留めなし起動キー", "Unpinned launch hotkey"),
                Command::SetUnpinnedHotkey,
            )
        };
        let draft = self.value(field).trim();
        let unchanged = active == Some(draft);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(hint(
                cx,
                format!(
                    "{label} · {}",
                    active.unwrap_or(tr(locale, "未登録", "Unregistered"))
                ),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(200.))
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
                            .label(tr(locale, "既定に戻す", "Restore default"))
                            .on_click(cx.listener(move |overlay, _, _, _| {
                                drop(overlay.commands.unbounded_send(command(None)));
                            })),
                    ),
            )
            .child(div().flex().flex_wrap().gap_1().children(
                ["Alt+D", "Ctrl+Alt+D", "Ctrl+D", "Ctrl+Alt+Space"].map(|spec| {
                    Button::new((spec, field as usize))
                        .small()
                        .label(spec)
                        .highlight_selected(active == Some(spec))
                        .on_click(cx.listener(move |overlay, _, _, _| {
                            drop(overlay.commands.unbounded_send(command(Some(spec.into()))));
                        }))
                }),
            ))
    }

    fn appraisal_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let settings = &model.settings;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::appraisal_switches(model, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(hint(cx, tr(locale, "コピー方式", "Copy mode")))
                    .children(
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
                                tr(locale, "手動のみ", "Manual only"),
                            ),
                        ]
                        .map(|(mode, id, label)| {
                            Self::model_button(cx, id, label, move |model| {
                                model.settings.copy_mode = mode;
                            })
                            .highlight_selected(settings.copy_mode == mode)
                        }),
                    ),
            )
            .child(self.window_size_controls(model, cx))
            .child(Self::price_window_size_controls(model, cx))
            .child(Self::minimize_behavior_controls(model, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(hint(cx, tr(locale, "表示位置", "Position")))
                    .children(
                        [
                            (
                                OverlayPositionMode::Remembered,
                                "position-remembered",
                                tr(locale, "位置記憶", "Remember position"),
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
                            .highlight_selected(settings.position_mode == mode)
                        }),
                    ),
            )
    }

    fn minimize_behavior_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(hint(cx, tr(locale, "最小化時の動作", "Minimize behavior")))
            .children(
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
            )
    }

    fn window_size_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let settings = &model.settings;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(hint(
                cx,
                tr(locale, "メイン画面のサイズ", "Main window size"),
            ))
            .children(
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
            )
    }

    fn price_window_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(hint(
                cx,
                tr(locale, "査定画面のサイズ", "Price Check window size"),
            ))
            .children(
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
                    let (width, height) = preset.dimensions();
                    Self::model_button(cx, id, format!("{name} ({width}×{height})"), move |model| {
                        model.settings.price_window_size = Some(preset);
                    })
                    .highlight_selected(model.price_window_size() == preset)
                }),
            )
    }

    fn appraisal_switches(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                Switch::new("hide-seller-names")
                    .small()
                    .label(tr(
                        locale,
                        "価格一覧で出品者名を隠す（****#1234）",
                        "Hide seller names in price listings (****#1234)",
                    ))
                    .checked(model.settings.hide_seller_names)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.settings.hide_seller_names = *enabled);
                    })),
            )
            .child(
                Switch::new("poe-only")
                    .small()
                    .label(tr(locale, "PoE アクティブ時のみ", "Only in PoE"))
                    .checked(model.settings.poe_only_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| model.settings.poe_only_hotkey = *enabled);
                        drop(
                            overlay
                                .commands
                                .unbounded_send(Command::SetPoeOnly(*enabled)),
                        );
                    })),
            )
            .child(
                Switch::new("auto-search")
                    .small()
                    .label(tr(locale, "ホットキーで自動検索", "Search on hotkey"))
                    .checked(model.settings.auto_search_on_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_search_on_hotkey = *enabled;
                        });
                    })),
            )
            .child(
                Switch::new("auto-select-key-mods")
                    .small()
                    .label(tr(
                        locale,
                        "レア・マジックの主要 Mod を自動選択",
                        "Auto-select key mods for rare & magic",
                    ))
                    .checked(model.settings.auto_select_key_mods)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_select_key_mods = *enabled;
                        });
                    })),
            )
            .child(
                Switch::new("auto-search-rare")
                    .small()
                    .label(tr(
                        locale,
                        "レア・マジックも自動検索",
                        "Auto-search rare & magic on hotkey",
                    ))
                    .checked(model.settings.auto_search_rare_on_hotkey)
                    .disabled(!model.settings.auto_search_on_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_search_rare_on_hotkey = *enabled;
                        });
                    })),
            )
            .child(
                Switch::new("auto-hide")
                    .small()
                    .label(tr(
                        locale,
                        "ホットキー以外ではピン留めなしで査定を開く",
                        "Open Price Check unpinned from menus or startup",
                    ))
                    .checked(model.settings.auto_hide_on_blur)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay
                            .update_model(cx, |model| model.settings.auto_hide_on_blur = *enabled);
                    })),
            )
    }

    fn language_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div().flex().flex_col().items_start().gap_2().child(
            div().flex().flex_wrap().gap_2().children(
                [(Locale::Ja, "JA"), (Locale::En, "EN")].map(|(choice, label)| {
                    Self::model_button(cx, label, label, move |model| {
                        model.select_locale(choice);
                    })
                    .highlight_selected(locale == choice)
                }),
            ),
        )
    }

    fn theme_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_2()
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
                            tr(locale, "テンプレート書き出し", "Write template"),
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
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(format!(
                "{} · {size}px",
                tr(locale, "文字サイズ", "Font size")
            ))
            .child(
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
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(format!("{} · {resolved}", tr(locale, "フォント", "Font")))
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
        let synced = model.catalog_synced_at(model.market.game);
        let sync_status: String = match synced {
            Some(synced) => {
                let days = crate::worker::now()
                    .unwrap_or(synced)
                    .saturating_sub(synced)
                    / crate::settings::SECONDS_PER_DAY;
                match (locale, days) {
                    (Locale::Ja, 0) => "最終更新: 今日".into(),
                    (Locale::En, 0) => "Last synced: Today".into(),
                    (Locale::Ja, _) => format!("最終更新: {days}日前"),
                    (Locale::En, _) => format!("Last synced: {days}d ago"),
                }
            }
            None => tr(locale, "未同期", "Not synced").into(),
        };
        let selected = model.selected_theme_id();
        let palette = cx.theme();
        let warnings = model
            .settings_warning
            .iter()
            .chain(&model.settings_save_warning)
            .chain(&model.themes.warnings)
            .chain(&model.warnings);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(
                Self::model_button(
                    cx,
                    "sync-catalog",
                    tr(locale, "公式日英辞書を同期", "Sync official dictionary"),
                    |model| model.sync_catalog(model.market.game),
                )
                .disabled(!model.can_sync_catalog(model.market.game)),
            )
            .child(hint(cx, sync_status))
            .when(model.catalog_syncing(model.market.game), |panel| {
                panel.child(hint(
                    cx,
                    tr(locale, "公式辞書を同期中…", "Syncing official dictionary…"),
                ))
            })
            .children(model.data_dir.as_ref().map(|path| {
                hint(
                    cx,
                    format!(
                        "{}  {}",
                        tr(locale, "データ保存先", "Data directory"),
                        path.display()
                    ),
                )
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
                warnings.map(|warning| div().text_color(palette.warning).child(warning.clone())),
            )
    }

    fn system_info(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let count: usize = model
            .local
            .saved
            .folders
            .iter()
            .map(|folder| folder.bookmarks.len())
            .sum();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .children(
                [
                    (
                        tr(locale, "直前検出ゲーム", "Last detected game"),
                        self.info
                            .game
                            .map_or(tr(locale, "未検出", "None detected"), game_label)
                            .to_owned(),
                    ),
                    (
                        tr(locale, "保存トレード", "Saved trades"),
                        count.to_string(),
                    ),
                    (
                        tr(locale, "待機時", "Idle"),
                        localized_memory(self.info.idle_memory, locale),
                    ),
                    (
                        tr(locale, "表示時", "Visible"),
                        localized_memory(self.visible_memory, locale),
                    ),
                ]
                .map(|(label, value)| {
                    div()
                        .flex()
                        .gap_2()
                        .child(hint(cx, label).w(px(134.)).flex_shrink_0())
                        .child(value)
                }),
            )
            .child(
                Button::new("reset-position")
                    .label(tr(locale, "位置をリセット", "Reset window position"))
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
}
