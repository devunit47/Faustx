use faustx_core::{Locale, live_search::LiveSearchNotification};
use gpui_kit::{
    Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        tooltip::Tooltip,
    },
    div, rgb,
};

use super::{action_row, row_id};
use crate::{
    model::Model,
    overlay::{
        Overlay, SelectionButton, active_palette, game_tag, hint, pill_badge, section_body,
        section_card, section_header, sub_card, tr,
    },
    theme::{Palette, category_text, tint},
};

impl Overlay {
    pub(in crate::overlay) fn live_controls(&self, model: &Model, cx: &Context<Self>) -> Div {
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
            )
            .id("live-watched-count")
            .tooltip(move |window, cx| {
                Tooltip::new(tr(
                    locale,
                    "定期巡回（疑似ライブ）の対象件数です（PoE 1 / PoE 2 の合計）。\n保存行の「監視」で追加できます。",
                    "Total trades watched for periodic search across PoE 1 and PoE 2.\nUse Watch on a saved trade to add it.",
                ))
                .build(window, cx)
            }))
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
                .tooltip(if state.checking_live {
                    tr(locale, "実行中の一括確認を停止します。", "Stop the current one-time check.")
                } else {
                    tr(
                        locale,
                        "監視対象を順番に1回ずつ確認します。",
                        "Check each watched trade once, in order.",
                    )
                })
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
                        tr(locale, "定期巡回 ON", "Polling ON")
                    } else {
                        tr(locale, "定期巡回 OFF", "Polling OFF")
                    },
                    Model::toggle_periodic_live,
                )
                .highlight_selected(state.periodic)
                .tooltip(tr(
                    locale,
                    "定期巡回（疑似ライブ）を切り替えます。公式 Trade を\n約60秒ごとに1件ずつ検索します。\n非リアルタイムで、WebSocket は使いません。",
                    "Toggle periodic search. Polls Official Trade for one watched trade\nabout every 60 seconds. No real-time WebSocket connection.",
                ))
                .disabled(!(if state.periodic { can_stop } else { can_start })),
            )
            .child(
                Button::new("live-help")
                    .small()
                    .ghost()
                    .label(tr(locale, "仕組み", "How it works"))
                    .highlight_selected(self.collapsible.live_help_open)
                    .on_click(cx.listener(|overlay, _, _, cx| {
                        overlay.collapsible.live_help_open = !overlay.collapsible.live_help_open;
                        cx.notify();
                    })),
            )
    }

    pub(in crate::overlay) fn live_help(model: &Model) -> Div {
        let locale = model.locale;
        sub_card(active_palette(model))
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .children(
                [
                    tr(
                        locale,
                        "疑似ライブサーチ（定期巡回）は公式 Trade を約60秒ごとに1件ずつ検索します。非リアルタイムで、WebSocket は使いません。",
                        "Periodic Search (Polling) checks one watched trade about every 60 seconds via Official Trade. No real-time WebSocket connection.",
                    ),
                    tr(
                        locale,
                        "保存行の「監視」で登録し、各ゲームの選択中リーグを検索します。「今すぐ確認」は全件を順に1回確認します。429 で停止します。",
                        "Watch adds a trade for its game's selected league. Check now checks each trade once in order. HTTP 429 stops checks.",
                    ),
                    tr(
                        locale,
                        "初回は出品を記録します。以後は新着を一覧に表示し、設定に応じて通知音と巡回中のミニ通知バーで知らせます。編集・リーグ変更で基準を取り直します。",
                        "The first check records listings. Later checks show new listings, with optional sound and a mini notification bar during polling. Edits or league changes reset the baseline.",
                    ),
                    tr(
                        locale,
                        "保存行の「編集」で目標価格と「目標価格以下のみ通知」を設定できます。別通貨は相場レートで換算します。",
                        "Use Edit to set a target price and alert only at or below it. Other currencies are converted using market rates.",
                    ),
                ]
                .map(|text| {
                    div()
                        .flex()
                        .items_start()
                        .gap_1()
                        .child(div().flex_shrink_0().child("•"))
                        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                }),
            )
    }

    pub(in crate::overlay) fn live_notifications(model: &Model, cx: &Context<Self>) -> Div {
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
