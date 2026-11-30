use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{Sizable, button::Button, switch::Switch},
    div,
};

use crate::diagnostics::{self, COMMIT, VERSION};

use super::{Model, Overlay, setting_hint, setting_toggle, tr};

impl Overlay {
    pub(super) fn diagnostic_controls(model: &Model, cx: &Context<Self>) -> Div {
        let locale = model.locale;
        let has_data = model.data_dir.is_some();
        let has_repository = model
            .settings
            .updates
            .release_repository()
            .is_some_and(faustx_core::releases::valid_repository);
        let report_tooltip = if has_repository {
            tr(
                locale,
                "GitHub の不具合報告フォームを開きます",
                "Open the bug report form on GitHub",
            )
        } else {
            tr(
                locale,
                "更新先の GitHub リポジトリが設定されていません",
                "Configure a GitHub update repository to report a bug",
            )
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_toggle(
                tr(locale, "詳細ログ", "Verbose logging"),
                Some(setting_hint(
                    cx,
                    tr(
                        locale,
                        "読み込んだアイテムの本文を記録します。FAUSTX_LOG の指定が優先されます。",
                        "Logs text from parsed items. FAUSTX_LOG takes precedence.",
                    ),
                )),
                Switch::new("verbose-diagnostics-log")
                    .small()
                    .checked(model.settings.diagnostics.verbose_log)
                    .disabled(!has_data)
                    .on_change(cx.listener(|overlay, enabled, _, cx| {
                        overlay.update_model(cx, |model| {
                            model.settings.diagnostics.verbose_log = *enabled;
                            diagnostics::set_verbose(*enabled);
                        });
                    })),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("save-diagnostics")
                            .small()
                            .label(tr(locale, "診断情報を保存", "Save diagnostics"))
                            .disabled(!has_data)
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay
                                    .model
                                    .update(cx, |model, cx| model.save_diagnostics(cx));
                            })),
                    )
                    .child(
                        Button::new("open-logs")
                            .small()
                            .label(tr(locale, "ログフォルダを開く", "Open log folder"))
                            .disabled(!has_data)
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay
                                    .model
                                    .update(cx, |model, cx| model.open_log_directory(cx));
                            })),
                    )
                    .child(
                        Button::new("report-bug")
                            .small()
                            .label(tr(locale, "不具合を報告", "Report a bug"))
                            .disabled(!has_repository)
                            .tooltip(report_tooltip)
                            .on_click(cx.listener(|overlay, _, _, cx| {
                                overlay.model.update(cx, |model, cx| {
                                    if let Some(url) = diagnostics::issue_url(
                                        model.settings.updates.release_repository(),
                                        &format!("{VERSION} ({COMMIT})"),
                                        &diagnostics::windows_label(),
                                    ) {
                                        Model::open_release_page(url, cx);
                                    }
                                });
                            })),
                    ),
            )
            .children(
                model
                    .diagnostic_status
                    .as_ref()
                    .map(|status| setting_hint(cx, status.text(locale).to_owned())),
            )
    }
}
