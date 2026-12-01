use super::*;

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
