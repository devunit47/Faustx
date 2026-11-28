use serde::{Deserialize, Serialize};

use crate::{Catalog, GameVersion, LocalizedText};

/// Folds ASCII case, width variants, Japanese kana voicing and whitespace.
#[must_use]
pub fn normalize(text: &str) -> String {
    const HALF_WIDTH: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{ff01}'..='\u{ff5e}' => folded.push(
                char::from_u32(u32::from(ch) - 0xfee0)
                    .unwrap_or(ch)
                    .to_ascii_lowercase(),
            ),
            '\u{ff61}'..='\u{ff9d}' => {
                let offset = usize::from(ch as u16 - 0xff61);
                folded.push(HALF_WIDTH.chars().nth(offset).unwrap_or(ch));
            }
            '\u{ff9e}' | '\u{3099}' => apply_voicing(
                &mut folded,
                "ウカキクケコサシスセソタチツテトハヒフヘホワヲうかきくけこさしすせそたちつてとはひふへほ",
                "ヴガギグゲゴザジズゼゾダヂヅデドバビブベボヷヺゔがぎぐげござじずぜぞだぢづでどばびぶべぼ",
                '\u{3099}',
            ),
            '\u{ff9f}' | '\u{309a}' => apply_voicing(
                &mut folded,
                "ハヒフヘホはひふへほ",
                "パピプペポぱぴぷぺぽ",
                '\u{309a}',
            ),
            _ => folded.push(ch.to_ascii_lowercase()),
        }
    }
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn apply_voicing(text: &mut String, base: &str, voiced: &str, mark: char) {
    let replacement = text
        .chars()
        .next_back()
        .and_then(|last| base.chars().position(|ch| ch == last))
        .and_then(|index| voiced.chars().nth(index));
    if let Some(replacement) = replacement {
        if let Some((offset, _)) = text.char_indices().next_back() {
            text.truncate(offset);
        }
        text.push(replacement);
    } else {
        text.push(mark);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupKind {
    Item,
    Stat,
    Currency,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct LookupRequest {
    pub query: String,
    pub game: Option<GameVersion>,
    pub kind: Option<LookupKind>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LookupHit {
    pub id: String,
    pub game: GameVersion,
    pub kind: LookupKind,
    pub text: LocalizedText,
    pub score: u16,
}

#[derive(Debug)]
struct IndexedEntry {
    result: LookupHit,
    keys: Vec<String>,
}

/// Owns pre-normalized search keys and bilingual result labels.
#[derive(Debug)]
pub struct CrossLocaleIndex {
    entries: Vec<IndexedEntry>,
}

impl CrossLocaleIndex {
    #[must_use]
    pub fn new(catalog: &Catalog) -> Self {
        let items = catalog.items.iter().map(|item| {
            let base = item
                .base_type
                .iter()
                .flat_map(|base| [base.en.as_str(), base.ja.as_str()]);
            indexed(
                item.game,
                LookupKind::Item,
                &item.id,
                &item.name,
                item.aliases.iter().map(String::as_str).chain(base),
            )
        });
        let stats = catalog.stats.iter().map(|stat| {
            indexed(
                stat.game,
                LookupKind::Stat,
                &stat.stat_id,
                &stat.template,
                std::iter::empty(),
            )
        });
        let currencies = catalog.currencies.iter().map(|currency| {
            indexed(
                currency.game,
                LookupKind::Currency,
                &currency.id,
                &currency.name,
                currency
                    .aliases
                    .iter()
                    .map(String::as_str)
                    .chain([currency.id.as_str(), currency.metadata_id.as_str()]),
            )
        });
        Self {
            entries: items.chain(stats).chain(currencies).collect(),
        }
    }

    #[must_use]
    pub fn lookup(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.lookup_with_count(request).0
    }

    /// Returns the ranked results and the total number of matches before the display limit.
    #[must_use]
    pub fn lookup_with_count(&self, request: &LookupRequest) -> (Vec<LookupHit>, usize) {
        let query = normalize(&request.query);
        if query.is_empty() {
            return (Vec::new(), 0);
        }
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| request.game.is_none_or(|game| entry.result.game == game))
            .filter(|entry| request.kind.is_none_or(|kind| entry.result.kind == kind))
            .filter_map(|entry| {
                let score = entry.score(&query, &terms);
                (score > 0).then_some((score, &entry.result))
            })
            .collect();
        // Stable ordering preserves catalog order for equal scores.
        hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let total = hits.len();
        let results = hits
            .into_iter()
            .take(request.limit.unwrap_or(20))
            .map(|(score, result)| LookupHit {
                score,
                ..result.clone()
            })
            .collect();
        (results, total)
    }
}

fn indexed<'a>(
    game: GameVersion,
    kind: LookupKind,
    id: &str,
    text: &'a LocalizedText,
    keys: impl Iterator<Item = &'a str>,
) -> IndexedEntry {
    let mut keys: Vec<_> = [text.en.as_str(), text.ja.as_str()]
        .into_iter()
        .chain(keys)
        .map(normalize)
        .filter(|key| !key.is_empty())
        .collect();
    keys.sort_unstable();
    keys.dedup();
    IndexedEntry {
        result: LookupHit {
            game,
            kind,
            id: id.to_owned(),
            text: text.clone(),
            score: 0,
        },
        keys,
    }
}

impl IndexedEntry {
    fn score(&self, query: &str, terms: &[&str]) -> u16 {
        if self.keys.iter().any(|key| key == query) {
            100
        } else if self.keys.iter().any(|key| key.starts_with(query)) {
            80
        } else if self.keys.iter().any(|key| key.contains(query)) {
            60
        } else if terms.len() > 1
            && terms.iter().all(|term| {
                self.keys.iter().any(|key| {
                    if term.is_ascii() {
                        key.split_whitespace().any(|word| {
                            word.trim_start_matches(|ch: char| ch.is_ascii_punctuation())
                                .starts_with(term)
                        })
                    } else {
                        key.contains(term)
                    }
                })
            })
        {
            40
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bilingual_exact_prefix_substring_and_mixed_terms() {
        let catalog = Catalog::builtin_seed();
        let index = CrossLocaleIndex::new(&catalog);
        let mut request = LookupRequest {
            query: " ＨＥＡＤＨＵＮＴＥＲ　".to_owned(),
            kind: Some(LookupKind::Item),
            game: Some(GameVersion::Poe1),
            ..LookupRequest::default()
        };
        let hits = index.lookup(&request);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].text.ja, "ヘッドハンター");
        assert_eq!(hits[0].score, 100);
        for (query, score) in [
            ("ﾍｯﾄﾞﾊﾝﾀｰ", 100),
            ("head", 80),
            ("hunter", 60),
            ("head 革", 40),
        ] {
            request.query = query.to_owned();
            let hits = index.lookup(&request);
            assert_eq!(hits[0].text.en, "Headhunter");
            assert_eq!(hits[0].score, score);
        }
        request.kind = Some(LookupKind::Stat);
        assert!(index.lookup(&request).is_empty());
    }

    #[test]
    fn reports_total_matches_before_limiting_displayed_results() {
        let index = CrossLocaleIndex::new(&Catalog::builtin_seed());
        let mut request = LookupRequest {
            query: "orb".to_owned(),
            kind: Some(LookupKind::Currency),
            limit: Some(usize::MAX),
            ..LookupRequest::default()
        };
        let all = index.lookup(&request);
        assert!(all.len() > 1);
        request.limit = Some(1);
        let (results, count) = index.lookup_with_count(&request);
        assert_eq!(results, all[..1]);
        assert_eq!(count, all.len());
    }

    #[test]
    fn searches_stat_templates_and_currency_aliases() {
        let index = CrossLocaleIndex::new(&Catalog::builtin_seed());
        let mut request = LookupRequest {
            query: "maximum life".to_owned(),
            game: Some(GameVersion::Poe2),
            kind: Some(LookupKind::Stat),
            limit: Some(1),
        };
        assert_eq!(index.lookup(&request)[0].text.ja, "最大ライフ #");
        request.kind = Some(LookupKind::Currency);
        request.query = "div".to_owned();
        let hit = &index.lookup(&request)[0];
        assert_eq!(hit.id, "divine");
        assert_eq!(hit.text.ja, "神のオーブ");
        assert_eq!(serde_json::to_value(hit).unwrap()["kind"], "currency");
    }
}
