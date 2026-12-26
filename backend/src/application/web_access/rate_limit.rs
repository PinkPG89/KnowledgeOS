use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const FREE_FAILURE_BURST: u32 = 5;
const ACCOUNT_FREE_FAILURE_BURST: u32 = 15;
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

/// `(계정 ID, 클라이언트 IP)` 및 계정 ID 단독 버킷 기반 실패 Rate Limiter와
/// CPU 코어 비례 Argon2id 동시성 제한 풀입니다.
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

    /// 현재 `(account_id, client_key)` 또는 `account_id` 단독 버킷이 차단 상태인지 확인하고
    /// 차단 시 남은 대기 시간을 반환합니다.
    #[must_use]
    pub fn check_blocked(&self, account_id: &str, client_key: &str) -> Option<Duration> {
        let pair_key = bucket_key(account_id, client_key);
        let acct_key = account_only_key(account_id);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return None;
        };
        let pair_wait = check_entry_blocked(&mut map, &pair_key, now);
        let acct_wait = check_entry_blocked(&mut map, &acct_key, now);
        match (pair_wait, acct_wait) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// 로그인 실패를 `(account_id, client_key)`와 `account_id` 단독 버킷 모두에 기록합니다.
    pub fn record_failure(&self, account_id: &str, client_key: &str) {
        let pair_key = bucket_key(account_id, client_key);
        let acct_key = account_only_key(account_id);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        record_key_failure(&mut map, pair_key, FREE_FAILURE_BURST, now);
        record_key_failure(&mut map, acct_key, ACCOUNT_FREE_FAILURE_BURST, now);
    }

    /// 로그인 성공 시 해당 `(account_id, client_key)` 및 `account_id` 단독 실패 카운터를 초기화합니다.
    pub fn record_success(&self, account_id: &str, client_key: &str) {
        let pair_key = bucket_key(account_id, client_key);
        let acct_key = account_only_key(account_id);
        if let Ok(mut map) = self.entries.lock() {
            map.remove(&pair_key);
            map.remove(&acct_key);
        }
    }

    /// 특정 엔드포인트 스코프(예: `register`, `invite_peek`)에 대한 클라이언트별 차단 여부를 확인합니다.
    #[must_use]
    pub fn check_scope_blocked(&self, scope: &str, client_key: &str) -> Option<Duration> {
        let key = scope_bucket_key(scope, client_key);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return None;
        };
        check_entry_blocked(&mut map, &key, now)
    }

    /// 특정 엔드포인트 스코프의 실패(또는 남용 시도)를 기록합니다.
    pub fn record_scope_failure(&self, scope: &str, client_key: &str) {
        let key = scope_bucket_key(scope, client_key);
        let now = Instant::now();
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        record_key_failure(&mut map, key, FREE_FAILURE_BURST, now);
    }

    /// 특정 엔드포인트 스코프의 정상 완료 시 클라이언트 실패 카운터를 초기화합니다.
    pub fn record_scope_success(&self, scope: &str, client_key: &str) {
        let key = scope_bucket_key(scope, client_key);
        if let Ok(mut map) = self.entries.lock() {
            map.remove(&key);
        }
    }

    /// Argon2id 검증·해싱용 bounded concurrency permit을 비차단으로 획득합니다.
    #[must_use]
    pub fn try_acquire_verification_permit(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.permits).try_acquire_owned().ok()
    }
}

fn check_entry_blocked(
    map: &mut HashMap<String, FailureState>,
    key: &str,
    now: Instant,
) -> Option<Duration> {
    let state = map.get_mut(key)?;
    if let Some(until) = state.blocked_until {
        if until > now {
            return Some(until.duration_since(now));
        }
        state.blocked_until = None;
    }
    None
}

fn record_key_failure(
    map: &mut HashMap<String, FailureState>,
    key: String,
    free_burst: u32,
    now: Instant,
) {
    if map.len() >= MAX_TRACKED_KEYS && !map.contains_key(&key) {
        prune_entries(map, now);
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
    if entry.failures > free_burst {
        let exponent = (entry.failures - free_burst - 1).min(8);
        let secs = BASE_LOCKOUT_SECS
            .saturating_mul(1_u64 << exponent)
            .min(MAX_LOCKOUT_SECS);
        entry.blocked_until = Some(now + Duration::from_secs(secs));
    }
}

fn bucket_key(account_id: &str, client_key: &str) -> String {
    let normalized_account: String = account_id.chars().take(64).collect();
    let normalized_client: String = client_key.chars().take(64).collect();
    format!("pair\0{normalized_client}\0{normalized_account}")
}

fn account_only_key(account_id: &str) -> String {
    let normalized_account: String = account_id.chars().take(64).collect();
    format!("acct\0{normalized_account}")
}

fn scope_bucket_key(scope: &str, client_key: &str) -> String {
    let normalized_scope: String = scope.chars().take(32).collect();
    let normalized_client: String = client_key.chars().take(64).collect();
    format!("scope\0{normalized_scope}\0{normalized_client}")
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
    use super::{ACCOUNT_FREE_FAILURE_BURST, FREE_FAILURE_BURST, LoginRateLimiter};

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

    #[test]
    fn account_only_bucket_blocks_distributed_ip_brute_force() {
        let limiter = LoginRateLimiter::with_concurrency(4);
        for i in 0..=ACCOUNT_FREE_FAILURE_BURST {
            limiter.record_failure("alice", &format!("198.51.100.{i}"));
        }
        assert!(limiter.check_blocked("alice", "203.0.113.99").is_some());
        assert!(limiter.check_blocked("bob", "203.0.113.99").is_none());
    }

    #[test]
    fn scope_bucket_rate_limits_invite_and_register_independently() {
        let limiter = LoginRateLimiter::with_concurrency(4);
        for _ in 0..=FREE_FAILURE_BURST {
            limiter.record_scope_failure("invite_peek", "100.64.0.10");
        }
        assert!(
            limiter
                .check_scope_blocked("invite_peek", "100.64.0.10")
                .is_some()
        );
        assert!(
            limiter
                .check_scope_blocked("register", "100.64.0.10")
                .is_none()
        );
        limiter.record_scope_success("invite_peek", "100.64.0.10");
        assert!(
            limiter
                .check_scope_blocked("invite_peek", "100.64.0.10")
                .is_none()
        );
    }
}
