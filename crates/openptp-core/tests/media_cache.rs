//! The on-disk cache: layout, atomic writes, in-flight de-duplication, forgetting and pruning.

mod media_support;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use openptp_core::cache::{Cache, CacheKind};
use openptp_core::model::{CameraFile, FileFormat};
use openptp_core::{CoreError, ErrorKind};

use media_support::{assert_no_temp_files, files_under, set_mtime};

const KEY: &str = "demo-DEMO0001";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

fn file(handle: u32, size: u64, name: &str) -> CameraFile {
    CameraFile {
        handle,
        storage_id: 0x0008_0001,
        parent: 2,
        folder: "DCIM/100MEDIA".into(),
        filename: name.into(),
        format: FileFormat::from_filename(name),
        size,
        captured_at: None,
        modified_at: None,
        width: None,
        height: None,
        protected: false,
        has_thumbnail: true,
    }
}

fn cache(dir: &Path) -> Arc<Cache> {
    Arc::new(Cache::new(dir.join("media")).unwrap())
}

#[test]
fn new_creates_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("a").join("b").join("media");
    let cache = Cache::new(root.clone()).unwrap();
    assert!(root.is_dir());
    assert_eq!(cache.root(), root);
}

#[cfg(unix)]
#[test]
fn new_explains_an_unusable_root() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("file"), b"x").unwrap();
    let err = match Cache::new(tmp.path().join("file").join("media")) {
        Ok(_) => panic!("a cache under a file"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Io);
    assert_eq!(err.message, "Couldn't create OpenPTP's cache folder.");
    assert!(err.detail.is_some());
}

/// `<handle>-<size>-<16 hex digits of identity>-<name>.<suffix>`, with that identity part
/// replaced by `#` so names compare across files.
fn shape(path: &Path) -> String {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut parts = name.splitn(4, '-');
    let (handle, size, identity, rest) = (
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
        parts.next().unwrap(),
    );
    assert_eq!(identity.len(), 16, "{name}");
    assert!(identity.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    format!("{handle}-{size}-#-{rest}")
}

#[test]
fn layout_is_deterministic_and_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let mut f = file(42, 1234, "IMG_1234.JPG");
    f.captured_at = Some("2026-11-04T09:30:00".into());
    f.modified_at = f.captured_at.clone();
    let root = cache.root().to_path_buf();
    let base = root.join(KEY).join("00080001");
    for (kind, expected) in [
        (CacheKind::Thumb, "42-1234-#-IMG_1234.JPG.thumb.jpg"),
        (CacheKind::Preview, "42-1234-#-IMG_1234.JPG.preview.jpg"),
        (CacheKind::Meta, "42-1234-#-IMG_1234.JPG.meta.json"),
        // Originals keep their extension last so they open in the right app.
        (CacheKind::Original, "42-1234-#-IMG_1234.JPG.orig.JPG"),
    ] {
        let path = cache.path_for(kind, KEY, &f);
        assert_eq!(path.parent(), Some(base.as_path()));
        assert_eq!(shape(&path), expected);
    }
    // Same input, same path; any change of handle, size, name, storage, folder or time,
    // another path.
    assert_eq!(
        cache.path_for(CacheKind::Thumb, KEY, &f),
        cache.path_for(CacheKind::Thumb, KEY, &f.clone())
    );
    let changed = |change: &dyn Fn(&mut CameraFile)| {
        let mut v = f.clone();
        change(&mut v);
        v
    };
    let variants = vec![
        changed(&|v| v.handle = 43),
        changed(&|v| v.size = 1235),
        changed(&|v| v.filename = "IMG_1235.JPG".into()),
        changed(&|v| v.storage_id = 0x0001_0001),
        changed(&|v| v.parent = 3),
        changed(&|v| v.folder = "DCIM/101MEDIA".into()),
        changed(&|v| v.captured_at = Some("2026-11-04T09:30:01".into())),
        changed(&|v| v.modified_at = None),
    ];
    for v in &variants {
        assert_ne!(
            cache.path_for(CacheKind::Thumb, KEY, v),
            cache.path_for(CacheKind::Thumb, KEY, &f)
        );
    }
    assert_ne!(
        cache.path_for(CacheKind::Thumb, "other-camera", &f),
        cache.path_for(CacheKind::Thumb, KEY, &f)
    );

    // Hostile keys and names stay inside the root, one folder per level.
    for (key, name) in [
        ("../../etc", "../../passwd"),
        ("a/b\\c", "x/y\\z.JPG"),
        ("", ""),
        (".", ".."),
        ("usb-1", "写真 1.JPG"),
        ("usb-1", "\u{0}\n.JPG"),
    ] {
        let path = cache.path_for(CacheKind::Original, key, &file(1, 2, name));
        let relative = path.strip_prefix(&root).expect("inside the root");
        assert_eq!(
            relative.components().count(),
            3,
            "{key:?}/{name:?}: {path:?}"
        );
        for part in relative.components() {
            let part = part.as_os_str().to_string_lossy();
            assert!(
                part.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c)),
                "{part}"
            );
            assert!(!part.starts_with('.'), "{part}");
        }
    }
    // Names that only differ in characters that had to go still get different entries.
    assert_ne!(
        cache.path_for(CacheKind::Thumb, KEY, &file(1, 2, "写真.JPG")),
        cache.path_for(CacheKind::Thumb, KEY, &file(1, 2, "寫真.JPG"))
    );
}

#[tokio::test]
async fn put_and_get_round_trip_atomically() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(7, 5, "IMG_0007.JPG");
    assert_eq!(cache.get(CacheKind::Thumb, KEY, &f).await, None);

    let path = cache
        .put(CacheKind::Thumb, KEY, &f, b"thumb bytes")
        .await
        .unwrap();
    assert_eq!(path, cache.path_for(CacheKind::Thumb, KEY, &f));
    assert_eq!(
        cache.get(CacheKind::Thumb, KEY, &f).await.as_deref(),
        Some(&b"thumb bytes"[..])
    );
    // Replacing an entry is atomic too.
    cache
        .put(CacheKind::Thumb, KEY, &f, b"newer")
        .await
        .unwrap();
    assert_eq!(
        cache.get(CacheKind::Thumb, KEY, &f).await.as_deref(),
        Some(&b"newer"[..])
    );
    assert_no_temp_files(cache.root());
    assert_eq!(files_under(cache.root()).len(), 1);

    // Kinds don't mix.
    assert_eq!(cache.get(CacheKind::Preview, KEY, &f).await, None);
}

#[tokio::test]
async fn originals_must_match_the_catalogue_size() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(7, 5, "IMG_0007.JPG");
    let err = cache
        .put(CacheKind::Original, KEY, &f, b"too long")
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Internal);
    assert!(files_under(cache.root()).is_empty());

    cache
        .put(CacheKind::Original, KEY, &f, b"12345")
        .await
        .unwrap();
    assert_eq!(
        cache.get(CacheKind::Original, KEY, &f).await.as_deref(),
        Some(&b"12345"[..])
    );
    // A truncated original on disk is a miss, not a short file.
    fs::write(cache.path_for(CacheKind::Original, KEY, &f), b"123").unwrap();
    assert_eq!(cache.get(CacheKind::Original, KEY, &f).await, None);

    // An empty camera file is a valid empty original; an empty thumbnail is a miss.
    let empty = file(8, 0, "EMPTY.JPG");
    cache
        .put(CacheKind::Original, KEY, &empty, b"")
        .await
        .unwrap();
    assert_eq!(
        cache.get(CacheKind::Original, KEY, &empty).await,
        Some(Vec::new())
    );
    fs::write(cache.path_for(CacheKind::Thumb, KEY, &empty), b"").unwrap();
    assert_eq!(cache.get(CacheKind::Thumb, KEY, &empty).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn get_or_make_runs_make_once_for_many_concurrent_callers() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(9, 100, "IMG_0009.JPG");
    let makes = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..64 {
        let (cache, f, makes) = (cache.clone(), f.clone(), makes.clone());
        tasks.push(tokio::spawn(async move {
            cache
                .get_or_make(CacheKind::Thumb, KEY, &f, || async {
                    makes.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok(b"made once".to_vec())
                })
                .await
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap(), b"made once");
    }
    assert_eq!(makes.load(Ordering::SeqCst), 1, "one make for 64 callers");
    assert_eq!(
        cache.get(CacheKind::Thumb, KEY, &f).await.as_deref(),
        Some(&b"made once"[..])
    );

    // Later callers are served from disk without making anything.
    let again = cache
        .get_or_make(CacheKind::Thumb, KEY, &f, || async {
            makes.fetch_add(1, Ordering::SeqCst);
            Ok(b"made twice".to_vec())
        })
        .await
        .unwrap();
    assert_eq!(again, b"made once");
    assert_eq!(makes.load(Ordering::SeqCst), 1);
    assert_no_temp_files(cache.root());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn get_or_make_shares_a_failure_then_tries_again() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(10, 100, "IMG_0010.JPG");
    let makes = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let (cache, f, makes) = (cache.clone(), f.clone(), makes.clone());
        tasks.push(tokio::spawn(async move {
            cache
                .get_or_make(CacheKind::Preview, KEY, &f, || async {
                    makes.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Err(CoreError::new(ErrorKind::Busy, "The camera is busy."))
                })
                .await
        }));
    }
    for task in tasks {
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Busy);
    }
    assert_eq!(makes.load(Ordering::SeqCst), 1, "the failure was shared");
    assert_eq!(cache.get(CacheKind::Preview, KEY, &f).await, None);

    // Nothing was cached, so the next caller makes it again.
    let made = cache
        .get_or_make(CacheKind::Preview, KEY, &f, || async {
            makes.fetch_add(1, Ordering::SeqCst);
            Ok(b"second try".to_vec())
        })
        .await
        .unwrap();
    assert_eq!(made, b"second try");
    assert_eq!(makes.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn different_entries_are_made_independently() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let makes = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for handle in 0..8u32 {
        for kind in [CacheKind::Thumb, CacheKind::Preview] {
            let (cache, makes) = (cache.clone(), makes.clone());
            let f = file(handle, 10, "R.JPG");
            tasks.push(tokio::spawn(async move {
                cache
                    .get_or_make(kind, KEY, &f, || async {
                        makes.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        Ok(format!("{handle}-{kind:?}").into_bytes())
                    })
                    .await
                    .map(|bytes| (handle, kind, bytes))
            }));
        }
    }
    for task in tasks {
        let (handle, kind, bytes) = task.await.unwrap().unwrap();
        assert_eq!(bytes, format!("{handle}-{kind:?}").into_bytes());
    }
    assert_eq!(makes.load(Ordering::SeqCst), 16);
}

#[tokio::test]
async fn forget_removes_every_kind_for_one_file() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let gone = file(1, 3, "IMG_0001.JPG");
    let kept = file(2, 3, "IMG_0002.JPG");
    for f in [&gone, &kept] {
        for kind in [CacheKind::Thumb, CacheKind::Preview, CacheKind::Meta] {
            cache.put(kind, KEY, f, b"x").await.unwrap();
        }
        cache
            .put(CacheKind::Original, KEY, f, b"abc")
            .await
            .unwrap();
    }
    cache.forget(KEY, &gone).await;
    for kind in [
        CacheKind::Thumb,
        CacheKind::Preview,
        CacheKind::Meta,
        CacheKind::Original,
    ] {
        assert_eq!(cache.get(kind, KEY, &gone).await, None, "{kind:?}");
        assert!(cache.get(kind, KEY, &kept).await.is_some(), "{kind:?}");
    }
    // Forgetting twice, or something never cached, is fine.
    cache.forget(KEY, &gone).await;
    cache.forget("never-seen", &kept).await;
}

fn age(cache: &Cache, kind: CacheKind, f: &CameraFile, by: Duration) {
    set_mtime(&cache.path_for(kind, KEY, f), SystemTime::now() - by);
}

#[tokio::test]
async fn prune_evicts_least_recently_used_originals_to_fit() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let files: Vec<CameraFile> = (1..=4).map(|h| file(h, 1000, "R.JPG")).collect();
    for (i, f) in files.iter().enumerate() {
        cache
            .put(CacheKind::Original, KEY, f, &vec![i as u8; 1000])
            .await
            .unwrap();
        cache.put(CacheKind::Thumb, KEY, f, b"t").await.unwrap();
        // File 1 was used longest ago, file 4 most recently.
        age(&cache, CacheKind::Original, f, HOUR * (5 - i as u32));
    }
    cache.prune(2500, 30).await.unwrap();
    let present: Vec<bool> = {
        let mut out = Vec::new();
        for f in &files {
            out.push(cache.get(CacheKind::Original, KEY, f).await.is_some());
        }
        out
    };
    assert_eq!(present, [false, false, true, true]);
    for f in &files {
        assert!(
            cache.get(CacheKind::Thumb, KEY, f).await.is_some(),
            "small entries don't count towards the limit"
        );
    }

    // A generous limit keeps everything; a zero limit drops every original.
    cache.prune(10_000, 30).await.unwrap();
    assert!(cache
        .get(CacheKind::Original, KEY, &files[3])
        .await
        .is_some());
    cache.prune(0, 30).await.unwrap();
    for f in &files {
        assert_eq!(cache.get(CacheKind::Original, KEY, f).await, None);
    }
}

#[tokio::test]
async fn prune_drops_anything_older_than_the_age_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let old = file(1, 1, "OLD.JPG");
    let fresh = file(2, 1, "NEW.JPG");
    for f in [&old, &fresh] {
        cache.put(CacheKind::Thumb, KEY, f, b"t").await.unwrap();
        cache.put(CacheKind::Meta, KEY, f, b"{}").await.unwrap();
        cache.put(CacheKind::Original, KEY, f, b"o").await.unwrap();
    }
    for kind in [CacheKind::Thumb, CacheKind::Meta, CacheKind::Original] {
        age(&cache, kind, &old, DAY * 31);
        age(&cache, kind, &fresh, DAY * 29);
    }
    cache.prune(u64::MAX, 30).await.unwrap();
    for kind in [CacheKind::Thumb, CacheKind::Meta, CacheKind::Original] {
        assert_eq!(cache.get(kind, KEY, &old).await, None, "{kind:?}");
        assert!(cache.get(kind, KEY, &fresh).await.is_some(), "{kind:?}");
    }
}

#[tokio::test]
async fn prune_leaves_active_temp_files_and_clears_stale_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(1, 1, "R.JPG");
    cache.put(CacheKind::Thumb, KEY, &f, b"t").await.unwrap();
    let dir = cache
        .path_for(CacheKind::Thumb, KEY, &f)
        .parent()
        .unwrap()
        .to_path_buf();
    let active = dir.join(".1-1-R.JPG.orig.JPG.123-0.tmp");
    let stale = dir.join(".1-1-R.JPG.orig.JPG.123-1.tmp");
    fs::write(&active, b"downloading").unwrap();
    fs::write(&stale, b"left by a crash").unwrap();
    set_mtime(&stale, SystemTime::now() - HOUR * 2);

    // Even "drop everything" leaves a temp file that may still be written.
    cache.prune(0, 0).await.unwrap();
    assert!(active.exists());
    assert!(!stale.exists());
    assert_eq!(cache.get(CacheKind::Thumb, KEY, &f).await, None);
}

#[tokio::test]
async fn prune_removes_folders_it_empties() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(1, 1, "R.JPG");
    cache.put(CacheKind::Thumb, KEY, &f, b"t").await.unwrap();
    let mut other = file(2, 1, "S.JPG");
    other.storage_id = 0x0001_0001;
    cache
        .put(CacheKind::Thumb, "other", &other, b"t")
        .await
        .unwrap();
    age(&cache, CacheKind::Thumb, &f, DAY * 40);
    cache.prune(u64::MAX, 30).await.unwrap();
    assert!(
        !cache.root().join(KEY).exists(),
        "an emptied camera folder goes"
    );
    assert!(cache.root().join("other").join("00010001").is_dir());
    assert!(cache.root().is_dir(), "the root stays");
}

#[tokio::test]
async fn prune_leaves_unknown_files_until_they_age_out() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    let f = file(1, 1, "R.JPG");
    cache.put(CacheKind::Thumb, KEY, &f, b"t").await.unwrap();
    let dir = cache
        .path_for(CacheKind::Thumb, KEY, &f)
        .parent()
        .unwrap()
        .to_path_buf();
    let finder = dir.join(".DS_Store");
    fs::write(&finder, b"finder").unwrap();
    cache.prune(0, 30).await.unwrap();
    assert!(finder.exists(), "not an original, so not size-limited");
    set_mtime(&finder, SystemTime::now() - DAY * 60);
    cache.prune(0, 30).await.unwrap();
    assert!(!finder.exists());
}

#[tokio::test]
async fn prune_of_an_empty_cache_is_fine() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = cache(tmp.path());
    cache.prune(0, 0).await.unwrap();
    // Stray files at the top level are not the cache's business.
    fs::write(cache.root().join("README"), b"x").unwrap();
    cache.prune(0, 0).await.unwrap();
    assert!(cache.root().join("README").exists());
}
