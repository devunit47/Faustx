use faustx_data::Locale;
use faustx_win32::Command;
use gpui_kit::{
    Anchor, Context, Div, IntoElement, ParentElement, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
        switch::Switch,
    },
    div,
    prelude::FluentBuilder,
    px,
};

use super::{Model, Overlay, setting_hint, setting_row, setting_toggle, tr};
use crate::overlay::Field;

impl Overlay {
    pub(super) fn hotkey_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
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
                    "PoE が前面のときだけ価格チェックキーを有効にする",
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
                tr(
                    locale,
                    "価格チェックをピン留めで開く",
                    "Open Price Check pinned",
                ),
                Command::SetHotkey,
            ),
            Field::UnpinnedHotkey => (
                tr(
                    locale,
                    "価格チェックをピン留めなしで開く",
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
        setting_row(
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
                .gap_1()
                .child(
                    div()
                        .w(px(132.))
                        .max_w_full()
                        .child(Input::new(self.input(field)).small().aria_label(label)),
                )
                .when(!main_window, |row| {
                    row.child(Self::hotkey_presets(field, active, locale, command, cx))
                })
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
                            tr(locale, "既定", "Default")
                        })
                        .tooltip(if main_window {
                            tr(locale, "ホットキーを解除", "Unassign hotkey")
                        } else {
                            tr(
                                locale,
                                "既定のホットキーに戻す",
                                "Restore the default hotkey",
                            )
                        })
                        .on_click(cx.listener(move |overlay, _, _, _| {
                            drop(overlay.commands.unbounded_send(command(None)));
                        })),
                ),
        )
    }

    fn hotkey_presets(
        field: Field,
        active: Option<&str>,
        locale: Locale,
        command: fn(Option<String>) -> Command,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let active = active.map(str::to_owned);
        let overlay = cx.weak_entity();
        Button::new(("hotkey-presets", field as usize))
            .small()
            .ghost()
            .label(tr(locale, "候補", "Presets"))
            .dropdown_caret(true)
            .tooltip(tr(
                locale,
                "定番のホットキーを適用",
                "Apply a common hotkey",
            ))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ["Alt+D", "Ctrl+Alt+D", "Ctrl+D", "Ctrl+Alt+Space"]
                    .into_iter()
                    .fold(menu, |menu, spec| {
                        let overlay = overlay.clone();
                        menu.item(
                            PopupMenuItem::new(spec)
                                .checked(active.as_deref() == Some(spec))
                                .on_click(move |_, _, cx| {
                                    drop(overlay.update(cx, |overlay, _| {
                                        drop(
                                            overlay
                                                .commands
                                                .unbounded_send(command(Some(spec.into()))),
                                        );
                                    }));
                                }),
                        )
                    })
            })
    }
}
