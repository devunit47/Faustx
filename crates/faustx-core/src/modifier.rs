use faustx_data::{Catalog, StatEntry, normalize};

use crate::model::{AffixKind, GameVersion, Locale, ParsedItem, ParsedModifier, StatKind};

#[derive(Clone, Debug, Default)]
struct Annotation {
    kind: StatKind,
    tier: Option<u32>,
    affix: Option<String>,
    affix_kind: Option<AffixKind>,
    quality_effect_percent: Option<f64>,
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
    default_kind: StatKind,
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
    let mut annotation = Annotation {
        kind: default_kind,
        ..Annotation::default()
    };
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        if let Some(inner) = annotation_text(line) {
            annotation = parse_annotation(inner, default_kind);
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
        let (mut match_result, mut consumed, ambiguous_stat_ids) =
            resolve(&group, item, catalog, kind, false);
        let mut negated = false;
        if match_result.is_none() {
            (match_result, consumed, _) = resolve(&group, item, catalog, kind, true);
            negated = match_result.is_some();
        }
        let (stat, numbers) = match_result.map_or_else(
            || (None, extract_numbers(&normalize(text))),
            |(entry, numbers)| (Some(entry), numbers),
        );
        let (roll_min, roll_max) = numbers
            .iter()
            .find_map(|number| number.roll)
            .map_or((None, None), |(min, max)| (Some(min), Some(max)));
        modifiers.push(ParsedModifier {
            raw_text: lines[index..index + consumed]
                .iter()
                .map(|line| without_unscalable_suffix(line))
                .collect::<Vec<_>>()
                .join("\n"),
            kind,
            values: numbers.iter().map(|number| number.value).collect(),
            negated,
            tier: annotation.tier,
            affix: annotation.affix.clone(),
            affix_kind: annotation.affix_kind,
            quality_effect_percent: annotation.quality_effect_percent,
            roll_ranges: if roll_min.is_some() {
                numbers.iter().map(|number| number.roll).collect()
            } else {
                Vec::new()
            },
            roll_min,
            roll_max,
            stat_id: stat.map(|entry| entry.stat_id.clone()),
            ambiguous_stat_ids: if stat.is_none() {
                ambiguous_stat_ids.into_iter().map(str::to_owned).collect()
            } else {
                Vec::new()
            },
            matched_template: stat.map(|entry| entry.template.clone()),
            is_local: stat.is_some_and(|entry| stat_locality(entry, item) == Some(true)),
        });
        index += consumed;
    }
    modifiers
}

fn parse_annotation(text: &str, default_kind: StatKind) -> Annotation {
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
    let header = lower
        .split(['"', '「', '“', '『'])
        .next()
        .unwrap_or_default();
    let contains = |labels: &[&str]| labels.iter().any(|label| header.contains(label));
    let affix_kind = if contains(&["prefix", "プレフィックス", "接頭"]) {
        Some(AffixKind::Prefix)
    } else if contains(&["suffix", "サフィックス", "接尾"]) {
        Some(AffixKind::Suffix)
    } else {
        None
    };
    let quality_effect_percent = lower.split(['(', '—']).find_map(|chunk| {
        if !chunk.contains("quality") && !chunk.contains("品質") {
            return None;
        }
        let (value, _) = chunk.split_once('%')?;
        let number = value
            .rsplit_once(|ch: char| !ch.is_ascii_digit() && !matches!(ch, '.' | '+' | '-' | '−'))
            .map_or(value, |(_, number)| number);
        take_decimal(number).map(|(value, _)| value)
    });
    Annotation {
        kind: kind_marker(header).unwrap_or(default_kind),
        tier,
        affix,
        affix_kind,
        quality_effect_percent,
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
            &["rune", "augment", "ルーン", "装着", "ソケット可能"][..],
        ),
        (
            StatKind::Other,
            &["desecrated", "scourge", "mutated", "冒涜", "変異"][..],
        ),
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

fn modifier_text(mut line: &str, default: StatKind) -> (&str, StatKind) {
    let mut kind = None;
    loop {
        line = without_unscalable_suffix(line);
        let Some((text, marker)) = trailing_tag(line) else {
            break;
        };
        // Keep the underlying fractured or rune ID when another tag marks its origin.
        if kind.is_none() || kind == Some(StatKind::Crafted) {
            kind = Some(marker);
        }
        line = text;
    }
    (line, kind.unwrap_or(default))
}

fn without_unscalable_suffix(line: &str) -> &str {
    line.rsplit_once(['—', '-'])
        .filter(|(_, suffix)| {
            let suffix = suffix.trim();
            suffix == "スケールできない値" || suffix.eq_ignore_ascii_case("Unscalable Value")
        })
        .map_or(line, |(text, _)| text.trim_end())
}

fn annotation_text(line: &str) -> Option<&str> {
    line.strip_prefix('{')?.strip_suffix('}')
}

pub(super) fn has_modifier_marker(line: &str) -> bool {
    annotation_text(line).is_some() || trailing_tag(without_unscalable_suffix(line)).is_some()
}

fn trailing_tag(line: &str) -> Option<(&str, StatKind)> {
    let (text, marker) = [('(', ')'), ('（', '）')]
        .into_iter()
        .find_map(|(start, end)| line.strip_suffix(end)?.rsplit_once(start))?;
    let marker = normalize(marker);
    let kind = match marker.as_str() {
        "implicit" | "暗黙" | "暗黙モッド" | "インプリシット" => StatKind::Implicit,
        "crafted" | "クラフト" => StatKind::Crafted,
        "fractured" | "フラクチャー" => StatKind::Fractured,
        "enchant" | "エンチャント" => StatKind::Enchant,
        "rune" | "augment" | "ルーン" => StatKind::Rune,
        "desecrated" | "scourge" | "mutated" | "冒涜" | "変異" => StatKind::Other,
        _ => return None,
    };
    Some((text.trim_end(), kind))
}

pub(super) fn is_augment_marker(line: &str) -> bool {
    let line = line.trim();
    modifier_text(line, StatKind::Explicit).1 == StatKind::Rune
        || line.strip_prefix('{').is_some_and(|header| {
            parse_annotation(header, StatKind::Explicit).kind == StatKind::Rune
        })
}

type Resolved<'a> = Option<(&'a StatEntry, Vec<Number>)>;
type Resolution<'a> = (Resolved<'a>, usize, Vec<&'a str>);

fn resolve<'a>(
    lines: &[(&str, StatKind)],
    item: &ParsedItem,
    catalog: &'a Catalog,
    kind: StatKind,
    inverse: bool,
) -> Resolution<'a> {
    let candidates: Vec<_> = (1..=lines.len())
        .map(|count| {
            let text = normalize(
                &lines[..count]
                    .iter()
                    .map(|(line, _)| *line)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            if inverse {
                flip_directions(&text, item.source_locale)
            } else {
                vec![text]
            }
        })
        .collect();
    if candidates.iter().all(Vec::is_empty) {
        return (None, 1, Vec::new());
    }
    let first = normalize(lines[0].0);
    let marked = locality_marker(&first).map(|(_, local)| local);
    let mut best = None;
    let mut best_score = (0, 0);
    let mut ambiguous = false;
    let mut tied = Vec::new();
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
        if marked.is_some_and(|marked| marked != local) {
            continue;
        }
        let priority = match (local, item.category.is_some(), marked) {
            (true, true, _) | (true, _, Some(true)) => 2,
            (false, _, _) => 1,
            (true, false, _) => 0,
        };
        let score = (count, priority);
        if count == 0 || count > lines.len() || score < best_score {
            continue;
        }
        let template = normalize(template);
        let template = without_locality_marker(&template).replace("+#", "#");
        if inverse && template.split('#').count() != 2 {
            continue;
        }
        if let Some(values) = candidates[count - 1]
            .iter()
            .find_map(|text| match_template(without_locality_marker(text), &template))
        {
            if score > best_score {
                best = Some((entry, values));
                best_score = score;
                ambiguous = false;
                tied.clear();
            } else if let Some((best, _)) = &best
                && best.stat_id != entry.stat_id
            {
                ambiguous = true;
                if !inverse && !local && count == 1 {
                    if tied.is_empty() {
                        tied.push(best.stat_id.as_str());
                    }
                    tied.push(entry.stat_id.as_str());
                }
            }
        }
    }
    if ambiguous || best.is_none() {
        (None, 1, tied)
    } else {
        (best, best_score.0, tied)
    }
}

fn flip_directions(text: &str, locale: Locale) -> Vec<String> {
    let pairs: &[(&str, &str)] = match locale {
        Locale::Ja => &[
            ("減少する", "増加する"),
            ("低下する", "増加する"),
            ("低下する", "上昇する"),
            ("遅く", "速く"),
            ("短く", "長く"),
            ("少なく", "多く"),
            ("低く", "高く"),
            ("減る", "増える"),
        ],
        Locale::En => &[
            ("reduced", "increased"),
            ("less", "more"),
            ("slower", "faster"),
            ("shorter", "longer"),
            ("fewer", "more"),
        ],
    };
    let mut candidates = Vec::new();
    let word_char = |ch: char| ch.is_alphanumeric() || ch == '_';
    for &(left, right) in pairs {
        for (from, to) in [(left, right), (right, left)] {
            for (start, _) in text.match_indices(from) {
                let (before, after) = (&text[..start], &text[start + from.len()..]);
                if locale == Locale::En
                    && (before.ends_with(word_char) || after.starts_with(word_char))
                {
                    continue;
                }
                candidates.push(format!("{before}{to}{after}"));
            }
        }
    }
    candidates
}

fn locality_marker(text: &str) -> Option<(&str, bool)> {
    [
        ("(local)", true),
        ("(ローカル)", true),
        ("(global)", false),
        ("(グローバル)", false),
    ]
    .into_iter()
    .find_map(|(suffix, local)| Some((text.strip_suffix(suffix)?.trim_end(), local)))
}

fn without_locality_marker(text: &str) -> &str {
    locality_marker(text).map_or(text, |(text, _)| text)
}

fn stat_locality(entry: &StatEntry, item: &ParsedItem) -> Option<bool> {
    let local_suffix = entry
        .template
        .en
        .trim_end()
        .to_ascii_lowercase()
        .ends_with("(local)")
        || entry.template.ja.trim_end().ends_with("(ローカル)");
    let stat = entry
        .stat_id
        .split_once(".stat_")
        .map_or("", |(_, stat)| stat);
    let (family, local_only) = match (item.game, stat) {
        (_, "210067635")
        | (
            GameVersion::Poe1,
            "2375316951" | "1940865751" | "709508406" | "3336890334" | "1037193709" | "2223678961",
        )
        | (GameVersion::Poe2, "518292764") => ("weapon", true),
        (_, "1509134228")
        | (
            GameVersion::Poe2,
            "1940865751" | "709508406" | "3336890334" | "1037193709" | "2223678961",
        ) => ("weapon", false),
        (_, "124859000" | "53045048" | "1062208444" | "3484657501" | "4052037485") => {
            ("armour", true)
        }
        (
            _,
            "4015621042" | "1999113824" | "3321629045" | "2451402625" | "3523867985" | "830161081"
            | "774059442",
        ) => ("armour", false),
        _ => ("", false),
    };
    let Some(category) = item.category.as_deref() else {
        return Some(local_suffix || local_only);
    };
    let is_category = |prefix: &str| {
        category == prefix
            || category
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.starts_with('.'))
    };
    let local = if !entry.local_categories.is_empty() {
        entry
            .local_categories
            .iter()
            .any(|local| is_category(local))
    } else if family.is_empty() {
        return Some(local_suffix);
    } else {
        is_category(family) && category != "armour.quiver"
    };
    (local || !(local_only || local_suffix)).then_some(local)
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
    Some((min.min(max), min.max(max), rest))
}

pub(super) fn take_decimal(text: &str) -> Option<(f64, &str)> {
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
    fn strips_mutated_tags_from_matching_text_in_both_widths() {
        for line in [
            "Grants a Skill (mutated) — Unscalable Value",
            "Grants a Skill — Unscalable Value（mutated）",
        ] {
            assert_eq!(
                modifier_text(line, StatKind::Explicit),
                ("Grants a Skill", StatKind::Other),
            );
        }
    }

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
