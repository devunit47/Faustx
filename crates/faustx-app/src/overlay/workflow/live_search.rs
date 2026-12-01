use faustx_core::{Locale, live_search::LiveSearchNotification};
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::{Disableable, StyledExt},
    component::button::ButtonVariants,
    div, rgb,
};

use super::{action_row, row_id};
use crate::{
    model::Model,
    overlay::{
        Overlay, SelectionButton, active_palette, game_tag, hint, pill_badge, section_body,
        section_card, section_header, tr,
    },
    theme::{Palette, category_text, tint},
};

impl Overlay {
    pub(in crate::overlay) fn live_controls(model: &Model, cx: &Context<Self>) -> Div {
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
