use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LockResult, Mutex, MutexGuard, OnceLock, TryLockError, TryLockResult};
use std::time::{Duration, Instant};

#[cfg(test)]
mod properties;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RateLimitWindow {
    pub limit: u64,
    pub hits: u64,
    pub period: Duration,
    pub penalty_remaining: Duration,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RateLimitHeaders {
    pub policy: Option<String>,
    pub windows: Vec<RateLimitWindow>,
    pub retry_after: Option<Duration>,
}

impl RateLimitHeaders {
    #[must_use]
    pub fn parse(headers: &BTreeMap<String, String>) -> Self {
        let header = |name: &str| headers.get(name).map(String::as_str);
        let mut windows = Vec::new();
        let rules = header("x-rate-limit-rules").unwrap_or("ip,account,client");
        for scope in rules
            .split(',')
            .map(str::trim)
            .filter(|rule| !rule.is_empty())
        {
            let scope = scope.to_ascii_lowercase();
            let prefix = format!("x-rate-limit-{scope}");
            let limits = triplets(header(&prefix));
            let mut states = triplets(header(&format!("{prefix}-state")));
            for (limit, period, _) in limits {
                if let Some(index) = states.iter().position(|(_, seconds, _)| *seconds == period) {
                    let (hits, _, penalty) = states.remove(index);
                    windows.push(RateLimitWindow {
                        limit,
                        hits,
                        period: Duration::from_secs(period),
                        penalty_remaining: Duration::from_secs(penalty),
                    });
                }
            }
        }
        Self {
            policy: header("x-rate-limit-policy")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            windows,
            retry_after: header("retry-after")
                .and_then(|value| value.trim().parse().ok())
                .map(Duration::from_secs),
        }
    }

    #[must_use]
    pub fn wait_time(&self, elapsed: Duration) -> Duration {
        let window_wait = self
            .windows
            .iter()
            .map(|window| {
                if !window.penalty_remaining.is_zero() {
                    window.penalty_remaining
                } else if window.hits >= window.limit {
                    window.period
                } else {
                    Duration::ZERO
                }
            })
            .max()
            .unwrap_or_default();
        window_wait
            .max(self.retry_after.unwrap_or_default())
            .saturating_sub(elapsed)
    }
}

fn triplets(header: Option<&str>) -> Vec<(u64, u64, u64)> {
    header
        .unwrap_or_default()
        .split(',')
        .filter_map(|value| {
            let mut fields = value
                .split(':')
                .map(|field| field.trim().parse::<u64>().ok());
            let triple = (fields.next()??, fields.next()??, fields.next()??);
            (fields.next().is_none() && triple.1 > 0).then_some(triple)
        })
        .collect()
}

/// Local budget shared by official Trade searches and listing fetches.
#[derive(Debug)]
pub struct TradePace {
    units: u128,
    updated_at: Duration,
}

impl Default for TradePace {
    fn default() -> Self {
        Self {
            units: Self::CAPACITY,
            updated_at: Duration::ZERO,
        }
    }
}

impl TradePace {
    // Fixed-point tokens. Three units per nanosecond is exactly 1.8 tokens per minute.
    const TOKEN: u128 = 100_000_000_000;
    const CAPACITY: u128 = 20 * Self::TOKEN;
    const REFILL_PER_NS: u128 = 3;

    #[must_use]
    pub fn wait_for(&self, requests: u32, now: Duration) -> Duration {
        self.wait_for_sparing(requests, 0, now)
    }

    /// Returns `Duration::MAX` when the requested budget exceeds the bucket capacity.
    #[must_use]
    pub fn wait_for_sparing(&self, requests: u32, spare: u32, now: Duration) -> Duration {
        let required = (u128::from(requests) + u128::from(spare)) * Self::TOKEN;
        if required > Self::CAPACITY {
            return Duration::MAX;
        }
        let nanos = required
            .saturating_sub(self.available_at(now))
            .div_ceil(Self::REFILL_PER_NS);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    pub fn take(&mut self, now: Duration) {
        self.units = self.available_at(now).saturating_sub(Self::TOKEN);
        self.updated_at = self.updated_at.max(now);
    }

    fn available_at(&self, now: Duration) -> u128 {
        let elapsed = now.saturating_sub(self.updated_at).as_nanos();
        (self.units + elapsed * Self::REFILL_PER_NS).min(Self::CAPACITY)
    }

    fn try_take(&mut self, required_requests: u32, now: Duration) -> Result<(), Duration> {
        let wait = self.wait_for(required_requests, now);
        if !wait.is_zero() {
            return Err(wait);
        }
        self.take(now);
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct RateLimiter {
    endpoint_policies: HashMap<&'static str, String>,
    policies: HashMap<String, (Duration, RateLimitHeaders)>,
    cooldown: Duration,
}

impl RateLimiter {
    /// Records a response at a time relative to the caller's monotonic clock.
    /// Returns the indicated wait for this response.
    pub fn observe(
        &mut self,
        endpoint: &'static str,
        now: Duration,
        status: u16,
        headers: RateLimitHeaders,
    ) -> Duration {
        let mut wait = headers.wait_time(Duration::ZERO);
        if status == 429 {
            if wait.is_zero() && headers.retry_after.is_none() {
                wait = Duration::from_secs(60);
            }
            self.cooldown = self.cooldown.max(now.saturating_add(wait));
        } else if let Some(retry_after) = headers.retry_after {
            self.cooldown = self.cooldown.max(now.saturating_add(retry_after));
        }

        let policy = headers
            .policy
            .clone()
            .or_else(|| self.endpoint_policies.get(endpoint).cloned())
            .or_else(|| (!headers.windows.is_empty()).then(|| endpoint.to_owned()));
        if let Some(policy) = policy {
            self.endpoint_policies.insert(endpoint, policy.clone());
            if !headers.windows.is_empty() {
                self.policies.insert(policy, (now, headers));
            }
        }
        let wait = wait.max(self.wait_time(endpoint, now));
        if status == 429 {
            log::warn!("HTTP 429 endpoint={endpoint} wait_s={}", wait.as_secs());
        }
        wait
    }

    /// Returns the remaining wait at a time on the same clock as `observe`.
    #[must_use]
    pub fn wait_time(&self, endpoint: &str, now: Duration) -> Duration {
        let remaining = |(observed_at, headers): &(Duration, RateLimitHeaders)| {
            headers.wait_time(now.saturating_sub(*observed_at))
        };
        let policy_wait = if let Some(policy) = self.endpoint_policies.get(endpoint) {
            self.policies.get(policy).map_or(Duration::ZERO, remaining)
        } else {
            self.policies
                .values()
                .map(remaining)
                .max()
                .unwrap_or_default()
        };
        self.cooldown.saturating_sub(now).max(policy_wait)
    }
}

/// Shared request state for GGG endpoints. Inject a fresh instance for isolated transports.
#[derive(Clone, Debug, Default)]
pub struct GggRateLimits(Arc<HostLimits>);

#[derive(Debug)]
struct HostLimits {
    started: Instant,
    trade_en: Mutex<RateLimiter>,
    trade_ja: Mutex<RateLimiter>,
    exchange: Mutex<RateLimiter>,
    trade_pace: Mutex<TradePace>,
}

impl Default for HostLimits {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            trade_en: Mutex::default(),
            trade_ja: Mutex::default(),
            exchange: Mutex::default(),
            trade_pace: Mutex::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum GggHost {
    TradeEn,
    TradeJa,
    Exchange,
}

impl GggRateLimits {
    #[must_use]
    pub fn process() -> Self {
        static LIMITS: OnceLock<GggRateLimits> = OnceLock::new();
        LIMITS.get_or_init(Self::default).clone()
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.0.started.elapsed()
    }

    pub(crate) fn take_trade_request(
        &self,
        endpoint: &str,
        optional: bool,
    ) -> Result<(), Duration> {
        self.take_trade_request_at(endpoint, optional, || self.elapsed())
    }

    fn take_trade_request_at(
        &self,
        endpoint: &str,
        optional: bool,
        now: impl FnOnce() -> Duration,
    ) -> Result<(), Duration> {
        let required_requests = match endpoint {
            "poe1/search" | "poe2/search" => 2,
            "poe1/fetch" | "poe2/fetch" => 1,
            _ => return Ok(()),
        };
        self.0
            .trade_pace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_take(required_requests + if optional { 2 } else { 0 }, now())
    }

    pub(crate) fn can_run_optional_trade_search(
        &self,
        search: (GggHost, &str),
        fetch: (GggHost, &str),
    ) -> bool {
        let now = self.elapsed();
        [search, fetch].into_iter().all(|(host, endpoint)| {
            self.host(host)
                .try_lock()
                .is_ok_and(|limiter| limiter.wait_time(endpoint, now).is_zero())
        }) && self
            .0
            .trade_pace
            .try_lock()
            .is_ok_and(|pace| pace.wait_for_sparing(2, 2, now).is_zero())
    }

    // Keep the host locked through send and observation. Requests targeting
    // different endpoints may turn out to share a policy.
    pub(crate) fn lock(&self, host: GggHost) -> LockResult<MutexGuard<'_, RateLimiter>> {
        self.host(host).lock()
    }

    pub(crate) fn try_lock(&self, host: GggHost) -> TryLockResult<MutexGuard<'_, RateLimiter>> {
        self.host(host).try_lock()
    }

    pub(crate) fn lock_cancellable(
        &self,
        host: GggHost,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<MutexGuard<'_, RateLimiter>>, ()> {
        let limiter = self.host(host);
        while !cancelled() {
            match limiter.try_lock() {
                Ok(guard) => return Ok(Some(guard)),
                Err(TryLockError::Poisoned(_)) => return Err(()),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
        Ok(None)
    }

    fn host(&self, host: GggHost) -> &Mutex<RateLimiter> {
        match host {
            GggHost::TradeEn => &self.0.trade_en,
            GggHost::TradeJa => &self.0.trade_ja,
            GggHost::Exchange => &self.0.exchange,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_trade_bucket_allows_twenty_requests_then_refills_every_33_seconds() {
        let mut pace = TradePace::default();
        let mut now = Duration::ZERO;
        for _ in 0..20 {
            assert!(pace.wait_for(1, now).is_zero());
            pace.take(now);
        }
        for _ in 0..3 {
            let wait = pace.wait_for(1, now);
            assert!((Duration::from_secs(33)..Duration::from_secs(34)).contains(&wait));
            assert!(
                !pace
                    .wait_for(1, (now + wait).saturating_sub(Duration::from_nanos(1)))
                    .is_zero()
            );
            now += wait;
            assert!(pace.wait_for(1, now).is_zero());
            pace.take(now);
        }
    }

    #[test]
    fn alternating_trade_requests_wait_before_a_33_request_burst_can_reach_the_server() {
        let limits = GggRateLimits::default();
        let mut now = Duration::ZERO;
        for index in 0..33 {
            let endpoint = ["poe1/search", "poe1/fetch", "poe2/search", "poe2/fetch"][index % 4];
            let attempt = limits.take_trade_request_at(endpoint, false, || now);
            if index < 20 || index % 2 == 1 {
                assert_eq!(attempt, Ok(()));
            } else {
                let wait = attempt.unwrap_err();
                assert!((Duration::from_secs(66)..Duration::from_secs(67)).contains(&wait));
                for unpaced in ["poe1/leagues", "poe2/leagues", "poe1/items", "exchange"] {
                    assert_eq!(limits.take_trade_request_at(unpaced, false, || now), Ok(()));
                }
                now += wait;
                assert_eq!(
                    limits.take_trade_request_at(endpoint, false, || now),
                    Ok(())
                );
            }
        }
    }

    #[test]
    fn optional_trade_search_budget_leaves_two_tokens_for_the_following_search_and_fetch() {
        let mut pace = TradePace::default();
        let mut now = Duration::ZERO;
        for _ in 0..17 {
            pace.take(now);
        }
        assert!(pace.wait_for(2, now).is_zero());
        let wait = pace.wait_for_sparing(2, 2, now);
        assert!(!wait.is_zero());
        now += wait;
        assert!(pace.wait_for_sparing(2, 2, now).is_zero());
        for _ in 0..2 {
            assert_eq!(pace.try_take(2, now), Ok(()));
            assert_eq!(pace.try_take(1, now), Ok(()));
        }
        assert!(!pace.wait_for(1, now).is_zero());
        assert_eq!(
            pace.wait_for_sparing(u32::MAX, u32::MAX, now),
            Duration::MAX
        );
    }

    #[test]
    fn parses_ip_and_account_limits_and_uses_longest_wait() {
        let headers = [
            ("x-rate-limit-policy", "trade-fetch"),
            ("x-rate-limit-ip", "5:5:10,broken,10:10:30,15:10:300"),
            ("x-rate-limit-ip-state", "5:5:0,8:10:0,8:10:0"),
            ("x-rate-limit-account", "2:10:60,30:60:300"),
            ("x-rate-limit-account-state", "4:60:0,3:10:12"),
            ("retry-after", "7"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
        let parsed = RateLimitHeaders::parse(&headers);
        assert_eq!(parsed.policy.as_deref(), Some("trade-fetch"));
        assert_eq!(parsed.windows.len(), 5);
        assert_eq!(parsed.windows[3].hits, 3);
        assert_eq!(parsed.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(parsed.wait_time(Duration::ZERO), Duration::from_secs(12));
        assert_eq!(
            parsed.wait_time(Duration::from_secs(5)),
            Duration::from_secs(7)
        );
        assert_eq!(parsed.wait_time(Duration::from_secs(12)), Duration::ZERO);
    }

    #[test]
    fn observes_policy_and_429_cooldown_with_synthetic_time() {
        let mut limiter = RateLimiter::default();
        let second = Duration::from_secs(1);
        let full = RateLimitHeaders {
            policy: Some("shared".to_owned()),
            windows: vec![RateLimitWindow {
                limit: 2,
                hits: 2,
                period: second * 5,
                penalty_remaining: Duration::ZERO,
            }],
            retry_after: None,
        };
        assert_eq!(
            limiter.observe("search", second, 200, full.clone()),
            second * 5
        );
        assert_eq!(limiter.wait_time("fetch", second * 2), second * 4);
        limiter.observe(
            "fetch",
            second * 6,
            200,
            RateLimitHeaders {
                policy: full.policy.clone(),
                ..RateLimitHeaders::default()
            },
        );
        assert_eq!(limiter.wait_time("fetch", second * 6), Duration::ZERO);
        limiter.observe("search", second * 6, 200, full);
        assert_eq!(limiter.wait_time("fetch", second * 7), second * 4);
        assert_eq!(
            limiter.observe("leagues", second * 8, 429, RateLimitHeaders::default()),
            second * 60
        );
        assert_eq!(limiter.wait_time("fetch", second * 65), second * 3);
        assert!(limiter.wait_time("fetch", second * 68).is_zero());
    }
}
