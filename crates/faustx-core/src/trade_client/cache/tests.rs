use super::*;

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
