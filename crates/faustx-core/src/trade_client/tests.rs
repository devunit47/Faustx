use std::collections::BTreeMap;

use super::*;

mod major_currency;

#[test]
fn trade_cache_hits_do_not_use_the_shared_pacing_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Listings(AtomicUsize);
    impl HttpTransport for Listings {
        fn get(&self, _: &str) -> Result<crate::http::HttpResponse, HttpError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(crate::http::HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: r#"{"result":[]}"#.into(),
            })
        }

        fn post_json(&self, _: &str, _: &Value) -> Result<crate::http::HttpResponse, HttpError> {
            unreachable!("only listing fetches are exercised");
        }
    }

    let transport = Arc::new(Listings(AtomicUsize::new(0)));
    let client = TradeClient::new(transport.clone(), Arc::new(Catalog::builtin_seed()));
    let fetch = |id: u32, locale| {
        client.fetch_more_listings(GameVersion::Poe1, "search", &[id.to_string()], locale)
    };
    fetch(0, Locale::Ja).unwrap();
    for id in 1..20 {
        fetch(0, Locale::Ja).unwrap();
        fetch(id, Locale::En).unwrap();
    }
    fetch(0, Locale::Ja).unwrap();
    assert!(
        matches!(fetch(20, Locale::En), Err(TradeClientError::LocalPace { retry_after }) if !retry_after.is_zero())
    );
    assert_eq!(transport.0.load(Ordering::Relaxed), 20);
}

#[test]
fn optional_trade_search_requires_public_fetch_availability_and_local_spare_tokens() {
    let client = TradeClient::new(
        Arc::new(crate::http::UreqTransport::default()),
        Arc::new(Catalog::builtin_seed()),
    );
    let query = TradeQuery::empty(GameVersion::Poe1);
    assert!(client.can_run_optional_trade_search(&query, Locale::Ja));
    let now = client.rate_limits.elapsed();
    client.rate_limits.lock(GggHost::TradeJa).unwrap().observe(
        "poe1/fetch",
        now,
        429,
        RateLimitHeaders::default(),
    );
    assert!(!client.can_run_optional_trade_search(&query, Locale::Ja));
    assert!(client.can_run_optional_trade_search(&query, Locale::En));
    for _ in 0..17 {
        assert_eq!(
            client.rate_limits.take_trade_request("poe1/fetch", false),
            Ok(())
        );
    }
    assert!(!client.can_run_optional_trade_search(&query, Locale::En));
}

#[test]
fn cancelling_a_request_queued_behind_the_host_lock_never_sends_it() {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };

    struct NoSend;
    impl HttpTransport for NoSend {
        fn get(&self, _: &str) -> Result<crate::http::HttpResponse, HttpError> {
            unreachable!("a cancelled request must not send");
        }

        fn post_json(&self, _: &str, _: &Value) -> Result<crate::http::HttpResponse, HttpError> {
            unreachable!("a cancelled request must not send");
        }
    }

    let client = TradeClient::new(Arc::new(NoSend), Arc::new(Catalog::builtin_seed()));
    let held = client.rate_limits.lock(GggHost::TradeEn).unwrap();
    let cancellation = AtomicBool::new(false);
    let (waiting, ready) = mpsc::channel();
    let (finished, completion) = mpsc::channel();
    std::thread::scope(|scope| {
        let cancel = &cancellation;
        let client = &client;
        scope.spawn(move || {
            let checks = AtomicUsize::new(0);
            let cancelled = || {
                if checks.fetch_add(1, Ordering::Relaxed) == 1 {
                    waiting.send(()).unwrap();
                }
                cancel.load(Ordering::Relaxed)
            };
            let result = client.request::<Value>(
                "poe1/fetch",
                format!("{EN_HOST}/api/trade/fetch/listing"),
                None,
                RequestOptions {
                    bypass_cache: true,
                    cancelled: Some(&cancelled),
                    ..RequestOptions::default()
                },
                decode_json,
            );
            finished.send(result).unwrap();
        });
        let timeout = Duration::from_secs(5);
        let started = ready.recv_timeout(timeout);
        cancellation.store(true, Ordering::Relaxed);
        let exited_before_release = completion.recv_timeout(timeout);
        drop(held);
        started.unwrap();
        assert!(matches!(
            exited_before_release.unwrap(),
            Err(TradeClientError::Cancelled)
        ));
    });
}
