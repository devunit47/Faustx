use std::fmt::Write as _;

use faustx_data::{CatalogView, ItemKind};
use serde_json::{Value, json};

use crate::model::{GameVersion, Locale, TradeQuery};

impl TradeQuery {
    /// Builds a browser link using an English-host search ID or a localized query payload.
    #[must_use]
    pub fn official_browser_url(
        &self,
        catalog: &dyn CatalogView,
        locale: Locale,
        league: &str,
        en_search_id: Option<&str>,
    ) -> String {
        if let Some(payload) = &self.raw_official_payload {
            let source = self.official_payload_locale();
            return match en_search_id.filter(|id| !id.trim().is_empty()) {
                Some(id) => official_trade_url(self.game, Locale::En, league, id),
                None => official_trade_query_url(self.game, source, league, payload),
            };
        }
        let mut payload = self.to_official_payload(catalog);
        if self.official_payload_locale() == Locale::Ja
            || (locale == Locale::Ja && self.localize_selector(catalog, &mut payload["query"]))
        {
            return official_trade_query_url(self.game, Locale::Ja, league, &payload);
        }
        if let Some(id) = en_search_id.filter(|id| !id.trim().is_empty()) {
            return official_trade_url(self.game, Locale::En, league, id);
        }
        official_trade_query_url(self.game, Locale::En, league, &payload)
    }

    pub(crate) fn official_payload_locale(&self) -> Locale {
        let selectors = if let Some(payload) = &self.raw_official_payload {
            ["name", "type"].map(|key| crate::trade_import::selector(&payload["query"][key]))
        } else {
            [self.name.as_deref(), self.base_type.as_deref()]
        };
        if selectors.into_iter().flatten().any(|text| {
            text.chars()
                .any(|ch| matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'))
        }) {
            Locale::Ja
        } else {
            Locale::En
        }
    }

    fn localize_selector(&self, catalog: &dyn CatalogView, query: &mut Value) -> bool {
        let keys = ["name", "type"];
        if keys.iter().all(|key| query.get(*key).is_none()) {
            return true;
        }
        let item = self.catalog_item(catalog);
        let currency = if item.is_none() {
            self.catalog_currency(catalog)
        } else {
            None
        };
        let mut translations = [None; 2];
        for (key, translation) in keys.into_iter().zip(&mut translations) {
            let Some(selector) = query.get(key) else {
                continue;
            };
            let japanese = if let Some(entry) = item {
                if entry.kind == ItemKind::Unique && key == "type" {
                    entry.base_type.map(|base| base.ja)
                } else {
                    Some(entry.trade_type.unwrap_or(entry.name.ja))
                }
            } else if let Some(entry) = currency {
                Some(entry.name.ja)
            } else {
                crate::trade_import::selector(selector).and_then(|english| {
                    self.translate_raw_selector(catalog, english, key == "name")
                })
            };
            let Some(japanese) = japanese.filter(|name| !name.trim().is_empty()) else {
                return false;
            };
            *translation = Some(japanese);
        }
        for (key, japanese) in keys.into_iter().zip(translations) {
            if let Some(japanese) = japanese {
                let selector = &mut query[key];
                if let Some(option) = selector.get_mut("option") {
                    *option = json!(japanese);
                } else {
                    *selector = json!(japanese);
                }
            }
        }
        true
    }

    fn translate_raw_selector<'a>(
        &self,
        catalog: &'a dyn CatalogView,
        english: &str,
        is_name: bool,
    ) -> Option<&'a str> {
        let items = catalog
            .items()
            .filter(|entry| entry.game == self.game && (entry.kind == ItemKind::Unique) == is_name)
            .map(|entry| entry.name);
        let currencies = catalog
            .currencies()
            .filter(|entry| !is_name && entry.game == self.game)
            .map(|entry| entry.name);
        let mut translations = items
            .chain(currencies)
            .filter(|name| name.en == english)
            .map(|name| name.ja);
        let japanese = translations.next()?;
        translations
            .all(|other| other == japanese)
            .then_some(japanese)
    }
}

/// Returns a localized search results URL with each path component encoded independently.
#[must_use]
pub fn official_trade_url(
    game: GameVersion,
    locale: Locale,
    league: &str,
    search_id: &str,
) -> String {
    format!(
        "{}/{}",
        trade_search_page(game, locale, league),
        encode_segment(search_id)
    )
}

/// Builds a browser link with the search payload embedded in its query string.
#[must_use]
pub fn official_trade_query_url(
    game: GameVersion,
    locale: Locale,
    league: &str,
    payload: &Value,
) -> String {
    format!(
        "{}?q={}",
        trade_search_page(game, locale, league),
        encode_segment(&payload.to_string())
    )
}

fn trade_search_page(game: GameVersion, locale: Locale, league: &str) -> String {
    let host = match locale {
        Locale::Ja => "jp",
        Locale::En => "www",
    };
    let path = match game {
        GameVersion::Poe1 => "trade/search",
        GameVersion::Poe2 => "trade2/search/poe2",
    };
    format!(
        "https://{host}.pathofexile.com/{path}/{}",
        encode_segment(league)
    )
}

pub(crate) fn encode_segment(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    let dot_segment = matches!(text, "." | "..");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'~')
            || (byte == b'.' && !dot_segment)
        {
            encoded.push(char::from(byte));
        } else if write!(encoded, "%{byte:02X}").is_err() {
            // Formatting into a String is infallible.
            return encoded;
        }
    }
    encoded
}
