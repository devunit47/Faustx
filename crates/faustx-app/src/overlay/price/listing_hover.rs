use gpui_kit::{
    Anchor, AppContext, Bounds, Context, IntoElement, ParentElement, ScrollEvent, SharedString,
    Styled, Window, anchored, deferred, div, point, px, size,
};

use super::{LISTING_HOVER_DELAY, ListingHover, hover_fixture, item_card::ListingItemCard};
use crate::{
    model::Model,
    overlay::{Overlay, PriceView, Tab},
};

impl Overlay {
    pub(crate) fn clear_listing_hover(&mut self) {
        self.listing_hover.current = None;
    }

    pub(in crate::overlay) fn can_hover_listing(&self, model: &Model, revision: u64) -> bool {
        self.tab == Tab::Price
            && self.price_view == PriceView::Appraisal
            && !model.settings.grouped_listings
            && model.price_results_revision == revision
            && model.prices.is_some()
    }

    pub(in crate::overlay) fn listing_card(&self, model: &Model) -> Option<impl IntoElement> {
        let hover = self.listing_hover.current.as_ref()?;
        if !hover.visible || !self.can_hover_listing(model, hover.revision) {
            return None;
        }
        let offset = point(px(16.), px(16.));
        let pointer_area = Bounds::new(hover.position - offset, size(px(32.), px(32.)));
        // Keep price rows interactive even when the card overlaps them.
        Some(
            deferred(
                anchored()
                    .attach(pointer_area, Anchor::BottomRight)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div().relative().child(hover.card.clone()).children(
                            self.listing_hover
                                .fixture
                                .as_ref()
                                .map(hover_fixture::RowPositions::card_probe),
                        ),
                    ),
            )
            .with_priority(1),
        )
    }

    pub(super) fn listing_hover_changed(
        &mut self,
        id: &SharedString,
        revision: u64,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            if let Some(hover) = &self.listing_hover.current
                && hover.id == *id
                && hover.revision == revision
            {
                let generation = hover.generation;
                // Both rows receive the same mouse move. Let the entered row replace
                // the card before clearing it, regardless of listener order.
                cx.defer_in(window, move |overlay, _, cx| {
                    if overlay
                        .listing_hover
                        .current
                        .as_ref()
                        .is_some_and(|hover| hover.generation == generation)
                    {
                        overlay.clear_listing_hover();
                        cx.notify();
                    }
                });
            }
            return;
        }
        let model = self.model.read(cx);
        if !self.can_hover_listing(model, revision) {
            return;
        }
        let Some((item, details)) = model.prices.as_ref().and_then(|prices| {
            let item = prices.listings.iter().find(|item| item.id == id.as_ref())?;
            Some((item, item.item_details.as_ref()?))
        }) else {
            return;
        };
        let card = ListingItemCard::new(
            item,
            details,
            model.locale,
            model.settings.listing_card_size,
        );
        let visible = self
            .listing_hover
            .current
            .as_ref()
            .is_some_and(|hover| hover.visible && hover.revision == revision);
        let generation = self.listing_hover.generation.wrapping_add(1);
        self.listing_hover.generation = generation;
        self.listing_hover.current = Some(ListingHover {
            revision,
            generation,
            id: id.clone(),
            position: window.mouse_position(),
            card: cx.new(|_| card),
            visible,
        });
        if visible {
            cx.notify();
            return;
        }
        let timer = cx.background_executor().timer(LISTING_HOVER_DELAY);
        cx.spawn(async move |overlay, cx| {
            timer.await;
            drop(overlay.update(cx, |overlay, cx| {
                if overlay.can_hover_listing(overlay.model.read(cx), revision)
                    && let Some(hover) = &mut overlay.listing_hover.current
                    && hover.generation == generation
                {
                    hover.visible = true;
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    pub(super) fn scroll_listing_card(
        &self,
        id: &SharedString,
        event: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.control {
            return;
        }
        let Some(hover) = self.listing_hover.current.as_ref().filter(|hover| {
            hover.visible
                && hover.id == *id
                && self.can_hover_listing(self.model.read(cx), hover.revision)
        }) else {
            return;
        };
        let scroll = &hover.card.read(cx).scroll;
        let max = scroll.max_offset().y;
        if max > px(0.) {
            let delta = event.delta.pixel_delta(window.line_height()).y;
            let offset = (scroll.offset().y + delta).clamp(-max, px(0.));
            scroll.set_offset(point(px(0.), offset));
            cx.stop_propagation();
            cx.notify();
        }
    }
}
