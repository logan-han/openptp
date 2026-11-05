//! Rate limiting for catalogue progress.
//!
//! Every message on a Tauri channel is a script evaluation in the webview, and the camera
//! layer reports progress for every folder (the mock camera even more often), so a camera with
//! thousands of files would flood the UI with updates nobody can read. Messages that carry
//! items are another matter: the UI needs every one of them, and the catalogue already sends
//! them in batches.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use openptp_core::model::CatalogProgress;

/// At most this many progress-only messages per second reach the UI.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Lets through the first update of each storage, every update with items and the one that
/// has read everything the storage listed (so the UI's count reaches the total), and
/// otherwise at most one per interval.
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
        let read_all = progress
            .total
            .is_some_and(|total| progress.scanned >= total);
        let send = !progress.new_items.is_empty()
            || read_all
            || match *last {
                None => true,
                Some((storage_id, sent_at)) => {
                    storage_id != progress.storage_id
                        || now.duration_since(sent_at) >= self.interval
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
    use openptp_core::model::{CameraFile, FileFormat, PhotoItem};

    use super::*;

    fn progress(storage_id: u32, scanned: u32) -> CatalogProgress {
        CatalogProgress::scanning(
            storage_id,
            scanned,
            1,
            Some("DCIM/100MEDIA".into()),
            Some(100),
        )
    }

    fn with_item(storage_id: u32, scanned: u32) -> CatalogProgress {
        let file = CameraFile {
            handle: scanned,
            storage_id,
            parent: 0,
            folder: "DCIM/100MEDIA".into(),
            filename: format!("IMG_{scanned:04}.JPG"),
            format: FileFormat::Jpeg,
            size: 1,
            captured_at: None,
            modified_at: None,
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        };
        let item = openptp_core::catalog::build_items(&[file], Default::default())
            .pop()
            .unwrap();
        let items: Vec<PhotoItem> = vec![item];
        CatalogProgress {
            new_items: items,
            ..progress(storage_id, scanned)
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
    fn items_always_get_through() {
        let throttle = ProgressThrottle::new(Duration::from_secs(10));
        let start = Instant::now();
        assert!(throttle.admit_at(&progress(1, 1), start));
        for n in 2..10 {
            assert!(throttle.admit_at(&with_item(1, n), start + Duration::from_millis(n.into())));
        }
        // Progress alone waits for the interval again, counted from the last message sent.
        assert!(!throttle.admit_at(&progress(1, 11), start + Duration::from_millis(20)));
    }

    #[test]
    fn the_end_of_a_storage_gets_through() {
        let throttle = ProgressThrottle::new(Duration::from_secs(10));
        let start = Instant::now();
        assert!(throttle.admit_at(&progress(1, 1), start));
        assert!(!throttle.admit_at(&progress(1, 99), start + Duration::from_millis(1)));
        // Everything the storage listed has been read (`progress` lists 100 objects).
        assert!(throttle.admit_at(&progress(1, 100), start + Duration::from_millis(2)));
        // Unknown totals never count as the end.
        let unknown = CatalogProgress {
            total: None,
            ..progress(1, 200)
        };
        assert!(!throttle.admit_at(&unknown, start + Duration::from_millis(3)));
    }

    #[test]
    fn real_clock() {
        let throttle = ProgressThrottle::new(Duration::from_secs(3600));
        assert!(throttle.admit(&progress(1, 1)));
        assert!(!throttle.admit(&progress(1, 2)));
    }
}
