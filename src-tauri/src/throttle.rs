//! Rate limiting for catalogue progress.
//!
//! Every message on a Tauri channel is a script evaluation in the webview, and the camera
//! layer reports progress for every folder (the mock camera even more often), so a camera with
//! thousands of files would flood the UI with updates nobody can read.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use openptp_core::model::CatalogProgress;

/// At most this many catalogue progress messages per second reach the UI.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Lets through the first update of each storage, then at most one per interval.
#[derive(Debug)]
pub struct ProgressThrottle {
    interval: Duration,
    last: Mutex<Option<(u32, Instant)>>,
}

impl ProgressThrottle {
    pub fn new(interval: Duration) -> ProgressThrottle {
        ProgressThrottle {
            interval,
            last: Mutex::new(None),
        }
    }

    /// Whether `progress` should be sent now.
    pub fn admit(&self, progress: &CatalogProgress) -> bool {
        self.admit_at(progress, Instant::now())
    }

    fn admit_at(&self, progress: &CatalogProgress, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let send = match *last {
            None => true,
            Some((storage_id, sent_at)) => {
                storage_id != progress.storage_id || now.duration_since(sent_at) >= self.interval
            }
        };
        if send {
            *last = Some((progress.storage_id, now));
        }
        send
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(storage_id: u32, scanned: u32) -> CatalogProgress {
        CatalogProgress {
            storage_id,
            scanned,
            folders_scanned: 1,
            current_folder: Some("DCIM/100RICOH".into()),
        }
    }

    #[test]
    fn first_update_then_one_per_interval() {
        let throttle = ProgressThrottle::new(Duration::from_millis(100));
        let start = Instant::now();
        assert!(throttle.admit_at(&progress(1, 1), start));
        assert!(!throttle.admit_at(&progress(1, 2), start + Duration::from_millis(40)));
        assert!(!throttle.admit_at(&progress(1, 3), start + Duration::from_millis(99)));
        assert!(throttle.admit_at(&progress(1, 4), start + Duration::from_millis(100)));
        // The interval restarts at the last update that went through.
        assert!(!throttle.admit_at(&progress(1, 5), start + Duration::from_millis(150)));
        assert!(throttle.admit_at(&progress(1, 6), start + Duration::from_millis(201)));
    }

    #[test]
    fn a_new_storage_always_gets_through() {
        let throttle = ProgressThrottle::new(Duration::from_secs(10));
        let start = Instant::now();
        assert!(throttle.admit_at(&progress(0x0001_0001, 10), start));
        assert!(throttle.admit_at(&progress(0x0008_0001, 1), start + Duration::from_millis(1)));
        assert!(!throttle.admit_at(&progress(0x0008_0001, 2), start + Duration::from_millis(2)));
    }

    #[test]
    fn real_clock() {
        let throttle = ProgressThrottle::new(Duration::from_secs(3600));
        assert!(throttle.admit(&progress(1, 1)));
        assert!(!throttle.admit(&progress(1, 2)));
    }
}
