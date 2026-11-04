use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::AtomicUsize;

use super::*;
use crate::camera::mock::{MockCamera, MockOptions};
use crate::camera::Camera;
use crate::catalog::build_items;
use crate::model::{CatalogOptions, FileFormat, ItemKind, StorageKind};

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
}

/// Stand-in JPEG: real marker structure (SOI, APP1, COM, SOS, EOI) with the parameters
/// spelled out in the COM segment so tests can read them back.
fn fake_jpeg(width: u32, height: u32, seed: u32, exif: &FixtureExif) -> Vec<u8> {
    let text = format!(
        "jpeg {width}x{height} seed {seed} orientation {} date {} thumbnail {}",
        exif.orientation, exif.date_time_original, exif.with_thumbnail
    );
    let mut out = vec![0xFF, 0xD8];
    for (marker, payload) in [(0xE1, format!("Exif\0\0{text}")), (0xFE, text)] {
        let len = u16::try_from(payload.len() + 2).unwrap();
        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload.as_bytes());
    }
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0x12, 0x34, 0xFF, 0xD9]);
    out
}

fn fake_dng(preview: &[u8], width: u32, height: u32, exif: &FixtureExif) -> Vec<u8> {
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(
        format!(
            "dng preview {width}x{height} orientation {} date {}\n",
            exif.orientation, exif.date_time_original
        )
        .as_bytes(),
    );
    out.extend_from_slice(preview);
    out
}

fn fakes() -> Encoders<'static> {
    Encoders {
        jpeg: &fake_jpeg,
        dng: &fake_dng,
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn relative_files(dir: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

fn expected_files() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for shot in SHOTS {
        let base = format!("{}/{}/{}", shot.storage, shot.folder, shot.stem());
        if shot.files.has_jpeg() {
            out.insert(format!("{base}.JPG"));
        }
        if shot.files.has_dng() {
            out.insert(format!("{base}.DNG"));
        }
        if shot.files == Files::Movie {
            out.insert(format!("{base}.MOV"));
        }
    }
    out
}

fn shot(number: u32) -> &'static Shot {
    SHOTS.iter().find(|s| s.number == number).unwrap()
}

fn mtime_text(path: &Path) -> String {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    chrono::DateTime::<Local>::from(modified)
        .format("%Y:%m:%d %H:%M:%S")
        .to_string()
}

#[test]
fn plan_matches_the_documented_layout() {
    let internal: Vec<&Shot> = SHOTS
        .iter()
        .filter(|s| s.storage == INTERNAL_MEMORY)
        .collect();
    let sd: Vec<&Shot> = SHOTS.iter().filter(|s| s.storage == SD_CARD).collect();
    assert_eq!(internal.len(), 19);
    assert_eq!(sd.len(), 6);
    assert!(internal.iter().all(|s| s.folder == "DCIM/100MEDIA"));
    assert!(sd
        .iter()
        .all(|s| s.folder == "DCIM/101MEDIA" && s.files == Files::Jpeg));
    assert_eq!(storage_names(), vec![INTERNAL_MEMORY, SD_CARD]);

    let pairs = internal
        .iter()
        .filter(|s| s.files == Files::JpegAndDng)
        .count();
    assert!(pairs >= 3, "several RAW+JPEG pairs");
    assert_eq!(internal.iter().filter(|s| s.files == Files::Dng).count(), 1);
    assert_eq!(SHOTS.iter().filter(|s| s.files == Files::Movie).count(), 1);

    let portraits: Vec<&Shot> = SHOTS.iter().filter(|s| s.orientation != 1).collect();
    assert_eq!(portraits.len(), 1);
    assert_eq!(portraits[0].orientation, 6);

    let protected: Vec<&Shot> = SHOTS.iter().filter(|s| s.protected).collect();
    assert_eq!(protected.len(), 1);
    assert_eq!(
        protected[0].files,
        Files::Jpeg,
        "the protected shot is a single JPEG"
    );

    let numbers: Vec<u32> = SHOTS.iter().map(|s| s.number).collect();
    assert_eq!(
        numbers,
        (1..=SHOTS.len() as u32).collect::<Vec<_>>(),
        "files are numbered in order, internal memory first"
    );
    assert_eq!(shot(1).stem(), "IMG_0001");
    assert_eq!(shot(25).stem(), "IMG_0025");

    let focal_lengths: BTreeSet<u32> = SHOTS.iter().map(|s| s.focal_35mm).collect();
    assert_eq!(
        focal_lengths,
        BTreeSet::from([24, 28, 35, 50, 85]),
        "focal-length crops meet shots wider than, as wide as and longer than they emulate"
    );
    for focal in focal_lengths {
        let photos = SHOTS
            .iter()
            .filter(|s| s.focal_35mm == focal && s.files != Files::Movie)
            .count();
        assert!(photos >= 3, "{photos} photos at {focal} mm");
    }

    let days: BTreeSet<u64> = SHOTS.iter().map(|s| s.days_ago).collect();
    assert_eq!(
        days,
        BTreeSet::from([1, 2, 3]),
        "three recent days, none in the future"
    );
    for shot in SHOTS {
        let (h, m, s) = shot.time;
        assert!(
            NaiveTime::from_hms_opt(h, m, s).is_some(),
            "{} has a valid time",
            shot.stem()
        );
        // Clear of the small hours, when daylight saving changes happen.
        assert!(
            (6..23).contains(&h),
            "{} is taken at a normal hour",
            shot.stem()
        );
        assert!(shot.size.0 >= shot.size.1, "pixels are stored landscape");
    }
    let hours: BTreeSet<u32> = SHOTS.iter().map(|s| s.time.0).collect();
    assert!(hours.iter().any(|&h| h < 9) && hours.iter().any(|&h| (12..17).contains(&h)));
    assert!(
        hours.iter().any(|&h| h >= 21),
        "morning, afternoon and night shots"
    );

    let full_size = SHOTS.iter().filter(|s| s.size == (3000, 2000)).count();
    assert!(full_size > SHOTS.len() / 2, "most images are ~3000x2000");
}

#[test]
fn generates_the_layout_with_matching_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("demo");
    ensure_with(&dir, today(), 1, &fakes()).unwrap();

    assert_eq!(relative_files(&dir), expected_files());
    let leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(
        leftovers.is_empty(),
        "no staging folder left: {leftovers:?}"
    );

    for shot in SHOTS {
        let taken = shot.taken(today());
        let date = taken.format("%Y:%m:%d %H:%M:%S").to_string();
        assert_eq!(taken.date(), today() - Days::new(shot.days_ago));
        let base = dir.join(shot.storage).join(shot.folder).join(shot.stem());
        let mut paths = Vec::new();

        if shot.files.has_jpeg() {
            let path = base.with_extension("JPG");
            let jpeg = text(&fs::read(&path).unwrap());
            let expected = format!(
                "jpeg {}x{} seed {} orientation {} date {date} thumbnail true",
                shot.size.0, shot.size.1, shot.number, shot.orientation
            );
            assert!(jpeg.contains(&expected), "{jpeg}");
            assert!(jpeg.contains("Exif\0\0"), "camera JPEGs keep their EXIF");
            paths.push(path);
        }
        if shot.files.has_dng() {
            let path = base.with_extension("DNG");
            let dng = text(&fs::read(&path).unwrap());
            let (pw, ph) = fit_long_edge(shot.size.0, shot.size.1, DNG_PREVIEW_LONG_EDGE);
            assert_eq!(pw.max(ph), 1600);
            assert!(dng.starts_with(&format!(
                "II*\0dng preview {pw}x{ph} orientation {} date {date}\n",
                shot.orientation
            )));
            assert!(
                dng.contains(&format!(
                    "jpeg {pw}x{ph} seed {} orientation 1 date {date} thumbnail false",
                    shot.number
                )),
                "the preview is the same picture, stored upright: {dng}"
            );
            assert!(
                !dng.contains("Exif\0\0"),
                "the embedded preview has no EXIF of its own"
            );
            paths.push(path);
        }
        if shot.files == Files::Movie {
            let path = base.with_extension("MOV");
            let movie = fs::read(&path).unwrap();
            assert_eq!(&movie[4..12], b"ftypqt  ");
            assert!(movie.len() < 64 * 1024, "the movie stays tiny");
            let movie_text = text(&movie);
            assert!(
                movie_text.contains("jpeg 320x180 seed 10 orientation 1"),
                "{movie_text}"
            );
            assert!(!movie_text.contains("Exif\0\0"));
            paths.push(path);
        }

        for path in paths {
            assert_eq!(
                mtime_text(&path),
                date,
                "{} has the capture time as mtime",
                path.display()
            );
            let read_only = fs::metadata(&path).unwrap().permissions().readonly();
            assert_eq!(read_only, shot.protected, "{}", path.display());
        }
    }
}

#[tokio::test]
async fn mock_camera_serves_the_demo_layout() {
    let tmp = tempfile::tempdir().unwrap();
    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    let cam = MockCamera::open(tmp.path(), MockOptions::default()).unwrap();

    let details = cam.details().await.unwrap();
    let storages: Vec<(u32, &str, StorageKind)> = details
        .storages
        .iter()
        .map(|s| (s.id, s.label.as_str(), s.kind))
        .collect();
    assert_eq!(
        storages,
        vec![
            (0x0001_0001, INTERNAL_MEMORY, StorageKind::Internal),
            (0x0002_0001, SD_CARD, StorageKind::Removable)
        ]
    );

    let mut files = Vec::new();
    for storage in &details.storages {
        files.extend(cam.list_files(storage.id, &|_| {}).await.unwrap());
    }
    assert_eq!(files.len(), expected_files().len());
    assert_eq!(
        files.iter().filter(|f| f.format == FileFormat::Dng).count(),
        6
    );
    let protected: Vec<&str> = files
        .iter()
        .filter(|f| f.protected)
        .map(|f| f.filename.as_str())
        .collect();
    assert_eq!(protected, vec!["IMG_0009.JPG"]);
    for file in &files {
        let number: u32 = file.stem().strip_prefix("IMG_").unwrap().parse().unwrap();
        let expected = shot(number)
            .taken(today())
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        assert_eq!(
            file.captured_at.as_deref(),
            Some(expected.as_str()),
            "{}",
            file.filename
        );
    }

    let items = build_items(
        &files,
        CatalogOptions {
            pair_raw_jpeg: true,
        },
    );
    assert_eq!(items.len(), SHOTS.len());
    assert_eq!(items.first().unwrap().base_name, "IMG_0019", "newest first");
    assert_eq!(items.last().unwrap().base_name, "IMG_0001", "oldest last");
    assert_eq!(items.iter().filter(|i| i.has_raw && i.has_jpeg).count(), 5);
    assert_eq!(
        items.iter().filter(|i| i.kind == ItemKind::Video).count(),
        1
    );
    let raw_only = items.iter().find(|i| i.base_name == "IMG_0012").unwrap();
    assert!(raw_only.has_raw && !raw_only.has_jpeg);
}

#[test]
fn existing_content_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let storage = tmp.path().join("My card/DCIM");
    fs::create_dir_all(&storage).unwrap();
    fs::write(storage.join("KEEP.JPG"), b"mine").unwrap();

    assert_eq!(run_counting(tmp.path()), 0);
    assert_eq!(
        relative_files(tmp.path()),
        BTreeSet::from(["My card/DCIM/KEEP.JPG".to_owned()])
    );
}

/// What the demo of earlier versions left in `dir`: each of `storages` with some of its shots
/// (`with_files`, one of them protected as the old demo did), or only the folders once every
/// photo was deleted in the app.
fn write_old_layout(dir: &Path, storages: &[OldStorage], with_files: bool) {
    for old in storages {
        let folder = dir.join(old.storage).join("DCIM").join(old.folder);
        fs::create_dir_all(&folder).unwrap();
        if !with_files {
            continue;
        }
        let (first, last) = old.numbers;
        let names = [
            format!("R{first:07}.JPG"),
            format!("R{first:07}.DNG"),
            format!("R{last:07}.JPG"),
        ];
        for name in &names {
            fs::write(folder.join(name), b"old").unwrap();
        }
        let protected = folder.join(&names[2]);
        let mut perms = fs::metadata(&protected).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&protected, perms).unwrap();
    }
}

fn hidden_entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect()
}

/// `ensure_with` with encoders that count how many images they make.
fn run_counting(dir: &Path) -> usize {
    let calls = AtomicUsize::new(0);
    let counting_jpeg = |w: u32, h: u32, seed: u32, exif: &FixtureExif| {
        calls.fetch_add(1, Ordering::SeqCst);
        fake_jpeg(w, h, seed, exif)
    };
    let encoders = Encoders {
        jpeg: &counting_jpeg,
        dng: &fake_dng,
    };
    ensure_with(dir, today(), 1, &encoders).unwrap();
    calls.load(Ordering::SeqCst)
}

#[test]
fn the_old_layout_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    write_old_layout(tmp.path(), &OLD_LAYOUT, true);
    let old_folder = tmp.path().join("Internal memory/DCIM/100RICOH");
    fs::write(old_folder.join("R0001010.MOV"), b"old movie").unwrap();
    // Files Finder leaves behind don't count as content.
    fs::write(old_folder.join(".DS_Store"), b"finder").unwrap();
    fs::write(tmp.path().join("SD card/.DS_Store"), b"finder").unwrap();
    // A storage the old demo never made stays as it is.
    fs::create_dir_all(tmp.path().join("My card/DCIM")).unwrap();
    fs::write(tmp.path().join("My card/DCIM/KEEP.JPG"), b"mine").unwrap();
    assert_eq!(old_layout_storages(tmp.path()), [INTERNAL_MEMORY, SD_CARD]);

    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();

    let mut expected = expected_files();
    expected.insert("My card/DCIM/KEEP.JPG".to_owned());
    assert_eq!(relative_files(tmp.path()), expected);
    let leftovers = hidden_entries(tmp.path());
    assert!(leftovers.is_empty(), "nothing hidden left: {leftovers:?}");
    assert!(old_layout_storages(tmp.path()).is_empty());

    // Replaced once: the next run finds current content and leaves it alone.
    assert_eq!(run_counting(tmp.path()), 0);
    assert_eq!(relative_files(tmp.path()), expected);
}

#[test]
fn an_emptied_old_layout_is_replaced_too() {
    // Every photo deleted in the app, and only one of the old storages there.
    let tmp = tempfile::tempdir().unwrap();
    write_old_layout(tmp.path(), &OLD_LAYOUT[..1], false);
    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    assert_eq!(relative_files(tmp.path()), expected_files());
    assert!(hidden_entries(tmp.path()).is_empty());
    assert!(!tmp.path().join("Internal memory/DCIM/100RICOH").exists());
}

#[test]
fn an_old_layout_with_other_files_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    write_old_layout(tmp.path(), &OLD_LAYOUT[..1], true);
    assert_eq!(old_layout_storages(tmp.path()), [INTERNAL_MEMORY]);
    // A camera's own photo copied in by hand, named the way the old demo named its shots.
    let copied = tmp
        .path()
        .join("Internal memory/DCIM/100RICOH/R0001234.JPG");
    fs::write(&copied, b"a real photo").unwrap();
    let before = relative_files(tmp.path());
    assert_eq!(run_counting(tmp.path()), 0, "nothing is generated");
    assert_eq!(relative_files(tmp.path()), before);
    fs::remove_file(&copied).unwrap();

    // The same for any other folder in the storage.
    for extra in ["Internal memory/MISC", "Internal memory/DCIM/102RICOH"] {
        let extra = tmp.path().join(extra);
        fs::create_dir(&extra).unwrap();
        assert!(old_layout_storages(tmp.path()).is_empty(), "{extra:?}");
        fs::remove_dir(&extra).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn links_in_an_old_layout_keep_it() {
    let tmp = tempfile::tempdir().unwrap();
    write_old_layout(tmp.path(), &OLD_LAYOUT[1..], false);
    let elsewhere = tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(
        &elsewhere,
        tmp.path().join("SD card/DCIM/101RICOH/R0002001.JPG"),
    )
    .unwrap();
    assert!(old_layout_storages(tmp.path()).is_empty());
}

#[test]
fn old_shot_names_are_matched_exactly() {
    let [internal, card] = &OLD_LAYOUT;
    for name in [
        "R0001001.JPG",
        "R0001001.DNG",
        "R0001010.MOV",
        "R0001019.JPG",
    ] {
        assert!(internal.is_shot(name), "{name}");
        assert!(!card.is_shot(name), "{name}");
    }
    assert!(card.is_shot("R0002001.JPG") && card.is_shot("R0002006.JPG"));
    for name in [
        "R0001000.JPG",
        "R0001020.JPG",
        "R0002001.JPG",
        "r0001001.jpg",
        "R0001001.jpg",
        "R0001001.JPG.bak",
        "R0001001.TXT",
        "R001001.JPG",
        "R00010011.JPG",
        "R000100A.JPG",
        "IMG_0001.JPG",
        "R0001001",
    ] {
        assert!(!internal.is_shot(name), "{name}");
    }
}

#[test]
fn hidden_folders_and_plain_files_do_not_count_as_content() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join(".cache")).unwrap();
    fs::write(tmp.path().join("notes.txt"), b"x").unwrap();
    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    assert!(tmp.path().join(INTERNAL_MEMORY).is_dir());
    assert!(tmp.path().join(SD_CARD).is_dir());
}

#[test]
fn second_run_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    let snapshot = |dir: &Path| {
        relative_files(dir)
            .into_iter()
            .map(|rel| {
                let path = dir.join(&rel);
                (
                    rel,
                    fs::read(&path).unwrap(),
                    fs::metadata(&path).unwrap().modified().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot(tmp.path());

    let calls = AtomicUsize::new(0);
    let counting_jpeg = |w: u32, h: u32, seed: u32, exif: &FixtureExif| {
        calls.fetch_add(1, Ordering::SeqCst);
        fake_jpeg(w, h, seed, exif)
    };
    let later = today() + Days::new(30);
    ensure_with(
        tmp.path(),
        later,
        1,
        &Encoders {
            jpeg: &counting_jpeg,
            dng: &fake_dng,
        },
    )
    .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(snapshot(tmp.path()), before);
}

#[test]
fn old_staging_folders_are_cleaned_up_and_fresh_ones_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join(format!("{STAGING_PREFIX}old"));
    let fresh = tmp.path().join(format!("{STAGING_PREFIX}busy"));
    for dir in [&old, &fresh] {
        fs::create_dir_all(dir.join("Internal memory")).unwrap();
    }
    let hour_ago = FileTime::from_system_time(SystemTime::now() - Duration::from_secs(3600));
    filetime::set_file_mtime(&old, hour_ago).unwrap();

    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    assert!(!old.exists(), "an interrupted run's folder is removed");
    assert!(fresh.exists(), "a folder that may still be in use is kept");
}

#[test]
fn a_panicking_encoder_leaves_no_partial_camera() {
    let tmp = tempfile::tempdir().unwrap();
    let exploding = |w: u32, h: u32, seed: u32, exif: &FixtureExif| {
        if seed == 16 {
            panic!("encoder exploded on {seed}");
        }
        fake_jpeg(w, h, seed, exif)
    };
    let encoders = Encoders {
        jpeg: &exploding,
        dng: &fake_dng,
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        ensure_with(tmp.path(), today(), 1, &encoders)
    }));
    let panic = result.expect_err("the panic reaches the caller");
    let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert_eq!(
        message, "encoder exploded on 16",
        "the original panic message is kept"
    );
    assert_eq!(
        fs::read_dir(tmp.path()).unwrap().count(),
        0,
        "nothing is left behind"
    );

    // The next attempt starts from scratch and succeeds.
    ensure_with(tmp.path(), today(), 1, &fakes()).unwrap();
    assert_eq!(relative_files(tmp.path()), expected_files());
}

#[cfg(unix)]
#[test]
fn an_unwritable_folder_is_a_clear_error() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("locked");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let writable_anyway = fs::write(dir.join("probe"), b"x").is_ok();
    let result = ensure_with(&dir, today(), 1, &fakes());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if writable_anyway {
        // Running as root: permissions don't apply, so there is nothing to check.
        return;
    }
    let err = result.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Io);
    assert_eq!(err.message, "Couldn't create the demo photos.");
    assert!(err.detail.unwrap().contains("locked"));
}

#[test]
fn without_app1_drops_only_exif_segments() {
    let jpeg = [
        &[0xFF, 0xD8][..],
        &[0xFF, 0xE0, 0x00, 0x04, b'J', b'F'], // APP0 kept
        &[0xFF, 0xE1, 0x00, 0x06, b'E', b'x', b'i', b'f'], // APP1 dropped
        &[0xFF, 0xFF, 0xDB, 0x00, 0x03, 0x07], // fill byte, then DQT kept
        &[0xFF, 0xE1, 0x00, 0x02],             // empty APP1 dropped
        &[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xE1, 0x00, 0x02, 0xFF, 0xD9], // scan copied as is
    ]
    .concat();
    let stripped = without_app1(jpeg);
    let expected = [
        &[0xFF, 0xD8][..],
        &[0xFF, 0xE0, 0x00, 0x04, b'J', b'F'],
        &[0xFF, 0xDB, 0x00, 0x03, 0x07],
        &[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xE1, 0x00, 0x02, 0xFF, 0xD9],
    ]
    .concat();
    assert_eq!(stripped, expected);
}

#[test]
fn without_app1_returns_malformed_input_unchanged() {
    for input in [
        b"not a jpeg".to_vec(),
        vec![0xFF, 0xD8],
        vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00],
        vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x40, 0x01],
        vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x01, 0xFF, 0xD9],
        vec![0xFF, 0xD8, 0x12, 0x34],
    ] {
        assert_eq!(without_app1(input.clone()), input);
    }
}

#[test]
fn fit_long_edge_keeps_the_aspect_ratio() {
    assert_eq!(fit_long_edge(3000, 2000, 1600), (1600, 1067));
    assert_eq!(fit_long_edge(2000, 3000, 1600), (1067, 1600));
    assert_eq!(fit_long_edge(3000, 1688, 1600), (1600, 900));
    assert_eq!(
        fit_long_edge(1000, 500, 1600),
        (1000, 500),
        "never upscales"
    );
    assert_eq!(fit_long_edge(10_000, 1, 100), (100, 1));
}

#[test]
fn capture_times_round_trip_through_the_local_clock() {
    for shot in SHOTS {
        let taken = shot.taken(today());
        let back = chrono::DateTime::<Local>::from(local_system_time(taken)).naive_local();
        assert_eq!(back, taken);
    }
}

// The tests below run the real image fixtures from `crate::imaging`.

/// Pixel size from a JPEG header.
fn jpeg_size(bytes: &[u8]) -> (u32, u32) {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .unwrap()
        .into_dimensions()
        .unwrap()
}

#[test]
fn real_images_are_valid_and_carry_their_metadata() {
    use crate::imaging::{dng_preview, embedded_thumbnail, exif_summary};

    let tmp = tempfile::tempdir().unwrap();
    let divisor = 8;
    ensure_with(
        tmp.path(),
        today(),
        divisor,
        &Encoders {
            jpeg: &synthetic_jpeg,
            dng: &synthetic_dng,
        },
    )
    .unwrap();
    assert_eq!(relative_files(tmp.path()), expected_files());

    for shot in SHOTS {
        let base = tmp
            .path()
            .join(shot.storage)
            .join(shot.folder)
            .join(shot.stem());
        let date = shot.taken(today()).format("%Y-%m-%dT%H:%M:%S").to_string();
        let (width, height) = (shot.size.0 / divisor, shot.size.1 / divisor);
        if shot.files.has_jpeg() {
            let jpeg = fs::read(base.with_extension("JPG")).unwrap();
            assert_eq!(jpeg_size(&jpeg), (width, height));
            let exif = exif_summary(&jpeg).expect("JPEG has EXIF");
            assert_eq!(exif.make.as_deref(), Some(MAKE));
            assert_eq!(exif.model.as_deref(), Some(MODEL));
            assert_eq!(exif.orientation.unwrap_or(1), shot.orientation);
            assert_eq!(exif.iso, Some(shot.iso));
            assert_eq!(exif.focal_length_35mm, Some(shot.focal_35mm));
            let focal = exif.focal_length_mm.expect("FocalLength");
            assert!(
                (focal - shot.focal_35mm as f32 / CROP_FACTOR).abs() < 0.06,
                "{focal} mm for {} mm equivalent",
                shot.focal_35mm
            );
            assert!(exif
                .captured_at
                .as_deref()
                .is_some_and(|d| d.starts_with(&date)));
            assert!(embedded_thumbnail(&jpeg[..jpeg.len().min(128 * 1024)]).is_some());
        }
        if shot.files.has_dng() {
            let dng = fs::read(base.with_extension("DNG")).unwrap();
            let preview = dng_preview(&dng).expect("DNG has a preview");
            let expected = fit_long_edge(width, height, DNG_PREVIEW_LONG_EDGE / divisor);
            assert_eq!((preview.width, preview.height), expected);
            assert_eq!(jpeg_size(&preview.jpeg), expected);
            assert_eq!(preview.orientation, shot.orientation);
        }
        if shot.files == Files::Movie {
            let movie = fs::read(base.with_extension("MOV")).unwrap();
            let frame_start = 28;
            let frame_len = u32::from_be_bytes(movie[20..24].try_into().unwrap()) as usize - 8;
            let frame = &movie[frame_start..frame_start + frame_len];
            assert_eq!(
                jpeg_size(frame),
                (MOVIE_FRAME.0 / divisor, MOVIE_FRAME.1 / divisor)
            );
        }
    }
}

#[tokio::test]
async fn full_size_demo_is_quick_and_realistic() {
    let tmp = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    ensure_demo_assets(tmp.path()).unwrap();
    let elapsed = started.elapsed();
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < Duration::from_secs(5),
            "generation took {elapsed:?}"
        );
    }

    let jpeg = fs::read(
        tmp.path()
            .join("Internal memory/DCIM/100MEDIA/IMG_0001.JPG"),
    )
    .unwrap();
    assert_eq!(jpeg_size(&jpeg), (3000, 2000));
    let dng = fs::read(
        tmp.path()
            .join("Internal memory/DCIM/100MEDIA/IMG_0002.DNG"),
    )
    .unwrap();
    let preview = crate::imaging::dng_preview(&dng).unwrap();
    assert_eq!((preview.width, preview.height), (1600, 1067));

    let again = std::time::Instant::now();
    ensure_demo_assets(tmp.path()).unwrap();
    assert!(
        again.elapsed() < Duration::from_millis(500),
        "a second call doesn't regenerate"
    );

    let cam = MockCamera::open(tmp.path(), MockOptions::default()).unwrap();
    let handle = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0006.JPG")
        .unwrap();
    let thumb = cam
        .camera_thumbnail(handle)
        .await
        .unwrap()
        .expect("JPEG thumbnail");
    assert!(thumb.starts_with(&[0xFF, 0xD8]));
    let movie = cam
        .handle_of("Internal memory/DCIM/100MEDIA/IMG_0010.MOV")
        .unwrap();
    assert_eq!(cam.camera_thumbnail(movie).await.unwrap(), None);
}
