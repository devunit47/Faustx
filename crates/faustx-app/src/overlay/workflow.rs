use faustx_core::{
    BulkValuationReport, GameVersion, Locale,
    live_search::LiveSearchNotification,
    whisper::{WhisperAction, WhisperDirection},
};
use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled,
    base::{Disableable, Selectable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, Textarea},
    },
    div,
    prelude::FluentBuilder,
    rgb,
};

use super::{Field, LINE, Overlay, game_label, heading, hint, tr};
use crate::model::{Model, WhisperRow};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkflowTab {
    Whispers,
    Live,
    Bulk,
}

impl Overlay {
    pub(super) fn workflow_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let tabs = action_row().children(
            [
                (
                    WorkflowTab::Whispers,
                    "workflow-whispers",
                    tr(locale, "ウィスパー支援", "Whispers"),
                ),
                (
                    WorkflowTab::Live,
                    "workflow-live",
                    tr(locale, "ライブサーチ", "Live search"),
                ),
                (
                    WorkflowTab::Bulk,
                    "workflow-bulk",
                    tr(locale, "バルク査定", "Bulk appraisal"),
                ),
            ]
            .map(|(tab, id, label)| {
                let button = Button::new(id).small().label(label).on_click(cx.listener(
                    move |overlay, _, window, cx| {
                        overlay.focus_overlay(window, cx);
                        overlay.workflow_tab = tab;
                        overlay.scroll_to_top();
                        cx.notify();
                    },
                ));
                if self.workflow_tab == tab {
                    button.primary()
                } else {
                    button.ghost()
                }
            }),
        );
        let content = match self.workflow_tab {
            WorkflowTab::Whispers => self.whisper_panel(model, cx),
            WorkflowTab::Live => Self::live_panel(model, cx),
            WorkflowTab::Bulk => self.bulk_panel(model, cx),
        };
        column().child(tabs).child(content)
    }

    fn whisper_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let active = model.workflow.monitoring_log;
        let path = Field::ClientLogPath;
        let label = tr(locale, "Client.txt ファイルパス", "Client.txt file path");
        column()
            .child(
                div().flex().flex_col().gap_1().child(label).child(
                    Input::new(self.input(path))
                        .aria_label(label)
                        .disabled(active),
                ),
            )
            .child(
                action_row()
                    .child(
                        Button::new("monitor-client-log")
                            .small()
                            .label(if active {
                                tr(locale, "監視停止", "Stop monitoring")
                            } else {
                                tr(locale, "監視開始", "Start monitoring")
                            })
                            .selected(active)
                            .disabled(
                                !model.can_submit()
                                    || (!active
                                        && (self.value(path).trim().is_empty()
                                            || self.is_composing(path))),
                            )
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                let path = overlay.value(Field::ClientLogPath);
                                overlay.update_model(cx, |model| model.monitor_log(path));
                            })),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "clear-whispers",
                            tr(locale, "一覧クリア", "Clear whispers"),
                            |model| model.workflow.whispers.clear(),
                        )
                        .disabled(model.workflow.whispers.is_empty()),
                    ),
            )
            .child(hint(tr(
                locale,
                "各ボタンでコマンドをコピーし、ゲーム内チャットへ手動で貼り付けて送信します。",
                "The buttons copy chat commands. Paste and send them manually in game chat.",
            )))
            .children(
                model
                    .workflow
                    .log_error
                    .as_ref()
                    .map(|message| hint(message.text(locale).to_owned())),
            )
            .when(model.workflow.whispers.is_empty(), |panel| {
                panel.child(hint(tr(
                    locale,
                    "検出したトレードウィスパーはここに表示されます。",
                    "Detected trade whispers will appear here.",
                )))
            })
            .children(
                model
                    .workflow
                    .whispers
                    .iter()
                    .map(|row| Self::whisper_row(row, model, cx)),
            )
    }

    fn whisper_row(row: &WhisperRow, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let id = row.id;
        let trade = &row.trade;
        let direction = match trade.direction {
            WhisperDirection::Incoming => tr(locale, "着信", "Incoming"),
            WhisperDirection::Outgoing => tr(locale, "発信", "Outgoing"),
        };
        let joined = model.workflow.player_in_area(&trade.player);
        let details = trade
            .price_amount
            .zip(trade.price_currency.as_deref())
            .map(|(amount, currency)| format!("{amount} {currency}"))
            .into_iter()
            .chain(trade.stash_tab.as_ref().map(|tab| {
                let position = trade
                    .position
                    .map_or_else(String::new, |(x, y)| format!(" ({x}, {y})"));
                format!("{} {tab}{position}", tr(locale, "スタッシュ", "Stash"))
            }))
            .collect::<Vec<_>>()
            .join(" · ");
        let actions = action_row()
            .children(
                [
                    (
                        WhisperAction::Invite,
                        "invite",
                        tr(locale, "招待", "Invite"),
                    ),
                    (WhisperAction::Trade, "trade", tr(locale, "取引", "Trade")),
                    (
                        WhisperAction::Wait,
                        "wait",
                        tr(locale, "待機", "Ask to wait"),
                    ),
                    (WhisperAction::Thanks, "thanks", tr(locale, "お礼", "Thank")),
                    (WhisperAction::Sold, "sold", tr(locale, "売切れ", "Sold")),
                    (WhisperAction::Kick, "kick", tr(locale, "キック", "Kick")),
                ]
                .map(|(action, key, label)| {
                    Self::model_button(cx, row_id(key, id), label, move |model| {
                        model.copy_whisper_command(id, action);
                    })
                }),
            )
            .child(Self::model_button(
                cx,
                row_id("done", id),
                tr(locale, "消去", "Dismiss"),
                move |model| model.workflow.dismiss_whisper(id),
            ));
        list_row()
            .child(
                div()
                    .font_semibold()
                    .child(format!("{direction} · {}", trade.player))
                    .when(joined, |title| {
                        title.child(tr(locale, " · 入室済み", " · In area"))
                    }),
            )
            .child(div().child(trade.item_name.clone()))
            .when(!details.is_empty(), |row| row.child(hint(details)))
            .child(actions)
    }

    fn live_panel(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let state = &model.workflow;
        let count = state.watched.len();
        let can_check = model.can_submit() && count > 0;
        column()
            .child(
                action_row()
                    .child(
                        Self::model_button(
                            cx,
                            "check-live",
                            tr(locale, "今すぐチェック", "Check now"),
                            Model::check_live,
                        )
                        .disabled(!can_check),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "periodic-live",
                            if state.periodic {
                                tr(locale, "定期チェック ON", "Periodic checks ON")
                            } else {
                                tr(locale, "定期チェック OFF", "Periodic checks OFF")
                            },
                            Model::toggle_periodic_live,
                        )
                        .selected(state.periodic)
                        .disabled(!can_check),
                    )
                    .child(hint(match locale {
                        Locale::Ja => format!("監視中 {count} 件"),
                        Locale::En => format!("{count} watched"),
                    })),
            )
            .children(
                state
                    .live_status
                    .as_ref()
                    .map(|message| hint(message.text(locale).to_owned())),
            )
            .child(
                action_row()
                    .child(heading(tr(locale, "新着通知", "New listings")))
                    .child(
                        Self::model_button(
                            cx,
                            "clear-live-notifications",
                            tr(locale, "通知クリア", "Clear notifications"),
                            |model| model.workflow.notifications.clear(),
                        )
                        .disabled(state.notifications.is_empty()),
                    ),
            )
            .when(state.notifications.is_empty(), |panel| {
                panel.child(hint(tr(
                    locale,
                    "新着通知はありません。",
                    "No new listings.",
                )))
            })
            .children(
                state
                    .notifications
                    .iter()
                    .enumerate()
                    .map(|(i, notice)| Self::notification_row(notice, i, locale, cx)),
            )
            .child(heading(tr(locale, "保存トレード", "Saved trades")))
            .child(Self::watched_bookmarks(model, cx))
    }

    fn watched_bookmarks(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let state = &model.workflow;
        div()
            .when(
                model
                    .local
                    .saved
                    .folders
                    .iter()
                    .all(|folder| folder.bookmarks.is_empty()),
                |panel| {
                    panel.child(hint(tr(
                        locale,
                        "保存した検索がここに表示されます。",
                        "Save a search to watch it here.",
                    )))
                },
            )
            .children(model.local.saved.folders.iter().flat_map(|folder| {
                folder.bookmarks.iter().map(move |bookmark| {
                    let watched = state.watched.contains(&bookmark.id);
                    let id = bookmark.id.clone();
                    list_row()
                        .child(div().font_semibold().child(bookmark.title.clone()))
                        .child(hint(format!(
                            "{} · {} · {}",
                            folder.title,
                            game_label(bookmark.game),
                            bookmark.league
                        )))
                        .child(
                            Self::model_button(
                                cx,
                                SharedString::from(format!("watch-{id}")),
                                if watched {
                                    tr(locale, "監視 ON", "Watch ON")
                                } else {
                                    tr(locale, "監視 OFF", "Watch OFF")
                                },
                                move |model| model.watch_bookmark(id.clone()),
                            )
                            .selected(watched)
                            .disabled(!model.can_submit()),
                        )
                })
            }))
    }

    fn notification_row(
        notice: &LiveSearchNotification,
        index: usize,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Div {
        let count = notice.new_listings.len();
        let url = notice.official_trade_url.clone();
        list_row()
            .child(
                div()
                    .font_semibold()
                    .child(format!("{} · {}", notice.title, notice.league)),
            )
            .child(hint(match locale {
                Locale::Ja => format!("新着 {count} 件"),
                Locale::En => format!("{count} new listings"),
            }))
            .children(notice.new_listings.iter().map(|listing| {
                div().child(format!(
                    "{} · {} {} · {}",
                    listing.item_name,
                    listing.amount,
                    listing.currency,
                    listing.account_name.as_deref().unwrap_or("—")
                ))
            }))
            .child(Self::model_button(
                cx,
                row_id("open-live", index),
                tr(locale, "公式 Trade を開く", "Open official Trade"),
                move |model| model.open_trade_url(&url),
            ))
    }

    fn bulk_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let label = tr(
            locale,
            "通貨名と数量を1行ずつ入力",
            "Enter one currency and quantity per line",
        );
        column()
            .child(hint(format!(
                "{} · {}",
                game_label(model.market.game),
                model.market.league
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label)
                    .child(Textarea::new(&self.bulk_input).aria_label(label)),
            )
            .child(
                action_row()
                    .child(
                        Button::new("assess-bulk")
                            .small()
                            .primary()
                            .label(tr(locale, "一括査定", "Appraise"))
                            .disabled(
                                !model.can_submit()
                                    || self.value(Field::BulkText).trim().is_empty()
                                    || self.is_composing(Field::BulkText),
                            )
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                let text = overlay.value(Field::BulkText);
                                overlay.update_model(cx, |model| model.assess_bulk(text));
                            })),
                    )
                    .child(
                        Self::model_button(
                            cx,
                            "assess-clipboard",
                            tr(locale, "クリップボードから査定", "Appraise clipboard"),
                            Model::assess_bulk_clipboard,
                        )
                        .disabled(!model.can_submit()),
                    ),
            )
            .children(model.workflow.bulk_cache_warning.as_ref().map(|error| {
                hint(format!(
                    "{} · {error}",
                    tr(
                        locale,
                        "相場キャッシュの読み込みに失敗しました",
                        "Could not load cached rates"
                    )
                ))
            }))
            .children(
                model
                    .workflow
                    .bulk
                    .as_ref()
                    .map(|report| Self::bulk_result(report, locale)),
            )
    }

    fn bulk_result(report: &BulkValuationReport, locale: Locale) -> Div {
        let base = match report.game {
            GameVersion::Poe1 => tr(locale, "カオス", "Chaos"),
            GameVersion::Poe2 => tr(locale, "高貴", "Exalted"),
        };
        let divine = report.total_divine.map_or_else(
            || tr(locale, "Divine 換算なし", "Divine equivalent unavailable").to_owned(),
            |total| format!("≈ {total:.4} Divine"),
        );
        column()
            .child(heading(format!("{} {:.*} {base} · {divine}", tr(locale, "合計", "Total"), 4, report.total_base)))
            .children(report.valued.iter().map(|item| {
                let name = item.localized_name.as_ref().map_or_else(
                    || item.input.query.clone(), |name| if name.ja.trim().is_empty() { name.en.clone() }
                    else if name.en.trim().is_empty() || name.en == name.ja { name.ja.clone() }
                    else { format!("{} / {}", name.get(locale), name.get(other_locale(locale))) },
                );
                list_row().child(div().font_semibold().child(name)).child(hint(format!(
                    "{} × {:.4} {base} = {:.4} {base}{}",
                    item.quantity, item.unit_base_price, item.subtotal_base_price,
                    if item.used_custom_rate { tr(locale, " · カスタムレート", " · Custom rate") } else { "" }
                )))
            }))
            .when(!report.unvalued.is_empty(), |panel| panel
                .child(heading(tr(locale, "未査定", "Unvalued")))
                .children(report.unvalued.iter().map(|item| div().child(format!("{} × {}", item.query, item.quantity)))))
            .when(report.divine_rate.is_none() || !report.unvalued.is_empty(), |panel| panel.child(hint(tr(
                locale,
                "レートがない通貨は「Currency Exchange 相場」で相場更新、またはカスタムレート設定後に再査定してください。",
                "For currencies with missing rates, update Currency Exchange or set a custom rate, then appraise again.",
            ))))
    }
}

fn row_id(action: &str, index: usize) -> SharedString {
    format!("workflow-{action}-{index}").into()
}

fn column() -> Div {
    div().flex().flex_col().gap_3()
}

fn action_row() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

fn list_row() -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .py_2()
        .border_b_1()
        .border_color(rgb(LINE))
}

fn other_locale(locale: Locale) -> Locale {
    match locale {
        Locale::Ja => Locale::En,
        Locale::En => Locale::Ja,
    }
}
