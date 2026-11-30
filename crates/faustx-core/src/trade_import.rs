use faustx_data::{CatalogView, normalize};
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
const MISSING_QUERY: &str = "検索 ID から検索条件は取得できません。?q= 付き URL または検索 JSON を貼り付けてください / Search criteria cannot be recovered from a search ID. Paste a URL with ?q= or search JSON.";
const INVALID_JSON: &str = "公式検索 JSON が無効です / Invalid official search JSON.";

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
    let input = input.trim().trim_start_matches('\u{feff}').trim_start();
    let (game, league, text) = if input.contains("://") && !input.starts_with(['{', '[']) {
        let (game, league, text) = parse_url(input)?;
        (Some(game), Some(league), text)
    } else {
        (None, None, input.to_owned())
    };
    let mut payload: Value = serde_json::from_str(&text).map_err(|_| INVALID_JSON)?;
    if !payload.is_object() {
        return Err(INVALID_JSON);
    }
    if payload.get("query").is_none() {
        payload = json!({"query": payload, "sort": {"price": "asc"}});
    }
    let query = &payload["query"];
    if !query.is_object() {
        return Err(INVALID_JSON);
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

fn parse_url(input: &str) -> Result<(GameVersion, String, String), &'static str> {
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
    if search_id.trim_end_matches('/').contains('/') {
        return Err(INVALID_URL);
    }
    let q = params
        .split('&')
        .find_map(|param| param.strip_prefix("q="))
        .ok_or(MISSING_QUERY)?;
    let text = decode_part(q, true).ok_or(INVALID_JSON)?;
    Ok((game, league, text))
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
    use super::*;
    use faustx_data::Catalog;
    use crate::query::official_trade_query_url;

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

        let parse = |input| parse_trade_import(input, GameVersion::Poe2, Locale::En, &catalog);
        let empty = parse("{}").unwrap();
        assert_eq!(empty.query.game, GameVersion::Poe2);
        assert_eq!(empty.title, "Imported trade");
        assert_eq!(empty.league, None);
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
}
