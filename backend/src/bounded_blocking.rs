use std::{error::Error as StdError, sync::Arc};

use thiserror::Error;
use tokio::{sync::Semaphore, task};

/// Blocking OS/storage 작업의 동시 실행 수를 process 단위로 제한합니다.
#[derive(Clone, Debug)]
pub struct BoundedBlockingExecutor {
    permits: Arc<Semaphore>,
    limit: usize,
}

impl BoundedBlockingExecutor {
    /// # Errors
    ///
    /// 동시 실행 제한이 0이면 작업을 영구 정지시킬 수 있으므로 거부합니다.
    pub fn new(limit: usize) -> Result<Self, BoundedBlockingExecutorConfigurationError> {
        if limit == 0 {
            return Err(BoundedBlockingExecutorConfigurationError::ZeroLimit);
        }
        Ok(Self {
            permits: Arc::new(Semaphore::new(limit)),
            limit,
        })
    }

    #[must_use]
    pub const fn limit(&self) -> usize {
        self.limit
    }

    /// permit을 획득한 뒤 Tokio blocking pool에서 작업을 실행합니다.
    ///
    /// permit은 blocking closure 안으로 이동하므로 요청 Future가 취소되어도 실제 blocking 작업이
    /// 끝날 때까지 동시성 슬롯이 조기에 반환되지 않습니다.
    ///
    /// # Errors
    ///
    /// executor가 닫혔거나 작업 자체가 실패하거나 blocking task가 panic/cancel되면 redacted typed
    /// error를 반환합니다.
    pub async fn run<F, T, E>(&self, operation: F) -> Result<T, BoundedBlockingError<E>>
    where
        F: FnOnce() -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: StdError + Send + Sync + 'static,
    {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| BoundedBlockingError::Unavailable)?;
        task::spawn_blocking(move || {
            let _permit = permit;
            operation()
        })
        .await
        .map_err(|_| BoundedBlockingError::TaskFailed)?
        .map_err(BoundedBlockingError::Operation)
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum BoundedBlockingExecutorConfigurationError {
    #[error("bounded blocking executor limit must be positive")]
    ZeroLimit,
}

#[derive(Debug, Error)]
pub enum BoundedBlockingError<E>
where
    E: StdError + 'static,
{
    #[error("bounded blocking executor is unavailable")]
    Unavailable,
    #[error("bounded blocking task failed")]
    TaskFailed,
    #[error("bounded blocking operation failed")]
    Operation(#[source] E),
}

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };

    use super::{BoundedBlockingError, BoundedBlockingExecutor};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn limits_concurrent_blocking_operations() {
        let executor = BoundedBlockingExecutor::new(2).expect("executor");
        let active = Arc::new(AtomicUsize::new(0));
        let maximum = Arc::new(AtomicUsize::new(0));
        let tasks = (0..8)
            .map(|_| {
                let executor = executor.clone();
                let active = active.clone();
                let maximum = maximum.clone();
                tokio::spawn(async move {
                    executor
                        .run(move || -> Result<(), Infallible> {
                            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                            maximum.fetch_max(now, Ordering::SeqCst);
                            thread::sleep(Duration::from_millis(10));
                            active.fetch_sub(1, Ordering::SeqCst);
                            Ok(())
                        })
                        .await
                })
            })
            .collect::<Vec<_>>();

        for task in tasks {
            task.await.expect("join").expect("operation");
        }
        assert_eq!(executor.limit(), 2);
        assert_eq!(maximum.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn maps_panics_without_exposing_payload() {
        let executor = BoundedBlockingExecutor::new(1).expect("executor");
        let result = executor
            .run(|| -> Result<(), Infallible> { panic!("sensitive panic payload") })
            .await;
        let error = result.expect_err("panic must fail");
        assert!(matches!(error, BoundedBlockingError::TaskFailed));
        assert!(!error.to_string().contains("sensitive"));
    }

    #[test]
    fn rejects_zero_limit() {
        assert!(BoundedBlockingExecutor::new(0).is_err());
    }
}
