use faustx_data::{CurrencyRef, GameVersion, Locale, LookupKind, LookupRequest};
use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled, Window,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, px, rgb,
};

use crate::{
    model::{Model, WatchPairError},
    overlay::{
        Field, Overlay, SelectionButton, active_palette, hint, pill_badge,
        price::{currency_icon_sized, major_currency_names},
        section_body, segment, tr,
    },
    settings::{MajorCurrency, WatchedCurrencyRate},
};

pub(in crate::overlay) struct CurrencyRegistration {
    game: GameVersion,
    pub(super) open: bool,
    pub(in crate::overlay) selected: Option<String>,
    to: MajorCurrency,
}

impl CurrencyRegistration {
    pub(in crate::overlay) fn new(game: GameVersion) -> Self {
        Self {
            game,
            open: false,
            selected: None,
            to: MajorCurrency::Base,
        }
    }
}

impl Overlay {
    pub(in crate::overlay) fn watch_currency_placeholder(locale: Locale) -> &'static str {
        tr(locale, "通貨名を入力してください", "Enter a currency name")
    }

    pub(in crate::overlay) fn sync_currency_registration(
        &mut self,
        game: GameVersion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.currency_registration.game != game {
            self.currency_registration = CurrencyRegistration::new(game);
            self.clear_currency_input(window, cx);
        }
    }

    fn clear_currency_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = Field::WatchCurrency;
        self.preedit[field as usize] = None;
        self.values[field as usize] = SharedString::default();
        self.input(field).update(cx, |state, cx| {
            state.set_value("", window, cx);
        });
    }

    pub(super) fn currency_registration_form(&self, model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let game = model.market.game;
        let palette = active_palette(model);
        let composing = self.is_composing(Field::WatchCurrency);
        let selected = self.currency_registration.selected.as_deref();
        let pair = selected.map(|from_id| WatchedCurrencyRate {
            from_id: from_id.into(),
            to: self.currency_registration.to,
        });
        let error = pair
            .as_ref()
            .and_then(|pair| model.validate_watch_pair(pair).err());
        let search = Input::new(self.input(Field::WatchCurrency))
            .small()
            .bg(rgb(palette.surface))
            .aria_label(tr(
                locale,
                "対象通貨を日英で検索",
                "Search for a currency in English or Japanese",
            ));
        let query = self.value(Field::WatchCurrency).trim();
        let candidates =
            (!composing && !query.is_empty()).then(|| currency_candidates(model, query));
        section_body()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(154.)).child(search))
                    .children(
                        selected
                            .and_then(|id| model.watch_currency_entry(id))
                            .map(|entry| {
                                pill_badge(
                                    currency_name(entry, locale).to_owned(),
                                    palette.categories().currency,
                                    palette,
                                )
                            }),
                    )
                    .child(self.currency_destinations(game, locale, cx))
                    .child(
                        Button::new("register-watched-currency")
                            .small()
                            .primary()
                            .label(tr(locale, "登録", "Add"))
                            .disabled(pair.is_none() || error.is_some() || composing)
                            .on_click(cx.listener(move |overlay, _, window, cx| {
                                if !overlay.is_composing(Field::WatchCurrency)
                                    && overlay.model.read(cx).market.game == game
                                {
                                    overlay.register_watched_currency(window, cx);
                                }
                            })),
                    ),
            )
            .children(error.map(|error| hint(cx, watch_pair_error(error, locale)).text_xs()))
            .children(candidates.map(|(entries, count)| {
                let remaining = count.saturating_sub(entries.len());
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(entries.is_empty().then(|| {
                        hint(
                            cx,
                            tr(
                                locale,
                                "一致する通貨がありません。",
                                "No matching currencies.",
                            ),
                        )
                        .text_xs()
                    }))
                    .child(
                        div().flex().flex_wrap().items_center().gap_1().children(
                            entries
                                .into_iter()
                                .map(|entry| self.currency_candidate(model, entry, cx)),
                        ),
                    )
                    .children((remaining > 0).then(|| {
                        let message = match locale {
                            Locale::Ja => format!(
                                "ほか {remaining} 件あります。さらに詳しく入力して絞り込んでください。"
                            ),
                            Locale::En => format!(
                                "{remaining} more matches. Type more to narrow results."
                            ),
                        };
                        hint(cx, message).text_xs()
                    }))
            }))
    }

    fn currency_destinations(&self, game: GameVersion, locale: Locale, cx: &Context<Self>) -> Div {
        segment(cx).children(
            [MajorCurrency::Base, MajorCurrency::Divine]
                .into_iter()
                .enumerate()
                .map(|(index, to)| {
                    let (ja, en) = major_currency_names(game, to);
                    Button::new(("watched-rate-to", index))
                        .small()
                        .label(tr(locale, ja, en))
                        .highlight_selected(self.currency_registration.to == to)
                        .on_click(cx.listener(move |overlay, _, _, cx| {
                            overlay.currency_registration.to = to;
                            cx.notify();
                        }))
                }),
        )
    }

    fn currency_candidate(
        &self,
        model: &Model,
        entry: CurrencyRef<'_>,
        cx: &Context<Self>,
    ) -> Button {
        let id: SharedString = entry.id.to_owned().into();
        let game = entry.game;
        let names = if entry.name.ja == entry.name.en || entry.name.ja.is_empty() {
            entry.name.en.to_owned()
        } else {
            format!("{} / {}", entry.name.ja, entry.name.en)
        };
        Button::new(SharedString::from(format!("watch-currency-candidate-{id}")))
            .small()
            .accessibility_label(names.clone())
            .highlight_selected(self.currency_registration.selected.as_deref() == Some(id.as_ref()))
            .child(currency_icon_sized(model, game, entry.name.en, None, 18.))
            .child(div().min_w_0().truncate().child(names))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                if !overlay.is_composing(Field::WatchCurrency)
                    && overlay.model.read(cx).market.game == game
                {
                    overlay.currency_registration.selected = Some(id.to_string());
                    cx.notify();
                }
            }))
    }

    fn register_watched_currency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from_id) = self.currency_registration.selected.clone() else {
            return;
        };
        let pair = WatchedCurrencyRate {
            from_id,
            to: self.currency_registration.to,
        };
        let added = self.model.update(cx, |model, cx| {
            let added = model.add_watched_rate(pair).is_ok();
            cx.notify();
            added
        });
        if added {
            self.currency_registration.open = false;
            self.currency_registration.selected = None;
            self.clear_currency_input(window, cx);
            cx.notify();
        }
    }
}

fn watch_pair_error(error: WatchPairError, locale: Locale) -> &'static str {
    match error {
        WatchPairError::UnknownCurrency => tr(
            locale,
            "対象通貨を選び直してください。",
            "Choose the source currency again.",
        ),
        WatchPairError::SameCurrency => tr(
            locale,
            "同じ通貨への換算は登録できません。",
            "Choose a different destination currency.",
        ),
        WatchPairError::Duplicate => tr(
            locale,
            "この通貨ペアは登録済みです。",
            "This currency pair is already registered.",
        ),
    }
}

pub(super) fn currency_candidates<'a>(
    model: &'a Model,
    query: &str,
) -> (Vec<CurrencyRef<'a>>, usize) {
    let query = query.trim();
    if query.is_empty() {
        return (Vec::new(), 0);
    }
    let game = model.market.game;
    let Some(index) = &model.dictionary else {
        return (Vec::new(), 0);
    };
    let (hits, count) = index.lookup_with_count(&LookupRequest {
        query: query.into(),
        game: Some(game),
        kind: Some(LookupKind::Currency),
        limit: Some(20),
    });
    let entries = hits
        .into_iter()
        .filter_map(|hit| model.watch_currency_entry(&hit.id))
        .collect();
    (entries, count)
}

pub(super) fn currency_name(entry: CurrencyRef<'_>, locale: Locale) -> &str {
    let label = entry.name.get(locale);
    if label.is_empty() {
        entry.name.en
    } else {
        label
    }
}
