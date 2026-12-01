use faustx_core::{Locale, whisper::TradeWhisper};
use gpui_kit::{Bounds, Div, ParentElement, Styled, canvas, div, fill, point, px, rems, rgb, size};

use crate::{
    overlay::tr,
    theme::{Palette, tint},
};

pub(in crate::overlay) fn stash_view(
    trade: &TradeWhisper,
    locale: Locale,
    palette: Palette,
    logical_size: f32,
) -> Option<Div> {
    let tab = trade.stash_tab.as_deref()?;
    let label = match trade.position {
        Some((left, top)) => format!("{tab} ({left}, {top})"),
        None => format!("{} {tab}", tr(locale, "スタッシュ", "Stash")),
    };
    Some(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().text_xs().child(label))
            .children(
                trade
                    .position
                    .and_then(stash_cell)
                    .map(|cell| stash_grid(cell, palette, logical_size)),
            ),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StashCell {
    pub(super) side: u8,
    pub(super) column: u8,
    pub(super) row: u8,
}

pub(super) fn stash_cell((left, top): (u32, u32)) -> Option<StashCell> {
    let left = u8::try_from(left).ok()?;
    let top = u8::try_from(top).ok()?;
    if !(1..=24).contains(&left) || !(1..=24).contains(&top) {
        return None;
    }
    Some(StashCell {
        side: if left > 12 || top > 12 { 24 } else { 12 },
        column: left - 1,
        row: top - 1,
    })
}

fn stash_grid(cell: StashCell, palette: Palette, logical_size: f32) -> Div {
    let dimensions = rems(logical_size / 16.);
    let line = rgb(tint(palette.canvas, palette.text, 28));
    div()
        .w(dimensions)
        .h(dimensions)
        .flex_shrink_0()
        .border_1()
        .border_color(line)
        .bg(rgb(palette.canvas))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let unit = bounds.size.width / f32::from(cell.side);
                    let origin = bounds.origin;
                    let stroke = px(0.4);
                    for index in 1..cell.side {
                        let offset = unit * f32::from(index);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(origin.x + offset, origin.y),
                                size(stroke, bounds.size.height),
                            ),
                            line,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(origin.x, origin.y + offset),
                                size(bounds.size.width, stroke),
                            ),
                            line,
                        ));
                    }
                    let active = point(
                        origin.x + unit * f32::from(cell.column),
                        origin.y + unit * f32::from(cell.row),
                    );
                    window.paint_quad(fill(
                        Bounds::new(active, size(unit, unit)),
                        rgb(palette.highlight),
                    ));
                },
            )
            .size_full(),
        )
}
