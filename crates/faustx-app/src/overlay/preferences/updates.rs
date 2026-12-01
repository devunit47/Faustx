use faustx_data::Locale;
use gpui_kit::{
    Context, Div, ParentElement, Styled,
    base::Disableable,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        switch::Switch,
    },
    div,
};

use super::{Model, Overlay, setting_hint, setting_toggle, tr};

impl Overlay {
    pub(super) fn update_card_content(model: &Model, cx: &Context<Self>) -> Div {
        let version = crate::diagnostics::VERSION;
        let commit = crate::diagnostics::COMMIT;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(setting_hint(cx, format!("Faustx {version} · {commit}")))
            .children(Self::update_controls(model, cx))
    }

    fn update_controls(model: &Model, cx: &Context<Self>) -> Option<Div> {
        model.settings.updates.release_repository()?;
        let locale = model.locale;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(setting_toggle(
                    tr(locale, "起動時に更新を確認", "Check for updates at startup"),
                    None,
                    Switch::new("updates-on-startup")
                        .small()
                        .checked(model.settings.updates.check_on_startup)
                        .on_change(cx.listener(|overlay, checked, _, cx| {
                            overlay.update_model(cx, |model| {
                                model.settings.updates.check_on_startup = *checked;
                            });
                        })),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("check-for-update")
                                .small()
                                .secondary()
                                .label(if model.update_check.checking {
                                    tr(locale, "確認中…", "Checking…")
                                } else {
                                    tr(locale, "今すぐ確認", "Check now")
                                })
                                .disabled(model.update_check.checking)
                                .on_click(cx.listener(|overlay, _, _, cx| {
                                    overlay
                                        .model
                                        .update(cx, |model, cx| model.check_for_update(true, cx));
                                })),
                        )
                        .children(model.available_release().map(|release| {
                            Self::release_button("settings-release", release, locale, cx)
                        })),
                )
                .children(
                    model
                        .update_check
                        .status
                        .as_ref()
                        .map(|status| setting_hint(cx, status.text(locale).to_owned())),
                ),
        )
    }

    pub(in crate::overlay) fn release_button(
        id: &'static str,
        release: &faustx_core::releases::Release,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Button {
        let url = release.html_url.clone();
        let label = tr(locale, "更新あり", "Update available");
        Button::new(id)
            .small()
            .ghost()
            .label(format!("{label} · {}", release.tag_name))
            .tooltip(tr(
                locale,
                "GitHub のリリースを開く",
                "Open the GitHub release",
            ))
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay
                    .model
                    .update(cx, |_, cx| Model::open_release_page(url.clone(), cx));
            }))
    }
}
