use std::time::Instant;

use faustx_core::{GameVersion, Locale, whisper::WhisperAction};
use faustx_win32::Command;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::FluentBuilder,
    rems, rgb,
};

use super::{action_row, row_id, stash_view, whisper_price};
use crate::{
    model::{Model, PurchaseRow, WhisperRow},
    overlay::{
        Overlay, SelectionButton, Tab, active_palette, game_label, guide, heading, hint,
        pill_badge, section_body, section_card, section_header, segment, striped_row, tr,
        vertical_divider,
    },
    settings::ChatMode,
    theme::{Palette, category_text, readable_text, tint},
};

impl Overlay {
    pub(in crate::overlay) fn schedule_purchase_expiry(
        &mut self,
        model: &Model,
        cx: &Context<Self>,
    ) {
        let now = Instant::now();
        let deadline = (self.tab == Tab::Whispers && self.show_sent_whispers)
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

    pub(in crate::overlay) fn whisper_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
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
                    .gap_1()
                    .py_1p5()
                    .child(heading(tr(locale, "取引ウィスパー", "Trade whispers")))
                    .child(pill_badge(
                        count.to_string(),
                        palette.categories().whisper,
                        palette,
                    ))
                    .child(
                        segment(cx).children(
                            [
                                (false, tr(locale, "受信", "Received")),
                                (true, tr(locale, "送信", "Sent")),
                            ]
                            .map(|(show_sent, label)| {
                                Button::new(("whisper-direction", usize::from(show_sent)))
                                    .small()
                                    .label(label)
                                    .ghost()
                                    .highlight_selected(sent == show_sent)
                                    .on_click(cx.listener(move |overlay, _, _, cx| {
                                        overlay.show_sent_whispers = show_sent;
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(Self::whisper_header_actions(model, sent, count, cx)),
            )
            .when(count == 0, |list| {
                let title = if sent {
                    tr(locale, "送信した取引依頼はありません", "No sent requests")
                } else {
                    tr(
                        locale,
                        "受信した取引依頼はありません",
                        "No incoming requests",
                    )
                };
                let description = if !state.monitoring_log {
                    tr(
                        locale,
                        "監視を開始すると、その後の取引依頼がここに表示されます。",
                        "Start monitoring to see new trade requests here.",
                    )
                } else if sent {
                    tr(
                        locale,
                        "ゲーム内で取引を依頼すると、相手の返信をここで確認できます。",
                        "Send a trade request in game to track the seller’s reply here.",
                    )
                } else {
                    tr(
                        locale,
                        "取引依頼が届くと、アイテムや価格を確認して返信できます。",
                        "When a request arrives you can check the item and price, then reply.",
                    )
                };
                list.child(section_body().child(guide(
                    palette,
                    IconName::MessageCircle,
                    title,
                    description,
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

    fn whisper_header_actions(model: &Model, sent: bool, count: usize, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        div()
            .ml_auto()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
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
                            "コピーしてゲーム内に貼り付け",
                            "Paste copied commands into game chat",
                        ),
                    }),
            )
            .children((count > 0).then(|| {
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
            }))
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
                            .min_w(rems(13.))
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
}

fn column() -> Div {
    div().flex().flex_col().gap_2p5()
}
