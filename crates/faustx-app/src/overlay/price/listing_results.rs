use std::time::{SystemTime, UNIX_EPOCH};

use faustx_core::{
    GameVersion, Locale,
    trade_client::{
        LISTINGS_PER_FETCH, PriceCheckResult, PriceSummary, summarize_listings,
        unique_seller_listings,
    },
};
use faustx_data::CatalogView;
use faustx_win32::Command;
use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled,
    base::{Disableable, StyledExt},
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        theme::ActiveTheme,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use super::{
    currency_rates::display_listing_currency,
    listings::{ListingRow, listing_rows},
    table_row,
};
use crate::{
    model::{Message, Model},
    overlay::{
        Overlay, SelectionButton, badge, heading, hint, section_body, section_card, section_header,
        segment, tr,
    },
    settings::ListingCardSize,
    theme::{Palette, category_text, readable_text},
};

impl Overlay {
    pub(super) fn price_results(
        &self,
        prices: &PriceCheckResult,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let grouped = model.settings.grouped_listings;
        let revision = model.price_results_revision;
        let game = model.external_search.as_ref().map_or_else(
            || {
                model
                    .item
                    .as_ref()
                    .map_or(model.market.game, |item| item.item.game)
            },
            |search| search.query.game,
        );
        let catalog = model
            .dictionary
            .as_ref()
            .map(|catalog| catalog.as_ref() as &dyn CatalogView);
        let currency_name = |id| display_listing_currency(catalog, game, id, locale);
        let listings: Vec<_> = if model.settings.unique_seller_listings {
            unique_seller_listings(&prices.listings).collect()
        } else {
            prices.listings.iter().collect()
        };
        let excluded = prices.listings.len() - listings.len();
        let summary = summarize_listings(listings.iter().copied());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|time| i64::try_from(time.as_secs()).ok())
            .unwrap_or_default();
        let mut section = section_card(palette)
            .child(Self::results_heading(prices, excluded, model, palette, cx));
        if listings.is_empty() {
            return section.child(
                section_body()
                    .child(hint(
                        cx,
                        tr(
                            locale,
                            "価格付きの出品はありません。",
                            "No priced listings.",
                        ),
                    ))
                    .children(load_more_listings(prices, model, cx)),
            );
        }
        section = section.child(result_columns(locale, cx));
        let rows = listing_rows(listings, grouped, model.price_search_status);
        let amount_width = listing_amount_width(rows.iter().map(|row| row.amount));
        for (index, listing) in rows.into_iter().enumerate() {
            let has_card = listing.first_detailed_item().is_some();
            let row = result_cells(
                cx,
                listing_price_cell(
                    &listing,
                    (currency_name(listing.currency), amount_width),
                    index,
                    locale,
                    palette,
                    (!has_card, model.settings.hide_seller_names),
                    cx,
                )
                .children(listing_whisper_button(&listing, model, game, cx)),
                div().child(listing.level_label()),
                hint(cx, listing.indexed_label(now, locale)),
            )
            .relative()
            .children(
                self.listing_hover
                    .fixture
                    .as_ref()
                    .and_then(|fixture| fixture.row_probe(index)),
            );
            section = section.child(attach_listing_actions(row, &listing, revision, cx));
        }
        section.child(
            section_body()
                .bg(rgb(palette.surface))
                .gap_1()
                .child(listing_summary(&summary, currency_name, locale, cx))
                .children(load_more_listings(prices, model, cx)),
        )
    }

    fn results_heading(
        prices: &PriceCheckResult,
        excluded: usize,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let grouped = model.settings.grouped_listings;
        let total = prices
            .total
            .map_or_else(|| "—".to_owned(), |total| total.to_string());
        let league = &model.market.league;
        let count = prices.listings.len();
        let summary = match locale {
            Locale::Ja => format!("{league}: 候補 {total} 件 / 取得 {count} 件"),
            Locale::En => format!("{league}: {total} matches / {count} fetched"),
        };
        section_header(palette)
            .child(heading(tr(locale, "価格一覧", "Price listings")))
            .child(hint(cx, summary).text_xs())
            .when(!prices.listings.is_empty(), |row| {
                row.child(
                    segment(cx).ml_auto().children(
                        [
                            (true, "grouped-prices", tr(locale, "まとめ", "Grouped")),
                            (false, "individual-prices", tr(locale, "個別", "Individual")),
                        ]
                        .map(|(value, id, label)| {
                            Button::new(id)
                                .small()
                                .ghost()
                                .label(label)
                                .tooltip(if value {
                                    tr(
                                        locale,
                                        "同じ通貨・価格の出品をまとめる",
                                        "Group listings with the same currency and price",
                                    )
                                } else {
                                    tr(locale, "出品を1件ずつ表示", "Show individual listings")
                                })
                                .highlight_selected(value == grouped)
                                .on_click(cx.listener(move |overlay, _, _, cx| {
                                    overlay.set_listing_grouping(value, cx);
                                }))
                        }),
                    ),
                )
                .child(
                    Checkbox::new("unique-sellers")
                        .label(tr(locale, "1人1件", "Unique sellers"))
                        .tooltip(tr(
                            locale,
                            "同じ出品者は先頭の1件のみ表示",
                            "Show only the first listing per seller",
                        ))
                        .checked(model.settings.unique_seller_listings)
                        .on_click(cx.listener(|overlay, checked, _, cx| {
                            overlay.model.update(cx, |model, cx| {
                                model.set_unique_seller_listings(*checked);
                                cx.notify();
                            });
                        })),
                )
                .when(!grouped, |row| {
                    row.child(Self::listing_card_size_controls(model, cx))
                })
                .when(excluded > 0, |row| {
                    row.child(
                        hint(
                            cx,
                            match locale {
                                Locale::Ja => format!("重複 {excluded} 件を除外"),
                                Locale::En => format!("{excluded} duplicates hidden"),
                            },
                        )
                        .text_xs(),
                    )
                })
            })
    }

    fn listing_card_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        segment(cx)
            .child(hint(cx, tr(locale, "カード", "Card")).pl_1().text_xs())
            .children(
                [
                    (ListingCardSize::Small, "listing-card-small", tr(locale, "小", "S")),
                    (ListingCardSize::Medium, "listing-card-medium", tr(locale, "中", "M")),
                    (ListingCardSize::Large, "listing-card-large", tr(locale, "大", "L")),
                ]
                .map(|(size, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.listing_card_size = size;
                    })
                    .ghost()
                    .highlight_selected(model.settings.listing_card_size == size)
                    .tooltip(tr(
                        locale,
                        "価格行のカードが長いときは、行にカーソルを置いて Ctrl＋ホイールでスクロール",
                        "For long cards, hover the price row and scroll with Ctrl + mouse wheel",
                    ))
                }),
            )
    }

    pub(super) fn set_listing_grouping(&mut self, grouped: bool, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            model.set_grouped_listings(grouped);
            cx.notify();
        });
    }
}

fn attach_listing_actions(
    row: Div,
    listing: &ListingRow<'_>,
    revision: u64,
    cx: &Context<Overlay>,
) -> impl IntoElement {
    let whisper = listing.first_listing.purchase_whisper().map(str::to_owned);
    let listing_id = SharedString::from(listing.first_listing.id.clone());
    let row = row
        .id(listing_id.clone())
        .when_some(whisper, |row, whisper| {
            row.cursor_pointer()
                .on_click(cx.listener(move |overlay, _, _, cx| {
                    overlay.copy_price_text(
                        &whisper,
                        Message::new("購入ウィスパーをコピーしました", "Purchase whisper copied"),
                        cx,
                    );
                }))
        })
        .when(listing.first_detailed_item().is_some(), |row| {
            let scroll_id = listing_id.clone();
            row.on_hover(cx.listener(move |overlay, hovered, window, cx| {
                overlay.listing_hover_changed(&listing_id, revision, *hovered, window, cx);
            }))
            .on_scroll(cx.listener(move |overlay, event, window, cx| {
                overlay.scroll_listing_card(&scroll_id, event, window, cx);
            }))
        });
    div().id(("listing-results", revision)).child(row)
}

fn listing_whisper_button(
    listing: &ListingRow<'_>,
    model: &Model,
    game: GameVersion,
    cx: &Context<Overlay>,
) -> Option<Button> {
    let text = listing
        .sendable_purchase_whisper(model.settings.chat_mode)?
        .to_owned();
    let locale = model.locale;
    Some(
        Button::new("send-purchase-whisper")
            .small()
            .secondary()
            .label(tr(locale, "送信", "Send"))
            .tooltip(tr(
                locale,
                "購入ウィスパーをゲーム内チャットに送信",
                "Send the purchase whisper to game chat",
            ))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                cx.stop_propagation();
                drop(overlay.commands.unbounded_send(Command::PriceChatAction {
                    text: text.clone(),
                    game,
                }));
            })),
    )
}

fn listing_summary<'a>(
    summary: &'a PriceSummary,
    currency_name: impl Fn(&'a str) -> &'a str,
    locale: Locale,
    cx: &Context<Overlay>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .pt_1()
        .children(summary.by_currency.iter().map(|(currency, stats)| {
            let currency = currency_name(currency);
            hint(
                cx,
                format!(
                    "{currency} · {} {} · {} {} · {} {}",
                    stats.count,
                    tr(locale, "件", "listings"),
                    tr(locale, "最安", "Min"),
                    stats.minimum,
                    tr(locale, "中央値", "Median"),
                    stats.median,
                ),
            )
            .text_xs()
        }))
}

fn load_more_listings(
    prices: &PriceCheckResult,
    model: &Model,
    cx: &Context<Overlay>,
) -> Option<Div> {
    let remaining = prices.remaining_ids.len();
    if remaining == 0 {
        return None;
    }
    let count = remaining.min(LISTINGS_PER_FETCH);
    let label = match model.locale {
        Locale::Ja => format!("さらに {count} 件取得（残り {remaining} 件）"),
        Locale::En => format!("Load {count} more ({remaining} left)"),
    };
    let wait = model.trade_retry_wait();
    Some(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pt_1()
            .child(
                Overlay::model_button(cx, "load-more-listings", label, Model::fetch_more_prices)
                    .disabled(!model.can_submit() || wait.is_some()),
            )
            .children(wait.map(|wait| {
                let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() != 0);
                hint(
                    cx,
                    match model.locale {
                        Locale::Ja => format!("429 · {seconds} 秒後に再試行"),
                        Locale::En => format!("429 · retry in {seconds} s"),
                    },
                )
                .text_xs()
            })),
    )
}

fn listing_amount_width(amounts: impl IntoIterator<Item = f64>) -> f32 {
    amounts
        .into_iter()
        .map(|amount| {
            amount
                .to_string()
                .chars()
                .map(|c| if c.is_ascii_digit() { 8.5 } else { 4.5 })
                .sum::<f32>()
                + 3.0
        })
        .fold(18.0, f32::max)
}

fn listing_price_cell(
    listing: &ListingRow<'_>,
    (currency, amount_width): (&str, f32),
    index: usize,
    locale: Locale,
    palette: Palette,
    (show_badge_tooltips, hide_seller_names): (bool, bool),
    cx: &Context<Overlay>,
) -> Div {
    let whisper_hint = listing.purchase_whisper_tooltip(locale);
    let mut price = currency.to_owned();
    if listing.count > 1 {
        use std::fmt::Write as _;
        let _written = write!(price, "  ·  ×{}", listing.count);
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .font_semibold()
                .text_color(rgb(category_text(
                    palette.categories().currency,
                    palette.panel,
                )))
                .child(
                    div()
                        .w(px(amount_width))
                        .flex_shrink_0()
                        .text_right()
                        .whitespace_nowrap()
                        .child(listing.amount.to_string()),
                )
                .child(div().w(px(16.)).flex_shrink_0().text_center().child("×"))
                .child(price)
                .id(("purchase-whisper", index))
                .tooltip(move |window, cx| Tooltip::new(whisper_hint).build(window, cx)),
        )
        .when(listing.has_afk, |cell| {
            cell.child(
                badge(
                    "AFK",
                    rgb(readable_text(palette.warning, palette.surface)).into(),
                )
                .id(("seller-afk", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(locale, "出品者が離席中 (AFK) です", "Seller is AFK"))
                            .build(window, cx)
                    })
                }),
            )
        })
        .when(listing.has_offline, |cell| {
            cell.child(
                badge(
                    tr(locale, "オフライン", "Offline"),
                    rgb(readable_text(palette.danger, palette.surface)).into(),
                )
                .id(("seller-offline", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(locale, "出品者がオフラインです", "Seller is offline"))
                            .build(window, cx)
                    })
                }),
            )
        })
        .when(listing.tab_wide_price, |cell| {
            cell.child(
                badge(
                    "?",
                    rgb(readable_text(palette.warning, palette.surface)).into(),
                )
                .id(("tab-wide-price", index))
                .when(show_badge_tooltips, |badge| {
                    badge.tooltip(move |window, cx| {
                        Tooltip::new(tr(
                            locale,
                            "タブ一括値付け（ダンプタブ）の可能性",
                            "Tab-wide price (possible dump tab)",
                        ))
                        .build(window, cx)
                    })
                }),
            )
        })
        .children(
            listing
                .account_label(hide_seller_names)
                .map(|account| hint(cx, account.into_owned()).text_xs()),
        )
}

fn result_columns(locale: Locale, cx: &Context<Overlay>) -> Div {
    result_cells(
        cx,
        hint(cx, tr(locale, "価格", "Price")),
        hint(cx, "ilvl"),
        hint(cx, tr(locale, "出品日時", "Listed")),
    )
    .bg(cx.theme().secondary)
    .text_xs()
}

fn result_cells(cx: &Context<Overlay>, price: Div, level: Div, indexed: Div) -> Div {
    table_row(cx)
        .child(price.flex_1().min_w_0())
        .child(level.w(px(62.)).flex_shrink_0().text_right())
        .child(indexed.w(px(124.)).flex_shrink_0().text_right())
}

#[cfg(test)]
mod tests {
    #[test]
    fn amount_width_fits_displayed_values() {
        use super::listing_amount_width;
        assert!((listing_amount_width([]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.5]) - 24.5).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0, 1234.0]) - 37.0).abs() < f32::EPSILON);
    }
}
