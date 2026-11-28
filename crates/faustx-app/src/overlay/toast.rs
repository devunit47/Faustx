use std::{collections::BTreeMap, time::Duration};

use faustx_core::{live_search::LiveSearchNotification, whisper::WhisperAction};
use faustx_data::Locale;
use faustx_win32::Command;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    Context, Div, ElementId, Entity, InteractiveElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Task, Window,
    base::StyledExt,
    component::{Sizable, button::Button},
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{badge, tr, workflow::whisper_details};
use crate::{
    model::{LiveNotice, Message, Model, WhisperRow},
    theme::Palette,
};

const MAX_WHISPERS: usize = 3;
const MAX_LIVE: usize = 2;
const WHISPER_HEIGHT: u16 = 60;
const LIVE_HEIGHT: u16 = 30;
const CARD_GAP: u16 = 4;
pub const WIDTH: u16 = 360;

pub fn height(whispers: usize, live: usize) -> u16 {
    let whispers = u16::try_from(whispers.min(MAX_WHISPERS)).unwrap_or_default();
    let live = u16::try_from(live.min(MAX_LIVE)).unwrap_or_default();
    62 + whispers * WHISPER_HEIGHT
        + live * LIVE_HEIGHT
        + (whispers + live).saturating_sub(1) * CARD_GAP
}

pub struct Toast {
    model: Entity<Model>,
    commands: UnboundedSender<Command>,
    feedback: Option<Message>,
    clear_feedback: Task<()>,
}

impl Toast {
    pub fn new(model: Entity<Model>, commands: UnboundedSender<Command>) -> Self {
        Self {
            model,
            commands,
            feedback: None,
            clear_feedback: Task::ready(()),
        }
    }

    fn button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: &'static str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .xsmall()
            .label(label)
            .on_click(cx.listener(move |toast, _, _, cx| action(toast, cx)))
    }

    fn show_feedback(&mut self, message: Message, cx: &mut Context<Self>) {
        self.feedback = Some(message);
        cx.notify();
        self.clear_feedback = cx.spawn(async move |toast, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            drop(toast.update(cx, |toast, cx| {
                toast.feedback = None;
                cx.notify();
            }));
        });
    }

    fn header(count: usize, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .h(px(24.))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .child(
                div()
                    .font_semibold()
                    .child(tr(locale, "Faustx 通知", "Faustx alerts")),
            )
            .child(badge(count.to_string(), rgb(palette.highlight).into()))
            .child(div().flex_1())
            .child(Self::button(
                cx,
                "toast-show-main",
                tr(locale, "本体を開く", "Open Faustx"),
                |toast, _| drop(toast.commands.unbounded_send(Command::ShowOverlay)),
            ))
            .child(Self::button(
                cx,
                "toast-dismiss-all",
                tr(locale, "すべて閉じる", "Dismiss all"),
                |toast, cx| {
                    toast.model.update(cx, |model, cx| {
                        model.workflow.dismiss_toasts();
                        cx.notify();
                    });
                },
            ))
    }

    fn whisper(row: &WhisperRow, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let id = row.id;
        let trade = &row.trade;
        let details = whisper_details(trade, locale);
        div()
            .flex()
            .flex_col()
            .justify_center()
            .h(px(f32::from(WHISPER_HEIGHT)))
            .flex_shrink_0()
            .px_1()
            .bg(rgb(palette.surface))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .h(px(16.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(trade.player.clone()),
                    )
                    .when(model.workflow.player_in_area(&trade.player), |title| {
                        title.child(badge(
                            tr(locale, "入室済み", "In area"),
                            rgb(palette.success).into(),
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .h(px(16.))
                    .text_color(rgb(palette.text_soft))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(trade.item_name.clone()),
                    )
                    .child(div().max_w(px(184.)).truncate().child(details)),
            )
            .child(Self::whisper_actions(id, locale, cx))
    }

    fn whisper_actions(id: usize, locale: Locale, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(
                [
                    (
                        WhisperAction::Invite,
                        "toast-invite",
                        tr(locale, "招待", "Invite"),
                    ),
                    (
                        WhisperAction::Trade,
                        "toast-trade",
                        tr(locale, "取引", "Trade"),
                    ),
                    (
                        WhisperAction::Wait,
                        "toast-wait",
                        tr(locale, "待機", "Wait"),
                    ),
                    (
                        WhisperAction::Thanks,
                        "toast-thanks",
                        tr(locale, "お礼", "Thanks"),
                    ),
                    (
                        WhisperAction::Sold,
                        "toast-sold",
                        tr(locale, "売切れ", "Sold"),
                    ),
                ]
                .map(|(action, key, label)| {
                    Self::button(cx, (key, id), label, move |toast, cx| {
                        let Some(command) = toast.model.read(cx).whisper_command(id, action) else {
                            return;
                        };
                        cx.spawn(async move |toast, cx| {
                            let message = match faustx_win32::write_clipboard_text(&command) {
                                Ok(()) => Message::new("コピーしました", "Copied"),
                                Err(error) => Message::new(
                                    format!("コピーに失敗しました · {error}"),
                                    format!("Could not copy · {error}"),
                                ),
                            };
                            drop(toast.update(cx, |toast, cx| toast.show_feedback(message, cx)));
                        })
                        .detach();
                    })
                }),
            )
            .child(Self::button(
                cx,
                ("toast-dismiss-whisper", id),
                tr(locale, "消去", "Dismiss"),
                move |toast, cx| {
                    toast.model.update(cx, |model, cx| {
                        model.workflow.dismiss_whisper(id);
                        cx.notify();
                    });
                },
            ))
    }

    fn live(row: &LiveNotice, locale: Locale, palette: Palette, cx: &Context<Self>) -> Div {
        let id = row.id;
        let url = row.notice.official_trade_url.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(f32::from(LIVE_HEIGHT)))
            .flex_shrink_0()
            .px_1()
            .bg(rgb(palette.surface))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .line_height(px(13.))
                    .child(
                        div()
                            .truncate()
                            .font_semibold()
                            .child(row.notice.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(palette.text_soft))
                            .child(live_details(&row.notice, locale)),
                    ),
            )
            .children((row.notice.matched_target_count > 0).then(|| {
                badge(
                    tr(locale, "目標価格以下", "Target hit"),
                    rgb(palette.highlight).into(),
                )
            }))
            .child(Self::button(
                cx,
                ("toast-open-live", id),
                tr(locale, "ブラウザで開く", "Open in browser"),
                move |toast, cx| {
                    let model = toast.model.downgrade();
                    let url = url.clone();
                    cx.spawn(async move |toast, cx| {
                        let message = Model::open_trade_url(model, url, cx).await;
                        drop(toast.update(cx, |toast, cx| toast.show_feedback(message, cx)));
                    })
                    .detach();
                },
            ))
            .child(Self::button(
                cx,
                ("toast-dismiss-live", id),
                tr(locale, "消去", "Dismiss"),
                move |toast, cx| {
                    toast.model.update(cx, |model, cx| {
                        model.workflow.dismiss_live_notice(id);
                        cx.notify();
                    });
                },
            ))
    }
}

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let model = self.model.read(cx);
        let palette = model.themes.palette(model.selected_theme_id());
        let workflow = &model.workflow;
        let count = workflow.toast_whispers().count() + workflow.toast_live_notices().count();
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .gap_1()
            .p(px(6.))
            .border_1()
            .border_color(rgb(palette.window_border))
            .bg(rgb(palette.canvas))
            .text_color(rgb(palette.text))
            .text_xs()
            .child(Self::header(count, model, palette, cx))
            .child(
                div()
                    .id("toast-cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(f32::from(CARD_GAP)))
                    .children(
                        workflow
                            .toast_whispers()
                            .take(MAX_WHISPERS)
                            .map(|row| Self::whisper(row, model, palette, cx)),
                    )
                    .children(
                        workflow
                            .toast_live_notices()
                            .take(MAX_LIVE)
                            .map(|row| Self::live(row, model.locale, palette, cx)),
                    ),
            )
            .child(
                div()
                    .h(px(16.))
                    .flex_shrink_0()
                    .truncate()
                    .text_color(rgb(palette.text_soft))
                    .children(
                        self.feedback
                            .as_ref()
                            .map(|status| status.text(model.locale).to_owned()),
                    ),
            )
    }
}

fn live_details(notice: &LiveSearchNotification, locale: Locale) -> String {
    // Prices in different currencies cannot be compared directly.
    let mut minimums = BTreeMap::<&str, f64>::new();
    for listing in &notice.new_listings {
        minimums
            .entry(&listing.currency)
            .and_modify(|minimum| *minimum = minimum.min(listing.amount))
            .or_insert(listing.amount);
    }
    let count = notice.new_listings.len();
    let prices = minimums
        .into_iter()
        .map(|(currency, amount)| format!("{amount} {currency}"))
        .collect::<Vec<_>>()
        .join(" / ");
    match locale {
        Locale::Ja => format!("新着 {count} 件 · 最安 {prices}"),
        Locale::En => format!("{count} new · From {prices}"),
    }
}
