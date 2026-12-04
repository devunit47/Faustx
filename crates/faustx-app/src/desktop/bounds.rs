use faustx_win32::{OverlayWindow, cursor_monitor, cursor_position};
use gpui_kit::{
    App, AsyncApp, Bounds, DisplayId, Entity, Pixels, Point, Size, WindowBounds, point, px, size,
};

use crate::{
    model::{Message, Model},
    settings::{OverlayPositionMode, SavedWindowBounds, ToastCorner, WindowSizePreset},
};

use super::{Desktop, Surface};

impl Desktop {
    pub(super) fn placement(
        &self,
        surface: Surface,
        cx: &App,
    ) -> (WindowBounds, Option<DisplayId>, bool) {
        let settings = &self.model.read(cx).settings;
        let preferred = match surface {
            Surface::Main => settings.window_size.unwrap_or_default().size(),
            Surface::Price => settings
                .price_window_size
                .unwrap_or_default()
                .size(settings.price_window_height),
        };
        let remembered = match surface {
            Surface::Main => settings.window_bounds,
            Surface::Price => settings.price_window_bounds,
        };
        let remember_position = settings.position_mode == OverlayPositionMode::Remembered;
        let restored = remember_position
            .then(|| self.restored_bounds(remembered, preferred, surface, cx))
            .flatten();
        let bounds = restored.or_else(|| {
            (surface == Surface::Price || !remember_position)
                .then(|| cursor_bounds(preferred, cx))
                .flatten()
        });
        let centered_size = cx.primary_display().map_or(preferred, |display| {
            let area = display.visible_bounds().size;
            size(
                preferred.width.min(area.width),
                preferred.height.min(area.height),
            )
        });
        let (window_bounds, display_id) = bounds.map_or_else(
            || (WindowBounds::centered(None, centered_size, cx), None),
            |(bounds, display)| (WindowBounds::Windowed(bounds), Some(display)),
        );
        (window_bounds, display_id, remember_position)
    }

    fn restored_bounds(
        &self,
        remembered: Option<SavedWindowBounds>,
        preferred: Size<Pixels>,
        surface: Surface,
        cx: &App,
    ) -> Option<(Bounds<Pixels>, DisplayId)> {
        let bounds = remembered.and_then(SavedWindowBounds::bounds)?;
        // Window coordinates on Windows are scaled for the window's display.
        restore_on_best_display(
            bounds,
            preferred,
            cx.displays()
                .into_iter()
                .map(|display| (display.id(), display.visible_bounds())),
            self.last_display[surface as usize],
        )
    }
}

pub(super) fn restore_on_best_display(
    saved: Bounds<Pixels>,
    preferred: Size<Pixels>,
    displays: impl IntoIterator<Item = (DisplayId, Bounds<Pixels>)>,
    last_display: Option<DisplayId>,
) -> Option<(Bounds<Pixels>, DisplayId)> {
    let (id, work_area, _) = displays
        .into_iter()
        .filter_map(|(id, work_area)| {
            let overlap = saved.intersect(&work_area).size;
            let area = f64::from(f32::from(overlap.width)) * f64::from(f32::from(overlap.height));
            (area > 0.).then_some((id, work_area, area))
        })
        .min_by(|(left_id, _, left), (right_id, _, right)| {
            right.total_cmp(left).then_with(|| {
                (Some(*right_id) == last_display).cmp(&(Some(*left_id) == last_display))
            })
        })?;
    Some((fit_restored_bounds(saved, preferred, work_area)?, id))
}

pub(super) fn fit_restored_bounds(
    mut bounds: Bounds<Pixels>,
    preferred: Size<Pixels>,
    work_area: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    fit_saved_bounds(bounds, work_area)?;
    bounds.size = preferred;
    fit_saved_bounds(bounds, work_area)
}

pub fn resize_price_overlay(native: OverlayWindow, (width, height): (u16, u16)) {
    // SetWindowPos delivers WM_SIZE synchronously. Call outside GPUI's AppCell borrow.
    if let Err(error) = native.resize_in_work_area(width, height) {
        log::warn!("価格チェックウィンドウのサイズを設定できませんでした ({error})");
    }
}

pub(super) fn toast_bounds(
    [left, top, right, bottom]: [i32; 4],
    dpi: u32,
    corner: ToastCorner,
    width: u16,
    height: u16,
) -> [i32; 4] {
    let physical = |pixels| {
        let scaled = (i64::from(pixels) * i64::from(dpi) + 48) / 96;
        i32::try_from(scaled).unwrap_or(i32::MAX)
    };
    let space_x = right - left;
    let space_y = bottom - top;
    let gap_x = physical(16).min((space_x - 1) / 2);
    let gap_y = physical(16).min((space_y - 1) / 2);
    let width = physical(width).min(space_x - 2 * gap_x);
    let height = physical(height).min(space_y - 2 * gap_y);
    let x = match corner {
        ToastCorner::TopLeft | ToastCorner::BottomLeft => left + gap_x,
        ToastCorner::TopRight | ToastCorner::BottomRight => right - gap_x - width,
    };
    let y = match corner {
        ToastCorner::TopLeft | ToastCorner::TopRight => top + gap_y,
        ToastCorner::BottomLeft | ToastCorner::BottomRight => bottom - gap_y - height,
    };
    [x, y, width, height]
}

pub fn resize_overlay(
    model: &Entity<Model>,
    native: OverlayWindow,
    preset: WindowSizePreset,
    cx: &mut AsyncApp,
) {
    let (width, height) = preset.dimensions();
    // SetWindowPos delivers WM_SIZE synchronously. GPUI must be free to update
    // the window's viewport while Win32 is processing the resize.
    let result = native.resize_in_work_area(width, height);
    model.update(cx, |model, cx| {
        match result {
            Ok(()) => {
                model.settings.window_size = Some(preset);
                model.persist_settings();
            }
            Err(error) => {
                model.status = Message::new(
                    format!("ウィンドウサイズを変更できませんでした · {error}"),
                    format!("Could not resize the window · {error}"),
                );
            }
        }
        cx.notify();
    });
}

#[allow(clippy::cast_precision_loss)] // Win32 screen coordinates fit in f32 at desktop resolutions.
fn cursor_bounds(preferred: Size<Pixels>, cx: &App) -> Option<(Bounds<Pixels>, DisplayId)> {
    let cursor = cursor_position()?;
    let (monitor, dpi) = cursor_monitor(cursor)?;
    let display = cx
        .displays()
        .into_iter()
        .find(|display| u64::from(display.id()) == monitor)?;
    let scale = dpi as f32 / 96.;
    let cursor = point(px(cursor.0 as f32 / scale), px(cursor.1 as f32 / scale));
    Some((
        near_cursor_bounds(cursor, preferred, display.visible_bounds()),
        display.id(),
    ))
}

pub(super) fn near_cursor_bounds(
    cursor: Point<Pixels>,
    preferred: Size<Pixels>,
    work_area: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let gap = px(12.);
    let size = size(
        preferred.width.min(work_area.size.width),
        preferred.height.min(work_area.size.height),
    );
    let right = cursor.x + gap;
    let x = if right + size.width <= work_area.right() {
        right
    } else {
        cursor.x - gap - size.width
    };
    Bounds {
        origin: point(x, cursor.y)
            .clamp(&work_area.origin, &(work_area.bottom_right() - size.into())),
        size,
    }
}

pub(super) fn fit_saved_bounds(
    bounds: Bounds<Pixels>,
    work_area: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let overlap = bounds.intersect(&work_area).size;
    if overlap.width <= px(0.) || overlap.height <= px(0.) {
        return None;
    }
    let size = size(
        bounds.size.width.min(work_area.size.width),
        bounds.size.height.min(work_area.size.height),
    );
    Some(Bounds {
        origin: bounds
            .origin
            .clamp(&work_area.origin, &(work_area.bottom_right() - size.into())),
        size,
    })
}
