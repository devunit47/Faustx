use std::{collections::BTreeMap, fs, sync::Arc};

use faustx_core::{
    CoreService, GameVersion, MarketScope, ReferencePriceResult,
    http::{HttpError, HttpResponse, HttpTransport},
};
use faustx_data::Catalog;

use super::CatalogFixture;
use crate::{
    settings::Settings,
    worker::{
        Job, JobError, Output, detail, execute, now,
        storage::{load_local_stores, major_rate, watched_rates},
        workflow::WorkflowWorker,
    },
};

#[test]
fn reference_and_watched_rates_reuse_the_exchange_snapshot_cached_on_disk() -> Result<(), JobError>
{
    use faustx_core::exchange::{DIVINE_METADATA, base_metadata, latest_completed_hour};

    let directory = crate::settings::tests::TestDirectory::new().map_err(|error| detail(&error))?;
    let market = MarketScope {
        game: GameVersion::Poe1,
        league: "Standard".into(),
    };
    let base = base_metadata(market.game);
    let regal = "Metadata/Items/Currency/CurrencyUpgradeMagicToRare";
    let markets = [(DIVINE_METADATA, 150), (regal, 2)].map(|(id, price)| {
        serde_json::json!({
            "league": market.league,
            "market_pair": [id, base],
            "volume_traded": { (id): 2, (base): price * 2 },
            "lowest_ratio": { (id): 1, (base): price },
            "highest_ratio": { (id): 1, (base): price },
            "lowest_stock": { (id): 5, (base): 5 },
            "highest_stock": { (id): 5, (base): 5 }
        })
    });
    let payload = serde_json::json!({ "markets": markets });
    let hour = latest_completed_hour(now()?);
    fs::write(
        directory.0.join(format!("poe1-{hour}.json")),
        payload.to_string(),
    )
    .map_err(|error| detail(&error))?;
    fs::write(
        directory.0.join(format!("poe1-{}.json", hour - 3600)),
        payload.to_string(),
    )
    .map_err(|error| detail(&error))?;
    let catalog = Catalog::builtin_seed();
    let item =
        faustx_core::parse_item_text("Rarity: Currency\nChaos Orb", &catalog, Some(market.game))
            .map_err(|error| detail(&error))?;
    let mut service =
        CoreService::with_transport(catalog, Arc::new(CatalogFixture), Some(directory.0.clone()));
    assert!(service.exchange_snapshot(&market).is_none());
    let output = execute(
        Job::ReferencePrice {
            market: market.clone(),
            item: Box::new(item),
            force_refresh: false,
        },
        None,
        &mut service,
        &mut WorkflowWorker::new(Settings::default().active_leagues()),
    )?;
    assert!(
        matches!(output, Output::ReferencePrice(Ok(ReferencePriceResult::Quote(price)))
            if price.source == faustx_core::ReferenceSource::OfficialExchange
                && (price.base_amount - 1.0).abs() < 1e-9
                && price.divine_amount.is_some_and(|amount| (amount - 1.0 / 150.0).abs() < 1e-9))
    );
    let rates = watched_rates(&mut service, market, ["regal".into()].into(), false)?;
    assert_eq!(rates.latest_hour, Some(hour));
    assert!(rates.prices.contains_key("regal"));
    assert!(!rates.prices.contains_key("divine"));
    assert!(rates.major_rate.is_some_and(|price| {
        price.source == faustx_core::ReferenceSource::OfficialExchange
            && (price.base_amount - 150.0).abs() < 1e-9
    }));
    assert_eq!(rates.trends["regal"].points.len(), 2);
    assert!((rates.trends["regal"].latest_price - 2.0).abs() < 1e-9);
    let divine = &rates.trends["divine"];
    assert_eq!(
        divine
            .points
            .iter()
            .map(|point| point.hour_unix_secs)
            .collect::<Vec<_>>(),
        [hour - 3600, hour]
    );
    assert!((divine.latest_price - 150.0).abs() < 1e-9);
    Ok(())
}

#[test]
fn watched_rates_ignore_legacy_rates_and_fall_back_for_currencies_missing_from_exchange()
-> Result<(), JobError> {
    use faustx_core::ReferenceSource;
    use faustx_core::exchange::latest_completed_hour;
    use faustx_data::{CurrencyEntry, LocalizedText};

    struct FallbackFixture;
    impl HttpTransport for FallbackFixture {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            let body = if url.contains("/api/currency-exchange/") {
                return Err(HttpError::Transport("Official exchange offline".into()));
            } else if url.ends_with("&type=Currency") {
                r#"{"lines":[{"currencyTypeName":"Divine Orb","chaosEquivalent":150.0}]}"#
            } else if url.ends_with("&type=Essence") {
                r#"{"core":{"primary":"chaos","rates":{},"items":[]},"items":[{"id":"seed-essence","name":"Screaming Essence of Greed"}],"lines":[{"id":"seed-essence","primaryValue":3.0,"maxVolumeCurrency":"chaos","sparkline":{"data":[0.0,5.0],"totalChange":5.0}}]}"#
            } else {
                r#"{"lines":[]}"#
            };
            Ok(HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: body.into(),
            })
        }

        fn post_json(&self, _: &str, _: &serde_json::Value) -> Result<HttpResponse, HttpError> {
            Err(HttpError::Transport("Unexpected POST".into()))
        }
    }

    let directory = crate::settings::tests::TestDirectory::new().map_err(|error| detail(&error))?;
    let market = MarketScope {
        game: GameVersion::Poe1,
        league: "Standard".into(),
    };
    let mut catalog = Catalog::builtin_seed();
    catalog.currencies.push(CurrencyEntry {
        game: market.game,
        id: "seed-essence".into(),
        category: None,
        metadata_id: String::new(),
        exchange_icon_stem: None,
        icon_path: None,
        name: LocalizedText::new("強欲のエッセンス", "Screaming Essence of Greed"),
        aliases: Vec::new(),
    });
    let legacy = directory.0.join("custom-rates.json");
    let contents = b"{ invalid JSON";
    fs::write(&legacy, contents).map_err(|error| detail(&error))?;
    let cache = directory.0.join("exchange-cache");
    // A cached, empty digest also verifies that an unlisted currency still falls back.
    fs::create_dir(&cache).map_err(|error| detail(&error))?;
    let hour = latest_completed_hour(now()?);
    fs::write(cache.join(format!("poe1-{hour}.json")), r#"{"markets":[]}"#)
        .map_err(|error| detail(&error))?;
    let mut service = CoreService::with_transport(catalog, Arc::new(FallbackFixture), Some(cache));
    let mut warnings = Vec::new();
    load_local_stores(&mut service, &directory.0, &mut warnings);
    assert_eq!(warnings, [] as [String; 0]);
    let (quote, _) = major_rate(&mut service, &market)?;
    assert!(quote.is_some_and(|price| {
        price.source == ReferenceSource::PoeNinja && (price.base_amount - 150.0).abs() < 1e-9
    }));
    let rates = watched_rates(
        &mut service,
        market,
        ["divine", "seed-essence"].map(str::to_owned).into(),
        true,
    )?;
    let divine = &rates.prices["divine"];
    assert_eq!(divine.source, ReferenceSource::PoeNinja);
    assert!((divine.base_amount - 150.0).abs() < 1e-9);
    let essence = &rates.prices["seed-essence"];
    assert_eq!(essence.source, ReferenceSource::PoeNinja);
    assert!((essence.base_amount - 3.0).abs() < 1e-9);
    assert!(
        essence
            .divine_amount
            .is_some_and(|rate| (rate - 0.02).abs() < 1e-9)
    );
    assert!(
        essence
            .change_7d_percent
            .is_some_and(|change| (change - 5.0).abs() < 1e-9)
    );
    assert_eq!(fs::read(legacy).map_err(|error| detail(&error))?, contents);
    Ok(())
}
