use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use crate::{PriceCheckRequest, http::HttpResponse};

use super::*;

fn base_listing(id: &str, currency: &str, amount: f64) -> PriceListing {
    PriceListing {
        id: id.into(),
        currency: currency.into(),
        amount,
        account_name: None,
        indexed_at: None,
        item_name: "Ring".into(),
        item_level: None,
        seller_status: SellerStatus::Unknown,
        tab_wide_price: false,
        instant_buyout: false,
        whisper: None,
        item_details: None,
    }
}

#[test]
fn recommends_a_major_search_only_for_eligible_pages_in_both_games() {
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let mut query = TradeQuery::empty(game);
        let base = base_trade_currency(game);
        let rates = ListingPriceRates::from([
            (base.into(), 1.0),
            ("divine".into(), 100.0),
            ("vaal".into(), 2.0),
        ]);
        let mut listings = [
            base_listing("vaal", "vaal", 50.0),
            base_listing("base", base, 10.0),
            base_listing("divine", "divine", 1.0),
        ];
        assert!(!prices::needs_major_search(&query, &[], &rates));
        assert!(!prices::needs_major_search(&query, &listings[1..], &rates));
        assert!(prices::needs_major_search(
            &query,
            &listings[..1],
            &ListingPriceRates::new()
        ));
        assert!(prices::needs_major_search(&query, &listings[..2], &rates));
        // Exact ties do not indicate that a cheaper major listing is hidden.
        assert!(!prices::needs_major_search(&query, &listings, &rates));
        listings[0].amount = 51.0;
        assert!(prices::needs_major_search(&query, &listings, &rates));
        assert!(!prices::needs_major_search(
            &query,
            &listings[..2],
            &ListingPriceRates::new()
        ));
        let missing_divine = ListingPriceRates::from([(base.into(), 1.0), ("vaal".into(), 50.0)]);
        assert!(!prices::needs_major_search(
            &query,
            &listings,
            &missing_divine
        ));
        query.price_currency = Some(base.into());
        assert!(!prices::needs_major_search(&query, &listings[..2], &rates));
        query.price_currency = None;
        query.raw_official_payload = Some(json!({"query": {}, "sort": {"price": "asc"}}));
        assert!(!prices::needs_major_search(&query, &listings[..2], &rates));
    }
}

struct MajorSearch {
    game: GameVersion,
    extra_failure: Option<u16>,
    requests: AtomicUsize,
}

impl HttpTransport for MajorSearch {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        assert!(url.starts_with(JA_HOST));
        let is_extra = url.contains("query=major");
        let base = base_trade_currency(self.game);
        let listing = |id: &str, currency: &str, amount| {
            json!({
                "id": id, "listing": {"price": {"currency": currency, "amount": amount}}
            })
        };
        let result = if is_extra {
            assert!(url.contains("extra9?query=major"));
            assert!(!url.contains("extra10"));
            if let Some(status) = self.extra_failure {
                return Ok(response(status, &json!({})));
            }
            std::iter::once(listing("base", base, 10))
                .chain((1..=10).map(|i| listing(&format!("extra{i}"), base, i)))
                .collect::<Vec<_>>()
        } else {
            assert!(url.contains("query=original"));
            assert!(!url.contains("later9"));
            vec![listing("base", base, 10), listing("vaal", "vaal", 21)]
        };
        Ok(response(200, &json!({"result": result})))
    }

    fn post_json(&self, url: &str, payload: &Value) -> Result<HttpResponse, HttpError> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let (route, currency) = match self.game {
            GameVersion::Poe1 => ("/api/trade/search/", "chaos_divine"),
            GameVersion::Poe2 => ("/api/trade2/search/poe2/", "exalted_divine"),
        };
        assert!(url.contains(route));
        assert_eq!(
            payload["query"]["filters"]["trade_filters"]["filters"]["price"]["min"],
            1.0
        );
        let option = &payload["query"]["filters"]["trade_filters"]["filters"]["price"]["option"];
        let body = if option.is_null() {
            let ids = ["vaal".to_owned(), "base".to_owned()]
                .into_iter()
                .chain((1..=9).map(|i| format!("later{i}")))
                .collect::<Vec<_>>();
            json!({"id":"original","result":ids,"total":123})
        } else {
            assert_eq!(option, currency);
            let ids = std::iter::once("base".to_owned())
                .chain((1..=10).map(|i| format!("extra{i}")))
                .collect::<Vec<_>>();
            json!({"id":"major","result":ids,"total":90})
        };
        Ok(response(200, &body))
    }
}

fn response(status: u16, body: &Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: BTreeMap::new(),
        body: body.to_string(),
    }
}

fn search_fixture(
    game: GameVersion,
    extra_failure: Option<u16>,
) -> (
    TradeClient,
    Arc<MajorSearch>,
    PriceCheckRequest,
    ListingPriceRates,
) {
    let mock = Arc::new(MajorSearch {
        game,
        extra_failure,
        requests: AtomicUsize::new(0),
    });
    let client = TradeClient::new(mock.clone(), Arc::new(Catalog::builtin_seed()));
    let mut query = TradeQuery::empty(game);
    query.price_range.min = Some(1.0);
    let request = PriceCheckRequest {
        query,
        league: "Standard".into(),
        result_locale: Locale::Ja,
        max_fetch: LISTINGS_PER_FETCH,
        bypass_cache: false,
    };
    let rates = ListingPriceRates::from([
        (base_trade_currency(game).into(), 1.0),
        ("vaal".into(), 2.0),
    ]);
    (client, mock, request, rates)
}

#[test]
fn merges_the_extra_first_page_and_keeps_original_pagination_in_both_games() {
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        let (client, mock, request, rates) = search_fixture(game, None);
        let original = client.search_request(&request, None).unwrap();
        let (merged, status) = client.search_with_major_currency(&request, &rates).unwrap();
        assert_eq!(status, ExtraMajorSearchStatus::Merged(9));
        assert_eq!(mock.requests.load(Ordering::Relaxed), 4);
        assert_eq!(merged.search_id, original.search_id);
        assert_eq!(merged.official_trade_url, original.official_trade_url);
        assert_eq!(merged.total, Some(123));
        assert_eq!(merged.remaining_ids, ["later9"]);
        assert_eq!(&merged.listings[..2], original.listings);
        assert_eq!(merged.listings[2].id, "extra1");
        assert_eq!(merged.summary.count, 11);
        assert_eq!(
            merged.summary.by_currency[base_trade_currency(game)].count,
            10
        );
    }
}

#[test]
fn insufficient_local_pacing_budget_skips_the_extra_requests() {
    let (client, mock, request, rates) = search_fixture(GameVersion::Poe1, None);
    for _ in 0..15 {
        assert_eq!(
            client.rate_limits.take_trade_request("poe1/fetch", false),
            Ok(())
        );
    }
    let original = client.search_request(&request, None).unwrap();
    let (result, status) = client.search_with_major_currency(&request, &rates).unwrap();
    assert_eq!(mock.requests.load(Ordering::Relaxed), 2);
    assert_eq!(result, original);
    assert_eq!(status, ExtraMajorSearchStatus::SkippedForRateLimit);
}

#[test]
fn a_public_fetch_cooldown_skips_the_extra_requests() {
    let (client, mock, request, rates) = search_fixture(GameVersion::Poe2, None);
    let original = client.search_request(&request, None).unwrap();
    client.rate_limits.lock(GggHost::TradeJa).unwrap().observe(
        "poe2/fetch",
        client.rate_limits.elapsed(),
        429,
        RateLimitHeaders::default(),
    );
    let (result, status) = client.search_with_major_currency(&request, &rates).unwrap();
    assert_eq!(mock.requests.load(Ordering::Relaxed), 2);
    assert_eq!(result, original);
    assert_eq!(status, ExtraMajorSearchStatus::SkippedForRateLimit);
}

#[test]
fn an_extra_request_failure_keeps_the_original_result() {
    use ExtraMajorSearchStatus::{SkippedForRateLimit, Unavailable};

    for (code, expected) in [(429, SkippedForRateLimit), (503, Unavailable)] {
        let (client, mock, request, rates) = search_fixture(GameVersion::Poe2, Some(code));
        let original = client.search_request(&request, None).unwrap();
        let (result, status) = client.search_with_major_currency(&request, &rates).unwrap();
        assert_eq!(mock.requests.load(Ordering::Relaxed), 4);
        assert_eq!(result, original);
        assert_eq!(status, expected);
    }
}
