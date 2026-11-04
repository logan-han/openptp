//! In-flight de-duplication: when several callers want the same cache entry at once, one of
//! them (the leader) does the work and the others wait for its result.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::OnceCell;

use crate::cancel::CancelToken;
use crate::error::{CoreError, CoreResult};

/// How often a waiting caller checks its own cancel token.
const CANCEL_POLL: Duration = Duration::from_millis(25);

type Slot<T> = Arc<OnceCell<CoreResult<T>>>;

/// Work in progress, keyed by cache path. A slot lives until its result is known; a failed
/// result is shared with the callers that were waiting, and the next caller tries again.
pub(crate) struct InFlight<T> {
    slots: Mutex<HashMap<PathBuf, Slot<T>>>,
}

impl<T> Default for InFlight<T> {
    fn default() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
        }
    }
}

impl<T: Clone> InFlight<T> {
    /// Run `work` for `key` unless another caller is already running it, in which case wait
    /// for that result instead. `work` is only called by the leader.
    ///
    /// With `cancel`, a waiting caller whose token is cancelled returns `Cancelled` straight
    /// away while the leader carries on. The leader is never abandoned half way (it may be
    /// in the middle of a camera transaction); its work must watch the token itself.
    pub(crate) async fn run<F, Fut>(
        &self,
        key: &Path,
        cancel: Option<&CancelToken>,
        work: F,
    ) -> CoreResult<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = CoreResult<T>>,
    {
        let slot = self.slot(key);
        let leading = AtomicBool::new(false);
        let shared = slot.get_or_init(|| {
            leading.store(true, Ordering::Relaxed);
            work()
        });
        tokio::pin!(shared);
        let result = match cancel {
            None => shared.await.clone(),
            Some(cancel) => loop {
                tokio::select! {
                    biased;
                    done = &mut shared => break done.clone(),
                    () = tokio::time::sleep(CANCEL_POLL) => {
                        if cancel.is_cancelled() && !leading.load(Ordering::Relaxed) {
                            break Err(CoreError::cancelled());
                        }
                    }
                }
            },
        };
        self.release(key, &slot);
        result
    }

    /// Number of keys with work in progress (for tests and diagnostics).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    fn slot(&self, key: &Path) -> Slot<T> {
        self.lock()
            .entry(key.to_path_buf())
            .or_insert_with(|| Arc::new(OnceCell::new()))
            .clone()
    }

    /// Forget a finished slot so the next caller starts afresh. A slot whose work is still
    /// running (this caller gave up waiting) stays for the others.
    fn release(&self, key: &Path, slot: &Slot<T>) {
        if !slot.initialized() {
            return;
        }
        let mut slots = self.lock();
        if slots
            .get(key)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
        {
            slots.remove(key);
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, Slot<T>>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::error::ErrorKind;

    #[tokio::test]
    async fn concurrent_callers_share_one_run() {
        let flight = Arc::new(InFlight::<u32>::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..32 {
            let flight = flight.clone();
            let runs = runs.clone();
            tasks.push(tokio::spawn(async move {
                flight
                    .run(Path::new("k"), None, || async {
                        runs.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok(7)
                    })
                    .await
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap().unwrap(), 7);
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(flight.len(), 0, "finished slots are released");

        // Later callers run the work again.
        let again = flight.run(Path::new("k"), None, || async { Ok(8) }).await;
        assert_eq!(again.unwrap(), 8);
    }

    #[tokio::test]
    async fn waiting_callers_can_leave_when_cancelled() {
        let flight = Arc::new(InFlight::<u32>::default());
        let leader = {
            let flight = flight.clone();
            tokio::spawn(async move {
                flight
                    .run(Path::new("k"), None, || async {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        Ok(1)
                    })
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        let cancel = CancelToken::new();
        cancel.cancel();
        let err = flight
            .run(Path::new("k"), Some(&cancel), || async { Ok(2) })
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Cancelled);
        assert!(
            !leader.is_finished(),
            "the follower didn't wait for the leader"
        );
        assert_eq!(leader.await.unwrap().unwrap(), 1, "the leader finished");
        assert_eq!(flight.len(), 0);
    }

    #[tokio::test]
    async fn a_cancelled_leader_finishes_through_its_own_work() {
        let flight = InFlight::<u32>::default();
        let cancel = CancelToken::new();
        cancel.cancel();
        let result = flight
            .run(Path::new("k"), Some(&cancel), || async {
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(3)
            })
            .await;
        assert_eq!(
            result.unwrap(),
            3,
            "the leader's work decides, not the poll"
        );
    }
}
