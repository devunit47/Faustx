use std::{fmt::Write as _, ops::Range};

use faustx_core::{Locale, ParsedModifier, split_modifier_number};
use gpui_kit::{
    Context, Div, FontWeight, HighlightStyle, ParentElement, Styled, StyledText, div,
    prelude::FluentBuilder, rems, rgb,
};

use super::compact_number;
use crate::{
    model::ModRow,
    overlay::{Overlay, hint},
};

pub(super) struct ConditionText {
    pub(super) label: String,
    values: Vec<Range<usize>>,
}

pub(super) fn format_equipment_label(label: &str, value: Option<f64>) -> ConditionText {
    let mut label = label.to_owned();
    let mut values = Vec::new();
    if let Some(value) = value {
        label.push_str(": ");
        let start = label.len();
        label.push_str(&compact_number(value));
        values.push(start..label.len());
    }
    ConditionText { label, values }
}

const VALUE_SIGNS: [char; 3] = ['+', '-', '−'];

pub(super) fn format_pseudo_label(label: &str, value: Option<f64>) -> ConditionText {
    let Some(value) = value else {
        return format_equipment_label(label, None);
    };
    let Some((prefix, suffix)) = label.split_once('#') else {
        return format_equipment_label(label, Some(value));
    };
    let formatted = compact_number(value);
    let unsigned_prefix = prefix.strip_suffix(VALUE_SIGNS).unwrap_or(prefix);
    let prefix = if formatted.starts_with('-') {
        unsigned_prefix
    } else {
        prefix
    };
    let label = format!("{prefix}{formatted}{suffix}");
    let end = prefix.len() + formatted.len() + usize::from(suffix.starts_with('%'));
    ConditionText {
        label,
        values: std::iter::once(unsigned_prefix.len()..end).collect(),
    }
}

struct ModifierValueSpan {
    start: usize,
    end: usize,
    roll_end: usize,
}

fn modifier_value_span(raw: &str, remaining: &str) -> Option<ModifierValueSpan> {
    let (number, tail) = split_modifier_number(remaining)?;
    let start = raw.len() - remaining.len();
    Some(ModifierValueSpan {
        start,
        end: start + number.len(),
        roll_end: raw.len() - tail.len(),
    })
}

fn template_value_spans(raw: &str, template: &str) -> Option<Vec<ModifierValueSpan>> {
    let mut fragments = template.split('#').peekable();
    let mut remaining = raw;
    let mut spans = Vec::new();
    while let Some(fragment) = fragments.next() {
        remaining = remaining.strip_prefix(fragment)?;
        if fragments.peek().is_none() {
            break;
        }
        let mut span = modifier_value_span(raw, remaining)?;
        if !remaining.starts_with(VALUE_SIGNS) {
            let unsigned = fragment.strip_suffix(VALUE_SIGNS).unwrap_or(fragment);
            span.start -= fragment.len() - unsigned.len();
        }
        remaining = &raw[span.roll_end..];
        spans.push(span);
    }
    remaining.is_empty().then_some(spans)
}

fn fallback_value_spans(raw: &str) -> Vec<ModifierValueSpan> {
    let mut spans = Vec::new();
    let mut remaining = raw;
    while let Some(ch) = remaining.chars().next() {
        if let Some(span) = modifier_value_span(raw, remaining) {
            remaining = &raw[span.roll_end..];
            spans.push(span);
        } else {
            remaining = &remaining[ch.len_utf8()..];
        }
    }
    spans
}

pub(super) fn localized_modifier_label(
    modifier: &ParsedModifier,
    source: Locale,
    locale: Locale,
    hide_roll_ranges: bool,
) -> Option<ConditionText> {
    let templates = modifier.matched_template.as_ref()?;
    let template = templates.get(locale).trim();
    if source == locale || template.is_empty() {
        return None;
    }
    let mut fragments = template.split('#');
    let mut fragment = fragments.next()?;
    if fragments.clone().count() != modifier.values.len() {
        return None;
    }

    let raw = &modifier.raw_text;
    let spans = if modifier.values.is_empty() {
        Vec::new()
    } else {
        template_value_spans(raw, templates.get(source))
            .unwrap_or_else(|| fallback_value_spans(raw))
    };
    let raw_spans = (spans.len() == modifier.values.len()).then_some(spans);
    let mut label = String::with_capacity(template.len());
    let mut values = Vec::with_capacity(modifier.values.len());
    for (index, (next, &value)) in fragments.zip(&modifier.values).enumerate() {
        let span = raw_spans.as_ref().and_then(|spans| spans.get(index));
        // A literal minus in the source template is consumed before the parser reads the number.
        let value = if span.is_some_and(|span| raw[span.start..span.end].starts_with(['-', '−']))
        {
            -value.abs()
        } else {
            value
        };
        // Inverse matches keep the clipboard value but use the opposite wording in the template.
        let value = if modifier.negated { -value } else { value };
        let unsigned = fragment.strip_suffix(VALUE_SIGNS).unwrap_or(fragment);
        label.push_str(unsigned);
        let start = label.len();
        if value < 0. {
            label.push(if fragment.ends_with('−') {
                '−'
            } else {
                '-'
            });
        } else {
            label.push_str(&fragment[unsigned.len()..]);
        }
        label.push_str(&value.abs().to_string());
        let number_end = label.len();
        if !hide_roll_ranges {
            let raw_roll = span.map_or("", |span| &raw[span.end..span.roll_end]);
            let roll = modifier.roll_ranges.get(index).copied().flatten();
            if !raw_roll.is_empty() && (!modifier.negated || roll.is_none()) {
                label.push_str(raw_roll);
            } else if let Some((min, max)) = roll {
                let (min, max) = if modifier.negated {
                    (-max, -min)
                } else {
                    (min, max)
                };
                write!(label, "({min}-{max})").ok()?;
            }
        }
        let percent = usize::from(label.len() == number_end && next.starts_with('%'));
        values.push(start..number_end + percent);
        fragment = next;
    }
    label.push_str(fragment);
    Some(ConditionText { label, values })
}

pub(super) fn format_modifier_label(
    modifier: &ParsedModifier,
    source: Locale,
    hide_roll_ranges: bool,
) -> ConditionText {
    let raw = &modifier.raw_text;
    let spans = modifier
        .matched_template
        .as_ref()
        .and_then(|template| {
            let localized = template.get(source);
            let template = if localized.is_empty() {
                match source {
                    Locale::Ja => &template.en,
                    Locale::En => &template.ja,
                }
            } else {
                localized
            };
            template_value_spans(raw, template)
        })
        .unwrap_or_else(|| {
            if modifier.values.is_empty() {
                Vec::new()
            } else {
                fallback_value_spans(raw)
            }
        });
    let mut label = String::with_capacity(raw.len());
    let mut values = Vec::with_capacity(spans.len());
    let mut copied = 0;
    for span in spans {
        let start = label.len() + (span.start - copied);
        label.push_str(&raw[copied..span.end]);
        copied = if hide_roll_ranges {
            span.roll_end
        } else {
            span.end
        };
        if raw[copied..].starts_with('%') {
            label.push('%');
            copied += 1;
        }
        values.push(start..label.len());
    }
    label.push_str(&raw[copied..]);
    ConditionText { label, values }
}

pub(super) fn condition_value(
    text: ConditionText,
    details: String,
    color: u32,
    cx: &Context<Overlay>,
) -> Div {
    let style = HighlightStyle {
        color: Some(rgb(color).into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    div()
        .child(
            StyledText::new(text.label)
                .with_highlights(text.values.into_iter().map(|range| (range, style))),
        )
        .when(!details.is_empty(), |cell| {
            cell.child(hint(cx, details).text_xs().line_height(rems(13. / 16.)))
        })
}

pub(super) fn condition_checkbox_label(
    row: ModRow,
    label: &str,
) -> ((&'static str, usize), String) {
    let id = match row {
        ModRow::Modifier(index) => ("mod-check", index),
        ModRow::Pseudo(index) => ("pseudo-check", index),
        ModRow::Equipment(index) => ("equipment-check", index),
    };
    (id, label.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use faustx_core::StatKind;
    use faustx_data::LocalizedText;

    fn assert_condition_text(text: ConditionText, expected: &str, values: &[&str]) {
        assert_eq!(text.label, expected);
        let highlighted: Vec<_> = text
            .values
            .into_iter()
            .map(|range| &text.label[range])
            .collect();
        assert_eq!(highlighted, values);
    }

    #[test]
    fn equipment_condition_highlights_the_value_after_the_colon() {
        for (label, value, expected, highlighted) in [
            ("アーマー", 214.0, "アーマー: 214", "214"),
            ("Energy Shield", 43.0, "Energy Shield: 43", "43"),
        ] {
            assert_condition_text(
                format_equipment_label(label, Some(value)),
                expected,
                &[highlighted],
            );
        }
        assert_condition_text(format_equipment_label("Armour", None), "Armour", &[]);
    }

    #[test]
    fn pseudo_condition_highlights_the_inserted_value() {
        for (template, value, expected, highlighted) in [
            ("最大ライフ合計 +#", 128.0, "最大ライフ合計 +128", "+128"),
            ("元素耐性合計 +#%", 46.0, "元素耐性合計 +46%", "+46%"),
            (
                "+# total maximum Life",
                128.5,
                "+128.5 total maximum Life",
                "+128.5",
            ),
            ("元素耐性合計 +#%", -15.0, "元素耐性合計 -15%", "-15%"),
            ("元素耐性合計 −#%", 15.0, "元素耐性合計 −15%", "−15%"),
            ("Level 2: -#%", 15.0, "Level 2: -15%", "-15%"),
            ("Total Resistance", 46.0, "Total Resistance: 46", "46"),
        ] {
            assert_condition_text(
                format_pseudo_label(template, Some(value)),
                expected,
                &[highlighted],
            );
        }
        assert_condition_text(
            format_pseudo_label("最大ライフ合計 +#", None),
            "最大ライフ合計 +#",
            &[],
        );
    }

    fn condition_modifier(
        raw: &str,
        template: Option<LocalizedText>,
        values: Vec<f64>,
    ) -> ParsedModifier {
        ParsedModifier {
            raw_text: raw.to_owned(),
            kind: StatKind::Explicit,
            values,
            negated: false,
            tier: None,
            affix: None,
            affix_kind: None,
            rare_only: false,
            quality_effect_percent: None,
            effective_values: Vec::new(),
            roll_ranges: Vec::new(),
            roll_min: None,
            roll_max: None,
            stat_id: None,
            ambiguous_stat_ids: Vec::new(),
            matched_template: template,
            is_local: false,
        }
    }

    #[test]
    fn modifier_condition_hides_roll_ranges_in_the_label_only_when_requested() {
        for (raw, template, locale, expected, with_roll, without_roll) in [
            (
                "最大ライフ +128(115-129)",
                "最大ライフ +#",
                Locale::Ja,
                "最大ライフ +128",
                "+128",
                "+128",
            ),
            (
                "混沌耐性 +32(31-35)%",
                "混沌耐性 +#%",
                Locale::Ja,
                "混沌耐性 +32%",
                "+32",
                "+32%",
            ),
            (
                "+128(115-129) to maximum Life",
                "+# to maximum Life",
                Locale::En,
                "+128 to maximum Life",
                "+128",
                "+128",
            ),
            (
                "冷気耐性 −3.5(-5.5--2)%",
                "冷気耐性 −#%",
                Locale::Ja,
                "冷気耐性 −3.5%",
                "−3.5",
                "−3.5%",
            ),
        ] {
            let template = match locale {
                Locale::Ja => LocalizedText::new(template, "unused"),
                Locale::En => LocalizedText::new("unused", template),
            };
            let modifier = condition_modifier(raw, Some(template), vec![1.0]);
            assert_condition_text(
                format_modifier_label(&modifier, locale, false),
                raw,
                &[with_roll],
            );
            let display = format_modifier_label(&modifier, locale, true);
            assert_eq!(
                condition_checkbox_label(ModRow::Modifier(0), &display.label).1,
                expected
            );
            assert_condition_text(display, expected, &[without_roll]);
        }
    }

    #[test]
    fn modifier_condition_highlights_template_values_and_leaves_fixed_numbers_plain() {
        let raw = "adds 12(10-13) to 24(22-26) damage at level 2";
        let modifier = condition_modifier(
            raw,
            Some(LocalizedText::new("adds # to # damage at level 2", "")),
            vec![12.0, 24.0],
        );
        assert_condition_text(
            format_modifier_label(&modifier, Locale::En, false),
            raw,
            &["12", "24"],
        );

        let modifier = condition_modifier(
            "物理ダメージを 12〜24 追加する",
            Some(LocalizedText::new(
                "物理ダメージを #〜# 追加する",
                "Adds # to # Physical Damage",
            )),
            vec![12.0, 24.0],
        );
        assert_condition_text(
            format_modifier_label(&modifier, Locale::Ja, false),
            "物理ダメージを 12〜24 追加する",
            &["12", "24"],
        );
    }

    #[test]
    fn localized_modifier_highlights_values_in_both_ui_languages() {
        for (raw, ja, en, source, locale, value, expected, highlight) in [
            (
                "最大ライフ +128",
                "最大ライフ +#",
                "+# to maximum Life",
                Locale::Ja,
                Locale::En,
                128.,
                "+128 to maximum Life",
                "+128",
            ),
            (
                "混沌耐性 +32%",
                "混沌耐性 +#%",
                "+#% to Chaos Resistance",
                Locale::Ja,
                Locale::En,
                32.,
                "+32% to Chaos Resistance",
                "+32%",
            ),
            (
                "+46% to Cold Resistance",
                "冷気耐性 +#%",
                "+#% to Cold Resistance",
                Locale::En,
                Locale::Ja,
                46.,
                "冷気耐性 +46%",
                "+46%",
            ),
            (
                "冷気耐性 −15%",
                "冷気耐性 −#%",
                "+#% to Cold Resistance",
                Locale::Ja,
                Locale::En,
                15.,
                "-15% to Cold Resistance",
                "-15%",
            ),
        ] {
            let modifier = condition_modifier(raw, Some(LocalizedText::new(ja, en)), vec![value]);
            assert_condition_text(
                localized_modifier_label(&modifier, source, locale, false).unwrap(),
                expected,
                &[highlight],
            );
        }
    }

    #[test]
    fn localized_modifier_preserves_multiple_rolls_and_leaves_fixed_numbers_plain() {
        let mut modifier = condition_modifier(
            "レベル2で雷ダメージを12(10〜13)〜24追加する",
            Some(LocalizedText::new(
                "レベル2で雷ダメージを#〜#追加する",
                "Adds # to # Lightning Damage at level 2",
            )),
            vec![12., 24.],
        );
        modifier.roll_ranges = vec![None, Some((22., 26.))];
        for (hide, expected) in [
            (
                false,
                "Adds 12(10〜13) to 24(22-26) Lightning Damage at level 2",
            ),
            (true, "Adds 12 to 24 Lightning Damage at level 2"),
        ] {
            assert_condition_text(
                localized_modifier_label(&modifier, Locale::Ja, Locale::En, hide).unwrap(),
                expected,
                &["12", "24"],
            );
        }
    }

    #[test]
    fn localized_modifier_uses_the_canonical_sign_for_inverse_matches() {
        let mut modifier = condition_modifier(
            "回復レートが15(10-20)%減少する",
            Some(LocalizedText::new(
                "回復レートが#%増加する",
                "+#% increased Recovery rate",
            )),
            vec![15.],
        );
        modifier.negated = true;
        modifier.roll_ranges = vec![Some((10., 20.))];
        for (hide, expected, highlight) in [
            (false, "-15(-20--10)% increased Recovery rate", "-15"),
            (true, "-15% increased Recovery rate", "-15%"),
        ] {
            assert_condition_text(
                localized_modifier_label(&modifier, Locale::Ja, Locale::En, hide).unwrap(),
                expected,
                &[highlight],
            );
        }
    }

    #[test]
    fn localized_modifier_handles_no_values_and_rejects_unusable_templates() {
        let mut modifier = condition_modifier(
            "レベル20のスキルを付与する",
            Some(LocalizedText::new(
                "レベル20のスキルを付与する",
                "Grants a Level 20 Skill",
            )),
            Vec::new(),
        );
        assert_condition_text(
            localized_modifier_label(&modifier, Locale::Ja, Locale::En, false).unwrap(),
            "Grants a Level 20 Skill",
            &[],
        );
        for template in [
            None,
            Some(LocalizedText::new("レベル20のスキルを付与する", " ")),
            Some(LocalizedText::new(
                "レベル20のスキルを付与する",
                "Grants a Level # Skill",
            )),
        ] {
            modifier.matched_template = template;
            assert!(localized_modifier_label(&modifier, Locale::Ja, Locale::En, false).is_none());
        }
    }

    #[test]
    fn modifier_condition_falls_back_to_numbers_only_when_values_exist() {
        let mut modifier = condition_modifier(
            "-15(-20--10)% reduced effect",
            Some(LocalizedText::new("", "#% increased effect")),
            vec![15.0],
        );
        modifier.negated = true;
        assert_condition_text(
            format_modifier_label(&modifier, Locale::En, true),
            "-15% reduced effect",
            &["-15%"],
        );
        let raw = "特殊 +4% ／ -8.5 ／ −2%";
        let modifier = condition_modifier(raw, None, vec![4.0, -8.5, -2.0]);
        assert_condition_text(
            format_modifier_label(&modifier, Locale::Ja, false),
            raw,
            &["+4%", "-8.5", "−2%"],
        );
        let raw = "Grants a Level 20 Skill";
        let modifier = condition_modifier(raw, None, Vec::new());
        assert_condition_text(
            format_modifier_label(&modifier, Locale::En, false),
            raw,
            &[],
        );
    }
}
