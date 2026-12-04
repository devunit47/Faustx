use std::ops::Range;

use faustx_core::{
    Locale,
    trade_client::{
        ListingExtended, ListingItemDetails, ListingMod, ListingModStyle, ListingProperty,
        PriceListing,
    },
};
use gpui_kit::{
    Context, Div, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, StyledText, Window, base::StyledExt, div,
    prelude::FluentBuilder, px, rems, rgb,
};

use crate::{overlay::tr, settings::ListingCardSize};

const LABEL: u32 = 0x009a_9a9a;
const VALUE: u32 = 0x00ff_ffff;
const MOD_BLUE: u32 = 0x0088_88ff;
const DIVIDER: u32 = 0x003a_3222;

pub(super) struct ListingItemCard {
    name: String,
    level: Option<u32>,
    details: ListingItemDetails,
    locale: Locale,
    size: ListingCardSize,
    pub(super) scroll: ScrollHandle,
}

impl ListingItemCard {
    pub(super) fn new(
        listing: &PriceListing,
        details: &ListingItemDetails,
        locale: Locale,
        size: ListingCardSize,
    ) -> Self {
        Self {
            name: listing.item_name.clone(),
            level: listing.item_level,
            details: details.clone(),
            locale,
            size,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for ListingItemCard {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let details = &self.details;
        let locale = self.locale;
        let (width, scale) = self.size.width_and_scale();
        let (header_bg, border, title_color) = match details.frame_type {
            Some(1) => (0x0016_1a30, 0x004d_5696, 0x0088_88ff),
            Some(2) => (0x002b_2312, 0x007c_6533, 0x00ff_ff77),
            Some(3) => (0x002a_180d, 0x008f_4f20, 0x00e7_975b),
            Some(4) => (0x0010_2626, 0x001b_7a75, 0x0045_c5bd),
            Some(5) => (0x0024_2017, 0x006e_6346, 0x00aa_9e82),
            _ => (0x001e_2024, 0x0055_5860, 0x00c8_c8c8),
        };
        let title = details
            .name
            .as_ref()
            .or(details.type_line.as_ref())
            .unwrap_or(&self.name);
        let base = details.type_line.as_ref().filter(|base| *base != title);

        div()
            .w(px(width))
            .max_w((window.viewport_size().width - px(16.)).max(px(0.)))
            .flex()
            .flex_col()
            .bg(rgb(0x000c_0d11))
            .border_1()
            .border_color(rgb(border))
            .rounded_sm()
            .shadow_lg()
            .overflow_hidden()
            .text_size(rems(13. / 16. * scale))
            .line_height(rems(17. / 16. * scale))
            .text_color(rgb(VALUE))
            .text_center()
            .child(
                div()
                    .id("listing-card-scroll")
                    .max_h((window.viewport_size().height - px(18.)).max(px(0.)))
                    .flex()
                    .flex_col()
                    // Apply wheel input explicitly from the hovered price row.
                    .overflow_hidden()
                    .track_scroll(&self.scroll)
                    .when(!title.is_empty(), |card| {
                        card.child(
                            div()
                                .flex_shrink_0()
                                .bg(rgb(header_bg))
                                .border_b_1()
                                .border_color(rgb(border))
                                .font_bold()
                                .text_size(rems(14. / 16. * scale))
                                .line_height(rems(18. / 16. * scale))
                                .text_color(rgb(title_color))
                                .px_2()
                                .py_1()
                                .child(div().child(title.clone()))
                                .children(base.map(|text| div().child(text.clone()))),
                        )
                    })
                    .child(card_body(details, self.level, locale, scale))
                    .children(
                        details
                            .extended
                            .as_ref()
                            .map(|extended| footer(extended, locale, scale)),
                    ),
            )
    }
}

fn card_body(details: &ListingItemDetails, level: Option<u32>, locale: Locale, scale: f32) -> Div {
    let mod_groups = [
        (&details.enchant_mods, 0x00b4_b4ff),
        (&details.implicit_mods, MOD_BLUE),
        (&details.rune_mods, 0x007f_d8d8),
        (&details.fractured_mods, 0x00a2_9162),
        (&details.explicit_mods, MOD_BLUE),
        (&details.crafted_mods, 0x00b4_b4ff),
        (&details.veiled_mods, 0x00b5_acc9),
        (&details.utility_mods, MOD_BLUE),
        (&details.desecrated_mods, 0x007f_d8d8),
    ];

    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .px_2()
        .children((!details.properties.is_empty()).then(|| {
            section().children(
                details
                    .properties
                    .iter()
                    .map(|property| div().child(listing_property_line(property, locale).styled())),
            )
        }))
        .children(level_and_requirements(level, &details.requirements, locale))
        .children(
            mod_groups
                .into_iter()
                .filter(|(mods, _)| !mods.is_empty())
                .map(|(mods, color)| {
                    section().children(mods.iter().map(|modifier| mod_row(modifier, color, scale)))
                }),
        )
        .children(flags(details, locale))
        .children(
            details
                .note
                .as_ref()
                .map(|note| section().text_color(rgb(LABEL)).child(note.clone())),
        )
}

fn listing_property_line(property: &ListingProperty, locale: Locale) -> ColoredLine {
    let mut line = ColoredLine::default();
    if property.stored_experience().is_some()
        && let Some(value) = property.values.first()
    {
        line.push(tr(locale, "蓄積経験値", "Stored Experience"), LABEL);
        line.push(": ", LABEL);
        line.value(value);
    } else {
        line.property(property, false);
    }
    line
}

fn section() -> Div {
    div().py_1().border_t_1().border_color(rgb(DIVIDER))
}

fn level_and_requirements(
    level: Option<u32>,
    requirements: &[ListingProperty],
    locale: Locale,
) -> Option<Div> {
    if level.is_none() && requirements.is_empty() {
        return None;
    }
    Some(
        section()
            .children(level.map(|level| {
                let mut line = ColoredLine::default();
                line.push(tr(locale, "アイテムレベル: ", "Item Level: "), LABEL);
                line.push(&level.to_string(), VALUE);
                div().child(line.styled())
            }))
            .when(!requirements.is_empty(), |section| {
                let mut line = ColoredLine::default();
                line.push(tr(locale, "必要 ", "Requires "), LABEL);
                for (index, requirement) in requirements.iter().enumerate() {
                    if index > 0 {
                        line.push(", ", LABEL);
                    }
                    line.property(requirement, true);
                }
                section.child(div().child(line.styled()))
            }),
    )
}

fn mod_color(modifier: &ListingMod, default_color: u32) -> u32 {
    match modifier.style {
        ListingModStyle::Fractured => 0x00a2_9162,
        ListingModStyle::Crafted => 0x00b4_b4ff,
        ListingModStyle::Desecrated => 0x007f_d8d8,
        ListingModStyle::Normal => default_color,
    }
}

fn mod_row(modifier: &ListingMod, default_color: u32, scale: f32) -> Div {
    let tier_width = px(26. * scale);
    let color = mod_color(modifier, default_color);
    let tier = modifier.tier.as_deref().unwrap_or_default();
    let tier_color = match tier.as_bytes().first() {
        Some(b'P') => 0x00e0_5a47,
        Some(b'S') => 0x0060_a5fa,
        _ => LABEL,
    };
    div()
        .flex()
        .child(
            div()
                .w(tier_width)
                .flex_shrink_0()
                .text_size(rems(11. / 16. * scale))
                .font_semibold()
                .text_color(rgb(tier_color))
                .child(tier.to_owned()),
        )
        .child(
            div().flex_1().min_w_0().text_color(rgb(color)).children(
                modifier
                    .text
                    .lines()
                    .map(|line| div().child(line.to_owned())),
            ),
        )
        .child(div().w(tier_width).flex_shrink_0())
}

fn flags(details: &ListingItemDetails, locale: Locale) -> Option<Div> {
    let mut active = [
        (details.corrupted, "コラプト済み", "Corrupted", 0x00f0_5555),
        (details.unidentified, "未鑑定", "Unidentified", 0x00f0_5555),
        (details.mirrored, "ミラー済み", "Mirrored", 0x00a4_b6d0),
        (details.split, "分割済み", "Split", 0x00c7_aa7a),
        (
            details.synthesised,
            "シンセサイズ",
            "Synthesised",
            0x00b4_b4ff,
        ),
        (details.fractured, "フラクチャー", "Fractured", 0x00a2_9162),
    ]
    .into_iter()
    .filter(|(active, _, _, _)| *active)
    .peekable();
    active.peek()?;
    Some(section().children(
        active.map(|(_, ja, en, color)| div().text_color(rgb(color)).child(tr(locale, ja, en))),
    ))
}

fn footer(extended: &ListingExtended, locale: Locale, scale: f32) -> Div {
    let percentile = extended
        .base_defence_percentile
        .map(|value| format!("{}: {value}%", tr(locale, "基礎割合", "Base Percentile")));
    let metrics = [
        (tr(locale, "アーマー", "AR"), extended.ar),
        (tr(locale, "回避力", "EV"), extended.ev),
        (tr(locale, "エナジーシールド", "ES"), extended.es),
        (tr(locale, "ウォード", "Ward"), extended.ward),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| format!("{label}: {value}")))
    .chain(
        [
            ("DPS", extended.dps),
            ("pDPS", extended.pdps),
            ("eDPS", extended.edps),
        ]
        .into_iter()
        .filter_map(|(label, value)| value.map(|value| format!("{label}: {value:.1}"))),
    );
    div()
        .flex()
        .flex_shrink_0()
        .flex_wrap()
        .justify_center()
        .gap_x_2()
        .bg(rgb(0x0013_151b))
        .border_t_1()
        .border_color(rgb(DIVIDER))
        .px_2()
        .py_1()
        .text_size(rems(12. / 16. * scale))
        .text_color(rgb(0x00bc_c0ca))
        .children(
            percentile
                .into_iter()
                .chain(metrics)
                .map(|text| div().child(text)),
        )
}

#[derive(Default)]
struct ColoredLine {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl ColoredLine {
    fn push(&mut self, text: &str, color: u32) {
        if !text.is_empty() {
            let start = self.text.len();
            self.text.push_str(text);
            self.highlights.push((
                start..self.text.len(),
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    ..HighlightStyle::default()
                },
            ));
        }
    }

    fn styled(self) -> StyledText {
        StyledText::new(self.text).with_highlights(self.highlights)
    }

    fn value(&mut self, (value, kind): &(String, u8)) {
        let color = match kind {
            1 => MOD_BLUE,
            4 => 0x00e4_6059,
            5 => 0x0058_a6ff,
            6 => 0x00ff_d700,
            7 => 0x00ec_6caf,
            _ => VALUE,
        };
        self.push(value, color);
    }

    fn property(&mut self, property: &ListingProperty, requirement: bool) {
        let label = property.name.as_str();
        if property.display_mode == 3 {
            self.template(label, &property.values);
            return;
        }

        let value_first = property.display_mode == 1 && !requirement;
        if !value_first && !label.is_empty() {
            self.push(label, LABEL);
            self.push(if requirement { " " } else { ": " }, LABEL);
        }
        for (index, value) in property
            .values
            .iter()
            .filter(|(value, _)| !value.is_empty())
            .enumerate()
        {
            if index > 0 {
                self.push(", ", LABEL);
            }
            self.value(value);
        }
        if value_first && !label.is_empty() {
            self.push(" ", LABEL);
            self.push(label, LABEL);
        }
    }

    fn template(&mut self, template: &str, values: &[(String, u8)]) {
        for part in template.split_inclusive('}') {
            let placeholder = part
                .strip_suffix('}')
                .and_then(|part| part.rsplit_once('{'))
                .and_then(|(label, index)| Some((label, index.parse::<usize>().ok()?)));
            if let Some((label, index)) = placeholder {
                self.push(label, LABEL);
                if let Some(value) = values.get(index) {
                    self.value(value);
                }
            } else {
                self.push(part, LABEL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_card_shows_exact_experience_with_a_localized_label() {
        let property = ListingProperty {
            values: vec![("123,456,789".into(), 0)],
            type_id: Some(31),
            ..ListingProperty::default()
        };
        assert_eq!(
            listing_property_line(&property, Locale::Ja).text,
            "蓄積経験値: 123,456,789"
        );
        assert_eq!(
            listing_property_line(&property, Locale::En).text,
            "Stored Experience: 123,456,789"
        );
    }

    #[test]
    fn formats_indexed_property_values_with_their_own_colors() {
        let property = ListingProperty {
            name: "{1} と {0}".into(),
            values: vec![("+20%".into(), 1), ("37".into(), 0)],
            display_mode: 3,
            type_id: None,
        };
        let mut line = ColoredLine::default();
        line.property(&property, false);
        assert_eq!(line.text, "37 と +20%");
        assert_eq!(line.highlights[0].1.color, Some(rgb(VALUE).into()));
        assert_eq!(line.highlights[2].1.color, Some(rgb(MOD_BLUE).into()));
    }

    #[test]
    fn resolves_official_mod_colors_from_inline_mod_style() {
        let fractured = ListingMod {
            text: "命中力 +18".into(),
            tier: Some("S0".into()),
            style: ListingModStyle::Fractured,
        };
        let crafted = ListingMod {
            text: "+18% to Cold Resistance".into(),
            tier: None,
            style: ListingModStyle::Crafted,
        };
        let normal = ListingMod {
            text: "+42 to maximum Life".into(),
            tier: Some("P1".into()),
            style: ListingModStyle::Normal,
        };
        assert_eq!(mod_color(&fractured, MOD_BLUE), 0x00a2_9162);
        assert_eq!(mod_color(&crafted, MOD_BLUE), 0x00b4_b4ff);
        assert_eq!(mod_color(&normal, MOD_BLUE), MOD_BLUE);
    }
}
