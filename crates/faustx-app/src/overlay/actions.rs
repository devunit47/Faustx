use gpui_kit::{
    Context, ElementId, SharedString,
    base::Disableable,
    component::{Sizable, button::Button},
};

use crate::{model::Model, worker::Search};

use super::{Overlay, tr};

impl Overlay {
    pub(super) fn replay_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        search: Search,
        bookmark_id: Option<String>,
        model: &Model,
    ) -> Button {
        Button::new(id)
            .small()
            .label(tr(model.locale, "検索", "Search"))
            .tooltip(tr(
                model.locale,
                "この条件で再検索",
                "Search again using these filters",
            ))
            .disabled(!model.can_submit())
            .on_click(cx.listener(move |overlay, _, window, cx| {
                overlay.update_model(cx, |model| {
                    if let Some(id) = &bookmark_id {
                        model.replay_bookmark(search.clone(), id.clone());
                    } else {
                        model.replay_search(search.clone());
                    }
                });
                overlay.show_appraisal(window, cx);
            }))
    }

    pub(super) fn model_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: impl Fn(&mut Model) + 'static,
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.update_model(cx, &action);
            }))
    }

    pub(super) fn clipboard_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: fn(&mut Model, Result<Option<String>, String>),
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| overlay.import_clipboard(action, cx)))
    }

    pub(super) fn import_clipboard(
        &self,
        action: fn(&mut Model, Result<Option<String>, String>),
        cx: &mut Context<Self>,
    ) {
        if !self.model.read(cx).can_submit() {
            return;
        }
        cx.spawn(async move |overlay, cx| {
            let result = faustx_win32::read_clipboard_text().map_err(|error| error.to_string());
            drop(overlay.update(cx, |overlay, cx| {
                overlay.update_model(cx, |model| action(model, result));
            }));
        })
        .detach();
    }

    pub(super) fn trade_button(
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        url: impl Fn(&Model) -> String + 'static,
    ) -> Button {
        Button::new(id)
            .label(label)
            .small()
            .on_click(cx.listener(move |overlay, _, _, cx| {
                overlay.preserve_on_next_blur();
                let url = url(overlay.model.read(cx));
                let model = overlay.model.downgrade();
                cx.spawn(async move |_, cx| {
                    Model::open_trade_url(model, url, cx).await;
                })
                .detach();
            }))
    }
}
