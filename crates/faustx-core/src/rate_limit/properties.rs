use super::*;
use proptest::prelude::*;

proptest! {
    // 93b3616, e83976e: subsequent replies cannot shorten a shared Retry-After deadline.
    #[test]
    fn prop_cooldown_never_shortens(responses in prop::collection::vec((0_u64..120, 0_u64..600, any::<bool>()), 1..80)) {
        let mut limiter = RateLimiter::default();
        let mut now = 0;
        let mut deadline = 0;
        for (advance, retry, rate_limited) in responses {
            now += advance;
            deadline = deadline.max(now + retry);
            let wait = limiter.observe("search", Duration::from_secs(now), if rate_limited {429} else {200}, RateLimitHeaders {
                retry_after: Some(Duration::from_secs(retry)), ..RateLimitHeaders::default()
            });
            prop_assert_eq!(wait.as_secs(), deadline - now);
            for endpoint in ["search", "fetch", "leagues"] {
                prop_assert_eq!(limiter.wait_time(endpoint, Duration::from_secs(now)).as_secs(), deadline - now);
                prop_assert!(limiter.wait_time(endpoint, Duration::from_secs(deadline)).is_zero());
            }
        }
    }

    // 93b3616: response rules join by period, not by array order, including custom rule names.
    #[test]
    fn prop_rate_limit_states_match_periods(
        windows in prop::collection::btree_map(1_u64..3600, (1_u64..100, 0_u64..150, 0_u64..120), 1..8),
        elapsed in 0_u64..4000, scope in "[a-z]{1,12}",
    ) {
        let limits = windows.iter().map(|(period,(limit,_,_))| format!("{limit}:{period}:60")).collect::<Vec<_>>().join(",");
        let states = windows.iter().rev().map(|(period,(_,hits,penalty))| format!("{hits}:{period}:{penalty}")).collect::<Vec<_>>().join(",");
        let headers = BTreeMap::from([
            ("x-rate-limit-rules".into(), scope.clone()),
            (format!("x-rate-limit-{scope}"), limits),
            (format!("x-rate-limit-{scope}-state"), states),
        ]);
        let parsed = RateLimitHeaders::parse(&headers);
        prop_assert_eq!(parsed.windows.len(), windows.len());
        for window in &parsed.windows {
            let &(limit, hits, penalty) = &windows[&window.period.as_secs()];
            prop_assert_eq!((window.limit, window.hits, window.penalty_remaining.as_secs()), (limit, hits, penalty));
        }
        let wait = windows.iter().map(|(&period,&(limit,hits,penalty))| {
            if penalty > 0 { penalty } else if hits >= limit { period } else { 0 }
        }).max().unwrap_or(0).saturating_sub(elapsed);
        prop_assert_eq!(parsed.wait_time(Duration::from_secs(elapsed)).as_secs(), wait);
    }
}
