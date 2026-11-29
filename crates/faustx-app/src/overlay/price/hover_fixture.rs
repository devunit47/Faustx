use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use faustx_core::trade_client::{
    ListingItemDetails, PriceCheckResult, PriceListing, SellerStatus, summarize_listings,
};
use gpui_kit::{
    AnyWindowHandle, AsyncApp, Bounds, Entity, IntoElement, MouseMoveEvent, Pixels, PlatformInput,
    Point, Styled, canvas, point, px,
};

use super::{LISTING_HOVER_DELAY, Overlay};

#[derive(Default)]
pub(in crate::overlay) struct RowPositions {
    centers: [Cell<Option<Point<Pixels>>>; 2],
    card: Cell<Option<Bounds<Pixels>>>,
}

impl RowPositions {
    pub(super) fn card_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, _, _| fixture.card.set(Some(bounds)),
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn row_probe(self: &Rc<Self>, index: usize) -> Option<impl IntoElement> {
        self.centers.get(index)?;
        let fixture = self.clone();
        Some(
            canvas(
                move |bounds, _, _| fixture.centers[index].set(Some(bounds.center())),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

impl Overlay {
    pub(crate) async fn verify_listing_hover(
        view: &Entity<Self>,
        window: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> bool {
        let fixture = Rc::new(RowPositions::default());
        view.update(cx, |view, cx| {
            view.listing_hover.fixture = Some(fixture.clone());
            view.model.update(cx, |model, cx| {
                model.item = None;
                model.set_grouped_listings(false);
                model.replace_prices(Some(results()));
                cx.notify();
            });
            view.scroll_to_top();
            cx.notify();
        });
        let move_to = |position, cx: &mut AsyncApp| {
            window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            ..MouseMoveEvent::default()
                        }),
                        cx,
                    );
                })
                .is_ok()
        };
        let card = |expected: Option<&str>, cx: &mut AsyncApp| {
            window
                .update(cx, |_, window, cx| {
                    fixture.card.set(None);
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let id = view
                        .read(cx)
                        .listing_hover
                        .current
                        .as_ref()
                        .filter(|hover| hover.visible)
                        .map(|hover| hover.id.as_ref());
                    let bounds = fixture.card.get();
                    let viewport = Bounds::new(Point::default(), window.viewport_size());
                    id == expected
                        && match expected {
                            Some(_) => bounds.is_some_and(|bounds| {
                                viewport.contains(&bounds.origin)
                                    && viewport.contains(&bounds.bottom_right())
                            }),
                            None => bounds.is_none(),
                        }
                })
                .unwrap_or(false)
        };
        let wait = |cx: &AsyncApp| {
            cx.background_executor()
                .timer(LISTING_HOVER_DELAY + Duration::from_millis(30))
        };
        let outside = point(px(4.), px(4.));
        let initial = move_to(outside, cx) && card(None, cx);
        let [Some(first), Some(second)] = fixture.centers.each_ref().map(Cell::get) else {
            println!("listing hover fixture rows did not render");
            return false;
        };
        let delayed = move_to(first, cx) && card(None, cx);
        let shown = wait_for_card("first", &card, cx).await;
        let switched_down = move_to(second, cx) && card(Some("second"), cx);
        let switched_up = move_to(first, cx) && card(Some("first"), cx);
        let left = move_to(outside, cx) && card(None, cx);
        let cancelled = move_to(first, cx) && move_to(outside, cx);
        wait(cx).await;
        let cancelled = cancelled && card(None, cx);

        let reentered = move_to(second, cx);
        let reentered = reentered && wait_for_card("second", &card, cx).await;
        view.update(cx, |view, cx| view.set_listing_grouping(true, cx));
        let grouped = card(None, cx) && move_to(first, cx);
        wait(cx).await;
        let grouped = grouped && card(None, cx);
        view.update(cx, |view, cx| {
            view.listing_hover.fixture = None;
            view.model.update(cx, |model, cx| {
                model.clear_prices();
                cx.notify();
            });
        });
        let passed = initial
            && delayed
            && shown
            && switched_down
            && switched_up
            && left
            && cancelled
            && reentered
            && grouped;
        println!(
            "listing hover: delay {delayed}, shown {shown}, immediate next {switched_down}, immediate previous {switched_up}, left {left}, cancelled {cancelled}, reentered {reentered}, grouped {grouped}"
        );
        passed
    }
}

async fn wait_for_card(
    id: &str,
    card: &impl Fn(Option<&str>, &mut AsyncApp) -> bool,
    cx: &mut AsyncApp,
) -> bool {
    // The background delay and its foreground update can run on different ticks.
    let deadline = Instant::now() + LISTING_HOVER_DELAY + Duration::from_millis(400);
    loop {
        if card(Some(id), cx) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        cx.background_executor()
            .timer(Duration::from_millis(15))
            .await;
    }
}

fn results() -> PriceCheckResult {
    let listings: Vec<_> = [("first", 1.), ("second", 2.)]
        .into_iter()
        .map(|(id, amount)| PriceListing {
            id: id.into(),
            amount,
            currency: "divine".into(),
            account_name: Some(id.into()),
            indexed_at: None,
            item_name: format!("{id} listing card"),
            item_level: Some(84),
            seller_status: SellerStatus::default(),
            tab_wide_price: false,
            instant_buyout: false,
            whisper: None,
            item_details: Some(ListingItemDetails::default()),
        })
        .collect();
    PriceCheckResult {
        search_id: "listing-hover-fixture".into(),
        total: Some(2),
        summary: summarize_listings(&listings),
        listings,
        official_trade_url: String::new(),
        remaining_ids: Vec::new(),
    }
}
