use gpui_kit::{AssetSource, Bounds, DisplayId, Pixels, point, px, size};

use crate::{
    model::{ClipboardLoad, Model},
    overlay::toast,
    settings::{PriceWindowHeight, PriceWindowSizePreset, ToastCorner},
    theme,
};

use super::{
    AppAssets, HEADER_ICON,
    bounds::{
        fit_restored_bounds, fit_saved_bounds, near_cursor_bounds, restore_on_best_display,
        toast_bounds,
    },
    hotkeys::{HotkeyAction, hotkey_action},
    toast::toast_height,
};

#[test]
fn every_used_icon_is_available() -> gpui_kit::Result<()> {
    use gpui_kit::assets::IconName;

    // Includes component-provided check marks, clear controls, and spinners.
    let icons = [
        IconName::Pin,
        IconName::ArrowLeft,
        IconName::Trash,
        IconName::Bell,
        IconName::BookOpen,
        IconName::Bookmark,
        IconName::ChartLine,
        IconName::Coins,
        IconName::Cpu,
        IconName::Info,
        IconName::Keyboard,
        IconName::MessageCircle,
        IconName::Monitor,
        IconName::Palette,
        IconName::RefreshCw,
        IconName::Search,
        IconName::SearchX,
        IconName::SlidersHorizontal,
        IconName::TriangleAlert,
        IconName::Check,
        IconName::Plus,
        IconName::Minus,
        IconName::ClipboardPaste,
        IconName::BookmarkPlus,
        IconName::BookmarkCheck,
        IconName::Scale,
        IconName::Clock,
        IconName::Settings,
        IconName::ChevronDown,
        IconName::ChevronRight,
        IconName::ChevronUp,
        IconName::FolderOpen,
        IconName::Folder,
        IconName::ExternalLink,
        IconName::Close,
        IconName::Loader,
    ];
    let listed = AppAssets.list("icons/")?;
    for path in icons
        .into_iter()
        .map(IconName::path)
        .chain([HEADER_ICON.into()])
    {
        assert!(listed.contains(&path));
        assert!(
            AppAssets
                .load(&path)?
                .is_some_and(|bytes| !bytes.is_empty()),
            "{path}"
        );
    }
    assert_eq!(listed.len(), icons.len() + 1);
    Ok(())
}

#[test]
fn header_icon_loads_as_a_multicolor_png() -> gpui_kit::Result<()> {
    use gpui_kit::{Image, ImageFormat, SvgRenderer};
    use std::sync::Arc;

    let bytes = AppAssets
        .load(HEADER_ICON)?
        .ok_or_else(|| std::io::Error::other("missing header icon"))?;
    let image = Image::from_bytes(ImageFormat::Png, bytes.into_owned())
        .to_image_data(SvgRenderer::new(Arc::new(AppAssets)))?;
    assert_eq!(image.size(0), size(16_u32.into(), 16_u32.into()));
    let pixels = image.as_bytes(0).unwrap_or_default();
    assert_eq!(pixels.len(), 16 * 16 * 4);
    assert!(pixels[3] < 255);
    let (pixels, _) = pixels.as_chunks::<4>();
    assert!(pixels.contains(&[255; 4]));
    assert!(pixels.contains(&[255, 249, 126, 255]));
    Ok(())
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(width), px(height)),
    }
}

#[test]
fn anchors_to_each_work_area_corner_and_scales_on_high_dpi() {
    let area = [-1280, -100, 0, 860];
    let height = toast::height(1, 1, theme::DEFAULT_FONT_SIZE);
    let width = toast::width(theme::DEFAULT_FONT_SIZE);
    assert_eq!(height, 156);
    for (corner, x, y) in [
        (ToastCorner::TopLeft, -1264, -84),
        (ToastCorner::TopRight, -376, -84),
        (ToastCorner::BottomLeft, -1264, 688),
        (ToastCorner::BottomRight, -376, 688),
    ] {
        assert_eq!(
            toast_bounds(area, 96, corner, width, height),
            [x, y, 360, 156]
        );
    }
    assert_eq!(
        toast_bounds(area, 144, ToastCorner::BottomRight, width, height),
        [-564, 602, 540, 234]
    );
    assert_eq!(
        toast_bounds(
            [10, 20, 210, 120],
            96,
            ToastCorner::BottomRight,
            width,
            height
        ),
        [26, 36, 168, 68]
    );
    assert!(toast::height(30, 30, theme::DEFAULT_FONT_SIZE) <= 320);
    assert_eq!(toast::width(24), 540);
}

#[test]
fn tray_guidance_shows_once_even_with_trade_toasts_disabled() {
    let mut model = Model::new(None, None);
    model.settings.toast_notifications = false;
    assert!(model.begin_tray_guidance());
    assert!(!model.begin_tray_guidance());
    assert!(toast_height(&model).is_some());

    model.mark_tray_guidance_shown();
    model.dismiss_toasts();
    assert_eq!(toast_height(&model), None);
    assert!(!model.begin_tray_guidance());
}

#[test]
fn stops_requesting_a_toast_after_the_last_notification_is_removed() {
    use crate::worker::{Event, workflow::WorkflowUpdate};
    use faustx_core::whisper::parse_client_log_line;

    let mut model = Model::new(None, None);
    assert_eq!(toast_height(&model), None);
    model.receive(Event::Workflow(WorkflowUpdate::MonitoringLog(true)));
    let event = parse_client_log_line(
        "@From Buyer: Hi, I would like to buy your Ring listed for 3 chaos in Standard.",
    )
    .unwrap();
    model.receive(Event::Workflow(WorkflowUpdate::LogEvents(vec![event])));
    assert_eq!(toast_height(&model), Some(122));
    model.select_font_size(Some(theme::MAX_FONT_SIZE));
    assert_eq!(toast_height(&model), Some(183));
    let id = model.workflow.whispers.front().unwrap().id;
    model.workflow.dismiss_whisper(id);
    assert_eq!(toast_height(&model), None);
}

#[test]
fn keeps_position_on_a_connected_secondary_display() {
    let saved = rect(-1100., 100., 720., 560.);
    assert_eq!(
        fit_saved_bounds(saved, rect(-1280., 0., 1280., 984.)),
        Some(saved)
    );
}

#[test]
fn restored_main_bounds_use_current_preset_and_fit_the_work_area() {
    let saved = rect(100., 100., 760., 560.);
    let preferred = crate::settings::WindowSizePreset::Standard.size();
    assert_eq!(
        fit_restored_bounds(saved, preferred, rect(0., 0., 1920., 1080.)),
        Some(rect(100., 100., 760., 680.))
    );
    assert_eq!(
        fit_restored_bounds(saved, preferred, rect(0., 0., 640., 480.)),
        Some(rect(0., 0., 640., 480.))
    );
    assert_eq!(
        fit_restored_bounds(saved, preferred, rect(1000., 0., 640., 480.)),
        None
    );
}

#[test]
fn restored_bounds_choose_the_display_with_the_largest_overlap_area() {
    let left = DisplayId::new(1);
    let right = DisplayId::new(2);
    let displays = [
        (left, rect(0., 0., 800., 300.)),
        (right, rect(800., 0., 800., 600.)),
    ];
    let saved = rect(500., 100., 600., 400.);
    // Both overlaps are 300px wide. The right display covers twice the height.
    let expected = rect(800., 100., 600., 400.);
    assert_eq!(
        restore_on_best_display(saved, saved.size, displays, Some(left)),
        Some((expected, right))
    );
}

#[test]
fn restored_bounds_reject_the_empty_corner_of_an_l_shaped_display_layout() {
    let top = DisplayId::new(1);
    let bottom_left = DisplayId::new(2);
    let displays = [
        (top, rect(0., 0., 1600., 600.)),
        (bottom_left, rect(0., 600., 800., 600.)),
    ];
    let saved = rect(800., 600., 600., 400.);
    assert_eq!(
        restore_on_best_display(saved, saved.size, displays, Some(top)),
        None
    );
}

#[test]
fn restored_bounds_prefer_the_last_display_for_equal_areas() {
    let left = DisplayId::new(1);
    let right = DisplayId::new(2);
    let displays = [
        (left, rect(0., 0., 800., 600.)),
        (right, rect(800., 0., 800., 600.)),
    ];
    let saved = rect(500., 100., 600., 400.);
    for (last, expected) in [
        (left, rect(200., 100., 600., 400.)),
        (right, rect(800., 100., 600., 400.)),
    ] {
        assert_eq!(
            restore_on_best_display(saved, saved.size, displays, Some(last)),
            Some((expected, last))
        );
    }
}

#[test]
fn clamps_to_the_work_area() {
    assert_eq!(
        fit_saved_bounds(rect(1500., -50., 720., 560.), rect(0., 0., 1920., 1040.)),
        Some(rect(1200., 0., 720., 560.))
    );
}

#[test]
fn shrinks_to_a_smaller_work_area() {
    let work_area = rect(50., 30., 640., 480.);
    assert_eq!(
        fit_saved_bounds(rect(100., 60., 720., 560.), work_area),
        Some(work_area)
    );
}

#[test]
fn rejects_positions_outside_the_work_area() {
    let work_area = rect(0., 0., 1920., 1040.);
    assert_eq!(
        fit_saved_bounds(rect(-1280., 0., 720., 560.), work_area),
        None
    );
    assert_eq!(
        fit_saved_bounds(rect(1920., 0., 720., 560.), work_area),
        None
    );
}

#[test]
fn places_overlay_on_either_side_of_cursor_and_clamps_to_work_area() {
    let area = rect(-1280., -100., 1280., 984.);
    let preferred = size(px(760.), px(560.));
    assert_eq!(
        near_cursor_bounds(point(px(-1200.), px(-120.)), preferred, area),
        rect(-1188., -100., 760., 560.)
    );
    assert_eq!(
        near_cursor_bounds(point(px(-10.), px(870.)), preferred, area),
        rect(-782., 324., 760., 560.)
    );
    let small_area = rect(30., 20., 640., 480.);
    assert_eq!(
        near_cursor_bounds(point(px(340.), px(240.)), preferred, small_area),
        small_area
    );
}

#[test]
fn clamps_price_window_size_and_position_to_the_work_area() {
    let area = rect(100., 50., 1200., 1000.);
    assert_eq!(
        near_cursor_bounds(
            point(px(1290.), px(940.)),
            PriceWindowSizePreset::Standard.size(PriceWindowHeight::Standard),
            area,
        ),
        rect(698., 150., 580., 900.)
    );
    let small = rect(-480., 40., 480., 680.);
    for preset in [
        PriceWindowSizePreset::Compact,
        PriceWindowSizePreset::Standard,
        PriceWindowSizePreset::Wide,
    ] {
        let preferred = preset.size(PriceWindowHeight::Taller);
        assert_eq!(
            near_cursor_bounds(point(px(-4.), px(700.)), preferred, small),
            small
        );
        assert_eq!(
            fit_saved_bounds(
                Bounds {
                    origin: point(px(-450.), px(200.)),
                    size: preferred
                },
                small
            ),
            Some(small)
        );
    }
}

#[test]
fn refreshes_open_overlay_for_a_new_item_and_toggles_for_a_duplicate() {
    assert_eq!(
        hotkey_action(None, ClipboardLoad::New, true, true),
        HotkeyAction::Show
    );
    assert_eq!(
        hotkey_action(Some(true), ClipboardLoad::New, true, false),
        HotkeyAction::Refresh
    );
    assert_eq!(
        hotkey_action(None, ClipboardLoad::Same, true, true),
        HotkeyAction::Show
    );
    for pinned in [false, true] {
        assert_eq!(
            hotkey_action(Some(pinned), ClipboardLoad::Same, true, pinned),
            HotkeyAction::Hide
        );
        assert_eq!(
            hotkey_action(Some(pinned), ClipboardLoad::Same, true, !pinned),
            HotkeyAction::SetPin
        );
    }
}

#[test]
fn ignored_in_game_copy_uses_toast_when_price_window_is_closed() {
    assert_eq!(
        hotkey_action(None, ClipboardLoad::Ignored, true, true),
        HotkeyAction::NotifyCopyFailure
    );
    for current in [Some(false), Some(true)] {
        assert_eq!(
            hotkey_action(current, ClipboardLoad::Ignored, true, true),
            HotkeyAction::Keep
        );
    }
    assert_eq!(
        hotkey_action(None, ClipboardLoad::Ignored, false, true),
        HotkeyAction::Show
    );
}
