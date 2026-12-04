use std::borrow::Cow;

use faustx_data::{CatalogView, StatRef, normalize};

use crate::model::{AffixKind, GameVersion, Locale, ParsedItem, ParsedModifier, StatKind};
use crate::parser::ClipboardLine;

#[derive(Clone, Debug, Default)]
struct Annotation {
    kind: StatKind,
    tier: Option<u32>,
    affix: Option<String>,
    affix_kind: Option<AffixKind>,
    rare_only: bool,
    quality_effect_percent: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
struct Number {
    value: f64,
    roll: Option<(f64, f64)>,
}

pub(super) struct ModifierMatcher<'a> {
    stats: Vec<PreparedStat<'a>>,
    max_lines: usize,
}

struct PreparedStat<'a> {
    entry: StatRef<'a>,
    template: String,
    lines: usize,
    placeholders: usize,
}

impl<'a> ModifierMatcher<'a> {
    pub(super) fn new(item: &ParsedItem, catalog: &'a dyn CatalogView) -> Self {
        let mut max_lines = 1;
        let stats = catalog
            .stats()
            .filter(|entry| entry.game == item.game && entry.kind != StatKind::Pseudo)
            .filter_map(|entry| {
                let raw = entry.template.get(item.source_locale);
                let lines = raw.lines().count();
                let normalized = normalize(&without_display_placeholders(raw));
                let template = without_locality_marker(&normalized);
                if template.is_empty() {
                    return None;
                }
                let placeholders = template.bytes().filter(|&byte| byte == b'#').count();
                let template = if template.contains("+#") {
                    template.replace("+#", "#")
                } else if template.len() == normalized.len() {
                    normalized
                } else {
                    template.to_owned()
                };
                max_lines = max_lines.max(lines);
                Some(PreparedStat {
                    entry,
                    template,
                    lines,
                    placeholders,
                })
            })
            .collect();
        Self { stats, max_lines }
    }
}

pub(super) fn parse_modifiers(
    lines: &[&ClipboardLine<'_>],
    item: &ParsedItem,
    matcher: &ModifierMatcher<'_>,
    default_kind: StatKind,
) -> (Vec<ParsedModifier>, u32) {
    let mut modifiers = Vec::new();
    let mut affix_count = 0;
    let mut has_annotation = false;
    let mut counted_annotation = false;
    let count_affixes = item.is_poe1_map();
    let mut annotation = Annotation {
        kind: default_kind,
        ..Annotation::default()
    };
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        if let Some(inner) = annotation_text(line.clean) {
            annotation = parse_annotation(inner, default_kind);
            has_annotation = true;
            counted_annotation = false;
            index += 1;
            continue;
        }
        let mut kind = None;
        let mut joined = String::new();
        let mut candidates = Vec::new();
        for line in lines[index..].iter().take(matcher.max_lines) {
            if line.clean.starts_with('{') {
                break;
            }
            let cleaned = without_display_placeholders(line.clean);
            let (text, line_kind) = modifier_text(cleaned.trim_end(), annotation.kind);
            if kind.is_some_and(|previous| previous != line_kind) {
                break;
            }
            kind = Some(line_kind);
            if !joined.is_empty() {
                joined.push(' ');
            }
            joined.push_str(text);
            candidates.push(normalize(&joined));
        }
        let Some(kind) = kind else {
            index += 1;
            continue;
        };
        if count_affixes
            && matches!(kind, StatKind::Explicit | StatKind::Fractured)
            && !counted_annotation
        {
            affix_count += 1;
            counted_annotation = has_annotation;
        }
        let mut resolved = resolve_group(&candidates, item, matcher, kind);
        let consumed = resolved.as_ref().map_or(1, |result| result.lines);
        let numbers = resolved.as_mut().map_or_else(
            || extract_numbers(&candidates[0]),
            |result| std::mem::take(&mut result.numbers),
        );
        let (roll_min, roll_max) = numbers
            .iter()
            .find_map(|number| number.roll)
            .map_or((None, None), |(min, max)| (Some(min), Some(max)));
        modifiers.push(ParsedModifier {
            raw_text: lines[index..index + consumed]
                .iter()
                .map(|line| without_unscalable_suffix(line.original))
                .collect::<Vec<_>>()
                .join("\n"),
            kind,
            values: numbers.iter().map(|number| number.value).collect(),
            negated: resolved.as_ref().is_some_and(|result| result.negated),
            tier: annotation.tier,
            affix: annotation.affix.clone(),
            affix_kind: annotation.affix_kind,
            rare_only: annotation.rare_only,
            quality_effect_percent: annotation.quality_effect_percent,
            roll_ranges: if roll_min.is_some() {
                numbers.iter().map(|number| number.roll).collect()
            } else {
                Vec::new()
            },
            roll_min,
            roll_max,
            stat_id: resolved
                .as_ref()
                .filter(|result| result.ids.len() == 1)
                .map(|result| result.entry.stat_id.to_owned()),
            matched_template: resolved
                .as_ref()
                .map(|result| result.entry.template.to_owned()),
            is_local: resolved.as_ref().is_some_and(|result| result.local),
            ambiguous_stat_ids: resolved
                .filter(|result| result.ids.len() > 1)
                .map_or_else(Vec::new, |result| {
                    result.ids.into_iter().map(str::to_owned).collect()
                }),
        });
        index += consumed;
    }
    (modifiers, affix_count)
}

fn resolve_group<'a>(
    candidates: &[String],
    item: &ParsedItem,
    matcher: &ModifierMatcher<'a>,
    kind: StatKind,
) -> Option<Resolution<'a>> {
    let marked = locality_marker(&candidates[0]).map(|(_, local)| local);
    let direct = candidates
        .iter()
        .map(|text| vec![without_locality_marker(text)])
        .collect::<Vec<_>>();
    resolve(&direct, item, matcher, kind, marked, MatchMode::Direct)
        .or_else(|| {
            let flipped: Vec<_> = candidates
                .iter()
                .map(|text| flip_directions(text, item.source_locale))
                .collect();
            let inverse = flipped
                .iter()
                .map(|texts| {
                    texts
                        .iter()
                        .map(|text| without_locality_marker(text))
                        .collect()
                })
                .collect::<Vec<_>>();
            resolve(&inverse, item, matcher, kind, marked, MatchMode::Inverse)
        })
        .or_else(|| {
            resolve(
                &direct,
                item,
                matcher,
                kind,
                marked,
                MatchMode::GuaranteedChance,
            )
        })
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
    let affix_parts = [
        ('"', '"'),
        ('「', '」'),
        ('“', '”'),
        ('『', '』'),
        ('＂', '＂'),
    ]
    .into_iter()
    .find_map(|(open, close)| {
        let (_, rest) = text.split_once(open)?;
        rest.split_once(close)
    });
    let header = lower
        .split(['"', '「', '“', '『'])
        .next()
        .unwrap_or_default();
    let contains = |labels: &[&str]| labels.iter().any(|label| header.contains(label));
    let is_rare_only = |text: &str| text.contains("rare-only") || text.contains("レアのみ");
    let rare_only = is_rare_only(header)
        || affix_parts.is_some_and(|(_, tail)| is_rare_only(&tail.to_ascii_lowercase()));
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
        kind: kind_marker(header).unwrap_or(if rare_only {
            StatKind::Explicit
        } else {
            default_kind
        }),
        tier,
        affix: affix_parts.map(|(name, _)| name.to_owned()),
        affix_kind,
        rare_only,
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

fn without_display_placeholders(text: &str) -> Cow<'_, str> {
    let mut cleaned = String::new();
    let mut copied_through = 0;
    for (start, open) in text.match_indices(['(', '（']) {
        let close = if open == "(" { ')' } else { '）' };
        let content = text[start + open.len()..].trim_start();
        let after_ellipsis = content
            .strip_prefix("...")
            .or_else(|| content.strip_prefix('…'))
            .unwrap_or(content);
        if let Some(rest) = after_ellipsis.trim_start().strip_prefix(close) {
            cleaned.push_str(&text[copied_through..start]);
            copied_through = text.len() - rest.len();
        }
    }
    if copied_through == 0 {
        Cow::Borrowed(text)
    } else {
        cleaned.push_str(&text[copied_through..]);
        Cow::Owned(cleaned)
    }
}

pub(super) fn modifier_text(mut line: &str, default: StatKind) -> (&str, StatKind) {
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

pub(super) fn annotation_text(line: &str) -> Option<&str> {
    line.strip_prefix('{')?.strip_suffix('}')
}

pub(super) fn has_modifier_marker(line: &str) -> bool {
    annotation_text(line).is_some()
        || trailing_tag(without_unscalable_suffix(
            without_display_placeholders(line).trim_end(),
        ))
        .is_some()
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
    let cleaned = without_display_placeholders(line);
    let line = cleaned.trim();
    modifier_text(line, StatKind::Explicit).1 == StatKind::Rune
        || line.strip_prefix('{').is_some_and(|header| {
            parse_annotation(header, StatKind::Explicit).kind == StatKind::Rune
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchMode {
    Direct,
    Inverse,
    GuaranteedChance,
}

struct Resolution<'a> {
    entry: StatRef<'a>,
    ids: Vec<&'a str>,
    numbers: Vec<Number>,
    lines: usize,
    local: bool,
    negated: bool,
}

fn resolve<'a>(
    candidates: &[Vec<&str>],
    item: &ParsedItem,
    matcher: &ModifierMatcher<'a>,
    kind: StatKind,
    marked: Option<bool>,
    mode: MatchMode,
) -> Option<Resolution<'a>> {
    if candidates.iter().all(Vec::is_empty) {
        return None;
    }
    let mut best: Option<Resolution<'_>> = None;
    let mut best_score = (0, 0);
    for stat in &matcher.stats {
        if stat.entry.kind != kind
            || stat.lines < best_score.0
            || stat.lines > candidates.len()
            || (mode != MatchMode::Direct && stat.placeholders != 1)
        {
            continue;
        }
        let Some(values) = candidates[stat.lines - 1].iter().find_map(|text| {
            if mode == MatchMode::GuaranteedChance {
                match_guaranteed_chance(text, &stat.template, item.source_locale)
            } else {
                match_template(text, &stat.template)
            }
        }) else {
            continue;
        };
        let Some(local) = stat_locality(stat.entry, item) else {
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
        let score = (stat.lines, priority);
        if score < best_score {
            continue;
        }
        let id = stat.entry.stat_id;
        if score > best_score {
            best = Some(Resolution {
                entry: stat.entry,
                ids: vec![id],
                numbers: values,
                lines: stat.lines,
                local,
                negated: mode == MatchMode::Inverse,
            });
            best_score = score;
        } else if let Some(best) = &mut best {
            best.ids.push(id);
            if stat.entry.stat_id < best.entry.stat_id {
                best.entry = stat.entry;
                best.numbers = values;
            }
        }
    }
    if let Some(best) = &mut best {
        best.ids.sort_unstable();
        best.ids.dedup();
    }
    best
}

// Some guaranteed effects omit the 100% chance from the clipboard text.
fn match_guaranteed_chance(text: &str, template: &str, locale: Locale) -> Option<Vec<Number>> {
    let matches = match locale {
        Locale::Ja => {
            let (before, after) = template.split_once("#%の確率で")?;
            text.strip_prefix(before) == Some(after)
        }
        Locale::En => text == template.strip_prefix("#% chance to ")?,
    };
    matches.then(|| {
        vec![Number {
            value: 100.0,
            roll: None,
        }]
    })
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

fn stat_locality(entry: StatRef<'_>, item: &ParsedItem) -> Option<bool> {
    let stat = entry
        .stat_id
        .split_once(".stat_")
        .map_or("", |(_, stat)| stat);
    if matches!(stat, "2481353198" | "4253454700") {
        return Some(matches!(
            item.category.as_deref(),
            Some("armour" | "armour.shield" | "armour.buckler")
        ));
    }
    let local_suffix = entry
        .template
        .en
        .trim_end()
        .to_ascii_lowercase()
        .ends_with("(local)")
        || entry.template.ja.trim_end().ends_with("(ローカル)");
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
        entry.local_categories.iter().any(&is_category)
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

pub(super) fn after_number(text: &str) -> Option<&str> {
    take_number(text).map(|(_, remainder)| remainder)
}

/// Splits off the leading decimal as written and returns the text after its optional roll range.
#[must_use]
pub fn split_modifier_number(text: &str) -> Option<(&str, &str)> {
    let (_, remainder) = take_decimal(text)?;
    let number = &text[..text.len() - remainder.len()];
    let tail = parse_range(remainder).map_or(remainder, |(_, _, tail)| tail);
    Some((number, tail))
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
    fn shield_block_stats_are_local_only_on_shield_categories() {
        use faustx_data::{Catalog, LocalizedText, StatEntry};

        for game in [GameVersion::Poe1, GameVersion::Poe2] {
            let catalog = Catalog {
                stats: [
                    (
                        "2481353198",
                        "ブロック率が#%増加する",
                        "#% increased Chance to Block",
                    ),
                    ("4253454700", "ブロック率 +#%", "+#% Chance to Block"),
                ]
                .map(|(id, ja, en)| StatEntry {
                    game,
                    stat_id: format!("explicit.stat_{id}"),
                    kind: StatKind::Explicit,
                    template: LocalizedText::new(ja, en),
                    local_categories: Vec::new(),
                })
                .into(),
                ..Catalog::default()
            };
            for (en, ja, local) in [
                ("Shields", "盾", true),
                ("Bucklers", "バックラー", true),
                ("Rings", "指輪", false),
                ("Amulets", "アミュレット", false),
                ("Jewels", "ジュエル", false),
                ("Wands", "ワンド", false),
            ] {
                for text in [
                    format!(
                        "Item Class: {en}\nRarity: Rare\nStorm Guard\nBase\n--------\n10% increased Chance to Block\n+5% Chance to Block"
                    ),
                    format!(
                        "アイテムクラス: {ja}\nレアリティ: レア\n嵐の守護\nベース\n--------\nブロック率が10%増加する\nブロック率 +5%"
                    ),
                ] {
                    let parsed = crate::parse_item_text(&text, &catalog, Some(game)).unwrap();
                    assert_eq!(parsed.modifiers.len(), 2, "{text}");
                    for (modifier, entry) in parsed.modifiers.iter().zip(&catalog.stats) {
                        assert_eq!(modifier.stat_id.as_deref(), Some(entry.stat_id.as_str()));
                        assert_eq!(modifier.is_local, local, "{text}");
                    }
                }
            }
        }
    }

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
