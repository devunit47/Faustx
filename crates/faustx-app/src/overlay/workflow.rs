use std::{
    env,
    path::{Path, PathBuf},
    time::Instant,
};

use faustx_core::{
    GameVersion, Locale,
    live_search::LiveSearchNotification,
    whisper::{TradeWhisper, WhisperAction},
};
use faustx_win32::Command;
use futures::channel::oneshot::Canceled;
use gpui_kit::{
    Bounds, Context, Div, ParentElement, PathPromptOptions, SharedString, Styled,
    base::{Disableable, StyledExt},
    canvas,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, fill, point,
    prelude::FluentBuilder,
    px, rems, rgb, size,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, command_card, game_label, game_tag, heading,
    hint, pill_badge, preview, section_body, section_card, section_header, striped_row, tr,
    vertical_divider,
};
use crate::{
    model::{Message, Model, PurchaseRow, WhisperRow},
    settings::ChatMode,
    theme::{Palette, category_text, readable_text, tint},
};

pub(super) fn whisper_price(trade: &TradeWhisper) -> Option<String> {
    trade
        .price_amount
        .zip(trade.price_currency.as_deref())
        .map(|(amount, currency)| format!("{amount} {currency}"))
}

pub(super) fn stash_view(
    trade: &TradeWhisper,
    locale: Locale,
    palette: Palette,
    logical_size: f32,
) -> Option<Div> {
    let tab = trade.stash_tab.as_deref()?;
    let label = match trade.position {
        Some((left, top)) => format!("{tab} ({left}, {top})"),
        None => format!("{} {tab}", tr(locale, "スタッシュ", "Stash")),
    };
    Some(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().text_xs().child(label))
            .children(
                trade
                    .position
                    .and_then(stash_cell)
                    .map(|cell| stash_grid(cell, palette, logical_size)),
            ),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StashCell {
    side: u8,
    column: u8,
    row: u8,
}

fn stash_cell((left, top): (u32, u32)) -> Option<StashCell> {
    let left = u8::try_from(left).ok()?;
    let top = u8::try_from(top).ok()?;
    if !(1..=24).contains(&left) || !(1..=24).contains(&top) {
        return None;
    }
    Some(StashCell {
        side: if left > 12 || top > 12 { 24 } else { 12 },
        column: left - 1,
        row: top - 1,
    })
}

fn stash_grid(cell: StashCell, palette: Palette, logical_size: f32) -> Div {
    let dimensions = rems(logical_size / 16.);
    let line = rgb(tint(palette.canvas, palette.text, 28));
    div()
        .w(dimensions)
        .h(dimensions)
        .flex_shrink_0()
        .border_1()
        .border_color(line)
        .bg(rgb(palette.canvas))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let unit = bounds.size.width / f32::from(cell.side);
                    let origin = bounds.origin;
                    let stroke = px(0.4);
                    for index in 1..cell.side {
                        let offset = unit * f32::from(index);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(origin.x + offset, origin.y),
                                size(stroke, bounds.size.height),
                            ),
                            line,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(origin.x, origin.y + offset),
                                size(bounds.size.width, stroke),
                            ),
                            line,
                        ));
                    }
                    let active = point(
                        origin.x + unit * f32::from(cell.column),
                        origin.y + unit * f32::from(cell.row),
                    );
                    window.paint_quad(fill(
                        Bounds::new(active, size(unit, unit)),
                        rgb(palette.highlight),
                    ));
                },
            )
            .size_full(),
        )
}

#[cfg(test)]
#[test]
fn locates_normal_and_quad_stash_cells_from_one_based_coordinates() {
    for (position, side, column, row) in [
        ((1, 1), 12, 0, 0),
        ((5, 12), 12, 4, 11),
        ((13, 1), 24, 12, 0),
        ((1, 13), 24, 0, 12),
        ((24, 24), 24, 23, 23),
    ] {
        assert_eq!(stash_cell(position), Some(StashCell { side, column, row }));
    }
    for position in [(0, 1), (1, 0), (25, 1), (1, 25), (u32::MAX, 1)] {
        assert_eq!(stash_cell(position), None);
    }
}

pub(super) struct ClientLogCandidate {
    game: GameVersion,
    source: &'static str,
    path: PathBuf,
}

pub(super) fn client_log_candidates() -> Vec<ClientLogCandidate> {
    existing_client_logs(
        ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from),
    )
}

fn existing_client_logs(roots: impl IntoIterator<Item = PathBuf>) -> Vec<ClientLogCandidate> {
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
    pub(super) fn schedule_purchase_expiry(&mut self, model: &Model, cx: &Context<Self>) {
        let now = Instant::now();
        let deadline = (self.tab == super::Tab::Whispers && self.show_sent_whispers)
            .then(|| {
                model
                    .workflow
                    .purchases
                    .iter()
                    .filter(|row| row.is_pending(now))
                    .map(|row| row.expires_at)
                    .min()
            })
            .flatten();
        if self.purchase_expiry.as_ref().map(|(deadline, _)| *deadline) != deadline {
            self.purchase_expiry = deadline.map(|deadline| {
                let task = cx.spawn(async move |overlay, cx| {
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()))
                        .await;
                    drop(overlay.update(cx, |_, cx| cx.notify()));
                });
                (deadline, task)
            });
        }
    }

    pub(super) fn whisper_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let state = &model.workflow;
        let sent = self.show_sent_whispers;
        let count = if sent {
            state.purchases.len()
        } else {
            state.whispers.len()
        };
        let now = Instant::now();
        let list = section_card(palette)
            .child(
                section_header(palette)
                    .child(heading(tr(locale, "トレードウィスパー", "Trade whispers")))
                    .children(
                        [
                            (false, tr(locale, "受信", "Received")),
                            (true, tr(locale, "送信", "Sent")),
                        ]
                        .map(|(show_sent, label)| {
                            Button::new(("whisper-direction", usize::from(show_sent)))
                                .small()
                                .label(label)
                                .highlight_selected(sent == show_sent)
                                .on_click(cx.listener(move |overlay, _, _, cx| {
                                    overlay.show_sent_whispers = show_sent;
                                    cx.notify();
                                }))
                        }),
                    )
                    .child(pill_badge(
                        count.to_string(),
                        palette.categories().whisper,
                        palette,
                    ))
                    .child(Self::whisper_header_actions(model, sent, count, cx)),
            )
            .when(count == 0, |list| {
                list.child(section_body().child(hint(
                    cx,
                    if sent {
                        tr(
                            locale,
                            "送信した取引依頼はここに表示されます。",
                            "Sent trade requests will appear here.",
                        )
                    } else {
                        tr(
                            locale,
                            "検出したトレードウィスパーはここに表示されます。",
                            "Detected trade whispers will appear here.",
                        )
                    },
                )))
            })
            .when(sent, |list| {
                list.children(
                    state
                        .purchases
                        .iter()
                        .map(|row| Self::purchase_row(row, model, now, cx)),
                )
            })
            .when(!sent, |list| {
                list.children(
                    state
                        .whispers
                        .iter()
                        .map(|row| Self::whisper_row(row, model, cx)),
                )
            });
        column().child(self.whisper_monitor(model, cx)).child(list)
    }

    fn whisper_monitor(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let active = model.workflow.monitoring_log;
        let palette = active_palette(model);
        let path = Field::ClientLogPath;
        let label = tr(locale, "Client.txt ファイルパス", "Client.txt file path");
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
                            .text_color(rgb(readable_text(
                                palette.secondary,
                                tint(palette.panel, palette.accent, 6),
                            )))
                            .child(self.client_log_summary(&model.workflow.log_path, locale)),
                    )
                    .child(toggle)
                    .child(actions),
            )
        } else {
            let chips = self.client_log_chips(active, locale, cx);
            card = card.child(
                section_header(palette)
                    .child(heading(tr(
                        locale,
                        "Client.txt 監視",
                        "Client.txt monitoring",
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
                                    .disabled(active),
                            ),
                        )
                        .child(self.browse_client_log_button(model, cx))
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
            .label(tr(model.locale, "参照", "Browse"))
            .disabled(model.workflow.monitoring_log || self.browsing_client_log)
            .on_click(cx.listener(|overlay, _, window, cx| {
                if overlay.browsing_client_log || overlay.model.read(cx).workflow.monitoring_log {
                    return;
                }
                overlay.focus_overlay(window, cx);
                overlay.browsing_client_log = true;
                cx.notify();
                let locale = overlay.model.read(cx).locale;
                let selection = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(tr(locale, "選択", "Select").into()),
                });
                cx.spawn_in(window, async move |overlay, cx| {
                    let result = selection.await;
                    drop(overlay.update_in(cx, |overlay, window, cx| {
                        overlay.browsing_client_log = false;
                        let monitoring = overlay.model.read(cx).workflow.monitoring_log;
                        match client_log_selection(result, monitoring) {
                            Ok(Some(path)) => {
                                let value = SharedString::from(path.to_string_lossy().into_owned());
                                overlay.input(Field::ClientLogPath).update(cx, |state, cx| {
                                    state.set_value(value, window, cx);
                                });
                                overlay.update_model(cx, |model| model.workflow.log_error = None);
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

    fn whisper_header_actions(model: &Model, sent: bool, count: usize, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(readable_text(palette.secondary, palette.surface)))
                    .child(match model.settings.chat_mode {
                        ChatMode::Direct => tr(
                            locale,
                            "ゲーム内チャットに直接送信",
                            "Send directly to game chat",
                        ),
                        ChatMode::CopyOnly => tr(
                            locale,
                            "コピー後にゲーム内チャットへ貼り付け",
                            "Paste copied commands into game chat",
                        ),
                    }),
            )
            .child(
                Self::model_button(
                    cx,
                    "clear-whispers",
                    tr(locale, "一覧クリア", "Clear list"),
                    move |model| {
                        if sent {
                            model.workflow.purchases.clear();
                        } else {
                            model.workflow.whispers.clear();
                        }
                    },
                )
                .ghost()
                .tooltip(if sent {
                    tr(locale, "送信一覧をクリア", "Clear sent requests")
                } else {
                    tr(locale, "受信一覧をクリア", "Clear received whispers")
                })
                .disabled(count == 0),
            )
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
                .highlight_selected(active)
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

    fn client_log_chips(&self, active: bool, locale: Locale, cx: &Context<Self>) -> Option<Div> {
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
                            .disabled(active)
                            .highlight_selected(self.value(Field::ClientLogPath) == path.as_ref())
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                overlay.focus_overlay(window, cx);
                                overlay.input(Field::ClientLogPath).update(cx, |state, cx| {
                                    state.set_value(path.clone(), window, cx);
                                });
                            }))
                    }),
                )
            })
    }

    fn whisper_row(row: &WhisperRow, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let id = row.id;
        let trade = &row.trade;
        let palette = active_palette(model);
        let colors = palette.categories();
        let joined = model.workflow.player_in_area(&trade.player);
        let stripe = if joined {
            colors.live_search
        } else {
            colors.whisper
        };
        let background = if joined {
            tint(palette.panel, stripe, 6)
        } else {
            palette.panel
        };
        striped_row(palette, Some(stripe))
            .bg(rgb(background))
            .text_color(rgb(readable_text(palette.text, background)))
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .child(
                action_row()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(trade.player.clone()),
                    )
                    .children(joined.then(|| {
                        pill_badge(
                            tr(locale, "入室済み", "In area"),
                            colors.live_search,
                            palette,
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .ml_auto()
                            .children(whisper_price(trade).map(|price| {
                                div()
                                    .font_semibold()
                                    .text_color(rgb(category_text(colors.currency, background)))
                                    .child(price)
                            }))
                            .children(
                                stash_view(trade, locale, palette, 44.)
                                    .map(|stash| stash.max_w(rems(14.))),
                            ),
                    ),
            )
            .child(
                action_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(trade.item_name.clone()),
                    )
                    .child(Self::whisper_actions(id, locale, palette, cx)),
            )
    }

    fn whisper_actions(id: usize, locale: Locale, palette: Palette, cx: &Context<Self>) -> Div {
        let action = |key, label, command| Self::whisper_action(id, key, label, command, cx);
        action_row()
            .gap_1()
            .ml_auto()
            .child(
                action_row()
                    .gap_1()
                    .child(
                        action(
                            "invite",
                            tr(locale, "招待", "Invite"),
                            WhisperAction::Invite,
                        )
                        .primary()
                        .outline(),
                    )
                    .child(
                        action("trade", tr(locale, "取引", "Trade"), WhisperAction::Trade)
                            .success()
                            .outline(),
                    ),
            )
            .child(
                action_row()
                    .gap_1()
                    .child(vertical_divider(palette))
                    .child(action(
                        "wait",
                        tr(locale, "待機", "Ask to wait"),
                        WhisperAction::Wait,
                    ))
                    .child(action(
                        "thanks",
                        tr(locale, "お礼", "Thank"),
                        WhisperAction::Thanks,
                    ))
                    .child(action(
                        "sold",
                        tr(locale, "売切れ", "Sold"),
                        WhisperAction::Sold,
                    )),
            )
            .child(
                action_row()
                    .gap_1()
                    .child(vertical_divider(palette))
                    .child(
                        action("kick", tr(locale, "キック", "Kick"), WhisperAction::Kick).ghost(),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            row_id("done", id),
                            tr(locale, "消去", "Dismiss"),
                            move |model| model.workflow.dismiss_whisper(id),
                        )
                        .ghost(),
                    ),
            )
    }

    fn whisper_action(
        id: usize,
        key: &str,
        label: &'static str,
        action: WhisperAction,
        cx: &Context<Self>,
    ) -> Button {
        Button::new(row_id(key, id))
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                let Some(command) = overlay
                    .model
                    .read(cx)
                    .whisper_chat_action(id, action, false)
                else {
                    return;
                };
                drop(overlay.commands.unbounded_send(command));
            }))
    }

    fn purchase_row(row: &PurchaseRow, model: &Model, now: Instant, cx: &Context<Self>) -> Div {
        let trade = &row.trade;
        let locale = model.locale;
        let palette = active_palette(model);
        let (status, color) = if row.completed {
            (tr(locale, "完了", "Completed"), palette.success)
        } else if !row.is_pending(now) {
            (tr(locale, "期限切れ", "Expired"), palette.muted)
        } else if row.reply.is_some() {
            (tr(locale, "返信あり", "Replied"), palette.accent)
        } else {
            (
                tr(locale, "返信待ち", "Awaiting reply"),
                palette.categories().equipment,
            )
        };
        striped_row(palette, Some(color))
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .child(
                action_row()
                    .gap_2()
                    .child(pill_badge(status, color, palette))
                    .child(div().truncate().font_semibold().child(trade.player.clone()))
                    .child(hint(cx, game_label(row.game)))
                    .children(trade.league.as_ref().map(|league| hint(cx, league.clone())))
                    .child(
                        div().ml_auto().text_xs().child(
                            trade.log_timestamp.clone().unwrap_or_else(|| {
                                tr(locale, "時刻不明", "Time unavailable").into()
                            }),
                        ),
                    ),
            )
            .child(
                action_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(trade.item_name.clone()),
                    )
                    .children(whisper_price(trade).map(|price| hint(cx, price)))
                    .children(
                        stash_view(trade, locale, palette, 44.).map(|stash| stash.max_w(rems(14.))),
                    ),
            )
            .children(
                row.reply
                    .as_ref()
                    .map(|reply| hint(cx, reply.message.clone()).truncate()),
            )
            .child(Self::purchase_actions(row, locale, cx))
    }

    fn purchase_actions(row: &PurchaseRow, locale: Locale, cx: &Context<Self>) -> Div {
        let id = row.id;
        let chat_button = |key, label, command: Command| {
            Button::new(row_id(key, id))
                .small()
                .label(label)
                .on_click(cx.listener(move |overlay, _, _, _| {
                    drop(overlay.commands.unbounded_send(command.clone()));
                }))
        };
        let copy_hideout = row.game == GameVersion::Poe2;
        action_row()
            .gap_1()
            .child(chat_button(
                "resend",
                tr(locale, "再送", "Resend"),
                row.resend(),
            ))
            .child(
                chat_button(
                    "visit-hideout",
                    tr(locale, "相手のハイドアウトへ", "Visit hideout"),
                    row.visit_hideout(),
                )
                .when(copy_hideout, |button| {
                    button.tooltip(tr(
                        locale,
                        "PoE 2 はコマンドのコピーのみ",
                        "Copies the command in PoE 2",
                    ))
                }),
            )
            .child(
                Self::model_button(
                    cx,
                    row_id("complete-purchase", id),
                    tr(locale, "完了", "Complete"),
                    move |model| model.workflow.complete_purchase(id),
                )
                .disabled(row.completed),
            )
            .child(
                Self::model_button(
                    cx,
                    row_id("delete-purchase", id),
                    tr(locale, "削除", "Delete"),
                    move |model| model.workflow.purchases.retain(|row| row.id != id),
                )
                .ghost(),
            )
    }

    pub(super) fn live_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let state = &model.workflow;
        let count = state.watched.len();
        let can_start = model.can_start_live();
        let can_stop = model.can_stop_live();
        let palette = active_palette(model);
        action_row()
            .child(pill_badge(
                match locale {
                    Locale::Ja => format!("監視中 {count} 件"),
                    Locale::En => format!("{count} watched"),
                },
                if count == 0 {
                    palette.muted
                } else {
                    palette.categories().live_search
                },
                palette,
            ))
            .child(
                Self::model_button(
                    cx,
                    "check-live",
                    if state.checking_live {
                        tr(locale, "確認を停止", "Stop check")
                    } else {
                        tr(locale, "今すぐ確認", "Check now")
                    },
                    Model::check_live,
                )
                .disabled(
                    !(if state.checking_live {
                        can_stop
                    } else {
                        can_start
                    }),
                ),
            )
            .child(
                Self::model_button(
                    cx,
                    "periodic-live",
                    if state.periodic {
                        tr(locale, "定期監視 ON", "Periodic ON")
                    } else {
                        tr(locale, "定期監視 OFF", "Periodic OFF")
                    },
                    Model::toggle_periodic_live,
                )
                .highlight_selected(state.periodic)
                .disabled(!(if state.periodic { can_stop } else { can_start })),
            )
    }

    pub(super) fn live_notifications(model: &Model, cx: &Context<Self>) -> Div {
        let state = &model.workflow;
        let locale = model.locale;
        let palette = active_palette(model);
        let green = palette.categories().live_search;
        let background = tint(palette.panel, green, 12);
        section_card(palette)
            .border_color(rgb(tint(palette.border_strong, green, 48)))
            .child(
                section_header(palette)
                    .bg(rgb(background))
                    .child(pill_badge(
                        tr(locale, "新着通知", "New listings"),
                        green,
                        palette,
                    ))
                    .child(
                        div().ml_auto().child(
                            Self::model_button(
                                cx,
                                "clear-live-notifications",
                                tr(locale, "通知クリア", "Clear notifications"),
                                |model| model.workflow.notifications.clear(),
                            )
                            .ghost()
                            .disabled(state.notifications.is_empty()),
                        ),
                    ),
            )
            .children(
                model
                    .trade_retry_wait()
                    .map(|wait| {
                        let seconds = wait
                            .as_secs()
                            .saturating_add(u64::from(wait.subsec_nanos() != 0));
                        let text = match locale {
                            Locale::Ja => format!(
                                "公式 Trade のレート制限中 · {seconds} 秒後に再試行できます"
                            ),
                            Locale::En => {
                                format!("Official Trade rate limit · retry in {seconds} s")
                            }
                        };
                        section_body()
                            .text_xs()
                            .text_color(rgb(category_text(palette.warning, palette.panel)))
                            .child(text)
                    })
                    .or_else(|| {
                        state.live_status.as_ref().map(|message| {
                            section_body()
                                .text_xs()
                                .text_color(rgb(category_text(palette.muted, palette.panel)))
                                .child(message.text(locale).to_owned())
                        })
                    }),
            )
            .children(
                state
                    .notifications
                    .iter()
                    .map(|row| Self::notification_row(&row.notice, row.id, locale, palette, cx)),
            )
    }

    fn notification_row(
        notice: &LiveSearchNotification,
        index: usize,
        locale: Locale,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let count = notice.new_listings.len();
        let url = notice.official_trade_url.clone();
        let colors = palette.categories();
        let target = || {
            pill_badge(
                tr(locale, "目標価格以下", "Target hit"),
                colors.live_search,
                palette,
            )
        };
        section_body()
            .gap_1()
            .border_t_1()
            .border_color(rgb(palette.border))
            .child(
                action_row()
                    .child(game_tag(notice.game, palette).flex_shrink_0())
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("{} · {}", notice.title, notice.league)),
                    )
                    .child(
                        hint(
                            cx,
                            match locale {
                                Locale::Ja => format!("新着 {count} 件"),
                                Locale::En => format!("{count} new listings"),
                            },
                        )
                        .text_xs(),
                    )
                    .children((notice.matched_target_count > 0).then(target))
                    .child(
                        div().ml_auto().child(
                            Self::trade_button(
                                cx,
                                row_id("open-live", index),
                                tr(locale, "公式 Trade", "Official Trade"),
                                move |_| url.clone(),
                            )
                            .tooltip(tr(
                                locale,
                                "公式 Trade を開く",
                                "Open official Trade",
                            )),
                        ),
                    ),
            )
            .children(notice.new_listings.iter().map(|listing| {
                action_row()
                    .text_xs()
                    .child(listing.item_name.clone())
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(category_text(colors.currency, palette.panel)))
                            .child(format!("{} {}", listing.amount, listing.currency)),
                    )
                    .child(hint(
                        cx,
                        listing.account_name.as_deref().unwrap_or("—").to_owned(),
                    ))
                    .children(
                        notice
                            .matched_target_listings
                            .iter()
                            .any(|matched| matched.id == listing.id)
                            .then(target),
                    )
            }))
    }
}

fn row_id(action: &str, index: usize) -> SharedString {
    format!("workflow-{action}-{index}").into()
}

fn column() -> Div {
    div().flex().flex_col().gap_2()
}

fn client_log_unset(active: bool, path: &str) -> bool {
    !active && path.trim().is_empty()
}

fn client_log_status(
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

fn client_log_setup_hint(locale: Locale, has_candidates: bool) -> &'static str {
    if has_candidates {
        tr(
            locale,
            "未設定です。「参照」または下の候補から Client.txt を選択してください。",
            "Client.txt is not set. Choose it using Browse or select a suggestion below.",
        )
    } else {
        tr(
            locale,
            r"未設定です。「参照」から Path of Exile の logs\Client.txt を選択するか、パスを入力してください。",
            r"Client.txt is not set. Use Browse to select Path of Exile's logs\Client.txt or enter its path.",
        )
    }
}

fn client_log_selection(
    result: Result<gpui_kit::Result<Option<Vec<PathBuf>>>, Canceled>,
    monitoring: bool,
) -> Result<Option<PathBuf>, Message> {
    match result {
        Ok(Ok(Some(paths))) if !monitoring => Ok(paths.into_iter().next()),
        Ok(Err(error)) => Err(Message::new(
            format!("ファイル選択ダイアログを開けませんでした · {error}"),
            format!("Could not open the file picker. · {error}"),
        )),
        _ => Ok(None),
    }
}

fn action_row() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::*;
    use crate::settings::tests::TestDirectory;

    #[test]
    fn client_log_status_reflects_monitoring_and_path_in_both_locales() {
        let palette = crate::theme::Themes::load(None).palette(crate::theme::DEFAULT_ID);
        for (active, path, ja, en, color) in [
            (
                true,
                "",
                "● 監視中",
                "● Monitoring",
                palette.categories().live_search,
            ),
            (false, "", "未設定", "Not set", palette.warning),
            (false, " \t", "未設定", "Not set", palette.warning),
            (false, "Client.txt", "停止中", "Stopped", palette.muted),
        ] {
            let unset = client_log_unset(active, path);
            assert_eq!(
                client_log_status(active, unset, Locale::Ja, palette),
                (ja, color)
            );
            assert_eq!(
                client_log_status(active, unset, Locale::En, palette),
                (en, color)
            );
        }
    }

    #[test]
    fn client_log_setup_hint_reflects_available_suggestions() {
        assert!(client_log_setup_hint(Locale::Ja, true).contains("下の候補"));
        assert!(client_log_setup_hint(Locale::En, true).contains("suggestion below"));
        assert!(client_log_setup_hint(Locale::Ja, false).contains("パスを入力"));
        assert!(client_log_setup_hint(Locale::En, false).contains("enter its path"));
    }

    #[test]
    fn client_log_selection_uses_first_path_only_when_stopped() {
        let path = PathBuf::from(r"C:\Path of Exile\logs\Client.txt");
        let result = client_log_selection(
            Ok(Ok(Some(vec![path.clone(), PathBuf::from("another.txt")]))),
            false,
        );
        assert!(matches!(result, Ok(Some(selected)) if selected == path));
        assert!(matches!(
            client_log_selection(Ok(Ok(Some(vec![path]))), true),
            Ok(None)
        ));
    }

    #[test]
    fn client_log_selection_preserves_input_on_cancellation() {
        for result in [Ok(Ok(None)), Ok(Ok(Some(Vec::new()))), Err(Canceled)] {
            assert!(matches!(client_log_selection(result, false), Ok(None)));
        }
    }

    #[test]
    fn client_log_selection_reports_dialog_errors_in_both_locales() {
        let result = client_log_selection(Ok(Err(io::Error::other("test error").into())), false);
        assert!(matches!(result, Err(message)
            if message.text(Locale::Ja).contains("ファイル選択ダイアログ")
            && message.text(Locale::En).contains("file picker")
            && message.text(Locale::En).contains("test error")));
    }

    #[test]
    fn suggests_existing_log_files_once_without_reading_or_writing_them() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let steam = directory
            .0
            .join(r"Steam\steamapps\common\Path of Exile 2\logs");
        let standalone = directory
            .0
            .join(r"Grinding Gear Games\Path of Exile\logs\Client.txt");
        fs::create_dir_all(&steam)?;
        fs::create_dir_all(standalone)?;
        let path = steam.join("Client.txt");
        fs::write(&path, b"test log")?;

        let candidates = existing_client_logs([directory.0.clone(), directory.0.clone()]);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].path, path);
        assert_eq!(candidates[0].game, GameVersion::Poe2);
        assert_eq!(candidates[0].source, "Steam");
        assert_eq!(fs::read(path)?, b"test log");
        Ok(())
    }
}
