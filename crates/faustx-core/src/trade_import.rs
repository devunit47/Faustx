use std::io::Read;

use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use faustx_data::{CatalogView, normalize};
use flate2::bufread::GzDecoder;
use serde_json::{Value, json};

use crate::{
    CorruptedFilter, EquipmentFilters, FracturedFilter, GameVersion, ListedWithin, Locale,
    RangeFilter, TradeQuery, TradeStatus, trade_category_names,
};

pub const IMPORTED_FOLDER_TITLE: &str = "取込 / Imported";

#[derive(Debug, PartialEq)]
pub struct ImportedTrade {
    pub league: Option<String>,
    pub title: String,
    pub query: TradeQuery,
}

const INVALID_URL: &str = "公式 Trade URL を貼り付けてください / Paste an official Trade URL.";
const MISSING_QUERY: &str = "検索 ID だけでは条件を取得できません。公式サイトで検索条件を開き、表示された URL をそのままコピーするか、検索 JSON を貼り付けてください / A search ID alone has no criteria. Open the search filters on the official site and copy the URL as shown, or paste search JSON.";
const INVALID_JSON: &str = "公式検索 JSON が無効です / Invalid official search JSON.";
const INPUT_TOO_LARGE: &str = "検索 JSON が 1 MiB を超えています / Search JSON exceeds 1 MiB.";
const EMPTY_INPUT: &str = "入力が空です / The input is empty.";
const SAVED_TRADES_JSON: &str = "保存トレードの JSON です。「バックアップを取込」を使用してください / This is a saved trades JSON. Use Merge Backup instead.";
const EMPTY_QUERY: &str = "検索条件が空のため取り込めません。公式サイトで条件を設定した URL または検索 JSON をコピーしてください / Cannot import an empty search. Copy a URL or search JSON with at least one filter.";
const QUERY_KEYS: [&str; 7] = [
    "name", "type", "term", "status", "stats", "filters", "category",
];
const MAX_COMPRESSED_SEGMENT_BYTES: usize = 2 * 1024 * 1024;
const MAX_INFLATED_QUERY_BYTES: usize = 1024 * 1024;
const MAX_ENCODED_QUERY_BYTES: usize = MAX_INFLATED_QUERY_BYTES * 3;
const QUERY_BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

enum UrlQuery<'a> {
    Parameter(&'a str),
    Compressed(&'a str),
}

/// Parses official search criteria without requesting any web pages.
/// A bare JSON body uses the fallback game when it has no game or realm.
///
/// # Errors
/// Returns a bilingual error for unsupported URLs or invalid search JSON.
pub fn parse_trade_import(
    input: &str,
    fallback_game: GameVersion,
    locale: Locale,
    catalog: &dyn CatalogView,
) -> Result<ImportedTrade, &'static str> {
    let input = input
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .trim_end();
    if input.is_empty() {
        return Err(EMPTY_INPUT);
    }
    let (game, league, text) = if input.contains("://") && !input.starts_with(['{', '[']) {
        let (game, league, text) = parse_url(input)?;
        (Some(game), Some(league), text)
    } else {
        if input.len() > MAX_INFLATED_QUERY_BYTES {
            return Err(INPUT_TOO_LARGE);
        }
        (None, None, input.to_owned())
    };
    let mut payload: Value = serde_json::from_str(&text).map_err(|_| INVALID_JSON)?;
    let Some(root) = payload.as_object() else {
        return Err(INVALID_JSON);
    };
    if root.get("sort").is_some_and(|sort| !sort.is_object()) {
        return Err(INVALID_JSON);
    }
    if root.contains_key("schema_version") && root.contains_key("folders") {
        return Err(SAVED_TRADES_JSON);
    }
    if payload.get("query").is_none() {
        if root.is_empty() {
            return Err(EMPTY_QUERY);
        }
        if !QUERY_KEYS.iter().any(|key| root.contains_key(*key)) {
            return Err(INVALID_JSON);
        }
        payload = json!({"query": payload, "sort": {"price": "asc"}});
    }
    let query = &payload["query"];
    if !valid_query_shape(query) {
        return Err(INVALID_JSON);
    }
    if !has_meaningful_criteria(query) {
        return Err(EMPTY_QUERY);
    }
    let game = game
        .or_else(|| {
            [
                payload.get("game"),
                payload.get("realm"),
                query.get("game"),
                query.get("realm"),
            ]
            .into_iter()
            .flatten()
            .find_map(|value| match value.as_str()? {
                "poe1" | "pc" => Some(GameVersion::Poe1),
                "poe2" => Some(GameVersion::Poe2),
                _ => None,
            })
        })
        .unwrap_or(fallback_game);
    let league = league.or_else(|| {
        payload
            .get("league")
            .or_else(|| query.get("league"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    });
    let title = initial_title(query, game, locale, catalog);
    Ok(ImportedTrade {
        league,
        title,
        query: TradeQuery {
            game,
            raw_official_payload: Some(payload),
            item_identity: None,
            category: None,
            rarity: None,
            status: TradeStatus::default(),
            listed_within: ListedWithin::default(),
            corrupted: CorruptedFilter::default(),
            fractured: FracturedFilter::default(),
            min_item_level: None,
            min_gem_level: None,
            min_quality: None,
            min_memory_strands: None,
            min_empty_prefixes: None,
            min_empty_suffixes: None,
            equipment: EquipmentFilters::default(),
            price_currency: None,
            price_range: RangeFilter::default(),
            influences: Vec::new(),
            stats: Vec::new(),
            base_type: None,
            name: None,
        },
    })
}

fn valid_query_shape(query: &Value) -> bool {
    query.is_object()
        && ["status", "filters"]
            .into_iter()
            .all(|key| query.get(key).is_none_or(Value::is_object))
        && ["name", "type"].into_iter().all(|key| {
            query
                .get(key)
                .is_none_or(|value| value.is_string() || value.is_object())
        })
        && query.get("term").is_none_or(Value::is_string)
        && query.get("stats").is_none_or(|stats| {
            stats
                .as_array()
                .is_some_and(|groups| groups.iter().all(Value::is_object))
        })
}

fn has_meaningful_criteria(query: &Value) -> bool {
    ["name", "type", "term", "category"]
        .into_iter()
        .any(|key| selector(&query[key]).is_some())
        || query["stats"].as_array().is_some_and(|groups| {
            groups.iter().any(|group| {
                !disabled(group)
                    && group["filters"].as_array().is_some_and(|filters| {
                        filters.iter().any(|filter| {
                            !disabled(filter)
                                && filter["id"]
                                    .as_str()
                                    .is_some_and(|id| !id.trim().is_empty())
                        })
                    })
            })
        })
        || has_filter_value(&query["filters"])
}

fn disabled(value: &Value) -> bool {
    value["disabled"].as_bool() == Some(true)
}

fn has_filter_value(value: &Value) -> bool {
    !disabled(value)
        && value.as_object().is_some_and(|fields| {
            fields.iter().any(|(key, value)| match key.as_str() {
                "min" | "max" => value.is_number(),
                "option" | "input" => {
                    value.is_number() || value.is_boolean() || selector(value).is_some()
                }
                _ => has_filter_value(value),
            })
        })
}

/// Recognizes a standalone official search URL and reports whether it includes search criteria.
#[must_use]
pub fn official_trade_url_has_query(input: &str) -> Option<bool> {
    let input = input.trim().trim_start_matches('\u{feff}').trim_start();
    if input.contains(char::is_whitespace) {
        return None;
    }
    url_parts(input).ok().map(|(_, _, query)| query.is_some())
}

fn parse_url(input: &str) -> Result<(GameVersion, String, String), &'static str> {
    let (game, league, query) = url_parts(input)?;
    let text = match query.ok_or(MISSING_QUERY)? {
        UrlQuery::Parameter(query) => {
            if query.len() > MAX_ENCODED_QUERY_BYTES {
                return Err(INPUT_TOO_LARGE);
            }
            let decoded = decode_part(query, true).ok_or(INVALID_JSON)?;
            if decoded.len() > MAX_INFLATED_QUERY_BYTES {
                return Err(INPUT_TOO_LARGE);
            }
            Some(decoded)
        }
        UrlQuery::Compressed(segment) => decode_compressed_query(segment),
    }
    .ok_or(INVALID_JSON)?;
    Ok((game, league, text))
}

fn url_parts(input: &str) -> Result<(GameVersion, String, Option<UrlQuery<'_>>), &'static str> {
    let path = input
        .strip_prefix("https://www.pathofexile.com/")
        .or_else(|| input.strip_prefix("https://jp.pathofexile.com/"))
        .ok_or(INVALID_URL)?;
    let path = path.split('#').next().ok_or(INVALID_URL)?;
    let (path, params) = path.split_once('?').unwrap_or((path, ""));
    let (game, rest) = if let Some(rest) = path.strip_prefix("trade/search/") {
        (GameVersion::Poe1, rest)
    } else if let Some(rest) = path.strip_prefix("trade2/search/") {
        (
            GameVersion::Poe2,
            rest.strip_prefix("poe2/").unwrap_or(rest),
        )
    } else {
        return Err(INVALID_URL);
    };
    let (league, search_id) = rest.split_once('/').unwrap_or((rest, ""));
    let league = decode_part(league, false)
        .filter(|name| !name.trim().is_empty())
        .ok_or(INVALID_URL)?;
    let search_id = search_id.trim_end_matches('/');
    let compressed = search_id.starts_with("H4sI");
    // Standard base64 may include a literal slash inside the compressed query.
    if !compressed && search_id.contains('/') {
        return Err(INVALID_URL);
    }
    let q = params
        .split('&')
        .find_map(|param| param.strip_prefix("q="))
        .map(UrlQuery::Parameter)
        .or_else(|| compressed.then_some(UrlQuery::Compressed(search_id)));
    Ok((game, league, q))
}

fn decode_compressed_query(segment: &str) -> Option<String> {
    if segment.len() > MAX_COMPRESSED_SEGMENT_BYTES {
        return None;
    }
    let mut encoded = decode_part(segment, false)?.into_bytes();
    for byte in &mut encoded {
        *byte = match *byte {
            b'+' => b'-',
            b'/' => b'_',
            other => other,
        };
    }
    let compressed = QUERY_BASE64.decode(encoded).ok()?;
    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut output = Vec::new();
    decoder
        .by_ref()
        .take(MAX_INFLATED_QUERY_BYTES as u64 + 1)
        .read_to_end(&mut output)
        .ok()?;
    if output.len() > MAX_INFLATED_QUERY_BYTES || !decoder.into_inner().is_empty() {
        return None;
    }
    String::from_utf8(output).ok()
}

fn decode_part(text: &str, form_encoded: bool) -> Option<String> {
    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        let byte = match byte {
            b'%' => hex_digit(bytes.next()?)? * 16 + hex_digit(bytes.next()?)?,
            b'+' if form_encoded => b' ',
            _ => byte,
        };
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn selector(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value.get("option")?.as_str())
        .filter(|text| !text.trim().is_empty())
}

fn initial_title(
    query: &Value,
    game: GameVersion,
    locale: Locale,
    catalog: &dyn CatalogView,
) -> String {
    if let Some(text) = selector(&query["name"]).or_else(|| selector(&query["type"])) {
        let key = normalize(text);
        return catalog
            .items()
            .filter(|entry| entry.game == game)
            .map(|entry| entry.name)
            .chain(
                catalog
                    .currencies()
                    .filter(|entry| entry.game == game)
                    .map(|entry| entry.name),
            )
            .find(|name| normalize(name.en) == key || normalize(name.ja) == key)
            .map(|name| match locale {
                Locale::Ja => name.ja,
                Locale::En => name.en,
            })
            .filter(|name| !name.trim().is_empty())
            .map_or_else(|| text.to_owned(), str::to_owned);
    }
    let category = selector(&query["filters"]["type_filters"]["filters"]["category"])
        .or_else(|| selector(&query["category"]));
    if let Some(category) = category {
        return trade_category_names(game, category)
            .map_or(category, |(ja, en)| match locale {
                Locale::Ja => ja,
                Locale::En => en,
            })
            .to_owned();
    }
    match locale {
        Locale::Ja => "取込トレード",
        Locale::En => "Imported trade",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use faustx_data::Catalog;
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    use super::*;
    use crate::query::official_trade_query_url;

    const COVENS_SEGMENT: &str = "H4sIAAAAAAAACo2QSwrDMAxE7zJrU-jWVynFOLZMDf5hyaUh-O4lSTeFLrrSwBuekDawWBkMvaE2ibVAg8mNbpdEmOrgDH3bIGsjaNjioRBiEuoniB4ajWn4ejmHkSo2GUqUqeypE0cWWxxh3hV85N3voYNNTFNt_wndw1b-kqmf7TLyQt3UYCg3WU3rFOLL5Or52P85xdVRBApPmwbtL8ixQF_nvM83E7AIMBkBAAA";

    #[test]
    fn limits_raw_and_percent_encoded_json_by_bytes() {
        let catalog = Catalog::builtin_seed();
        let parse =
            |input: &str| parse_trade_import(input, GameVersion::Poe1, Locale::En, &catalog);
        let raw = format!(
            r#"{{"type":"{}xx"}}"#,
            "界".repeat((MAX_INFLATED_QUERY_BYTES - 13) / 3)
        );
        assert_eq!(raw.len(), MAX_INFLATED_QUERY_BYTES);
        assert!(parse(&raw).is_ok());
        let oversized = raw.replacen('x', "xx", 1);
        assert_eq!(parse(&oversized), Err(INPUT_TOO_LARGE));
        let prefix = "https://www.pathofexile.com/trade/search/Standard?q=";
        for (query, pass) in [(&raw, true), (&oversized, false)] {
            let encoded = crate::query::encode_segment(query);
            let result = parse(&format!("{prefix}{encoded}"));
            if pass {
                assert!(result.is_ok());
            } else {
                assert_eq!(result, Err(INPUT_TOO_LARGE));
            }
        }
        assert_eq!(
            parse(&format!(
                "{prefix}{}",
                "%41".repeat(MAX_INFLATED_QUERY_BYTES + 1)
            )),
            Err(INPUT_TOO_LARGE)
        );
    }

    #[test]
    fn imports_official_compressed_covens_search() {
        let catalog = Catalog::builtin_seed();
        let url = format!("https://jp.pathofexile.com/trade/search/Covens/{COVENS_SEGMENT}");
        assert_eq!(official_trade_url_has_query(&url), Some(true));
        let imported = parse_trade_import(&url, GameVersion::Poe2, Locale::Ja, &catalog).unwrap();
        assert_eq!(imported.query.game, GameVersion::Poe1);
        assert_eq!(imported.league.as_deref(), Some("Covens"));
        assert_eq!(
            imported.query.to_official_payload(&catalog),
            json!({
                "query": {
                    "status": {"option": "securable"},
                    "stats": [
                        {"type": "and", "filters": [{"id": "pseudo.pseudo_total_elemental_resistance"}], "disabled": false},
                        {"type": "count", "value": {"min": 1}, "filters": [
                            {"id": "pseudo.pseudo_total_chaos_resistance"},
                            {"id": "pseudo.pseudo_number_of_empty_prefix_mods"}
                        ]}
                    ]
                },
                "sort": {"price": "asc"}
            })
        );
    }

    #[test]
    fn imports_poe2_compressed_search_with_standard_base64_and_padding() {
        let catalog = Catalog::builtin_seed();
        for realm in ["", "poe2/"] {
            for segment in [
                "H4sIAAAAAAAC_6tWKqksSFWyUnLJLMvMS1XwL0pSqgUA3oIeOxUAAAA",
                "H4sIAAAAAAAC/6tWKqksSFWyUnLJLMvMS1XwL0pSqgUA3oIeOxUAAAA=",
                "H4sIAAAAAAAC%2F6tWKqksSFWyUnLJLMvMS1XwL0pSqgUA3oIeOxUAAAA%3D",
            ] {
                let url = format!(
                    "https://www.pathofexile.com/trade2/search/{realm}League%20%2B/{segment}"
                );
                assert_eq!(official_trade_url_has_query(&url), Some(true));
                let imported =
                    parse_trade_import(&url, GameVersion::Poe1, Locale::En, &catalog).unwrap();
                assert_eq!(imported.query.game, GameVersion::Poe2);
                assert_eq!(imported.league.as_deref(), Some("League +"));
                assert_eq!(
                    imported.query.to_official_payload(&catalog),
                    json!({"query": {"type": "Divine Orb"}, "sort": {"price": "asc"}})
                );
            }
        }
    }

    #[test]
    fn rejects_corrupt_and_oversized_compressed_queries() {
        let catalog = Catalog::builtin_seed();
        let parse = |segment: &str| {
            let url = format!("https://jp.pathofexile.com/trade/search/Covens/{segment}");
            parse_trade_import(&url, GameVersion::Poe1, Locale::Ja, &catalog)
        };
        let compress = |body: &[u8]| {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(body).unwrap();
            QUERY_BASE64.encode(encoder.finish().unwrap())
        };
        assert_eq!(parse("H4sI!"), Err(INVALID_JSON));
        assert_eq!(parse("H4sIAAAA"), Err(INVALID_JSON));
        assert_eq!(parse("e30"), Err(MISSING_QUERY)); // Base64 for JSON without gzip.
        assert_eq!(parse(&compress(b"{")), Err(INVALID_JSON));
        assert_eq!(
            parse(&format!("H4sI{}", "A".repeat(MAX_COMPRESSED_SEGMENT_BYTES))),
            Err(INVALID_JSON)
        );
        let mut body = vec![b' '; MAX_INFLATED_QUERY_BYTES];
        let query = br#"{"type":"Divine Orb"}"#;
        body[..query.len()].copy_from_slice(query);
        assert!(parse(&compress(&body)).is_ok());
        body.push(b' ');
        assert_eq!(parse(&compress(&body)), Err(INVALID_JSON));
    }

    #[test]
    fn recognizes_only_standalone_supported_search_urls() {
        for (input, expected) in [
            (
                " https://www.pathofexile.com/trade/search/Standard?q=%7B%7D ",
                Some(true),
            ),
            (
                "https://jp.pathofexile.com/trade2/search/poe2/Standard/abc",
                Some(false),
            ),
            (
                "https://www.pathofexile.com/trade2/search/Standard?q=%7B%7D",
                Some(true),
            ),
            (
                "https://jp.pathofexile.com/trade/search/Standard/abc#?q=%7B%7D",
                Some(false),
            ),
            (
                "https://www.pathofexile.com.example/trade/search/Standard",
                None,
            ),
            ("https://poe.game.qq.com/trade/search/Standard", None),
            ("https://www.pathofexile.com/trade/exchange/Standard", None),
            (
                "https://www.pathofexile.com/trade/search/Standard/abc\nnotes",
                None,
            ),
            ("Item Class: Rings\nRarity: Rare\nStorm Coil", None),
            ("copied text", None),
            ("{\"query\":{}}", None),
        ] {
            assert_eq!(official_trade_url_has_query(input), expected, "{input}");
        }
    }

    #[test]
    fn round_trips_advanced_payload_and_localized_selectors() {
        let catalog = Catalog::builtin_seed();
        let payload = json!({
            "query":{"type":{"option":"神のオーブ","discriminator":"fixture"},
                "stats":[{"type":"weight","value":{"min":9},"filters":[{"id":"a","value":{"weight":2}}]},
                    {"type":"count","value":{"min":1},"filters":[{"id":"b"}]},
                    {"type":"not","filters":[{"id":"c"}]}]},
            "sort":{"price":"desc"}, "fixture_extension":true
        });
        let league = "League + 特別";
        let url = official_trade_query_url(GameVersion::Poe2, Locale::Ja, league, &payload);
        for input in [&url, &url.replace("/search/poe2/", "/search/")] {
            let imported =
                parse_trade_import(input, GameVersion::Poe1, Locale::En, &catalog).unwrap();
            assert_eq!(imported.query.game, GameVersion::Poe2);
            assert_eq!(imported.league.as_deref(), Some(league));
            assert_eq!(imported.title, "Divine Orb");
            assert!(imported.query.has_valid_stat_filters());
            assert_eq!(imported.query.to_official_payload(&catalog), payload);
            assert_eq!(
                imported
                    .query
                    .official_browser_url(&catalog, Locale::En, league, None),
                url
            );
            assert!(
                imported
                    .query
                    .official_browser_url(&catalog, Locale::Ja, league, Some("id"))
                    .starts_with("https://www.pathofexile.com/")
            );
        }
    }

    #[test]
    fn normalizes_query_bodies_and_rejects_unavailable_searches() {
        let catalog = Catalog::builtin_seed();
        let body = json!({"filters":{"type_filters":{"filters":{"category":{"option":"accessory.ring"}}}}});
        let url = official_trade_query_url(GameVersion::Poe1, Locale::En, "Standard", &body);
        let imported = parse_trade_import(&url, GameVersion::Poe2, Locale::Ja, &catalog).unwrap();
        assert_eq!(imported.query.game, GameVersion::Poe1);
        assert_eq!(imported.league.as_deref(), Some("Standard"));
        assert_eq!(imported.title, "指輪");
        assert_eq!(
            imported.query.to_official_payload(&catalog),
            json!({"query":body,"sort":{"price":"asc"}})
        );

        let parse =
            |input: &str| parse_trade_import(input, GameVersion::Poe2, Locale::En, &catalog);
        let bare = parse(r#"{"term":"ring"}"#).unwrap();
        assert_eq!(bare.query.game, GameVersion::Poe2);
        assert_eq!(bare.title, "Imported trade");
        assert_eq!(bare.league, None);
        assert_eq!(
            parse("https://jp.pathofexile.com/trade2/search/poe2/Standard/abc"),
            Err(MISSING_QUERY)
        );
        assert_eq!(
            parse("https://www.pathofexile.com.invalid/trade/search/Standard?q=%7B%7D"),
            Err(INVALID_URL)
        );
        assert_eq!(parse(r#"{"query":null}"#), Err(INVALID_JSON));
        assert_eq!(
            parse("https://www.pathofexile.com/trade/search/Standard?q=%GG"),
            Err(INVALID_JSON)
        );
        let mut invalid = imported.query;
        invalid.raw_official_payload = Some(json!({"query":false}));
        assert!(!invalid.has_valid_stat_filters());
    }

    #[test]
    fn rejects_empty_and_unrelated_searches() {
        let catalog = Catalog::builtin_seed();
        for (input, error) in [
            ("", EMPTY_INPUT),
            (" \t\u{feff} \n", EMPTY_INPUT),
            ("{}", EMPTY_QUERY),
            (r#"{"query":{}}"#, EMPTY_QUERY),
            (r#"{"query":{"foo":"bar"}}"#, EMPTY_QUERY),
            (r#"{"query":{"status":{"option":"online"}}}"#, EMPTY_QUERY),
            (
                r#"{"query":{"status":{"option":"online"},"stats":[{"type":"and","filters":[],"disabled":false}]}}"#,
                EMPTY_QUERY,
            ),
            (
                r#"{"query":{"filters":{"type_filters":{"filters":{}}}}}"#,
                EMPTY_QUERY,
            ),
            (
                r#"{"filters":{"type_filters":{"disabled":true,"filters":{"category":{"option":"accessory.ring"}}}}}"#,
                EMPTY_QUERY,
            ),
            (
                r#"{"name":" ","type":{"option":""},"filters":{"price":{"min":null}}}"#,
                EMPTY_QUERY,
            ),
            (r#"{"foo":"bar"}"#, INVALID_JSON),
            (r#"{"schema_version":1,"folders":[]}"#, SAVED_TRADES_JSON),
            (
                "https://www.pathofexile.com/trade/search/Standard?q=%7B%7D",
                EMPTY_QUERY,
            ),
        ] {
            assert_eq!(
                parse_trade_import(input, GameVersion::Poe2, Locale::En, &catalog),
                Err(error),
                "{input}"
            );
        }
    }

    #[test]
    fn validates_known_field_types_without_dropping_extensions() {
        let catalog = Catalog::builtin_seed();
        let parse =
            |input: &str| parse_trade_import(input, GameVersion::Poe2, Locale::En, &catalog);
        for input in [
            "[]",
            r#"{"query":{"term":"ring"},"sort":[]}"#,
            r#"{"term":"ring","status":"online"}"#,
            r#"{"term":"ring","stats":{}}"#,
            r#"{"term":"ring","stats":[false]}"#,
            r#"{"term":"ring","filters":[]}"#,
            r#"{"term":"ring","name":null}"#,
            r#"{"term":"ring","type":42}"#,
            r#"{"term":{"option":"ring"}}"#,
        ] {
            assert_eq!(parse(input), Err(INVALID_JSON), "{input}");
        }
        for query in [
            json!({"category":"accessory.ring"}),
            json!({"stats":[{"type":"count","value":{"min":1},"filters":[{"id":"explicit.fixture"}]}]}),
            json!({"stats":[{"type":"future","filters":[{"id":"explicit.fixture","extension":true}]}]}),
            json!({"filters":{"price":{"min":0}}}),
        ] {
            let payload = json!({"query": query, "sort":{"price":"desc"}, "extension":42});
            let input = format!(" \u{feff} {payload} ");
            assert_eq!(
                parse(&input).unwrap().query.to_official_payload(&catalog),
                payload
            );
        }
    }
}
