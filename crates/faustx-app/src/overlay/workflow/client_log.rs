use std::{
    env,
    path::{Path, PathBuf},
};

use faustx_core::{GameVersion, Locale};
use futures::channel::oneshot::Canceled;
use gpui_kit::{
    Context, Div, ParentElement, PathPromptOptions, SharedString, Styled,
    assets::IconName,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::action_row;
use crate::{
    model::{Message, Model},
    overlay::{
        Field, Overlay, SelectionButton, active_palette, command_card, game_label, heading, hint,
        pill_badge, preview, section_body, section_header, tr,
    },
    theme::{Palette, readable_text},
};

pub(in crate::overlay) struct ClientLogCandidate {
    pub(super) game: GameVersion,
    pub(super) source: &'static str,
    pub(super) path: PathBuf,
}

pub(in crate::overlay) fn client_log_candidates() -> Vec<ClientLogCandidate> {
    existing_client_logs(
        ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from),
    )
}

pub(super) fn existing_client_logs(
    roots: impl IntoIterator<Item = PathBuf>,
) -> Vec<ClientLogCandidate> {
    let mut candidates: Vec<ClientLogCandidate> = Vec::new();
    for root in roots.into_iter().filter(|path| path.is_absolute()) {
        for (source, install) in [
            ("Steam", r"Steam\steamapps\common"),
            ("Standalone", "Grinding Gear Games"),
        ] {
            for (game, folder) in [
                (GameVersion::Poe1, "Path of Exile"),
                (GameVersion::Poe2, "Path of Exile 2"),
            ] {
                let path = root.join(install).join(folder).join(r"logs\Client.txt");
                if !candidates.iter().any(|candidate| candidate.path == path) && path.is_file() {
                    candidates.push(ClientLogCandidate { game, source, path });
                }
            }
        }
    }
    candidates
}

impl Overlay {
    pub(super) fn whisper_monitor(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let active = model.workflow.monitoring_log;
        let path_locked = model.workflow.log_path_locked();
        let palette = active_palette(model);
        let path = Field::ClientLogPath;
        let label = tr(
            locale,
            "ログファイルの場所（Client.txt）",
            "Client.txt file path",
        );
        let unset = client_log_unset(active, self.value(path));
        let (status, color) = client_log_status(active, unset, locale, palette);
        let status_badge = pill_badge(status, color, palette);
        let toggle = Button::new("toggle-log-path")
            .small()
            .ghost()
            .label(if self.collapsible.whisper_path_expanded {
                tr(locale, "折りたたむ ▴", "Collapse ▴")
            } else {
                tr(locale, "パス設定 ▾", "Path settings ▾")
            })
            .on_click(cx.listener(|overlay, _, window, cx| {
                overlay.focus_overlay(window, cx);
                overlay.collapsible.whisper_path_expanded =
                    !overlay.collapsible.whisper_path_expanded;
                cx.notify();
            }));
        let actions = self.whisper_monitor_actions(model, cx);
        let mut card = command_card(palette);
        let body = if active && !self.collapsible.whisper_path_expanded {
            section_body().child(
                action_row()
                    .child(status_badge)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(90.))
                            .text_xs()
                            .truncate()
                            .text_color(rgb(readable_text(palette.secondary, palette.panel)))
                            .child(self.client_log_summary(&model.workflow.log_path, locale)),
                    )
                    .child(toggle)
                    .child(actions),
            )
        } else {
            let chips = self.client_log_chips(path_locked, locale, cx);
            card = card.child(
                section_header(palette)
                    .child(heading(tr(
                        locale,
                        "ゲームログの監視",
                        "Game log monitoring",
                    )))
                    .child(status_badge)
                    .children(active.then(|| div().ml_auto().child(toggle))),
            );
            section_body()
                .child(hint(cx, label).text_xs())
                .child(
                    action_row()
                        .child(
                            div().flex_1().min_w(px(120.)).child(
                                Input::new(self.input(path))
                                    .small()
                                    .aria_label(label)
                                    .disabled(path_locked),
                            ),
                        )
                        .child(
                            self.browse_client_log_button(model, cx)
                                .when(unset, ButtonVariants::primary),
                        )
                        .child(actions),
                )
                .children(unset.then(|| hint(cx, client_log_setup_hint(locale, chips.is_some()))))
                .children(chips)
        };
        card.child(
            body.children(
                model
                    .workflow
                    .log_error
                    .as_ref()
                    .map(|message| hint(cx, message.text(locale).to_owned())),
            ),
        )
    }

    fn browse_client_log_button(&self, model: &Model, cx: &Context<Self>) -> Button {
        Button::new("browse-client-log")
            .small()
            .icon(IconName::FolderOpen)
            .label(tr(model.locale, "参照", "Browse"))
            .disabled(model.workflow.log_path_locked() || self.browsing_client_log)
            .on_click(cx.listener(|overlay, _, window, cx| {
                let model = overlay.model.read(cx);
                if overlay.browsing_client_log || model.workflow.log_path_locked() {
                    return;
                }
                let (locale, game) = (model.locale, model.market.game);
                overlay.focus_overlay(window, cx);
                overlay.browsing_client_log = true;
                cx.notify();
                let selection = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(tr(locale, "選択", "Select").into()),
                });
                cx.spawn_in(window, async move |overlay, cx| {
                    let result = selection.await;
                    drop(overlay.update_in(cx, |overlay, _, cx| {
                        overlay.browsing_client_log = false;
                        let model = overlay.model.read(cx);
                        let selection_obsolete =
                            model.workflow.log_path_locked() || model.market.game != game;
                        match client_log_selection(result, selection_obsolete) {
                            Ok(Some(path)) => {
                                overlay.update_model(cx, |model| {
                                    model.set_client_log_path(&path.to_string_lossy());
                                });
                            }
                            Err(message) => overlay.update_model(cx, |model| {
                                model.workflow.log_error = Some(message);
                            }),
                            Ok(None) => {}
                        }
                        cx.notify();
                    }));
                })
                .detach();
            }))
    }

    fn whisper_monitor_actions(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let active = model.workflow.monitoring_log;
        let path = Field::ClientLogPath;
        let unset = client_log_unset(active, self.value(path));
        action_row().child(
            Button::new("monitor-client-log")
                .small()
                .label(if active {
                    tr(locale, "監視停止", "Stop monitoring")
                } else {
                    tr(locale, "監視開始", "Start monitoring")
                })
                .when(!unset && !active, ButtonVariants::primary)
                .disabled(!model.can_submit() || unset || (!active && self.is_composing(path)))
                .when(unset, |button| {
                    button.tooltip(tr(
                        locale,
                        "監視を開始するには Client.txt を指定してください。",
                        "Specify Client.txt to start monitoring.",
                    ))
                })
                .on_click(cx.listener(|overlay, _, _, cx| {
                    if !overlay.model.read(cx).workflow.monitoring_log {
                        overlay.collapsible.whisper_path_expanded = false;
                    }
                    let path = overlay.value(Field::ClientLogPath);
                    overlay.update_model(cx, |model| model.monitor_log(path));
                })),
        )
    }

    fn client_log_summary(&self, path: &str, locale: Locale) -> String {
        if let Some(candidate) = self.client_log_candidates.as_ref().and_then(|paths| {
            paths
                .iter()
                .find(|candidate| candidate.path == Path::new(path))
        }) {
            let source = if candidate.source == "Standalone" {
                tr(locale, "スタンドアロン", "Standalone")
            } else {
                candidate.source
            };
            return format!("{} · {source} · Client.txt", game_label(candidate.game));
        }
        let path = Path::new(path);
        if let Some(tail) = path
            .ancestors()
            .nth(3)
            .filter(|parent| !parent.as_os_str().is_empty())
            .and_then(|parent| path.strip_prefix(parent).ok())
        {
            format!("…\\{}", preview(&tail.to_string_lossy(), 60))
        } else {
            preview(&path.to_string_lossy(), 64)
        }
    }

    fn client_log_chips(
        &self,
        path_locked: bool,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Option<Div> {
        self.client_log_candidates
            .as_ref()
            .filter(|paths| !paths.is_empty())
            .map(|paths| {
                div().flex().flex_wrap().items_center().gap_1().children(
                    paths.iter().enumerate().map(|(index, candidate)| {
                        let path =
                            SharedString::from(candidate.path.to_string_lossy().into_owned());
                        let source = if candidate.source == "Standalone" {
                            tr(locale, "スタンドアロン", "Standalone")
                        } else {
                            candidate.source
                        };
                        Button::new(("client-log-candidate", index))
                            .small()
                            .ghost()
                            .label(format!("{} · {source}", game_label(candidate.game)))
                            .tooltip(path.clone())
                            .disabled(path_locked)
                            .highlight_selected(self.value(Field::ClientLogPath) == path.as_ref())
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                overlay.focus_overlay(window, cx);
                                overlay.update_model(cx, |model| {
                                    model.set_client_log_path(&path);
                                });
                            }))
                    }),
                )
            })
    }
}

pub(super) fn client_log_unset(active: bool, path: &str) -> bool {
    !active && path.trim().is_empty()
}

pub(super) fn client_log_status(
    active: bool,
    unset: bool,
    locale: Locale,
    palette: Palette,
) -> (&'static str, u32) {
    if active {
        (
            tr(locale, "● 監視中", "● Monitoring"),
            palette.categories().live_search,
        )
    } else if unset {
        (tr(locale, "未設定", "Not set"), palette.warning)
    } else {
        (tr(locale, "停止中", "Stopped"), palette.muted)
    }
}

pub(super) fn client_log_setup_hint(locale: Locale, has_candidates: bool) -> &'static str {
    if has_candidates {
        tr(
            locale,
            "「参照」または下の候補から Client.txt を選び、「監視開始」を押してください。",
            "Use Browse or select a suggestion below, then choose Start monitoring.",
        )
    } else {
        tr(
            locale,
            r"「参照」でゲームの logs\Client.txt を選ぶか、パスを入力してください。",
            r"Use Browse to select the game’s logs\Client.txt or enter its path.",
        )
    }
}

pub(super) fn client_log_selection(
    result: Result<gpui_kit::Result<Option<Vec<PathBuf>>>, Canceled>,
    selection_obsolete: bool,
) -> Result<Option<PathBuf>, Message> {
    if selection_obsolete {
        return Ok(None);
    }
    match result {
        Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
        Ok(Err(error)) => Err(Message::new(
            format!("ファイル選択ダイアログを開けませんでした · {error}"),
            format!("Could not open the file picker. · {error}"),
        )),
        _ => Ok(None),
    }
}
