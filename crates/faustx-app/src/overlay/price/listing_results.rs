use faustx_core::{
    GameVersion, Locale,
    trade_client::{
        ExtraMajorSearchStatus, LISTINGS_PER_FETCH, PriceCheckResult, PriceSummary,
        summarize_listings,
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
    listings::{ListingRow, listing_rows, sort_listing_rows, visible_listings},
    table_row,
};
use crate::{
    listing_sort::{ListingSort, ListingSortColumn},
    model::{Message, Model},
    overlay::{
        Overlay, SelectionButton, badge, heading, hint, pill_badge, section_body, section_card,
        section_header, segment, tr,
    },
    theme::{Palette, category_text, readable_text},
    worker::now,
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
        let rates = &model.listing_market.rates;
        let listings = visible_listings(
            &prices.listings,
            model.settings.unique_seller_listings,
            rates,
        );
        let excluded = prices.listings.len() - listings.len();
        let summary = summarize_listings(listings.iter().copied());
        let now = now().map_or(0, |secs| i64::try_from(secs).unwrap_or_default());
        let mut section =
            section_card(palette).child(Self::results_heading(prices, model, palette, cx));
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
        let mut rows = listing_rows(listings, grouped, model.price_search_status);
        let show_experience = rows.iter().any(ListingRow::has_experience);
        sort_listing_rows(&mut rows, model.listing_sort, rates, show_experience);
        section = section.child(result_columns(
            locale,
            show_experience,
            model.listing_sort,
            cx,
        ));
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
                    !has_card,
                )
                .children(listing_whisper_button(&listing, model, game, cx)),
                div().child(if show_experience {
                    listing.experience_label().unwrap_or_else(|| "—".into())
                } else {
                    listing.level_label()
                }),
                hint(cx, listing.indexed_label(now, locale)),
                show_experience,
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
                .children(
                    [
                        excluded_listings_note(excluded, locale),
                        extra_major_search_note(model.listing_market.extra_search, game, locale),
                    ]
                    .into_iter()
                    .flatten()
                    .map(|text| hint(cx, text).text_xs()),
                )
                .children(load_more_listings(prices, model, cx)),
        )
    }

    fn results_heading(
        prices: &PriceCheckResult,
        model: &Model,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let grouped = model.settings.grouped_listings;
        let total = prices.total.map_or_else(
            || "—".to_owned(),
            |total| match locale {
                Locale::Ja => format!("{total}件"),
                Locale::En => total.to_string(),
            },
        );
        section_header(palette)
            .py_0p5()
            .gap_1p5()
            .child(heading(tr(locale, "価格一覧", "Listings")))
            .child(pill_badge(total, palette.highlight, palette))
            .when(!prices.listings.is_empty(), |row| {
                row.child(
                    segment(cx).ml_auto().children(
                        [
                            (true, "grouped-prices", tr(locale, "まとめ", "Group")),
                            (false, "individual-prices", tr(locale, "個別", "List")),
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
                        .label(tr(locale, "1人1件", "Unique"))
                        .tooltip(tr(
                            locale,
                            "出品者ごとに換算価格が最安の1件を表示",
                            "Show the cheapest listing per seller by market price",
                        ))
                        .checked(model.settings.unique_seller_listings)
                        .on_click(cx.listener(|overlay, checked, _, cx| {
                            overlay.model.update(cx, |model, cx| {
                                model.set_unique_seller_listings(*checked);
                                cx.notify();
                            });
                        })),
                )
            })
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
    let retry = model.trade_retry_notice();
    Some(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pt_1()
            .child(
                Overlay::model_button(cx, "load-more-listings", label, Model::fetch_more_prices)
                    .disabled(!model.can_submit() || retry.is_some()),
            )
            .children(retry.map(|notice| hint(cx, notice.text(model.locale).to_owned()).text_xs())),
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
    show_badge_tooltips: bool,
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
}

fn excluded_listings_note(excluded: usize, locale: Locale) -> Option<String> {
    (excluded > 0).then(|| match locale {
        Locale::Ja => format!("重複 {excluded} 件を除外"),
        Locale::En => format!("{excluded} duplicates hidden"),
    })
}

fn extra_major_search_note(
    status: ExtraMajorSearchStatus,
    game: GameVersion,
    locale: Locale,
) -> Option<String> {
    use ExtraMajorSearchStatus::{Merged, SkippedForRateLimit, Unavailable};

    let currencies = match game {
        GameVersion::Poe1 => "Chaos/Divine",
        GameVersion::Poe2 => "Exalted/Divine",
    };
    match (status, locale) {
        (Merged(0) | ExtraMajorSearchStatus::None, _) => None,
        (Merged(count), Locale::Ja) => {
            Some(format!("主力通貨（{currencies}）の追加検索で +{count} 件"))
        }
        (Merged(count), Locale::En) => Some(format!("+{count} listings from {currencies} search")),
        (SkippedForRateLimit, Locale::Ja) => {
            Some("レート制限のため主力通貨の追加検索を省略".into())
        }
        (SkippedForRateLimit, Locale::En) => {
            Some("Major-currency search skipped due to rate limits".into())
        }
        (Unavailable, Locale::Ja) => Some("主力通貨の追加検索結果を取得できませんでした".into()),
        (Unavailable, Locale::En) => Some("Major-currency search results unavailable".into()),
    }
}

fn result_columns(
    locale: Locale,
    show_experience: bool,
    sort: ListingSort,
    cx: &Context<Overlay>,
) -> Div {
    use ListingSortColumn::{Level, Listed, Price};

    let foreground = cx.theme().foreground;
    let header = |column, id, label, tooltip| {
        let text = if sort.column == column {
            format!("{label} {}", sort.direction.arrow())
        } else {
            String::from(label)
        };
        div().child(
            hint(cx, text)
                .id(id)
                .cursor_pointer()
                .hover(move |style| style.text_color(foreground))
                .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
                .on_click(cx.listener(move |overlay, _, _, cx| {
                    overlay.clear_listing_hover();
                    overlay.model.update(cx, |model, cx| {
                        model.listing_sort.select(column);
                        cx.notify();
                    });
                })),
        )
    };
    let (level, level_tooltip) = if show_experience {
        (
            tr(locale, "経験値 (百万)", "XP (M)"),
            tr(locale, "蓄積経験値で並べ替え", "Sort by stored experience"),
        )
    } else {
        (
            "ilvl",
            tr(locale, "アイテムレベルで並べ替え", "Sort by item level"),
        )
    };
    result_cells(
        cx,
        header(
            Price,
            "sort-listing-price",
            tr(locale, "価格", "Price"),
            tr(
                locale,
                "実勢レートで換算した価格で並べ替え",
                "Sort by market-adjusted price",
            ),
        ),
        header(Level, "sort-listing-level", level, level_tooltip),
        header(
            Listed,
            "sort-listing-date",
            tr(locale, "出品日時", "Listed"),
            tr(locale, "出品日時で並べ替え", "Sort by listing time"),
        ),
        show_experience,
    )
    .bg(cx.theme().secondary)
    .text_xs()
}

fn result_cells(
    cx: &Context<Overlay>,
    price: Div,
    level: Div,
    indexed: Div,
    show_experience: bool,
) -> Div {
    table_row(cx)
        .child(price.flex_1().min_w_0())
        .child(
            level
                .w(px(if show_experience { 124. } else { 62. }))
                .flex_shrink_0()
                .truncate()
                .text_right(),
        )
        .child(indexed.w(px(124.)).flex_shrink_0().text_right())
}

#[cfg(test)]
mod tests {
    use super::{ExtraMajorSearchStatus, GameVersion, Locale, extra_major_search_note};

    #[test]
    fn extra_search_notes_show_the_game_pair_and_hide_empty_merges() {
        use ExtraMajorSearchStatus::{Merged, SkippedForRateLimit};

        assert_eq!(
            extra_major_search_note(Merged(2), GameVersion::Poe1, Locale::Ja).as_deref(),
            Some("主力通貨（Chaos/Divine）の追加検索で +2 件"),
        );
        assert_eq!(
            extra_major_search_note(Merged(3), GameVersion::Poe2, Locale::En).as_deref(),
            Some("+3 listings from Exalted/Divine search"),
        );
        assert!(extra_major_search_note(Merged(0), GameVersion::Poe1, Locale::En).is_none());
        for locale in [Locale::Ja, Locale::En] {
            assert!(
                extra_major_search_note(SkippedForRateLimit, GameVersion::Poe2, locale).is_some()
            );
        }
    }

    #[test]
    fn amount_width_fits_displayed_values() {
        use super::listing_amount_width;
        assert!((listing_amount_width([]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0]) - 18.0).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.5]) - 24.5).abs() < f32::EPSILON);
        assert!((listing_amount_width([1.0, 1234.0]) - 37.0).abs() < f32::EPSILON);
    }
}
