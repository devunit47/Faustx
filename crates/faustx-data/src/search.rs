use std::collections::{HashMap, hash_map::Entry};

use serde::{Deserialize, Serialize};

use crate::{Catalog, GameVersion, ItemKind, LocalizedText, TextRef};

/// Folds ASCII case, width variants, Japanese kana voicing and whitespace, and ignores ZWSP.
#[must_use]
pub fn normalize(text: &str) -> String {
    const HALF_WIDTH: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{200b}' => {}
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
    item: Option<IndexedItem>,
}

#[derive(Debug)]
struct IndexedItem {
    kind: ItemKind,
    category: String,
    has_discriminator: bool,
}

pub(crate) struct ItemLookupMetadata<'a> {
    pub(crate) game: GameVersion,
    pub(crate) kind: ItemKind,
    pub(crate) category: &'a str,
    pub(crate) name: TextRef<'a>,
    pub(crate) has_discriminator: bool,
}

/// Owns pre-normalized search keys and bilingual result labels.
#[derive(Debug)]
pub struct CrossLocaleIndex {
    entries: Vec<IndexedEntry>,
}

/// Ranked bilingual lookup shared by the editable and compiled catalog paths.
pub trait LookupIndex {
    fn lookup(&self, request: &LookupRequest) -> Vec<LookupHit>;
}

impl LookupIndex for CrossLocaleIndex {
    fn lookup(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.lookup(request)
    }
}

impl LookupIndex for crate::CompiledCatalog {
    fn lookup(&self, request: &LookupRequest) -> Vec<LookupHit> {
        self.lookup(request)
    }
}

impl CrossLocaleIndex {
    #[must_use]
    pub fn new(catalog: &Catalog) -> Self {
        let items = catalog.items.iter().map(|item| {
            let base = item
                .base_type
                .iter()
                .flat_map(|base| [base.en.as_str(), base.ja.as_str()]);
            let mut entry = indexed(
                item.game,
                LookupKind::Item,
                &item.id,
                &item.name,
                item.aliases.iter().map(String::as_str).chain(base),
            );
            entry.item = Some(IndexedItem {
                kind: item.kind,
                category: item.category.clone(),
                has_discriminator: item.discriminator.is_some(),
            });
            entry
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

    /// Returns ranked results and the deduplicated match count before the display limit.
    #[must_use]
    pub fn lookup_with_count(&self, request: &LookupRequest) -> (Vec<LookupHit>, usize) {
        let entries = self
            .entries
            .iter()
            .filter(|entry| request.game.is_none_or(|game| entry.result.game == game))
            .filter(|entry| request.kind.is_none_or(|kind| entry.result.kind == kind))
            .map(|entry| (entry, entry.keys.iter().map(String::as_str)));
        lookup_ranked(
            request,
            entries,
            |entry| {
                entry.item.as_ref().map(|item| ItemLookupMetadata {
                    game: entry.result.game,
                    kind: item.kind,
                    category: &item.category,
                    name: (&entry.result.text).into(),
                    has_discriminator: item.has_discriminator,
                })
            },
            |score, entry| LookupHit {
                score,
                ..entry.result.clone()
            },
        )
    }
}

pub(crate) fn lookup_ranked<'a, T, K>(
    request: &LookupRequest,
    entries: impl Iterator<Item = (T, K)>,
    item_metadata: impl Fn(&T) -> Option<ItemLookupMetadata<'a>>,
    hit: impl Fn(u16, T) -> LookupHit,
) -> (Vec<LookupHit>, usize)
where
    K: Iterator<Item = &'a str> + Clone,
{
    let query = normalize(&request.query);
    if query.is_empty() {
        return (Vec::new(), 0);
    }
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut groups = HashMap::new();
    let mut hits: Vec<(u16, T, _)> = Vec::new();
    for (entry, keys) in entries {
        let entry_score = score(&keys, &query, &terms);
        if entry_score == 0 {
            continue;
        }
        let mut priority = None;
        if let Some(item) = item_metadata(&entry) {
            let name = normalize(if item.name.en.is_empty() {
                item.name.ja
            } else {
                item.name.en
            });
            if !name.is_empty() {
                let root_category = item.category.split('.').next().unwrap_or(item.category);
                // A PoE2 sync can retain an untranslated row after a unique
                // becomes legacy. Prefer the bilingual hit in either language.
                let translated = !item.name.ja.is_empty();
                priority = Some((
                    item.game == GameVersion::Poe2 && item.kind == ItemKind::Unique && translated,
                    !item.has_discriminator,
                    translated,
                    item.category.contains('.'),
                    entry_score,
                ));
                match groups.entry((item.game, item.kind, root_category, name)) {
                    Entry::Vacant(group) => {
                        group.insert(hits.len());
                    }
                    Entry::Occupied(group) => {
                        let (group_score, representative, best_priority) = &mut hits[*group.get()];
                        // The best match score can come from a different variant than the display label.
                        *group_score = (*group_score).max(entry_score);
                        if priority > *best_priority {
                            *representative = entry;
                            *best_priority = priority;
                        }
                        continue;
                    }
                }
            }
        }
        hits.push((entry_score, entry, priority));
    }
    // Stable ordering preserves catalog order for equal scores.
    hits.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
    let total = hits.len();
    let results = hits
        .into_iter()
        .take(request.limit.unwrap_or(20))
        .map(|(score, entry, _)| hit(score, entry))
        .collect();
    (results, total)
}

fn indexed<'a>(
    game: GameVersion,
    kind: LookupKind,
    id: &str,
    text: &'a LocalizedText,
    keys: impl Iterator<Item = &'a str>,
) -> IndexedEntry {
    let keys = normalized_keys(text.into(), keys);
    IndexedEntry {
        result: LookupHit {
            game,
            kind,
            id: id.to_owned(),
            text: text.clone(),
            score: 0,
        },
        keys,
        item: None,
    }
}

pub(crate) fn normalized_keys<'a>(
    text: TextRef<'a>,
    extra: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut keys: Vec<_> = [text.en, text.ja]
        .into_iter()
        .chain(extra)
        .map(normalize)
        .filter(|key| !key.is_empty())
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn score<'a>(keys: &(impl Iterator<Item = &'a str> + Clone), query: &str, terms: &[&str]) -> u16 {
    if keys.clone().any(|key| key == query) {
        100
    } else if keys.clone().any(|key| key.starts_with(query)) {
        80
    } else if keys.clone().any(|key| key.contains(query)) {
        60
    } else if terms.len() > 1
        && terms.iter().all(|term| {
            keys.clone().any(|key| {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(id: &str, name: &str, base: &str) -> crate::ItemEntry {
        crate::ItemEntry {
            game: GameVersion::Poe1,
            id: id.into(),
            kind: ItemKind::Unique,
            category: "accessory.belt".into(),
            name: LocalizedText::new("", name),
            base_type: Some(LocalizedText::new("", base)),
            aliases: Vec::new(),
            discriminator: None,
            trade_type: None,
        }
    }

    fn lookup_both(catalog: &Catalog, request: &LookupRequest) -> (Vec<LookupHit>, usize) {
        let editable = CrossLocaleIndex::new(catalog).lookup_with_count(request);
        let compiled = crate::CompiledCatalog::from_catalog(catalog).unwrap();
        assert_eq!(compiled.lookup_with_count(request), editable);
        assert_eq!(compiled.to_catalog(), *catalog);
        editable
    }

    #[test]
    fn ignores_zero_width_spaces_when_normalizing_search_text() {
        for (text, expected) in [
            (
                "\u{200b}  Ｆｉｒｅ\u{200b}ｂａｌｌ\tＳｋｉｌｌ\u{200b}  ",
                "fireball skill",
            ),
            (
                "\u{200b}ﾌｧｲｱﾎ\u{200b}ﾞｰﾙ　シ\u{200b}\u{3099}ェム",
                "ファイアボール ジェム",
            ),
            ("\u{200b}\t", ""),
        ] {
            assert_eq!(normalize(text), expected);
        }
    }

    #[test]
    fn deduplicates_unique_base_variants_before_count_and_limit() {
        let catalog = Catalog {
            items: vec![
                unique("craghead-first", "Craghead", "Test Quiver"),
                unique("craghead-second", "ＣＲＡＧＨＥＡＤ", "Test Heavy Quiver"),
                unique("craghead-third", "Craghead", "Test Light Quiver"),
                unique("steelworm-first", "Steelworm", "Test Broad Quiver"),
                unique("steelworm-second", "Steelworm", "Test Drillneck Quiver"),
                unique("third-unique", "Another Unique", "Test Belt"),
            ],
            ..Catalog::default()
        };
        let mut request = LookupRequest {
            query: "test".into(),
            game: Some(GameVersion::Poe1),
            kind: Some(LookupKind::Item),
            limit: Some(2),
        };
        let (hits, count) = lookup_both(&catalog, &request);
        assert_eq!(count, 3);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "craghead-first");
        assert_eq!(hits[1].id, "steelworm-first");
        request.limit = Some(0);
        assert_eq!(lookup_both(&catalog, &request), (Vec::new(), 3));
    }

    #[test]
    fn prefers_current_item_and_keeps_the_best_score_and_first_group_position() {
        let mut legacy = unique("legacy", "Steelworm", "Quiver");
        legacy.discriminator = Some("legacy".into());
        legacy.name.ja = "旧スチールワーム".into();
        let mut current = unique("current", "Steelworm", "New Quiver");
        current.category = "accessory".into();
        let catalog = Catalog {
            items: vec![legacy, unique("other", "Another Unique", "Quiver"), current],
            ..Catalog::default()
        };
        let mut request = LookupRequest {
            query: "quiver".into(),
            ..LookupRequest::default()
        };
        let (hits, count) = lookup_both(&catalog, &request);
        assert_eq!(count, 2);
        assert_eq!(hits[0].id, "current");
        assert_eq!(hits[0].text, LocalizedText::new("", "Steelworm"));
        assert_eq!(hits[0].score, 100);
        assert_eq!(hits[1].id, "other");

        request.query = "旧スチールワーム".into();
        let (hits, count) = lookup_both(&catalog, &request);
        assert_eq!(count, 1);
        assert_eq!(hits[0].id, "legacy");
    }

    #[test]
    fn poe2_translated_unique_survives_an_untranslated_pre_legacy_row() {
        let mut old = unique("old", "Irongrasp", "Vagabond Armour");
        old.game = GameVersion::Poe2;
        old.category = "armour".into();
        let mut legacy = old.clone();
        legacy.id = "legacy".into();
        legacy.discriminator = Some("legacy".into());
        legacy.name.ja = "アイアングラスプ".into();
        let mut catalog = Catalog {
            items: vec![old, legacy],
            ..Catalog::default()
        };
        let request = LookupRequest {
            query: "Irongrasp".into(),
            ..LookupRequest::default()
        };
        for _ in 0..2 {
            let (hits, count) = lookup_both(&catalog, &request);
            assert_eq!(count, 1);
            assert_eq!(hits[0].id, "legacy");
            assert_eq!(hits[0].text.ja, "アイアングラスプ");
            catalog.items.reverse();
        }
        catalog.items[0].name.ja = "アイアングラスプ".into();
        assert_eq!(lookup_both(&catalog, &request).0[0].id, "old");
    }

    #[test]
    fn prefers_translation_then_subcategory_then_entry_score() {
        let untranslated = unique("untranslated", "Test Unique", "Belt");
        let mut parent = unique("parent", "Test Unique", "Belt");
        parent.name.ja = "翻訳あり".into();
        parent.category = "accessory".into();
        let mut child = unique("child", "Test Unique", "New Belt");
        child.name.ja = "翻訳あり".into();
        let mut better_score = child.clone();
        better_score.id = "better-score".into();
        better_score.base_type = Some(LocalizedText::new("", "Belt"));
        let mut catalog = Catalog::default();
        let request = LookupRequest {
            query: "belt".into(),
            ..LookupRequest::default()
        };
        for entry in [untranslated, parent, child, better_score] {
            let expected_id = entry.id.clone();
            catalog.items.push(entry);
            let (hits, count) = lookup_both(&catalog, &request);
            assert_eq!(count, 1);
            assert_eq!(hits[0].id, expected_id);
            assert_eq!(hits[0].score, 100);
        }
    }

    #[test]
    fn keeps_distinct_keys_and_does_not_merge_empty_names() {
        let original = unique("original", "Same Name", "Search Alias");
        let distinct_kind = crate::ItemEntry {
            id: "distinct-kind".into(),
            kind: ItemKind::BaseType,
            ..original.clone()
        };
        let distinct_category = crate::ItemEntry {
            id: "distinct-category".into(),
            category: "weapon.bow".into(),
            ..original.clone()
        };
        let distinct_game = crate::ItemEntry {
            id: "distinct-game".into(),
            game: GameVersion::Poe2,
            ..original.clone()
        };
        let blighted = crate::ItemEntry {
            kind: ItemKind::Map,
            category: "map".into(),
            trade_type: Some("100".into()),
            ..unique("blighted", "Blighted Map (Strand)", "Search Alias")
        };
        let ravaged = crate::ItemEntry {
            id: "ravaged".into(),
            name: LocalizedText::new("", "Blight-ravaged Map (Strand)"),
            trade_type: Some("101".into()),
            ..blighted.clone()
        };
        let mut ja_only = unique("ja-only", "", "Search Alias");
        ja_only.name.ja = "ベルト".into();
        let mut ja_only_duplicate = ja_only.clone();
        ja_only_duplicate.id = "ja-only-duplicate".into();
        ja_only_duplicate.name.ja = "ﾍﾞﾙﾄ".into();
        let mut blank_en = ja_only.clone();
        blank_en.id = "blank-en".into();
        blank_en.name.en = " ".into();
        let catalog = Catalog {
            items: vec![
                original,
                distinct_kind,
                distinct_category,
                distinct_game,
                blighted,
                ravaged,
                unique("empty", "", "Search Alias"),
                unique("whitespace", " ", "Search Alias"),
                ja_only,
                ja_only_duplicate,
                blank_en,
            ],
            ..Catalog::default()
        };
        let (hits, count) = lookup_both(
            &catalog,
            &LookupRequest {
                query: "search alias".into(),
                ..LookupRequest::default()
            },
        );
        assert_eq!(count, 10);
        assert_eq!(
            hits.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>(),
            [
                "original",
                "distinct-kind",
                "distinct-category",
                "distinct-game",
                "blighted",
                "ravaged",
                "empty",
                "whitespace",
                "ja-only",
                "blank-en",
            ]
        );
    }

    #[test]
    fn preserves_duplicate_stat_and_currency_hits() {
        let mut catalog = Catalog::builtin_seed();
        catalog.stats.push(catalog.stats[0].clone());
        catalog.currencies.push(catalog.currencies[0].clone());
        for (kind, query, id, game) in [
            (
                LookupKind::Stat,
                &catalog.stats[0].template.en,
                &catalog.stats[0].stat_id,
                catalog.stats[0].game,
            ),
            (
                LookupKind::Currency,
                &catalog.currencies[0].name.en,
                &catalog.currencies[0].id,
                catalog.currencies[0].game,
            ),
        ] {
            let (hits, count) = lookup_both(
                &catalog,
                &LookupRequest {
                    query: query.clone(),
                    game: Some(game),
                    kind: Some(kind),
                    limit: Some(usize::MAX),
                },
            );
            assert_eq!(count, hits.len());
            assert_eq!(hits.iter().filter(|hit| &hit.id == id).count(), 2);
        }
    }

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
        assert_eq!(index.lookup(&request), []);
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
