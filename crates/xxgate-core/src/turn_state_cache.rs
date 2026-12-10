//! Upstream-issued state belongs to one authenticated binding and logical turn.
//! Never accept downstream state as authority for routing or account selection.
use http::{HeaderMap, HeaderValue};
use std::{collections::HashMap, sync::Mutex};
use tokio::time::{Duration, Instant};
use uuid::Uuid;

const CAPACITY: usize = 256;
const TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct TurnStateKey {
    binding: Uuid,
    profile_version: i64,
    credential_version: i64,
    thread: String,
    turn: String,
}

impl TurnStateKey {
    pub fn new(
        binding: Uuid,
        profile_version: i64,
        credential_version: i64,
        headers: &HeaderMap,
    ) -> Option<Self> {
        let metadata: serde_json::Value =
            serde_json::from_slice(headers.get("x-codex-turn-metadata")?.as_bytes()).ok()?;
        let turn = metadata.get("turn_id")?.as_str()?;
        let thread = metadata.get("thread_id")?.as_str()?;
        if turn.is_empty() || turn.len() > 512 || thread.is_empty() || thread.len() > 512 {
            return None;
        }
        Some(Self {
            binding,
            profile_version,
            credential_version,
            thread: thread.into(),
            turn: turn.into(),
        })
    }
}

#[derive(Default)]
pub(crate) struct TurnStateCache(Mutex<HashMap<TurnStateKey, (Instant, HeaderValue)>>);

impl TurnStateCache {
    pub fn apply(&self, key: Option<&TurnStateKey>, headers: &mut HeaderMap) {
        // Ignore any client-supplied state, even if the request has no usable turn.
        headers.remove("x-codex-turn-state");
        let Some(key) = key else { return };
        let mut states = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        states.retain(|_, (created, _)| now.duration_since(*created) < TTL);
        if let Some((_, value)) = states.get(key) {
            headers.insert("x-codex-turn-state", value.clone());
        }
    }

    pub fn observe(&self, key: Option<&TurnStateKey>, value: Option<HeaderValue>) {
        let (Some(key), Some(value)) = (key, value) else {
            return;
        };
        let mut states = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        states.retain(|_, (created, _)| now.duration_since(*created) < TTL);
        // Match Codex's OnceLock: preserve the first state observed in this turn.
        if states.contains_key(key) {
            return;
        }
        if states.len() >= CAPACITY
            && let Some(oldest) = states
                .iter()
                .min_by_key(|(_, (time, _))| *time)
                .map(|(key, _)| key.clone())
        {
            states.remove(&oldest);
        }
        states.insert(key.clone(), (now, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(binding: Uuid, turn: &str) -> TurnStateKey {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-codex-turn-metadata",
            HeaderValue::from_str(
                &serde_json::json!({"turn_id":turn,"thread_id":"thread"}).to_string(),
            )
            .unwrap(),
        );
        TurnStateKey::new(binding, 1, 1, &headers).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn state_is_first_wins_scoped_bounded_and_expires() {
        let cache = TurnStateCache::default();
        let binding = Uuid::new_v4();
        let original = key(binding, "turn-a");
        cache.observe(Some(&original), Some(HeaderValue::from_static("first")));
        cache.observe(Some(&original), Some(HeaderValue::from_static("second")));
        let mut headers = HeaderMap::new();
        cache.apply(Some(&original), &mut headers);
        assert_eq!(headers["x-codex-turn-state"], "first");
        for other in [
            key(binding, "turn-b"),
            key(Uuid::new_v4(), "turn-a"),
            TurnStateKey {
                credential_version: 2,
                ..original.clone()
            },
            TurnStateKey {
                profile_version: 2,
                ..original.clone()
            },
            TurnStateKey {
                thread: "another-thread".into(),
                ..original.clone()
            },
        ] {
            cache.apply(Some(&other), &mut headers);
            assert!(!headers.contains_key("x-codex-turn-state"));
        }
        headers.insert("x-codex-turn-state", HeaderValue::from_static("untrusted"));
        cache.apply(None, &mut headers);
        assert!(!headers.contains_key("x-codex-turn-state"));
        tokio::time::advance(TTL).await;
        cache.apply(Some(&original), &mut headers);
        assert!(!headers.contains_key("x-codex-turn-state"));
        for index in 0..CAPACITY + 10 {
            cache.observe(
                Some(&key(binding, &index.to_string())),
                Some(HeaderValue::from_static("opaque")),
            );
        }
        assert_eq!(cache.0.lock().unwrap().len(), CAPACITY);
    }
}
