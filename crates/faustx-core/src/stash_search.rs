use crate::{
    GameVersion, ParsedModifier,
    modifier::{after_number, modifier_text, take_decimal},
};

/// 実機確認済み: `PoE` 1 / `PoE` 2 とも検索欄の上限は 250 文字（日本語・英数字ともバイト数ではなく文字数）で、
/// 251 文字目以降は入力されない。
#[must_use]
pub const fn stash_search_limit(game: GameVersion) -> usize {
    match game {
        GameVersion::Poe1 | GameVersion::Poe2 => 250,
    }
}
const TEXT_FRAGMENT_CHARS: usize = 24;
const NUMBER_CONTEXT_CHARS: usize = 15;

/// Uses the modifier text from the original clipboard language.
#[must_use]
pub fn stash_search<'a>(
    modifiers: impl IntoIterator<Item = (&'a ParsedModifier, Option<f64>)>,
) -> String {
    type Term = (String, Option<(String, String)>, Option<f64>);
    let mut terms: Vec<Term> = Vec::new();
    for (modifier, minimum) in modifiers {
        if let Some(pattern) = modifier_pattern(modifier, minimum) {
            let line = modifier
                .raw_text
                .lines()
                .next()
                .map(|line| modifier_text(line, modifier.kind).0);
            let context = line.and_then(single_number).map(|(before, token, after)| {
                (
                    format!("{before}{}", if token.starts_with('+') { "+" } else { "" }),
                    after.to_owned(),
                )
            });
            let threshold = minimum
                .filter(|value| value.is_finite() && *value >= 0.0 && *value < 1_000_000.0)
                .filter(|_| {
                    modifier.values.len() == 1
                        && modifier.values[0].fract() == 0.0
                        && modifier.values[0] >= 0.0
                        && context.is_some()
                });
            if let Some(existing) = terms
                .iter_mut()
                .find(|(old, key, _)| old == &pattern || (context.is_some() && *key == context))
            {
                if threshold.is_some() && (existing.2.is_none() || threshold > existing.2) {
                    *existing = (pattern, context, threshold);
                }
            } else {
                terms.push((pattern, context, threshold));
            }
        }
    }
    terms
        .iter()
        .map(|(term, _, _)| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

fn modifier_pattern(modifier: &ParsedModifier, minimum: Option<f64>) -> Option<String> {
    let lines: Vec<_> = modifier
        .raw_text
        .lines()
        .map(|line| modifier_text(line, modifier.kind).0)
        .collect();
    if let [line] = lines.as_slice()
        && let [roll] = modifier.values.as_slice()
        && roll.fract() == 0.0
        && *roll >= 0.0
        && let Some(minimum) =
            minimum.filter(|value| value.is_finite() && *value >= 0.0 && *value < 1_000_000.0)
        && let Some((before, token, after)) = single_number(line)
    {
        let left = tail(before, NUMBER_CONTEXT_CHARS);
        let right = head(after, NUMBER_CONTEXT_CHARS);
        if left.chars().chain(right.chars()).any(char::is_alphabetic) {
            let left = if token.starts_with('+') {
                format!("{}\\+", escape(left))
            } else if left.is_empty() {
                r"(^|[^\d.+-])".into()
            } else {
                escape(left)
            };
            let right = if right.is_empty() {
                r"($|[^\d.])".into()
            } else {
                escape(right)
            };
            return Some(format!(
                "{left}{}{right}",
                at_least(&minimum.ceil().to_string())
            ));
        }
    }

    lines
        .into_iter()
        .flat_map(text_fragments)
        .map(str::trim)
        .filter(|text| text.chars().any(char::is_alphabetic))
        .max_by_key(|text| text.chars().filter(|ch| ch.is_alphabetic()).count())
        .map(|text| escape(head(text, TEXT_FRAGMENT_CHARS).trim_end()))
}

fn next_number(text: &str) -> Option<(usize, &str, &str)> {
    text.char_indices().find_map(|(index, _)| {
        let candidate = &text[index..];
        let remainder = after_number(candidate)?;
        Some((index, candidate, remainder))
    })
}

fn single_number(text: &str) -> Option<(&str, &str, &str)> {
    let (start, candidate, after) = next_number(text)?;
    let (_, after_decimal) = take_decimal(candidate)?;
    let token = &candidate[..candidate.len() - after_decimal.len()];
    (next_number(after).is_none()
        && token
            .strip_prefix('+')
            .unwrap_or(token)
            .bytes()
            .all(|byte| byte.is_ascii_digit()))
    .then_some((&text[..start], token, after))
}

fn text_fragments(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        if let Some((index, _, remainder)) = next_number(text) {
            let fragment = &text[..index];
            text = remainder;
            Some(fragment)
        } else {
            Some(std::mem::take(&mut text))
        }
    })
}

fn head(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(end, _)| &text[..end])
}

fn tail(text: &str, count: usize) -> &str {
    text.char_indices()
        .rev()
        .nth(count - 1)
        .map_or(text, |(start, _)| &text[start..])
}

fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        if ch == '"' {
            escaped.push_str("\\x22");
            continue;
        }
        if r"\.^$|?*+()[]{}".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn digits(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => r"\d".into(),
        _ => format!(r"\d{{{count}}}"),
    }
}

fn digit_range(low: u8) -> String {
    match low {
        b'0' => r"\d".into(),
        b'9' => "9".into(),
        _ => format!("[{}-9]", char::from(low)),
    }
}

// Each alternative fixes the prefix up to the first digit above the minimum.
fn at_least(minimum: &str) -> String {
    let mut alternatives = Vec::new();
    for (index, digit) in minimum.bytes().enumerate().rev() {
        let remaining = minimum.len() - index - 1;
        if minimum.as_bytes()[index + 1..]
            .iter()
            .all(|&digit| digit == b'0')
        {
            alternatives.clear();
            alternatives.push(format!(
                "{}{}{}",
                &minimum[..index],
                digit_range(digit),
                digits(remaining)
            ));
        } else if digit < b'9' {
            alternatives.push(format!(
                "{}{}{}",
                &minimum[..index],
                digit_range(digit + 1),
                digits(remaining)
            ));
        }
    }
    alternatives.push(format!(r"\d{{{},}}", minimum.len() + 1));
    format!("({})", alternatives.join("|"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameVersion, parse_item_text};
    use faustx_data::Catalog;

    fn modifier(text: &str) -> ParsedModifier {
        let input =
            format!("Item Class: Maps\nRarity: Rare\nStorm Expanse\nDunes Map\n--------\n{text}");
        parse_item_text(&input, &Catalog::default(), Some(GameVersion::Poe1))
            .unwrap()
            .modifiers
            .remove(0)
    }

    #[test]
    fn generates_integer_thresholds_across_digit_boundaries() {
        for (minimum, expected) in [
            ("0", r"(\d|\d{2,})"),
            ("9", r"(9|\d{2,})"),
            ("70", r"([7-9]\d|\d{3,})"),
            ("73", r"(7[3-9]|[8-9]\d|\d{3,})"),
            ("99", r"(99|\d{3,})"),
            ("100", r"([1-9]\d{2}|\d{4,})"),
            ("107", r"(10[7-9]|1[1-9]\d|[2-9]\d{2}|\d{4,})"),
            ("9999", r"(9999|\d{5,})"),
        ] {
            assert_eq!(at_least(minimum), expected);
        }
    }

    #[test]
    fn uses_raw_language_and_joins_distinct_quoted_terms() {
        let en = modifier("+80(70-90)% to Fire Resisance (implicit)");
        let ja = modifier("モンスターのダメージが80%増加する");
        let search = stash_search([(&en, Some(69.5)), (&ja, Some(70.0)), (&en, Some(70.0))]);
        assert_eq!(
            search,
            r#""\+([7-9]\d|\d{3,})% to Fire Resis" "モンスターのダメージが([7-9]\d|\d{3,})%増加する""#
        );
        assert!(search.chars().count() < stash_search_limit(GameVersion::Poe1));
    }

    #[test]
    fn combines_matching_contexts_and_preserves_distinct_terms() {
        let life = modifier("最大ライフ +25");
        let other = modifier("最大マナ +9");
        assert_eq!(
            stash_search([(&life, Some(25.0)), (&life, Some(9.0)), (&other, Some(9.0))]),
            r#""最大ライフ \+(2[5-9]|[3-9]\d|\d{3,})($|[^\d.])" "最大マナ \+(9|\d{2,})($|[^\d.])""#
        );
        assert_eq!(stash_search_limit(GameVersion::Poe1), 250);
        assert_eq!(stash_search_limit(GameVersion::Poe2), 250);
    }

    #[test]
    fn guards_numbers_without_literal_context_on_one_side() {
        let leading = modifier("80% increased Speed");
        let trailing = modifier("Monster Level is 80");
        assert_eq!(
            stash_search([(&leading, Some(70.0))]),
            r#""(^|[^\d.+-])([7-9]\d|\d{3,})% increased Spe""#
        );
        assert_eq!(
            stash_search([(&trailing, Some(70.0))]),
            r#""nster Level is ([7-9]\d|\d{3,})($|[^\d.])""#
        );
    }

    #[test]
    fn falls_back_to_literal_text_when_a_range_is_unsupported() {
        for (line, expected) in [
            ("Adds 12 to 29 Cold Damage", "\"Cold Damage\""),
            (
                "Enemies have -15% Chaos Resistance",
                "\"% Chaos Resistance\"",
            ),
            ("10.5% increased Speed", "\"% increased Speed\""),
            (
                "Immune to \"Freeze\" [Map]",
                r#""Immune to \x22Freeze\x22 \[Map\]""#,
            ),
        ] {
            assert_eq!(stash_search([(&modifier(line), Some(10.0))]), expected);
        }
        assert!(stash_search([]).is_empty());
    }
}
