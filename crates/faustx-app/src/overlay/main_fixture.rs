use std::{cell::Cell, rc::Rc, time::Duration};

use faustx_data::Locale;
use gpui_kit::{
    AnyWindowHandle, AsyncApp, Bounds, Entity, IntoElement, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, Styled, Window, canvas, point, px,
};

use super::{Overlay, Tab};
use crate::{settings::CloseBehavior, theme};

#[derive(Default)]
pub(super) struct MainLayout {
    first_tab: Cell<Option<Point<Pixels>>>,
    lookup_fits: Cell<bool>,
    settings_fits: Cell<bool>,
    price_button_fits: Cell<bool>,
    live_help_fits: Cell<bool>,
    startup_fits: Cell<bool>,
    close_tray_fits: Cell<bool>,
    close_quit_fits: Cell<bool>,
}

impl MainLayout {
    pub(super) fn startup_behavior_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                fixture
                    .startup_fits
                    .set(general_control_fits(bounds, window));
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn close_behavior_probe(
        self: &Rc<Self>,
        behavior: CloseBehavior,
    ) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                let fits = general_control_fits(bounds, window);
                match behavior {
                    CloseBehavior::Tray => fixture.close_tray_fits.set(fits),
                    CloseBehavior::Quit => fixture.close_quit_fits.set(fits),
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn live_help_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                fixture.live_help_fits.set(
                    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
                        && bounds.size.height > px(0.)
                        && clip.contains(&bounds.origin)
                        && clip.contains(&bounds.bottom_right()),
                );
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn tab_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, _, _| fixture.first_tab.set(Some(bounds.center())),
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn price_button_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                let on_nav_row = fixture.first_tab.get().is_some_and(|tab| {
                    tab.y >= bounds.top() && tab.y <= bounds.bottom() && tab.x < bounds.left()
                });
                fixture.price_button_fits.set(
                    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
                        && on_nav_row
                        && bounds.size.width > px(0.)
                        && clip.contains(&bounds.origin)
                        && clip.contains(&bounds.bottom_right()),
                );
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn settings_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                fixture.settings_fits.set(
                    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
                        && bounds.right() <= window.content_mask().bounds.right() - px(4.),
                );
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn lookup_probe(self: &Rc<Self>) -> impl IntoElement {
        let fixture = self.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                fixture.lookup_fits.set(
                    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
                        && bounds.left() >= clip.left()
                        && bounds.top() >= clip.top()
                        && bounds.right() <= clip.right()
                        && bounds.bottom() <= clip.bottom(),
                );
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

impl Overlay {
    pub(crate) async fn verify_main_tabs(
        view: &Entity<Self>,
        window: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> bool {
        let layout = Rc::new(MainLayout::default());
        let (initial, original_locale, original_font_size) = cx.update(|cx| {
            let overlay = view.read(cx);
            let model = overlay.model.read(cx);
            (
                overlay.tab == Tab::Exchange
                    && model.currency_rates_visible()
                    && model.watched_rates().is_empty(),
                model.locale,
                model.settings.font_size,
            )
        });
        view.update(cx, |view, cx| {
            view.main_fixture = Some(layout.clone());
            view.update_model(cx, |model| {
                model.select_font_size(Some(theme::MAX_FONT_SIZE));
            });
            cx.notify();
        });

        let scroll = |lines, expected, cx: &mut AsyncApp| {
            let Some(position) = layout.first_tab.get() else {
                return false;
            };
            window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position,
                            delta: ScrollDelta::Lines(point(0., lines)),
                            ..ScrollEvent::default()
                        }),
                        cx,
                    );
                    let overlay = view.read(cx);
                    overlay.tab == expected
                        && overlay.model.read(cx).currency_rates_visible()
                            == (expected == Tab::Exchange)
                })
                .unwrap_or(false)
        };
        wait_for_frame(cx).await;
        let navigation = scroll(1., Tab::Whispers, cx)
            && scroll(-1., Tab::Exchange, cx)
            && scroll(-1., Tab::Saved, cx)
            && scroll(-1., Tab::Lookup, cx);
        let mut fits = true;
        for locale in [Locale::Ja, Locale::En] {
            layout.lookup_fits.set(false);
            layout.settings_fits.set(false);
            layout.price_button_fits.set(false);
            view.update(cx, |view, cx| {
                view.update_model(cx, |model| model.select_locale(locale));
            });
            wait_for_frame(cx).await;
            let lookup_fits = layout.lookup_fits.get();
            let settings_fits = layout.settings_fits.get();
            let price_fits = layout.price_button_fits.get();
            println!(
                "compact main at 24px ({locale:?}): dictionary {lookup_fits}, settings button {settings_fits}, price button {price_fits}"
            );
            fits &= lookup_fits && settings_fits && price_fits;
        }
        let saved_help_fits = Self::verify_saved_live_help(view, window, &layout, cx).await;
        let settings_opened = window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| view.change_tab(Tab::Settings, window, cx));
            })
            .is_ok();
        for locale in [Locale::Ja, Locale::En] {
            layout.startup_fits.set(false);
            layout.close_tray_fits.set(false);
            layout.close_quit_fits.set(false);
            view.update(cx, |view, cx| {
                view.update_model(cx, |model| model.select_locale(locale));
            });
            wait_for_frame(cx).await;
            let close_fits = layout.close_tray_fits.get() && layout.close_quit_fits.get();
            let startup_fits = layout.startup_fits.get();
            println!(
                "compact general settings at 24px ({locale:?}): startup behavior {startup_fits}, close behavior {close_fits}"
            );
            fits &= startup_fits && close_fits;
        }
        let returned = settings_opened && scroll(1., Tab::Saved, cx);
        drop(window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.main_fixture = None;
                view.change_tab(Tab::Exchange, window, cx);
                view.update_model(cx, |model| {
                    model.select_locale(original_locale);
                    model.select_font_size(original_font_size);
                });
            });
        }));
        println!("main initial {initial}, wheel {navigation}, fit {fits}, returned {returned}");
        initial && navigation && fits && saved_help_fits && returned
    }

    async fn verify_saved_live_help(
        view: &Entity<Self>,
        window: AnyWindowHandle,
        layout: &MainLayout,
        cx: &mut AsyncApp,
    ) -> bool {
        let opened = window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.change_tab(Tab::Saved, window, cx);
                view.collapsible.live_help_open = true;
            });
        });
        let mut fits = opened.is_ok();
        for locale in [Locale::Ja, Locale::En] {
            layout.live_help_fits.set(false);
            view.update(cx, |view, cx| {
                view.update_model(cx, |model| model.select_locale(locale));
            });
            wait_for_frame(cx).await;
            let help_fits = layout.live_help_fits.get();
            println!("compact saved trades at 24px ({locale:?}): live search help {help_fits}");
            fits &= help_fits;
        }
        let closed = window
            .update(cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    view.change_tab(Tab::Lookup, window, cx);
                    !view.collapsible.live_help_open
                })
            })
            .unwrap_or(false);
        fits && closed
    }
}

fn general_control_fits(bounds: Bounds<Pixels>, window: &Window) -> bool {
    let clip = window.content_mask().bounds;
    window.rem_size() == px(f32::from(theme::MAX_FONT_SIZE))
        && bounds.size.width > px(0.)
        && bounds.size.height > px(0.)
        && clip.contains(&bounds.origin)
        && clip.contains(&bounds.bottom_right())
}

async fn wait_for_frame(cx: &AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
}
