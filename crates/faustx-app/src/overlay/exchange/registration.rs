use faustx_data::{CurrencyRef, GameVersion, Locale, LookupKind, LookupRequest};
use gpui_kit::{
    Context, Div, ParentElement, SharedString, Styled, Window,
    assets::IconName,
    base::{Disableable, StyledExt},
    component::{
        Icon, Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    div,
    prelude::FluentBuilder,
    rgb,
};

use crate::{
    model::{Model, WatchPairError},
    overlay::{
        Field, Overlay, SelectionButton, active_palette, hint,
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

    pub(super) fn currency_registration_form(
        &self,
        model: &Model,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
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
        let query = self.value(Field::WatchCurrency).trim();
        let search = Input::new(self.input(Field::WatchCurrency))
            .when(compact, Sizable::small)
            .prefix(Icon::new(IconName::Search).small())
            .cleanable(!composing)
            .bg(rgb(palette.surface))
            .aria_label(tr(
                locale,
                "通貨名を日本語または英語で検索",
                "Search for a currency in English or Japanese",
            ));

        section_body()
            .gap_3()
            .p_4()
            .when(compact, |body| body.gap_2().p_2())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!compact, |form| {
                        form.child(div().font_semibold().child(tr(
                            locale,
                            "相場を調べたい通貨",
                            "Currency to track",
                        )))
                    })
                    .child(search)
                    .when(!composing, |list| {
                        list.child(self.currency_matches(model, query, compact, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .pt_3()
                    .when(compact, |actions| actions.pt_2().gap_1())
                    .child(
                        div()
                            .font_semibold()
                            .child(tr(locale, "換算先", "Quote in")),
                    )
                    .child(self.currency_destinations(game, locale, cx))
                    .child(
                        Button::new("register-watched-currency")
                            .when(compact, Sizable::small)
                            .primary()
                            .ml_auto()
                            .icon(IconName::Plus)
                            .label(tr(locale, "登録する", "Add pair"))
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
            .children(error.map(|error| {
                hint(cx, watch_pair_error(error, locale)).text_color(rgb(
                    crate::theme::category_text(palette.warning, palette.panel),
                ))
            }))
    }

    fn currency_matches(
        &self,
        model: &Model,
        query: &str,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let locale = model.locale;
        let suggestions = query.is_empty();
        if !suggestions
            && let Some(entry) = self
                .currency_registration
                .selected
                .as_deref()
                .and_then(|id| model.watch_currency_entry(id))
        {
            return div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(self.currency_candidate(model, entry, false, cx))
                .child(
                    Button::new("reselect-currency")
                        .small()
                        .ghost()
                        .label(tr(locale, "選び直す", "Change"))
                        .on_click(cx.listener(|overlay, _, _, cx| {
                            overlay.currency_registration.selected = None;
                            cx.notify();
                        })),
                );
        }
        let (entries, count) = if suggestions {
            let entries = suggested_currencies(model);
            let count = entries.len();
            (entries, count)
        } else {
            currency_candidates(model, query)
        };
        if entries.is_empty() {
            let message = if model.dictionary.is_none() {
                tr(locale, "通貨辞書を読み込んでいます…", "Loading currencies…")
            } else if suggestions {
                tr(
                    locale,
                    "日本語または英語の通貨名で検索できます。",
                    "Search by name in English or Japanese.",
                )
            } else {
                tr(
                    locale,
                    "該当する通貨がありません。名前の一部で検索してみてください。",
                    "No matches. Try a shorter name.",
                )
            };
            return hint(cx, message);
        }
        let remaining = count.saturating_sub(entries.len());
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .when(suggestions && !compact, |list| {
                list.child(hint(cx, tr(locale, "よく使う通貨", "Common currencies")).text_xs())
            })
            .child(
                div().flex().flex_wrap().gap_1p5().children(
                    entries
                        .into_iter()
                        .map(|entry| self.currency_candidate(model, entry, suggestions, cx)),
                ),
            )
            .children((remaining > 0).then(|| {
                let message = match locale {
                    Locale::Ja => {
                        format!("ほか {remaining} 件あります。通貨名をさらに入力して絞り込めます。")
                    }
                    Locale::En => format!("{remaining} more matches. Type more to narrow results."),
                };
                hint(cx, message).text_xs()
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
        short: bool,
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
            .when(!short || model.resolved_font_size() > 18, Sizable::small)
            .max_w_full()
            .accessibility_label(names.clone())
            .tooltip(names.clone())
            .highlight_selected(self.currency_registration.selected.as_deref() == Some(id.as_ref()))
            .child(currency_icon_sized(model, game, entry.name.en, None, 18.))
            .child(div().min_w_0().truncate().child(if short {
                currency_name(entry, model.locale).to_owned()
            } else {
                names
            }))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                if !overlay.is_composing(Field::WatchCurrency)
                    && overlay.model.read(cx).market.game == game
                {
                    overlay.currency_registration.selected = Some(id.to_string());
                    overlay.scroll_to_top();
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
            self.focus_overlay(window, cx);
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

pub(super) fn suggested_currencies(model: &Model) -> Vec<CurrencyRef<'_>> {
    let other = match model.market.game {
        GameVersion::Poe1 => "exalted",
        GameVersion::Poe2 => "chaos",
    };
    ["divine", other, "annul", "alch", "regal"]
        .into_iter()
        .filter_map(|id| model.watch_currency_entry(id))
        .take(4)
        .collect()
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
