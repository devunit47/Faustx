use faustx_data::{GameVersion, Locale};
use faustx_win32::MemoryUsage;
use gpui_kit::{
    App, Div, Hsla, ParentElement, SharedString, Styled,
    assets::IconName,
    base::{Selectable, StyledExt},
    component::{
        Icon,
        button::{Button, ButtonVariants},
        theme::ActiveTheme,
    },
    div, px, relative, rems, rgb,
};

use crate::{desktop::memory_label, model::Model, theme};

pub(super) trait SelectionButton {
    fn highlight_selected(self, selected: bool) -> Self;
}

impl SelectionButton for Button {
    fn highlight_selected(self, selected: bool) -> Self {
        if selected {
            self.primary().selected(true)
        } else {
            self
        }
    }
}

pub(super) fn heading(text: impl Into<SharedString>) -> Div {
    div().text_base().font_semibold().child(text.into())
}

pub(super) fn guide(
    palette: theme::Palette,
    icon: IconName,
    title: &'static str,
    description: impl Into<SharedString>,
) -> Div {
    let icon_bg = theme::tint(palette.panel, palette.accent, 12);
    div()
        .flex()
        .items_start()
        .min_w_0()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(rems(2.25))
                .flex_shrink_0()
                .rounded_lg()
                .bg(rgb(icon_bg))
                .text_color(rgb(theme::category_text(palette.accent, icon_bg)))
                .child(Icon::new(icon).size(rems(1.25))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(heading(title))
                .child(
                    div()
                        .line_height(relative(1.6))
                        .text_color(rgb(theme::category_text(palette.secondary, palette.panel)))
                        .child(description.into()),
                ),
        )
}

pub(super) fn hint(cx: &App, text: impl Into<SharedString>) -> Div {
    div()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub(super) fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .bg(color.opacity(0.12))
        .text_color(color)
        .text_xs()
        .child(text.into())
}

pub(super) fn active_palette(model: &Model) -> theme::Palette {
    model.themes.palette(model.selected_theme_id())
}

pub(super) fn section_card(palette: theme::Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .bg(rgb(palette.panel))
        .text_color(rgb(theme::readable_text(palette.text, palette.panel)))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded_lg()
        .overflow_hidden()
}

pub(super) fn section_header(palette: theme::Palette) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .bg(rgb(palette.surface))
        .text_color(rgb(theme::readable_text(palette.text, palette.surface)))
        .border_b_1()
        .border_color(rgb(palette.border))
}

pub(super) fn table_header_row(palette: theme::Palette) -> Div {
    div()
        .bg(rgb(palette.surface))
        .border_b_1()
        .border_color(rgb(palette.border))
        .text_xs()
        .text_color(rgb(theme::readable_text(
            palette.text_soft,
            palette.surface,
        )))
        .px_2()
        .pl(px(11.))
        .py_1()
}

pub(super) fn striped_row(palette: theme::Palette, stripe_color: Option<u32>) -> Div {
    // Give the category stripe its own border color, independent of the row rule.
    div()
        .relative()
        .border_b_1()
        .border_color(rgb(palette.border))
        .px_2()
        .pl(px(11.))
        .py_0p5()
        .children(stripe_color.map(|color| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .border_l(px(3.))
                .border_color(rgb(color))
        }))
}

pub(super) fn sub_card(palette: theme::Palette) -> Div {
    div()
        .bg(rgb(palette.surface))
        .text_color(rgb(theme::readable_text(palette.text, palette.surface)))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded_sm()
        .px_2()
        .py_1()
}

pub(super) fn vertical_divider(palette: theme::Palette) -> Div {
    div()
        .w(px(1.))
        .h(px(14.))
        .flex_shrink_0()
        .bg(rgb(palette.border_strong))
}

pub(super) fn section_body() -> Div {
    div().flex().flex_col().min_w_0().gap_2().px_3().py_2()
}

pub(super) fn titled_card(
    palette: theme::Palette,
    title: impl Into<SharedString>,
    body: Div,
) -> Div {
    section_card(palette)
        .child(section_header(palette).child(heading(title)))
        .child(section_body().child(body))
}

pub(super) fn command_card(palette: theme::Palette) -> Div {
    section_card(palette).border_color(rgb(palette.border_strong))
}

pub(super) fn segment(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_0p5()
        .flex_wrap()
        .p_0p5()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().secondary)
}

pub(super) fn kind_tag(text: impl Into<SharedString>, color: u32, palette: theme::Palette) -> Div {
    let background = theme::tint(palette.panel, color, 12);
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .bg(rgb(background))
        .text_color(rgb(theme::category_text(color, background)))
        .text_xs()
        .child(text.into())
}

pub(super) fn pill_badge(
    text: impl Into<SharedString>,
    color: u32,
    palette: theme::Palette,
) -> Div {
    kind_tag(text, color, palette).rounded_full()
}

pub(super) fn tr(locale: Locale, ja: &'static str, en: &'static str) -> &'static str {
    match locale {
        Locale::Ja => ja,
        Locale::En => en,
    }
}

pub(super) fn game_color(game: GameVersion, palette: theme::Palette) -> u32 {
    let colors = palette.categories();
    match game {
        GameVersion::Poe1 => colors.poe1,
        GameVersion::Poe2 => colors.poe2,
    }
}

pub(super) fn game_tag(game: GameVersion, palette: theme::Palette) -> Div {
    kind_tag(game_label(game), game_color(game, palette), palette).font_semibold()
}

pub(crate) fn game_label(game: GameVersion) -> &'static str {
    match game {
        GameVersion::Poe1 => "PoE 1",
        GameVersion::Poe2 => "PoE 2",
    }
}

pub(super) fn localized_memory(usage: Option<MemoryUsage>, locale: Locale) -> String {
    if usage.is_some() {
        memory_label(usage)
    } else {
        tr(locale, "計測できませんでした", "Unavailable").to_owned()
    }
}

pub(super) fn preview(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}
