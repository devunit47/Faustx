use faustx_data::Locale;
use gpui_kit::{
    Context, Div, ParentElement, Styled, component::theme::ActiveTheme, div, prelude::FluentBuilder,
};

use super::{Model, Overlay, setting_hint, setting_row, tr};
use crate::overlay::game_label;

impl Overlay {
    pub(super) fn data_settings(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let selected = model.selected_theme_id();
        let palette = cx.theme();
        let warnings = model
            .settings_save_warning
            .iter()
            .chain(&model.themes.warnings)
            .chain(&model.warnings);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_row(
                tr(locale, "公式日英辞書", "Official bilingual dictionary"),
                Some(setting_hint(cx, game_label(model.market.game))),
                Self::dictionary_sync(model, "sync-catalog", cx),
            ))
            .children(model.data_dir.as_ref().map(|path| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .child(tr(locale, "データ保存先", "Data directory")),
                    )
                    .child(setting_hint(cx, path.display().to_string()))
            }))
            .when(selected != model.settings.theme_id, |panel| {
                panel.child(div().text_color(palette.warning).child(format!(
                    "{} · {}",
                    tr(locale, "テーマが見つかりません", "Theme unavailable"),
                    model.settings.theme_id
                )))
            })
            .children(model.unavailable_font_family().map(|family| {
                div().text_color(palette.warning).child(format!(
                    "{} · {family}",
                    tr(locale, "フォントが見つかりません", "Font unavailable"),
                ))
            }))
            .children(
                model
                    .settings_warning
                    .as_ref()
                    .map(|detail| Self::settings_recovery(locale, detail, cx)),
            )
            .children(
                warnings.map(|warning| div().text_color(palette.warning).child(warning.clone())),
            )
    }

    fn settings_recovery(locale: Locale, detail: &str, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .child(div().text_color(cx.theme().warning).child(tr(
                locale,
                "設定を読み込めなかったため、保存を一時停止しています。",
                "Saving is paused because settings could not be loaded.",
            )))
            .child(setting_hint(cx, detail.to_owned()))
            .child(setting_hint(
                cx,
                tr(
                    locale,
                    "設定ファイルを復元して再起動するか、下のボタンで元のファイルを退避して保存を再開できます。",
                    "Restore the settings file and restart Faustx, or back up the original and resume saving below.",
                ),
            ))
            .child(Self::model_button(
                cx,
                "resume-settings-saving",
                tr(locale, "既定値で保存を再開", "Resume saving with defaults"),
                Model::resume_settings_saving,
            ))
    }
}
