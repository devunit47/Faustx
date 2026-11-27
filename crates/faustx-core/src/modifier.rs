use faustx_data::{Catalog, StatEntry, normalize};

use crate::model::{ParsedItem, ParsedModifier, StatKind};

#[derive(Clone, Debug, Default)]
struct Annotation {
    kind: StatKind,
    tier: Option<u32>,
    affix: Option<String>,
}

#[derive(Clone, Copy, Debug)]
struct Number {
    value: f64,
    roll: Option<(f64, f64)>,
}

pub(super) fn parse_modifiers(
    lines: &[&str],
    item: &ParsedItem,
    catalog: &Catalog,
) -> Vec<ParsedModifier> {
    if lines.is_empty() {
        return Vec::new();
    }
    let max_lines = catalog
        .stats
        .iter()
        .filter(|entry| entry.game == item.game)
        .map(|entry| entry.template.get(item.source_locale).lines().count())
        .max()
        .unwrap_or(1)
        .max(1);
    let mut modifiers = Vec::new();
    let mut annotation = Annotation::default();
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        if let Some(inner) = line
            .strip_prefix('{')
            .and_then(|line| line.strip_suffix('}'))
        {
            annotation = parse_annotation(inner);
            index += 1;
            continue;
        }
        let mut group = Vec::new();
        for &line in lines[index..].iter().take(max_lines) {
            if line.starts_with('{') {
                break;
            }
            let (text, kind) = modifier_text(line, annotation.kind);
            if group.first().is_some_and(|(_, previous)| *previous != kind) {
                break;
            }
            group.push((text, kind));
        }
        let Some(&(text, kind)) = group.first() else {
            index += 1;
            continue;
        };
        let (match_result, consumed) = resolve(&group, item, catalog, kind);
        let (stat, numbers) = match_result.map_or_else(
            || (None, extract_numbers(&normalize(text))),
            |(entry, numbers)| (Some(entry), numbers),
        );
        let (roll_min, roll_max) = numbers
            .iter()
            .find_map(|number| number.roll)
            .map_or((None, None), |(min, max)| (Some(min), Some(max)));
        modifiers.push(ParsedModifier {
            raw_text: lines[index..index + consumed].join("\n"),
            kind,
            values: numbers.iter().map(|number| number.value).collect(),
            tier: annotation.tier,
            affix: annotation.affix.clone(),
            roll_min,
            roll_max,
            stat_id: stat.map(|entry| entry.stat_id.clone()),
            matched_template: stat.map(|entry| entry.template.clone()),
            is_local: stat.is_some_and(|entry| stat_locality(entry, item) == Some(true)),
        });
        index += consumed;
    }
    modifiers
}

fn parse_annotation(text: &str) -> Annotation {
    let lower = normalize(text);
    let tier = lower
        .split_once("tier:")
        .or_else(|| lower.split_once("ティア:"))
        .or_else(|| lower.split_once("階級:"))
        .and_then(|(_, tail)| {
            tail.trim_start()
                .split(|ch: char| !ch.is_ascii_digit())
                .next()
        })
        .and_then(|tier| tier.parse().ok());
    let affix = [
        ('"', '"'),
        ('「', '」'),
        ('“', '”'),
        ('『', '』'),
        ('＂', '＂'),
    ]
    .into_iter()
    .find_map(|(open, close)| {
        let (_, rest) = text.split_once(open)?;
        let (name, _) = rest.split_once(close)?;
        Some(name.to_owned())
    });
    Annotation {
        kind: kind_marker(
            lower
                .split(['"', '「', '“', '『'])
                .next()
                .unwrap_or_default(),
        )
        .unwrap_or_default(),
        tier,
        affix,
    }
}

fn kind_marker(text: &str) -> Option<StatKind> {
    [
        (
            StatKind::Implicit,
            &["implicit", "暗黙", "インプリシット"][..],
        ),
        (StatKind::Crafted, &["crafted", "クラフト"][..]),
        (StatKind::Fractured, &["fractured", "フラクチャー"][..]),
        (StatKind::Enchant, &["enchant", "エンチャント"][..]),
        (
            StatKind::Rune,
            &["rune", "augment", "ルーン", "ソケット可能"][..],
        ),
        (StatKind::Other, &["desecrated", "scourge", "冒涜"][..]),
    ]
    .into_iter()
    .find_map(|(kind, markers)| {
        markers
            .iter()
            .any(|marker| {
                if marker.is_ascii() {
                    text.split(|ch: char| !ch.is_ascii_alphabetic())
                        .any(|word| word == *marker)
                } else {
                    text.contains(marker)
                }
            })
            .then_some(kind)
    })
}

fn modifier_text(line: &str, default: StatKind) -> (&str, StatKind) {
    for (start, end) in [('(', ')'), ('（', '）')] {
        if let Some((text, marker)) = line
            .strip_suffix(end)
            .and_then(|line| line.rsplit_once(start))
            && let Some(kind) = kind_marker(&normalize(marker))
        {
            return (text.trim_end(), kind);
        }
    }
    (line, default)
}

type Resolved<'a> = Option<(&'a StatEntry, Vec<Number>)>;

fn resolve<'a>(
    lines: &[(&str, StatKind)],
    item: &ParsedItem,
    catalog: &'a Catalog,
    kind: StatKind,
) -> (Resolved<'a>, usize) {
    let Some((first, _)) = lines.first() else {
        return (None, 1);
    };
    let first = normalize(first);
    let marked_local = strip_local(&first) != first;
    let mut best = None;
    let mut best_score = (0, 0);
    let mut ambiguous = false;
    for entry in catalog
        .stats
        .iter()
        .filter(|entry| entry.game == item.game && entry.kind == kind)
    {
        let template = entry.template.get(item.source_locale);
        let count = template.lines().count();
        let Some(local) = stat_locality(entry, item) else {
            continue;
        };
        if marked_local && !local {
            continue;
        }
        let priority = match (local, entry.local_categories.is_empty()) {
            (true, false) => 2,
            (false, _) => 1,
            (true, true) => 0,
        };
        let score = (count, priority);
        if count == 0 || count > lines.len() || score < best_score {
            continue;
        }
        let additional;
        let text = if count == 1 {
            first.as_str()
        } else {
            additional = normalize(
                &lines[..count]
                    .iter()
                    .map(|(line, _)| *line)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            &additional
        };
        let template = normalize(template);
        let template = strip_local(&template).replace("+#", "#");
        if let Some(values) = match_template(strip_local(text), &template) {
            if score > best_score {
                best = Some((entry, values));
                best_score = score;
                ambiguous = false;
            } else if best
                .as_ref()
                .is_some_and(|(best, _)| best.stat_id != entry.stat_id)
            {
                ambiguous = true;
            }
        }
    }
    if ambiguous || best.is_none() {
        (None, 1)
    } else {
        (best, best_score.0)
    }
}

fn strip_local(text: &str) -> &str {
    text.strip_suffix(" (local)")
        .or_else(|| text.strip_suffix(" (ローカル)"))
        .unwrap_or(text)
}

fn stat_locality(entry: &StatEntry, item: &ParsedItem) -> Option<bool> {
    let local_suffix = entry
        .template
        .en
        .rsplit_once(' ')
        .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("(local)"))
        || entry.template.ja.ends_with("(ローカル)");
    if entry.local_categories.is_empty() {
        return Some(local_suffix);
    }
    let local = item.category.as_deref().is_some_and(|category| {
        entry.local_categories.iter().any(|local| {
            category == local
                || category
                    .strip_prefix(local)
                    .is_some_and(|tail| tail.starts_with('.'))
        })
    });
    // A stat without a separate global ID can affect both weapon and non-weapon items.
    (local || !local_suffix).then_some(local)
}

fn match_template(mut text: &str, template: &str) -> Option<Vec<Number>> {
    let mut fragments = template.split('#');
    text = text.strip_prefix(fragments.next()?)?;
    let mut values = Vec::new();
    for fragment in fragments {
        let (number, remainder) = take_number(text)?;
        text = remainder.strip_prefix(fragment)?;
        values.push(number);
    }
    text.is_empty().then_some(values)
}

fn extract_numbers(mut text: &str) -> Vec<Number> {
    let mut numbers = Vec::new();
    while !text.is_empty() {
        if let Some((number, remainder)) = take_number(text) {
            numbers.push(number);
            text = remainder;
        } else if let Some(ch) = text.chars().next() {
            text = &text[ch.len_utf8()..];
        }
    }
    numbers
}

fn take_number(text: &str) -> Option<(Number, &str)> {
    let (value, remainder) = take_decimal(text)?;
    let range = parse_range(remainder);
    let (roll, remainder) = range.map_or((None, remainder), |(min, max, tail)| {
        (Some((min, max)), tail)
    });
    Some((Number { value, roll }, remainder))
}

fn parse_range(text: &str) -> Option<(f64, f64, &str)> {
    let (min, rest) = take_decimal(text.trim_start().strip_prefix('(')?.trim_start())?;
    let rest = rest
        .trim_start()
        .strip_prefix(['-', '–', '−', '〜', '~', '～'])?;
    let (max, rest) = take_decimal(rest.trim_start())?;
    let rest = rest.trim_start().strip_prefix(')')?;
    (min <= max).then_some((min, max, rest))
}

fn take_decimal(text: &str) -> Option<(f64, &str)> {
    let digits = text.strip_prefix(['+', '-', '−']).unwrap_or(text);
    let integer = digits.bytes().take_while(u8::is_ascii_digit).count();
    let fraction = digits[integer..].strip_prefix('.').map_or(0, |tail| {
        tail.bytes().take_while(u8::is_ascii_digit).count()
    });
    if integer == 0 && fraction == 0 {
        return None;
    }
    let length = text.len() - digits.len() + integer + if fraction > 0 { 1 + fraction } else { 0 };
    let number = text[..length].replace('−', "-").parse::<f64>().ok()?;
    number.is_finite().then_some((number, &text[length..]))
}

/// Multi-value mods (e.g. flat damage) use the mean for a scalar trade filter.
pub(super) fn stat_value(values: &[f64]) -> Option<f64> {
    let count = f64::from(u32::try_from(values.len()).ok()?);
    let value = values.iter().map(|value| value / count).sum::<f64>();
    (!values.is_empty() && value.is_finite()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_fixed_literals_and_extracts_signed_decimal_rolls() {
        let numbers = match_template(
            "adds -3.5(-5.5--2) to 7 damage at level 2",
            "adds # to # damage at level 2",
        )
        .unwrap();
        assert_eq!(numbers.len(), 2);
        assert!((numbers[0].value + 3.5).abs() < f64::EPSILON);
        assert_eq!(numbers[0].roll, Some((-5.5, -2.0)));
        assert!(
            match_template(
                "adds 1 to 7 damage at level 3",
                "adds # to # damage at level 2"
            )
            .is_none()
        );
        assert!(take_number("12(garbage)").is_some_and(|(_, rest)| rest == "(garbage)"));
    }
}
