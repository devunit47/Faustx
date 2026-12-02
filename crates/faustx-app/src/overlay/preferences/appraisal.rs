use faustx_win32::CopyMode;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{Sizable, button::ButtonVariants, switch::Switch},
    div,
};

use super::{Model, Overlay, setting_group, setting_hint, setting_row, setting_toggle, tr};
use crate::{
    overlay::{SelectionButton, segment},
    settings::{ListingCardSize, PriceWindowHeight, PriceWindowSizePreset},
};

impl Overlay {
    pub(super) fn appraisal_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Self::appraisal_search_controls(model, cx))
            .child(
                setting_group(tr(locale, "価格チェック画面と結果", "Window and results"))
                    .child(Self::price_window_size_controls(model, cx))
                    .child(Self::price_window_height_controls(model, cx))
                    .child(Self::listing_card_size_controls(model, cx))
                    .child(Self::initial_pin_control(model, cx)),
            )
    }

    fn price_window_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(locale, "価格チェック画面の幅", "Price Check window width"),
            None,
            segment(cx).children(
                [
                    (
                        PriceWindowSizePreset::Compact,
                        "price-window-compact",
                        tr(locale, "小", "Compact"),
                    ),
                    (
                        PriceWindowSizePreset::Standard,
                        "price-window-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        PriceWindowSizePreset::Wide,
                        "price-window-wide",
                        tr(locale, "大", "Wide"),
                    ),
                ]
                .map(|(preset, id, name)| {
                    let (width, _) = preset.dimensions(PriceWindowHeight::Standard);
                    Self::model_button(cx, id, format!("{name} ({width})"), move |model| {
                        model.settings.price_window_size = Some(preset);
                    })
                    .ghost()
                    .highlight_selected(
                        model.settings.price_window_size.unwrap_or_default() == preset,
                    )
                }),
            ),
        )
    }

    fn price_window_height_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(
                locale,
                "価格チェック画面の高さ",
                "Price Check window height",
            ),
            None,
            segment(cx).children(
                [
                    (
                        PriceWindowHeight::Standard,
                        "price-window-height-standard",
                        tr(locale, "標準", "Standard"),
                    ),
                    (
                        PriceWindowHeight::Tall,
                        "price-window-height-tall",
                        tr(locale, "高め", "Tall"),
                    ),
                    (
                        PriceWindowHeight::Taller,
                        "price-window-height-taller",
                        tr(locale, "さらに高め", "Taller"),
                    ),
                ]
                .map(|(height, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.price_window_height = height;
                    })
                    .ghost()
                    .highlight_selected(model.settings.price_window_height == height)
                }),
            ),
        )
    }

    fn listing_card_size_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
            tr(
                locale,
                "価格一覧のホバーカードサイズ",
                "Listing hover card size",
            ),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "長いカードは行にカーソルを置き、Ctrl＋ホイールでスクロールできます。",
                    "For long cards, hover the listing row and scroll with Ctrl + mouse wheel.",
                ),
            )),
            segment(cx).children(
                [
                    (
                        ListingCardSize::Small,
                        "listing-card-small",
                        tr(locale, "小", "Small"),
                    ),
                    (
                        ListingCardSize::Medium,
                        "listing-card-medium",
                        tr(locale, "中", "Medium"),
                    ),
                    (
                        ListingCardSize::Large,
                        "listing-card-large",
                        tr(locale, "大", "Large"),
                    ),
                ]
                .map(|(size, id, label)| {
                    Self::model_button(cx, id, label, move |model| {
                        model.settings.listing_card_size = size;
                    })
                    .ghost()
                    .highlight_selected(model.settings.listing_card_size == size)
                }),
            ),
        )
    }

    fn copy_method_control(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_row(
                tr(locale, "アイテム情報のコピー方法", "Item copy method"),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "価格チェックキーを押したときのコピー操作です。",
                        "Controls how the appraisal hotkeys copy item details.",
                    ),
                )),
                segment(cx).children(
                    [
                        (
                            CopyMode::AdvancedWithFallback,
                            "copy-advanced",
                            "Ctrl+Alt+C",
                            tr(
                                locale,
                            "Mod の Tier・Prefix/Suffix・ロール幅などを\nコピーします。ゲームが反応しない場合は\nCtrl+C に自動で切り替えます。",
                            "Copies details such as mod tiers, prefix/suffix\ntypes, and roll ranges. Falls back to Ctrl+C\nif the game does not respond.",
                            ),
                        ),
                        (
                            CopyMode::Normal,
                            "copy-normal",
                            "Ctrl+C",
                            tr(
                                locale,
                            "Ctrl+C のみ送信します。Tier やロール幅などの\n詳細は取得しません。Ctrl+Alt+C を避けたい場合や\n反応が遅い場合に使えます。",
                            "Sends Ctrl+C only, without mod tiers or roll ranges.\nUse it if Ctrl+Alt+C is slow or you prefer to avoid it.",
                            ),
                        ),
                        (
                            CopyMode::ManualOnly,
                            "copy-manual",
                            tr(locale, "手動コピー", "Copy manually"),
                            tr(
                                locale,
                            "先に手動でコピーしたクリップボードの内容を\n読み込みます。Faustx からコピーキーは送信しません。",
                            "Reads the item you already copied to the clipboard.\nFaustx sends no copy keys.",
                            ),
                        ),
                    ]
                    .map(|(mode, id, label, tooltip)| {
                        Self::model_button(cx, id, label, move |model| {
                            model.settings.copy_mode = mode;
                        })
                        .ghost()
                        .highlight_selected(model.settings.copy_mode == mode)
                        .tooltip(tooltip)
                    }),
                ),
            )
    }

    fn appraisal_search_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_group(tr(locale, "取り込みと検索条件", "Item capture and search"))
            .child(Self::copy_method_control(model, cx))
            .child(setting_toggle(
                tr(
                    locale,
                    "レア・マジックの主要 Mod を条件に追加",
                    "Preselect key mods for rare and magic items",
                ),
                None,
                Switch::new("auto-select-key-mods")
                    .small()
                    .checked(model.settings.auto_select_key_mods)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_select_key_mods = *enabled;
                        });
                    })),
            ))
            .child(setting_toggle(
                tr(
                    locale,
                    "価格チェックキーで自動検索",
                    "Search automatically on appraisal hotkey",
                ),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "オフにすると条件を確認してから検索できます。",
                        "Turn off to review the filters before searching.",
                    ),
                )),
                Switch::new("auto-search")
                    .small()
                    .checked(model.settings.auto_search_on_hotkey)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.auto_search_on_hotkey = *enabled;
                        });
                    })),
            ))
            .child(
                div().pl_3().child(setting_toggle(
                    tr(
                        locale,
                        "レア・マジックも自動検索",
                        "Include rare and magic items in automatic searches",
                    ),
                    None,
                    Switch::new("auto-search-rare")
                        .small()
                        .checked(model.settings.auto_search_rare_on_hotkey)
                        .disabled(!model.settings.auto_search_on_hotkey)
                        .on_change(cx.listener(|overlay, enabled, _, cx| {
                            overlay.update_model(cx, |model| {
                                model.settings.auto_search_rare_on_hotkey = *enabled;
                            });
                        })),
                )),
            )
    }

    fn initial_pin_control(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        setting_toggle(
            tr(
                locale,
                "メニューや起動オプションから開く価格チェックをピン留めしない",
                "Open Price Check unpinned from menus or startup",
            ),
            Some(setting_hint(
                cx,
                tr(
                    locale,
                    "別のウィンドウに切り替えると価格チェック画面を閉じます。",
                    "Price Check closes when you switch to another window.",
                ),
            )),
            Switch::new("auto-hide")
                .small()
                .checked(model.settings.auto_hide_on_blur)
                .on_change(cx.listener(|overlay, enabled, _, cx| {
                    overlay.update_model(cx, |model| model.settings.auto_hide_on_blur = *enabled);
                })),
        )
    }
}
