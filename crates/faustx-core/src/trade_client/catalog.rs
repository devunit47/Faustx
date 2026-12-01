use std::sync::Arc;

use faustx_data::{Catalog, CompiledCatalog, ImportReport, TradeData};

use crate::model::{GameVersion, Locale};

use super::{
    Envelope, RequestOptions, TradeClient, TradeClientError, decode_json, locale_host, trade_path,
};

#[derive(Debug)]
pub struct OfficialTradeData {
    game: GameVersion,
    en: OwnedTradeData,
    ja: OwnedTradeData,
}

impl OfficialTradeData {
    pub(crate) fn merge(self, catalog: &mut Catalog) -> Result<ImportReport, TradeClientError> {
        catalog
            .merge_trade_data(self.game, self.en.borrowed(), self.ja.borrowed())
            .map_err(TradeClientError::Json)
    }
}

#[derive(Debug)]
struct OwnedTradeData {
    items: Arc<str>,
    stats: Arc<str>,
    static_data: Arc<str>,
}

impl OwnedTradeData {
    fn borrowed(&self) -> TradeData<'_> {
        TradeData {
            items: &self.items,
            stats: &self.stats,
            static_data: &self.static_data,
        }
    }
}

// The legacy constructors accept programmatically built catalogs and are infallible.
// File loading and official imports use the fallible compiled constructor.
#[allow(clippy::panic)]
pub(crate) fn compile_catalog(catalog: &Catalog) -> CompiledCatalog {
    CompiledCatalog::from_catalog(catalog)
        .unwrap_or_else(|error| panic!("cannot compile catalog: {error}"))
}

impl TradeClient {
    /// Builds the requested game's catalog on top of the bilingual offline seed.
    ///
    /// # Errors
    /// Returns an error if a data endpoint fails or its schema cannot be imported.
    pub fn fetch_official_catalog(
        &self,
        game: GameVersion,
    ) -> Result<(Catalog, ImportReport), TradeClientError> {
        let data = self.fetch_official_trade_data(game)?;
        let mut catalog = Catalog::builtin_seed();
        let report = data.merge(&mut catalog)?;
        Ok((catalog, report))
    }

    /// Fetches the English and Japanese snapshots for a game.
    ///
    /// # Errors
    /// Returns an error if an official data endpoint fails.
    pub fn fetch_official_trade_data(
        &self,
        game: GameVersion,
    ) -> Result<OfficialTradeData, TradeClientError> {
        Ok(OfficialTradeData {
            game,
            en: self.fetch_trade_data(game, Locale::En)?,
            ja: self.fetch_trade_data(game, Locale::Ja)?,
        })
    }

    fn fetch_trade_data(
        &self,
        game: GameVersion,
        locale: Locale,
    ) -> Result<OwnedTradeData, TradeClientError> {
        let host = locale_host(locale);
        let api = trade_path(game);
        let get = |name| {
            let endpoint = match (game, name) {
                (GameVersion::Poe1, "items") => "poe1/items",
                (GameVersion::Poe1, "stats") => "poe1/stats",
                (GameVersion::Poe1, _) => "poe1/static",
                (GameVersion::Poe2, "items") => "poe2/items",
                (GameVersion::Poe2, "stats") => "poe2/stats",
                (GameVersion::Poe2, _) => "poe2/static",
            };
            self.request(
                endpoint,
                format!("{host}/api/{api}/data/{name}"),
                None,
                RequestOptions::default(),
                |body| {
                    let _: Envelope<serde::de::IgnoredAny> = decode_json(body)?;
                    Ok(Arc::clone(body))
                },
            )
        };
        Ok(OwnedTradeData {
            items: get("items")?,
            stats: get("stats")?,
            static_data: get("static")?,
        })
    }
}
