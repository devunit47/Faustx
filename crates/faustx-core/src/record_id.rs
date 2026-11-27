use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn next(prefix: &str, is_taken: impl Fn(&str) -> bool) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    loop {
        let number = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let id = format!("{prefix}-{timestamp:x}-{:x}-{number:x}", std::process::id());
        if !is_taken(&id) {
            return id;
        }
    }
}
