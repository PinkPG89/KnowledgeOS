use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const FREE_FAILURE_BURST: u32 = 5;
const BASE_LOCKOUT_SECS: u64 = 5;
const MAX_LOCKOUT_SECS: u64 = 300;
const MAX_TRACKED_KEYS: usize = 4096;

#[derive(Clone, Copy, Debug)]
struct FailureState {
    failures: u32,
    window_started: Instant,
    blocked_until: Option<Instant>,
    last_seen: Instant,
}

/// `(계정 ID, 클라이언트 IP)`별 실패 Rate Limiter와 CPU 코어 비례 로그인 검증 동시성 풀입니다.
///
/// 전역 `Semaphore(2)` 병목을 해소하여 특정 계정에 대한 느린 로그인 공격이
/// 다른 사용자의 정상 로그인을 마비시키지 않도록 보호합니다.
#[derive(Clone, Debug)]
pub struct LoginRateLimiter {
    entries: Arc<Mutex<HashMap<String, FailureState>>>,
    permits: Arc<Semaphore>,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        let concurrency = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 16));
        Self::with_concurrency(concurrency)
    }
}

impl LoginRateLimiter {
    #[must_use]
    pub fn with_concurrency(max_concurrent_verifications: usize) -> Self {
        let permits = max_concurrent_verifications.max(1);
        Self {
            entries: Arc::new(Mutex::new(HashMap::new())),
            permits: Arc::new(Semaphore::new(permits)),
        }
    }

    /// 현재 `(account_id, client_key)`가 일시 차단 상태인지 확인하고, 차단 시 남은 대기 시간을 반환합니다.
    #[must_use]
    pub fn check_blocked(&self, account_id: &str, client_key: &str) -> Option<Duration> {
        let key = bucket_key(account_id, client_key);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return None;
        };
        let state = map.get_mut(&key)?;
        if let Some(until) = state.blocked_until {
            if until > now {
                return Some(until.duration_since(now));
            }
            state.blocked_until = None;
        }
        None
    }

    /// 로그인 실패를 기록하고 임계값 초과 시 지수 백오프 차단을 적용합니다.
    pub fn record_failure(&self, account_id: &str, client_key: &str) {
        let key = bucket_key(account_id, client_key);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        if map.len() >= MAX_TRACKED_KEYS && !map.contains_key(&key) {
            prune_entries(&mut map, now);
        }
        let entry = map.entry(key).or_insert(FailureState {
            failures: 0,
            window_started: now,
            blocked_until: None,
            last_seen: now,
        });
        if now.duration_since(entry.window_started) > FAILURE_WINDOW
            && entry.blocked_until.is_none_or(|until| until <= now)
        {
            entry.failures = 0;
            entry.window_started = now;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last_seen = now;
        if entry.failures > FREE_FAILURE_BURST {
            let exponent = (entry.failures - FREE_FAILURE_BURST - 1).min(8);
            let secs = BASE_LOCKOUT_SECS
                .saturating_mul(1_u64 << exponent)
                .min(MAX_LOCKOUT_SECS);
            entry.blocked_until = Some(now + Duration::from_secs(secs));
        }
    }

    /// 로그인 성공 시 해당 키의 실패 카운터를 초기화합니다.
    pub fn record_success(&self, account_id: &str, client_key: &str) {
        let key = bucket_key(account_id, client_key);
        if let Ok(mut map) = self.entries.lock() {
            map.remove(&key);
        }
    }

    /// Argon2id 검증용 bounded concurrency permit을 비차단으로 획득합니다.
    #[must_use]
    pub fn try_acquire_verification_permit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.permits).try_acquire_owned().ok()
    }
}

fn bucket_key(account_id: &str, client_key: &str) -> String {
    let normalized_account: String = account_id.chars().take(64).collect();
    let normalized_client: String = client_key.chars().take(64).collect();
    format!("{normalized_client}\0{normalized_account}")
}

fn prune_entries(map: &mut HashMap<String, FailureState>, now: Instant) {
    map.retain(|_, state| {
        state.blocked_until.is_some_and(|until| until > now)
            || now.duration_since(state.last_seen) <= FAILURE_WINDOW
    });
    if map.len() >= MAX_TRACKED_KEYS
        && let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, state)| state.last_seen)
            .map(|(k, _)| k.clone())
    {
        map.remove(&oldest_key);
    }
}

#[cfg(test)]
mod tests {
    use super::{FREE_FAILURE_BURST, LoginRateLimiter};

    #[test]
    fn rate_limits_repeated_failures_per_account_without_blocking_others() {
        let limiter = LoginRateLimiter::with_concurrency(4);
        for _ in 0..FREE_FAILURE_BURST {
            limiter.record_failure("alice", "100.64.0.1");
            assert!(limiter.check_blocked("alice", "100.64.0.1").is_none());
        }
        limiter.record_failure("alice", "100.64.0.1");
        assert!(limiter.check_blocked("alice", "100.64.0.1").is_some());
        assert!(limiter.check_blocked("bob", "100.64.0.1").is_none());
        assert!(limiter.check_blocked("alice", "100.64.0.2").is_none());

        limiter.record_success("alice", "100.64.0.1");
        assert!(limiter.check_blocked("alice", "100.64.0.1").is_none());
    }
}
