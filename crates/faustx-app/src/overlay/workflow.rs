use std::{env, path::PathBuf};

use faustx_core::{
    BulkValuationReport, GameVersion, Locale, ReferenceSource,
    live_search::LiveSearchNotification,
    whisper::{TradeWhisper, WhisperAction, WhisperDirection},
};
use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled,
    base::{Disableable, StyledExt},
    component::theme::ActiveTheme,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, Textarea},
    },
    div,
    prelude::FluentBuilder,
    rgb,
};

use super::{
    Field, Overlay, SelectionButton, active_palette, badge, command_card, game_label, heading,
    hint, pill_badge, section_body, section_card, section_header, titled_card, tr,
};
use crate::{
    model::{Model, WhisperRow},
    theme::{Palette, category_text},
};

pub(super) fn whisper_details(trade: &TradeWhisper, locale: Locale) -> String {
    trade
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
        .join(" · ")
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
    pub(super) fn whisper_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let active = model.workflow.monitoring_log;
        let path = Field::ClientLogPath;
        let label = tr(locale, "Client.txt ファイルパス", "Client.txt file path");
        let palette = active_palette(model);
        let controls = command_card(palette)
            .child(section_header(palette).child(heading(tr(
                locale,
                "Client.txt 監視",
                "Client.txt monitoring",
            ))))
            .child(
                section_body()
                    .child(hint(cx, label).text_xs())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(self.input(path))
                                        .small()
                                        .aria_label(label)
                                        .disabled(active),
                                ),
                            )
                            .child(
                                Button::new("monitor-client-log")
                                    .small()
                                    .label(if active {
                                        tr(locale, "監視停止", "Stop monitoring")
                                    } else {
                                        tr(locale, "監視開始", "Start monitoring")
                                    })
                                    .highlight_selected(active)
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
                    .children(self.client_log_chips(active, locale, cx))
                    .child(hint(
                        cx,
                        tr(
                            locale,
                            "コピーしたコマンドはゲーム内チャットへ手動で貼り付けて送信します。",
                            "Paste and send copied commands manually in game chat.",
                        ),
                    ))
                    .children(
                        model
                            .workflow
                            .log_error
                            .as_ref()
                            .map(|message| hint(cx, message.text(locale).to_owned())),
                    ),
            );
        column()
            .child(controls)
            .when(model.workflow.whispers.is_empty(), |panel| {
                panel.child(hint(
                    cx,
                    tr(
                        locale,
                        "検出したトレードウィスパーはここに表示されます。",
                        "Detected trade whispers will appear here.",
                    ),
                ))
            })
            .children(
                model
                    .workflow
                    .whispers
                    .iter()
                    .map(|row| Self::whisper_row(row, model, cx)),
            )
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
        let (direction, direction_color) = match trade.direction {
            WhisperDirection::Incoming => (tr(locale, "着信", "Incoming"), colors.whisper),
            WhisperDirection::Outgoing => (tr(locale, "発信", "Outgoing"), colors.equipment),
        };
        let joined = model.workflow.player_in_area(&trade.player);
        let details = whisper_details(trade, locale);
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
                    Button::new(row_id(key, id))
                        .label(label)
                        .small()
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            let Some(command) = overlay.model.read(cx).whisper_command(id, action)
                            else {
                                return;
                            };
                            let model = overlay.model.downgrade();
                            cx.spawn(async move |_, cx| {
                                let result = faustx_win32::write_clipboard_text(&command)
                                    .map_err(|error| error.to_string());
                                drop(model.update(cx, |model, cx| {
                                    model.report_whisper_copy(result);
                                    cx.notify();
                                }));
                            })
                            .detach();
                        }))
                }),
            )
            .child(Self::model_button(
                cx,
                row_id("done", id),
                tr(locale, "消去", "Dismiss"),
                move |model| model.workflow.dismiss_whisper(id),
            ));
        section_card(palette)
            .child(
                section_header(palette)
                    .gap_1()
                    .child(pill_badge(direction, direction_color, palette))
                    .child(div().font_semibold().child(trade.player.clone()))
                    .when(joined, |title| {
                        title.child(pill_badge(
                            tr(locale, "入室済み", "In area"),
                            colors.live_search,
                            palette,
                        ))
                    }),
            )
            .child(
                section_body()
                    .gap_1()
                    .child(div().child(trade.item_name.clone()))
                    .when(!details.is_empty(), |row| row.child(hint(cx, details)))
                    .child(actions),
            )
    }

    pub(super) fn live_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let state = &model.workflow;
        let count = state.watched.len();
        let can_check = model.can_submit() && count > 0;
        action_row()
            .child(badge(
                match locale {
                    Locale::Ja => format!("監視中 {count} 件"),
                    Locale::En => format!("{count} watched"),
                },
                if count == 0 {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().success
                },
            ))
            .child(
                Self::model_button(
                    cx,
                    "check-live",
                    tr(locale, "今すぐ確認", "Check now"),
                    Model::check_live,
                )
                .disabled(!can_check),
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
                .disabled(!can_check),
            )
    }

    pub(super) fn live_notifications(model: &Model, cx: &Context<Self>) -> Div {
        let state = &model.workflow;
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(state.live_status.as_ref().map(|message| {
                let text = message.text(locale);
                hint(cx, text.to_owned()).when(text.contains("429"), |line| {
                    line.text_color(cx.theme().warning)
                })
            }))
            .when(!state.notifications.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .child(
                            action_row()
                                .justify_between()
                                .child(badge(
                                    tr(locale, "新着通知", "New listings"),
                                    cx.theme().accent_foreground,
                                ))
                                .child(Self::model_button(
                                    cx,
                                    "clear-live-notifications",
                                    tr(locale, "通知クリア", "Clear notifications"),
                                    |model| model.workflow.notifications.clear(),
                                )),
                        )
                        .children(
                            state
                                .notifications
                                .iter()
                                .map(|row| Self::notification_row(&row.notice, row.id, locale, cx)),
                        ),
                )
            })
    }

    fn notification_row(
        notice: &LiveSearchNotification,
        index: usize,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Div {
        let count = notice.new_listings.len();
        let url = notice.official_trade_url.clone();
        list_row(cx)
            .child(
                action_row()
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("{} · {}", notice.title, notice.league)),
                    )
                    .children((notice.matched_target_count > 0).then(|| {
                        badge(tr(locale, "目標価格以下", "Target hit"), cx.theme().success)
                    })),
            )
            .child(hint(
                cx,
                match locale {
                    Locale::Ja => format!("新着 {count} 件"),
                    Locale::En => format!("{count} new listings"),
                },
            ))
            .children(notice.new_listings.iter().map(|listing| {
                action_row()
                    .child(format!(
                        "{} · {} {} · {}",
                        listing.item_name,
                        listing.amount,
                        listing.currency,
                        listing.account_name.as_deref().unwrap_or("—")
                    ))
                    .children(
                        notice
                            .matched_target_listings
                            .iter()
                            .any(|matched| matched.id == listing.id)
                            .then(|| {
                                badge(tr(locale, "目標価格以下", "Target hit"), cx.theme().success)
                            }),
                    )
            }))
            .child(Self::trade_button(
                cx,
                row_id("open-live", index),
                tr(locale, "公式 Trade を開く", "Open official Trade"),
                move |_| url.clone(),
            ))
    }

    pub(super) fn bulk_panel(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let palette = active_palette(model);
        let label = tr(
            locale,
            "通貨名と数量を1行ずつ入力",
            "Enter one currency and quantity per line",
        );
        let controls = command_card(palette)
            .child(section_header(palette).child(heading(tr(
                locale,
                "バルク査定",
                "Bulk appraisal",
            ))))
            .child(
                section_body()
                    .child(hint(
                        cx,
                        format!(
                            "{} · {}",
                            game_label(model.market.game),
                            model.market.league
                        ),
                    ))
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
                                Self::clipboard_button(
                                    cx,
                                    "assess-clipboard",
                                    tr(locale, "クリップボードから査定", "Appraise clipboard"),
                                    Model::assess_bulk_clipboard,
                                )
                                .disabled(!model.can_submit()),
                            ),
                    )
                    .children(model.workflow.bulk_cache_warning.as_ref().map(|error| {
                        hint(
                            cx,
                            format!(
                                "{} · {error}",
                                tr(
                                    locale,
                                    "相場キャッシュの読み込みに失敗しました",
                                    "Could not load cached rates"
                                )
                            ),
                        )
                    })),
            );
        column().child(controls).children(
            model
                .workflow
                .bulk
                .as_ref()
                .map(|report| Self::bulk_result(report, locale, palette, cx)),
        )
    }

    fn bulk_result(
        report: &BulkValuationReport,
        locale: Locale,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let base = match report.game {
            GameVersion::Poe1 => tr(locale, "カオス", "Chaos"),
            GameVersion::Poe2 => tr(locale, "高貴", "Exalted"),
        };
        let divine = report.total_divine.map_or_else(
            || tr(locale, "Divine 換算なし", "Divine equivalent unavailable").to_owned(),
            |total| format!("≈ {total:.4} Divine"),
        );
        let total = format!(
            "{} {:.4} {base} · {divine}",
            tr(locale, "合計", "Total"),
            report.total_base
        );
        let amount_color = rgb(category_text(palette.categories().currency, palette.panel));
        let rows = div().flex().flex_col().gap_1()
            .children(report.valued.iter().map(|item| {
                let name = item.localized_name.as_ref().map_or_else(
                    || item.input.query.clone(), |name| if name.ja.trim().is_empty() { name.en.clone() }
                    else if name.en.trim().is_empty() || name.en == name.ja { name.ja.clone() }
                    else { format!("{} / {}", name.get(locale), name.get(other_locale(locale))) },
                );
                list_row(cx).child(div().flex().flex_wrap().items_center().gap_2().w_full()
                    .child(div().font_semibold().child(name))
                    .child(div().flex_1().text_right().font_semibold().text_color(amount_color).child(format!(
                    "{} × {:.4} {base} = {:.4} {base}{}",
                    item.quantity, item.unit_base_price, item.subtotal_base_price,
                    if item.used_custom_rate { tr(locale, " · カスタムレート", " · Custom rate") }
                    else if item.source == Some(ReferenceSource::PoeNinja) { " · poe.ninja" }
                    else { "" }
                )))).children(item.unit_divine_price.zip(item.subtotal_divine).map(|(unit, subtotal)|
                    hint(cx, format!("{} × {unit:.4} div = {subtotal:.4} div", item.quantity)).w_full().text_right()
                ))
            }))
            .when(!report.unvalued.is_empty(), |panel| panel
                .child(heading(tr(locale, "未査定", "Unvalued")))
                .children(report.unvalued.iter().map(|item| div().child(format!("{} × {}", item.query, item.quantity)))))
            .when(report.divine_rate.is_none() || !report.unvalued.is_empty(), |panel| panel.child(hint(cx, tr(
                locale,
                "レートがない通貨は「相場・査定」で相場更新、またはカスタムレート設定後に再査定してください。",
                "For currencies with missing rates, update Currency Exchange or set a custom rate, then appraise again.",
            ))));
        titled_card(palette, total, rows)
    }
}

fn row_id(action: &str, index: usize) -> SharedString {
    format!("workflow-{action}-{index}").into()
}

fn column() -> Div {
    div().flex().flex_col().gap_2()
}

fn action_row() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

fn list_row(cx: &Context<Overlay>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
}

fn other_locale(locale: Locale) -> Locale {
    match locale {
        Locale::Ja => Locale::En,
        Locale::En => Locale::Ja,
    }
}
#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::*;
    use crate::settings::tests::TestDirectory;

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
