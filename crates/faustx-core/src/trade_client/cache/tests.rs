use super::*;
use proptest::prelude::*;

proptest! {
    // 2661c6a: key, TTL and capacity invariants across arbitrary cache operation sequences.
    #[test]
    fn prop_cache_matches_fifo_model(operations in prop::collection::vec((0_u8..80, 0_u64..400, any::<bool>()), 1..160), advance_time in any::<bool>()) {
        let mut cache = ResponseCache::default();
        let mut model = VecDeque::<(u8, bool, Duration, String)>::new();
        let mut now = Duration::ZERO;
        for (sequence, (id, advance, payload)) in operations.into_iter().enumerate() {
            if advance_time { now += Duration::from_secs(advance); }
            model.retain(|(_, _, stored, _)| now.checked_sub(*stored).unwrap() < CACHE_TTL);
            let key = || CacheKey { url: format!("/{id}"), payload: payload.then(|| "query".into()) };
            let expected = model.iter().find(|(old, body, _, _)| *old == id && *body == payload);
            prop_assert_eq!(cache.get(&key(), now).map(AsRef::as_ref), expected.map(|(_, _, _, body)| body.as_str()));
            let body = format!("{id}#{sequence}@{}", now.as_secs());
            cache.insert(key(), body.clone().into(), now);
            model.retain(|(old, old_payload, _, _)| *old != id || *old_payload != payload);
            model.push_back((id, payload, now, body));
            if model.len() > CACHE_CAPACITY { model.pop_front(); }
            prop_assert_eq!(cache.entries.len(), model.len());
            for (id, payload, _, body) in &model {
                let key = CacheKey { url: format!("/{id}"), payload: payload.then(|| "query".into()) };
                prop_assert_eq!(cache.get(&key, now).map(AsRef::as_ref), Some(body.as_str()));
            }
        }
    }
}

fn cache_key(index: usize) -> CacheKey {
    CacheKey {
        url: format!("test/{index}"),
        payload: None,
    }
}

#[test]
fn expires_entries_at_ttl_and_evicts_the_oldest_at_capacity() {
    let mut cache = ResponseCache::default();
    let body: Arc<str> = Arc::from("cached");
    cache.insert(cache_key(0), Arc::clone(&body), Duration::ZERO);
    assert!(
        cache
            .get(
                &cache_key(0),
                CACHE_TTL.saturating_sub(Duration::from_millis(1))
            )
            .is_some()
    );
    assert!(cache.get(&cache_key(0), CACHE_TTL).is_none());
    for index in 0..=CACHE_CAPACITY {
        let now = Duration::from_millis(u64::try_from(index).unwrap());
        cache.insert(cache_key(index), Arc::clone(&body), now);
    }
    assert_eq!(cache.entries.len(), CACHE_CAPACITY);
    assert!(cache.get(&cache_key(0), Duration::from_secs(1)).is_none());
    assert!(cache.get(&cache_key(1), Duration::from_secs(1)).is_some());
    assert!(
        cache
            .get(&cache_key(CACHE_CAPACITY), Duration::from_secs(1))
            .is_some()
    );
}

#[test]
fn evicts_oldest_responses_until_the_body_budget_fits() {
    let mut cache = ResponseCache::default();
    let small: Arc<str> = "x".repeat(CACHE_MAX_BODY_BYTES / 4).into();
    for index in 0..4 {
        cache.insert(cache_key(index), Arc::clone(&small), Duration::ZERO);
    }
    let larger: Arc<str> = "x".repeat(CACHE_MAX_BODY_BYTES / 2).into();
    cache.insert(cache_key(4), Arc::clone(&larger), Duration::ZERO);
    for index in 0..2 {
        assert!(cache.get(&cache_key(index), Duration::ZERO).is_none());
    }
    for index in 2..5 {
        assert!(cache.get(&cache_key(index), Duration::ZERO).is_some());
    }

    cache.insert(cache_key(4), larger, Duration::ZERO);
    assert_eq!(cache.entries.len(), 3);
}

#[test]
fn reclaims_expired_responses_on_insertion_and_skips_oversized_responses() {
    let mut cache = ResponseCache::default();
    cache.insert(cache_key(0), "expired".into(), Duration::ZERO);
    cache.insert(cache_key(1), "fresh".into(), Duration::from_secs(1));
    cache.insert(
        cache_key(2),
        "x".repeat(CACHE_MAX_BODY_BYTES + 1).into(),
        CACHE_TTL,
    );
    assert_eq!(cache.entries.len(), 1);
    assert!(cache.get(&cache_key(1), CACHE_TTL).is_some());
}
