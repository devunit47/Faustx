use std::{cmp::Reverse, collections::BTreeMap, time::Duration};

use faustx_core::{live_search::LiveSearchNotification, whisper::WhisperAction};
use faustx_data::Locale;
use faustx_win32::Command;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::{
    Context, Div, ElementId, Entity, InteractiveElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Task, Window,
    base::StyledExt,
    component::{Disableable, Sizable, button::Button},
    div,
    prelude::FluentBuilder,
    rems, rgb,
};

use super::{
    badge, pill_badge, tr,
    workflow::{stash_view, whisper_price},
};
use crate::{
    model::{
        ClipboardTradeNotice, LiveNotice, Message, Model, PurchaseReply, PurchaseRow, WhisperRow,
    },
    theme::{DEFAULT_FONT_SIZE, Palette, tint},
};

const MAX_WHISPERS: usize = 3;
const MAX_LIVE: usize = 2;
const WHISPER_HEIGHT: u16 = 60;
const LIVE_HEIGHT: u16 = 30;
const COPIED_TRADE_HEIGHT: u16 = 86;
const CARD_GAP: u16 = 4;
const WIDTH: u16 = 360;

enum WhisperNotice<'a> {
    Incoming(&'a WhisperRow),
    Reply(&'a PurchaseRow, &'a PurchaseReply),
}

pub fn height(whispers: usize, live: usize, copied_trade: bool, font_size: u8) -> u16 {
    let whispers = u16::try_from(whispers.min(MAX_WHISPERS)).unwrap_or_default();
    let live = u16::try_from(live.min(MAX_LIVE)).unwrap_or_default();
    let base = 62
        + whispers * WHISPER_HEIGHT
        + live * LIVE_HEIGHT
        + u16::from(copied_trade) * COPIED_TRADE_HEIGHT
        + (whispers + live + u16::from(copied_trade)).saturating_sub(1) * CARD_GAP;
    (base * u16::from(font_size)).div_ceil(u16::from(DEFAULT_FONT_SIZE))
}

pub fn width(font_size: u8) -> u16 {
    (WIDTH * u16::from(font_size.max(DEFAULT_FONT_SIZE))).div_ceil(u16::from(DEFAULT_FONT_SIZE))
}

pub fn tray_guidance_height(font_size: u8) -> u16 {
    (56 * u16::from(font_size)).div_ceil(u16::from(DEFAULT_FONT_SIZE))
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
            .h(rems(24. / 16.))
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
                        model.dismiss_toasts();
                        cx.notify();
                    });
                },
            ))
    }

    fn whisper(row: &WhisperRow, model: &Model, palette: Palette, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let id = row.id;
        let trade = &row.trade;
        let color = palette.categories().whisper;
        let details = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(rems(1.))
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
                    .gap_1()
                    .h(rems(1.))
                    .text_color(rgb(palette.text_soft))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(trade.item_name.clone()),
                    )
                    .children(
                        whisper_price(trade)
                            .map(|price| div().min_w_0().max_w(rems(6.)).truncate().child(price)),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .justify_center()
            .h(rems(f32::from(WHISPER_HEIGHT) / 16.))
            .flex_shrink_0()
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(tint(palette.border_strong, color, 52)))
            .bg(rgb(tint(palette.panel, color, 10)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(rems(2.))
                    .child(details)
                    .children(
                        stash_view(trade, locale, palette, 30.)
                            .map(|view| view.max_w(rems(10.5)).text_color(rgb(palette.text_soft))),
                    ),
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
                    (
                        WhisperAction::Kick,
                        "toast-kick",
                        tr(locale, "キック", "Kick"),
                    ),
                ]
                .map(|(action, key, label)| {
                    Self::button(cx, (key, id), label, move |toast, cx| {
                        let Some(command) =
                            toast.model.read(cx).whisper_chat_action(id, action, true)
                        else {
                            return;
                        };
                        drop(toast.commands.unbounded_send(command));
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

    fn purchase_reply(
        row: &PurchaseRow,
        reply: &PurchaseReply,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let id = reply.id;
        let locale = model.locale;
        let color = palette.categories().whisper;
        div()
            .flex()
            .items_center()
            .h(rems(f32::from(WHISPER_HEIGHT) / 16.))
            .flex_shrink_0()
            .gap_1()
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(tint(palette.border_strong, color, 52)))
            .bg(rgb(tint(palette.panel, color, 10)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(badge(
                                tr(locale, "購入依頼への返信", "Purchase reply"),
                                rgb(color).into(),
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(row.trade.player.clone()),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(palette.text_soft))
                            .child(row.trade.item_name.clone()),
                    )
                    .child(div().truncate().child(reply.message.clone())),
            )
            .child(Self::button(
                cx,
                ("toast-dismiss-reply", id),
                tr(locale, "消去", "Dismiss"),
                move |toast, cx| {
                    toast.model.update(cx, |model, cx| {
                        model.workflow.dismiss_purchase_reply(id);
                        cx.notify();
                    });
                },
            ))
    }

    fn live(row: &LiveNotice, locale: Locale, palette: Palette, cx: &Context<Self>) -> Div {
        let id = row.id;
        let url = row.notice.official_trade_url.clone();
        let color = palette.categories().live_search;
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(rems(f32::from(LIVE_HEIGHT) / 16.))
            .flex_shrink_0()
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(tint(palette.border_strong, color, 52)))
            .bg(rgb(tint(palette.panel, color, 10)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .line_height(rems(13. / 16.))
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
            .children(
                (row.notice.matched_target_count > 0)
                    .then(|| pill_badge(tr(locale, "目標価格以下", "Target hit"), color, palette)),
            )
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

    fn copied_trade(
        id: u32,
        notice: &ClipboardTradeNotice,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let (heading, detail) = copied_trade_text(notice, locale);
        let offer = matches!(notice, ClipboardTradeNotice::Offer(_));
        let color = palette.highlight;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .h(rems(f32::from(COPIED_TRADE_HEIGHT) / 16.))
            .flex_shrink_0()
            .overflow_hidden()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(tint(palette.border_strong, color, 52)))
            .bg(rgb(tint(palette.panel, color, 10)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_semibold()
                            .truncate()
                            .child(heading),
                    )
                    .children(offer.then(|| {
                        Self::button(
                            cx,
                            "toast-save-official",
                            tr(locale, "保存", "Save"),
                            move |toast, cx| {
                                toast.model.update(cx, |model, cx| {
                                    model.save_copied_trade(id);
                                    cx.notify();
                                });
                            },
                        )
                        .disabled(!model.can_submit())
                    }))
                    .child(Self::button(
                        cx,
                        "toast-dismiss-official",
                        tr(locale, "消去", "Dismiss"),
                        move |toast, cx| {
                            toast.model.update(cx, |model, cx| {
                                model.dismiss_copied_trade_notice(id);
                                cx.notify();
                            });
                        },
                    )),
            )
            .child(
                div()
                    .line_height(rems(14. / 16.))
                    .text_color(rgb(palette.text_soft))
                    .when(
                        matches!(
                            notice,
                            ClipboardTradeNotice::Offer(_) | ClipboardTradeNotice::AlreadySaved(_)
                        ),
                        Styled::truncate,
                    )
                    .child(detail.to_owned()),
            )
    }
}

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let model = self.model.read(cx);
        let palette = model.themes.palette(model.selected_theme_id());
        let workflow = &model.workflow;
        let mut notices: Vec<_> = workflow
            .toast_whispers()
            .map(|row| (row.id, WhisperNotice::Incoming(row)))
            .chain(
                workflow
                    .toast_purchase_replies()
                    .map(|(row, reply)| (reply.id, WhisperNotice::Reply(row, reply))),
            )
            .collect();
        notices.sort_unstable_by_key(|(id, _)| Reverse(*id));
        let copied_trade = model.clipboard_trade.notice.as_ref();
        let count = notices.len()
            + workflow.toast_live_notices().count()
            + usize::from(copied_trade.is_some())
            + usize::from(model.tray_guidance.is_some());
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .gap_1()
            .p(rems(6. / 16.))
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
                    .gap(rems(f32::from(CARD_GAP) / 16.))
                    .children(model.tray_guidance.as_ref().map(|message| {
                        super::section_card(palette).child(
                            super::section_body().child(message.text(model.locale).to_owned()),
                        )
                    }))
                    .children(
                        copied_trade.map(|(id, notice)| {
                            Self::copied_trade(*id, notice, model, palette, cx)
                        }),
                    )
                    .children(notices.into_iter().take(MAX_WHISPERS).map(
                        |(_, notice)| match notice {
                            WhisperNotice::Incoming(row) => Self::whisper(row, model, palette, cx),
                            WhisperNotice::Reply(row, reply) => {
                                Self::purchase_reply(row, reply, model, palette, cx)
                            }
                        },
                    ))
                    .children(
                        workflow
                            .toast_live_notices()
                            .take(MAX_LIVE)
                            .map(|row| Self::live(row, model.locale, palette, cx)),
                    ),
            )
            .child(
                div()
                    .h(rems(1.))
                    .flex_shrink_0()
                    .truncate()
                    .text_color(rgb(palette.text_soft))
                    .children(
                        model
                            .crash_notice
                            .as_ref()
                            .or_else(|| model.clipboard_trade.feedback())
                            .or(workflow.chat_feedback.as_ref())
                            .or(self.feedback.as_ref())
                            .map(|status| status.text(model.locale).to_owned()),
                    ),
            )
    }
}

fn copied_trade_text(notice: &ClipboardTradeNotice, locale: Locale) -> (&'static str, &str) {
    match notice {
        ClipboardTradeNotice::Offer(search) => (
            tr(locale, "公式検索を検出しました", "Official search detected"),
            search.title.as_str(),
        ),
        ClipboardTradeNotice::AlreadySaved(title) => (
            tr(
                locale,
                "公式検索は保存済みです",
                "Official search already saved",
            ),
            title.as_str(),
        ),
        ClipboardTradeNotice::MissingQuery => (
            tr(
                locale,
                "検索条件を取得できません",
                "Search criteria unavailable",
            ),
            tr(
                locale,
                "検索 ID だけでは条件を取得できません。公式サイトで検索条件を開き、表示された URL をそのままコピーしてください。",
                "A search ID alone has no criteria. Open the search filters on the official site and copy the URL as shown.",
            ),
        ),
        ClipboardTradeNotice::InvalidQuery => (
            tr(
                locale,
                "公式検索条件が無効です",
                "Invalid official search criteria",
            ),
            tr(
                locale,
                "公式サイトで検索条件を開き、表示された URL をコピーし直してください。",
                "Open the search filters on the official site and copy the URL again.",
            ),
        ),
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
