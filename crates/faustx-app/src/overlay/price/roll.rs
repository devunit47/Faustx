use std::{cell::Cell, rc::Rc};

use faustx_core::Locale;
use gpui_kit::{
    Bounds, Context, CursorStyle, DispatchPhase, Div, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, WeakEntity, Window, canvas, component::theme::ActiveTheme,
    component::tooltip::Tooltip, div, fill, point, px, size,
};

use super::{Overlay, compact_number, hint, tr};
use crate::model::{ItemSelection, ModRow};

pub(in crate::overlay) struct LayoutCheck {
    slider_index: usize,
    pub(super) heading: Cell<Option<Pixels>>,
    pub(super) checkbox: Cell<Option<Pixels>>,
    pub(super) not_catalysed: Cell<Option<Pixels>>,
    pub(super) special_minimum: Cell<Option<Pixels>>,
    pub(super) sanctified: Cell<Option<Pixels>>,
    pub(super) mutated: Cell<Option<Pixels>>,
    pub(super) unique_picker: Cell<Option<Pixels>>,
    pub(super) identified: Cell<Option<Pixels>>,
    pub(super) legacy_exclusion: Cell<Option<Pixels>>,
    track: Cell<Option<(Bounds<Pixels>, f64)>>,
}

impl LayoutCheck {
    pub(super) fn probe(
        self: &Rc<Self>,
        field: fn(&Self) -> &Cell<Option<Pixels>>,
    ) -> impl IntoElement + use<> {
        let check = self.clone();
        canvas(
            move |bounds, window, _| {
                field(&check).set(clear_of_clip(bounds, window).then_some(bounds.left()));
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

fn clear_of_clip(bounds: Bounds<Pixels>, window: &Window) -> bool {
    let clip = window.content_mask().bounds;
    bounds.left() >= clip.left() + px(2.)
        && bounds.right() <= clip.right()
        && bounds.top() >= clip.top()
        && bounds.bottom() <= clip.bottom()
}

impl Overlay {
    pub(crate) fn start_roll_layout_check(&mut self, slider_index: usize, cx: &mut Context<Self>) {
        self.roll_layout_check = Some(Rc::new(LayoutCheck {
            slider_index,
            heading: Cell::default(),
            checkbox: Cell::default(),
            not_catalysed: Cell::default(),
            special_minimum: Cell::default(),
            sanctified: Cell::default(),
            mutated: Cell::default(),
            unique_picker: Cell::default(),
            identified: Cell::default(),
            legacy_exclusion: Cell::default(),
            track: Cell::default(),
        }));
        cx.notify();
    }

    pub(crate) fn checked_roll_layout(&self) -> Option<(Bounds<Pixels>, f64)> {
        let check = self.roll_layout_check.as_ref()?;
        ((check.heading.get()? - check.checkbox.get()?).abs() <= px(1.))
            .then(|| check.track.get())
            .flatten()
    }

    pub(crate) fn not_catalysed_control_fits(&self) -> bool {
        self.roll_layout_check
            .as_ref()
            .is_some_and(|check| check.not_catalysed.get().is_some())
    }

    pub(crate) fn special_minimum_control_fits(&self) -> bool {
        self.roll_layout_check
            .as_ref()
            .is_some_and(|check| check.special_minimum.get().is_some())
    }

    pub(crate) fn poe2_item_state_controls_fit(&self) -> bool {
        self.roll_layout_check
            .as_ref()
            .is_some_and(|check| check.sanctified.get().is_some() && check.mutated.get().is_some())
    }

    pub(crate) fn unidentified_controls_fit(&self) -> bool {
        self.roll_layout_check.as_ref().is_some_and(|check| {
            check.unique_picker.get().is_some() && check.identified.get().is_some()
        })
    }

    pub(crate) fn legacy_exclusion_control_fits(&self) -> bool {
        self.roll_layout_check
            .as_ref()
            .is_some_and(|check| check.legacy_exclusion.get().is_some())
    }

    pub(super) fn roll_slider(
        &self,
        selection: &ItemSelection,
        row: ModRow,
        locale: Locale,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let ModRow::Modifier(index) = row else {
            return None;
        };
        let range = selection.roll_range(row)?;
        let uses_max = selection.row_auto_bound_mode(row).uses_max();
        let min = range.ratio(selection.roll_search_min(row, range));
        let max = range.ratio(selection.roll_search_max(row, range));
        let handle = if uses_max { max } else { min };
        let current = range.ratio(range.current);
        let perfect = if uses_max {
            range.current <= range.min
        } else {
            range.current >= range.max
        };
        let colors = (
            cx.theme().border,
            cx.theme().primary,
            if perfect {
                cx.theme().warning
            } else {
                cx.theme().foreground
            },
        );
        let check = self
            .roll_layout_check
            .as_ref()
            .filter(|check| check.slider_index == index)
            .cloned();
        let overlay = cx.weak_entity();
        let drag_key = (self.model.read(cx).item_revision, index);
        let track = canvas(
            move |bounds, window, _| {
                let track = Bounds::new(
                    point(bounds.left() + px(3.), bounds.center().y - px(2.)),
                    size((bounds.size.width - px(6.)).max(px(0.)), px(4.)),
                );
                if let Some(check) = check {
                    check
                        .track
                        .set(clear_of_clip(bounds, window).then_some((track, handle)));
                }
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                (hitbox, track)
            },
            move |_, (hitbox, track), window, _| {
                window.paint_quad(fill(track, colors.0));
                let x = |ratio| track.left() + scale_pixels(track.size.width, ratio);
                if max > min {
                    let selected = Bounds::new(
                        point(x(min), track.top()),
                        size(x(max) - x(min), track.size.height),
                    );
                    window.paint_quad(fill(selected, colors.1.alpha(0.6)));
                }
                let marker = |x, width, height| {
                    Bounds::new(
                        point(x - px(width / 2.), track.center().y - px(height / 2.)),
                        size(px(width), px(height)),
                    )
                };
                window.paint_quad(fill(marker(x(handle), 6., 6.), colors.1));
                window.paint_quad(fill(marker(x(current), 2., 12.), colors.2));
                track_events(overlay, drag_key, hitbox, track, window);
            },
        )
        .w_full()
        .h(px(16.));
        let tooltip = if uses_max {
            tr(
                locale,
                "クリック／ドラッグで最大を設定。右クリックで自動上限に戻します。縦線は実ロールです。",
                "Click or drag to set Max. Right-click to restore automatic Max. The vertical mark shows the item roll.",
            )
        } else {
            tr(
                locale,
                "クリック／ドラッグで最小を設定。右クリックで自動下限に戻します。縦線は実ロールです。",
                "Click or drag to set Min. Right-click to restore automatic Min. The vertical mark shows the item roll.",
            )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .child(hint(cx, compact_number(range.min)).flex_shrink_0())
                .child(
                    div()
                        .id(("mod-roll", index))
                        .flex_1()
                        .min_w_0()
                        .child(track)
                        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx)),
                )
                .child(hint(cx, compact_number(range.max)).flex_shrink_0()),
        )
    }
}

#[allow(clippy::cast_possible_truncation)]
fn scale_pixels(width: Pixels, ratio: f64) -> Pixels {
    // The ratio is in 0..=1 and the canvas is laid out in f32 pixels.
    width * ratio as f32
}

fn track_events(
    overlay: WeakEntity<Overlay>,
    key: (u64, usize),
    hitbox: Hitbox,
    track: Bounds<Pixels>,
    window: &mut Window,
) {
    if track.size.width <= px(0.) {
        return;
    }
    let (revision, index) = key;
    let row = ModRow::Modifier(index);
    let ratio = move |x| f64::from((x - track.left()) / track.size.width);
    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
    let view = overlay.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && hitbox.is_hovered(window)
            && matches!(event.button, MouseButton::Left | MouseButton::Right)
        {
            let left = event.button == MouseButton::Left;
            drop(view.update(cx, |view, cx| {
                view.focus_overlay(window, cx);
                view.roll_drag = left.then_some(key);
                view.update_roll_slider(
                    revision,
                    row,
                    left.then(|| ratio(event.position.x)),
                    window,
                    cx,
                );
            }));
            cx.stop_propagation();
        }
    });
    let view = overlay.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture
            && let Some(view) = view.upgrade()
            && view.read(cx).roll_drag == Some(key)
        {
            view.update(cx, |view, cx| {
                if event.dragging() {
                    view.update_roll_slider(
                        revision,
                        row,
                        Some(ratio(event.position.x)),
                        window,
                        cx,
                    );
                } else {
                    view.roll_drag = None;
                    cx.notify();
                }
            });
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture
            && event.button == MouseButton::Left
            && let Some(view) = overlay.upgrade()
            && view.read(cx).roll_drag == Some(key)
        {
            view.update(cx, |view, cx| {
                view.roll_drag = None;
                cx.notify();
            });
        }
    });
}
