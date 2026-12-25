//! MediaService against a MockCamera: thumbnails (head, camera thumbnail, preview fallback),
//! previews (JPEG, PNG, RAW by ranged reads and by full download), originals (shared,
//! size-checked, cancellable) and metadata.

mod imaging_support;
mod media_support;

use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use openptp_core::camera::mock::MockOptions;
use openptp_core::imaging::fixtures::{
    synthetic_dng, synthetic_dng_with, synthetic_jpeg, synthetic_png, synthetic_raw,
    DngFixtureOptions, FixtureExif, RawKind,
};
use openptp_core::imaging::{
    crop_source_size, locate_previews, orientation_of, raw_preview, PREVIEW_MAX_EDGE,
    THUMB_MAX_EDGE,
};
use openptp_core::media::MediaService;
use openptp_core::model::FileFormat;
use openptp_core::{CancelToken, ErrorKind};

use imaging_support::{decode_rgb, expected_markers, markers};
use media_support::{assert_no_temp_files, bytes, camera, files_under, media, Probe};

const LANDSCAPE: &str = "Internal memory/DCIM/100MEDIA/IMG_0001.JPG";
const PORTRAIT: &str = "Internal memory/DCIM/100MEDIA/IMG_0002.JPG";
const RAW: &str = "Internal memory/DCIM/100MEDIA/IMG_0003.DNG";
const MOVIE: &str = "Internal memory/DCIM/100MEDIA/IMG_0004.MOV";
const GRAPHIC: &str = "Internal memory/DCIM/100MEDIA/IMG_0005.PNG";
const WIDE: &str = "Internal memory/DCIM/100MEDIA/IMG_0006.JPG";
const BROKEN_RAW: &str = "Internal memory/DCIM/100MEDIA/IMG_0007.DNG";
const BIG: &str = "Internal memory/DCIM/100MEDIA/IMG_0008.MOV";

/// The DNG preview's stored size; the DNG's orientation 8 shows it portrait.
const RAW_PREVIEW: (u32, u32) = (2000, 1500);
const DNG_HEAD: usize = 256 * 1024;

fn exif(orientation: u16) -> FixtureExif {
    FixtureExif {
        orientation,
        ..FixtureExif::default()
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    cam: Arc<Probe>,
    media: Arc<MediaService>,
    cache_dir: std::path::PathBuf,
    dng: Vec<u8>,
}

/// The camera's files (path and bytes) and the DNG among them.
type Generated = (Vec<(String, Vec<u8>)>, Vec<u8>);

/// The camera's files, generated once for all tests in this binary.
fn files() -> &'static Generated {
    static FILES: OnceLock<Generated> = OnceLock::new();
    FILES.get_or_init(|| {
        let preview = synthetic_jpeg(
            RAW_PREVIEW.0,
            RAW_PREVIEW.1,
            3,
            &FixtureExif {
                with_thumbnail: false,
                ..exif(1)
            },
        );
        let dng = synthetic_dng(&preview, RAW_PREVIEW.0, RAW_PREVIEW.1, &exif(8));
        // A DNG whose largest tagged preview is junk: only the full-file path can show it.
        let broken = synthetic_dng_with(
            &preview,
            RAW_PREVIEW.0,
            RAW_PREVIEW.1,
            &exif(8),
            &DngFixtureOptions {
                extra_previews: vec![(bytes(20_000, 7), 4000, 3000)],
                ..DngFixtureOptions::default()
            },
        );
        let files = vec![
            (LANDSCAPE.to_owned(), synthetic_jpeg(640, 480, 1, &exif(1))),
            (PORTRAIT.to_owned(), synthetic_jpeg(640, 480, 2, &exif(6))),
            (RAW.to_owned(), dng.clone()),
            (MOVIE.to_owned(), bytes(5000, 9)),
            (GRAPHIC.to_owned(), synthetic_png(300, 200, 4)),
            (WIDE.to_owned(), synthetic_jpeg(4000, 1000, 5, &exif(1))),
            (BROKEN_RAW.to_owned(), broken),
            (BIG.to_owned(), bytes(6 * 1024 * 1024 + 11, 3)),
        ];
        (files, dng)
    })
}

fn fixture(opts: MockOptions) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let (files, dng) = files();
    let cam = camera(&tmp.path().join("camera"), files.clone(), opts);
    let cache_dir = tmp.path().join("cache");
    let media = media(&cache_dir);
    Fixture {
        _tmp: tmp,
        cam,
        media,
        cache_dir,
        dng: dng.clone(),
    }
}

fn size(jpeg: &[u8]) -> (u32, u32) {
    let img = decode_rgb(jpeg);
    (img.width(), img.height())
}

#[tokio::test]
async fn thumbnails_come_from_the_head_turned_upright() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(PORTRAIT);
    let thumb = f
        .media
        .thumbnail(f.cam.as_ref(), &file)
        .await
        .unwrap()
        .expect("a thumbnail");
    let img = decode_rgb(&thumb);
    assert!(img.height() > img.width(), "portrait tile");
    assert!(img.width().max(img.height()) <= THUMB_MAX_EDGE);
    assert_eq!(markers(&img), expected_markers(6, 0, false));
    assert_eq!(orientation_of(&thumb), None, "rendered tiles carry no EXIF");
    assert_eq!(f.cam.calls.reads(), 1, "one head read");
    assert_eq!(f.cam.calls.thumbnails(), 0);
    assert_eq!(f.cam.calls.downloads(), 0);

    // Cached: the camera isn't asked again.
    let again = f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(again.as_deref(), Some(&thumb[..]));
    assert_eq!(f.cam.calls.reads(), 1);

    // The head's EXIF was kept for the info panel.
    let meta = f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    let exif = meta.exif.expect("EXIF from the head");
    assert_eq!(exif.orientation, Some(6));
    assert_eq!(exif.model.as_deref(), Some("Fixture Camera"));
    assert_eq!(meta.file, file);
    assert_eq!(f.cam.calls.reads(), 1, "metadata came from the cache");
}

#[tokio::test]
async fn dng_thumbnails_come_from_the_head_too() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(RAW);
    let thumb = f
        .media
        .thumbnail(f.cam.as_ref(), &file)
        .await
        .unwrap()
        .unwrap();
    let (w, h) = size(&thumb);
    assert!(h > w, "orientation 8 is portrait: {w}x{h}");
    assert_eq!(f.cam.calls.reads(), 1);
    assert_eq!(f.cam.calls.downloads(), 0);
}

/// A DNG laid out like the Ricoh GR's: IFD0 describes a 256x171 RGB thumbnail (131,328 bytes)
/// stored straight after the IFDs, so it ends beyond the first 128 KiB of the file.
fn dng_with_a_large_rgb_thumbnail() -> Vec<u8> {
    const WIDTH: u32 = 256;
    const HEIGHT: u32 = 171;
    const ENTRIES: u16 = 12;
    let ifd_end = 8 + 2 + u32::from(ENTRIES) * 12 + 4;
    let bits_at = ifd_end;
    let strip_at = bits_at + 6;
    let strip_len = WIDTH * HEIGHT * 3;
    // (tag, type, count, value): SHORT = 3, LONG = 4, BYTE = 1.
    let entries: [(u16, u16, u32, u32); ENTRIES as usize] = [
        (0x00FE, 4, 1, 1),
        (0x0100, 4, 1, WIDTH),
        (0x0101, 4, 1, HEIGHT),
        (0x0102, 3, 3, bits_at),
        (0x0103, 3, 1, 1),
        (0x0106, 3, 1, 2),
        (0x0111, 4, 1, strip_at),
        (0x0112, 3, 1, 1),
        (0x0115, 3, 1, 3),
        (0x0116, 4, 1, HEIGHT),
        (0x0117, 4, 1, strip_len),
        (0xC612, 1, 4, u32::from_le_bytes([1, 4, 0, 0])),
    ];
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend(ENTRIES.to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        if kind == 3 && count == 1 {
            out.extend((value as u16).to_le_bytes());
            out.extend([0, 0]);
        } else {
            out.extend(value.to_le_bytes());
        }
    }
    out.extend(0u32.to_le_bytes());
    for _ in 0..3 {
        out.extend(8u16.to_le_bytes());
    }
    assert_eq!(out.len() as u32, strip_at);
    out.extend((0..strip_len).map(|i| (i % 251) as u8));
    // The raw image data would follow.
    out.extend(bytes(400_000, 5));
    out
}

#[tokio::test]
async fn a_large_dng_thumbnail_fits_in_the_head() {
    let tmp = tempfile::tempdir().unwrap();
    let dng = dng_with_a_large_rgb_thumbnail();
    let path = "Internal memory/DCIM/100MEDIA/IMG_0009.DNG";
    let cam = camera(
        &tmp.path().join("camera"),
        vec![(path.to_owned(), dng)],
        MockOptions::default(),
    );
    let media = media(&tmp.path().join("cache"));
    let thumb = media
        .thumbnail(cam.as_ref(), &cam.file(path))
        .await
        .unwrap()
        .expect("a thumbnail");
    assert_eq!(size(&thumb), (256, 171));
    assert_eq!(cam.calls.reads(), 1, "one head read");
    assert_eq!(cam.calls.thumbnails(), 0, "not the camera's thumbnail");
    assert_eq!(cam.calls.downloads(), 0);
}

#[tokio::test]
async fn without_ranged_reads_the_camera_thumbnail_is_used() {
    let f = fixture(MockOptions {
        can_partial_read: false,
        ..MockOptions::default()
    });
    let file = f.cam.file(LANDSCAPE);
    let thumb = f
        .media
        .thumbnail(f.cam.as_ref(), &file)
        .await
        .unwrap()
        .unwrap();
    let (w, h) = size(&thumb);
    assert!(w > h && w <= THUMB_MAX_EDGE, "{w}x{h}");
    assert_eq!(f.cam.calls.thumbnails(), 1);
    assert_eq!(f.cam.calls.downloads(), 0, "no full download for a tile");
}

#[tokio::test]
async fn without_any_thumbnail_the_preview_is_scaled_down() {
    let f = fixture(MockOptions {
        can_partial_read: false,
        can_thumbnail: false,
        ..MockOptions::default()
    });
    let file = f.cam.file(PORTRAIT);
    let thumb = f
        .media
        .thumbnail(f.cam.as_ref(), &file)
        .await
        .unwrap()
        .unwrap();
    let img = decode_rgb(&thumb);
    assert_eq!(
        (img.width(), img.height()),
        (240, 320),
        "upright, at most 320 px"
    );
    assert_eq!(markers(&img), expected_markers(6, 0, false));
    assert_eq!(f.cam.calls.downloads(), 1);
    // The preview made on the way is cached for the viewer.
    let preview = f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(size(&preview), (480, 640));
    assert_eq!(f.cam.calls.downloads(), 1);
}

#[tokio::test]
async fn videos_without_a_thumbnail_give_none_once() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(MOVIE);
    assert_eq!(file.format, FileFormat::Video);
    assert_eq!(
        f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap(),
        None
    );
    assert_eq!(f.cam.calls.thumbnails(), 1);
    assert_eq!(f.cam.calls.reads(), 0, "a movie's head holds no EXIF");
    // Remembered: scrolling past again doesn't ask the camera.
    assert_eq!(
        f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap(),
        None
    );
    assert_eq!(f.cam.calls.thumbnails(), 1);
}

#[tokio::test]
async fn jpeg_previews_are_upright_and_reuse_the_original() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(PORTRAIT);
    let preview = f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    let img = decode_rgb(&preview);
    assert_eq!((img.width(), img.height()), (480, 640));
    assert_eq!(markers(&img), expected_markers(6, 0, false));
    assert_eq!(orientation_of(&preview), None);
    assert_eq!(f.cam.calls.downloads(), 1);

    // The preview and the original are both cached now.
    f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    let original = f
        .media
        .original(f.cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(f.cam.calls.downloads(), 1);
    assert_eq!(
        fs::read(original).unwrap(),
        fs::read(f.cam.mock.root().join(PORTRAIT)).unwrap()
    );
}

#[tokio::test]
async fn previews_fit_the_viewer() {
    let f = fixture(MockOptions::default());
    let preview = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(WIDE))
        .await
        .unwrap();
    assert_eq!(size(&preview), (PREVIEW_MAX_EDGE, 800));
}

#[tokio::test]
async fn png_previews_are_jpegs() {
    let f = fixture(MockOptions::default());
    let preview = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(GRAPHIC))
        .await
        .unwrap();
    assert_eq!(&preview[..2], &[0xFF, 0xD8]);
    let img = decode_rgb(&preview);
    assert_eq!((img.width(), img.height()), (300, 200));
    assert_eq!(markers(&img), expected_markers(1, 0, false));
}

#[tokio::test]
async fn dng_previews_read_only_the_preview() {
    let f = fixture(MockOptions::default());
    // The fixture's preview lies beyond the 256 KiB head, as in real files.
    let (locations, _) = locate_previews(&f.dng[..DNG_HEAD]);
    let largest = locations.first().expect("a tagged preview");
    assert!(largest.offset + largest.length > DNG_HEAD as u64);

    let file = f.cam.file(RAW);
    let preview = f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    let img = decode_rgb(&preview);
    assert_eq!(
        (img.width(), img.height()),
        (RAW_PREVIEW.1, RAW_PREVIEW.0),
        "the DNG's orientation 8 turns it upright"
    );
    assert_eq!(markers(&img), expected_markers(8, 0, false));
    assert_eq!(f.cam.calls.downloads(), 0, "the RAW file isn't downloaded");
    assert_eq!(f.cam.calls.reads(), 2, "the head, then the preview");
}

#[tokio::test]
async fn dng_previews_download_the_file_without_ranged_reads() {
    let f = fixture(MockOptions {
        can_partial_read: false,
        ..MockOptions::default()
    });
    let preview = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(RAW))
        .await
        .unwrap();
    assert_eq!(size(&preview), (RAW_PREVIEW.1, RAW_PREVIEW.0));
    assert_eq!(f.cam.calls.downloads(), 1);
}

#[tokio::test]
async fn dng_previews_that_dont_decode_fall_back_to_the_whole_file() {
    let f = fixture(MockOptions::default());
    let preview = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(BROKEN_RAW))
        .await
        .unwrap();
    let img = decode_rgb(&preview);
    assert_eq!((img.width(), img.height()), (RAW_PREVIEW.1, RAW_PREVIEW.0));
    assert_eq!(markers(&img), expected_markers(8, 0, false));
    assert_eq!(
        f.cam.calls.downloads(),
        1,
        "the junk preview sent it to the full file"
    );
}

/// A TIFF file whose first IFD comes `ifd_at` bytes in, gives `orientation` and points at
/// `preview`, which follows it.
fn tiff_with_ifd_at(ifd_at: usize, orientation: Option<u16>, preview: &[u8]) -> Vec<u8> {
    let u32_of = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
    let mut entries = vec![(0x0103u16, 3u16, 6usize), (0x0111, 4, ifd_at + 100)];
    entries.extend(orientation.map(|o| (0x0112, 3, usize::from(o))));
    entries.push((0x0117, 4, preview.len()));
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(&u32_of(ifd_at));
    out.resize(ifd_at, 0x55);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, kind, value) in entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&u32_of(1));
        out.extend_from_slice(&u32_of(value));
    }
    out.resize(ifd_at + 100, 0);
    out.extend_from_slice(preview);
    out
}

/// A camera with one RAW file on it.
fn one_raw(name: &str, bytes: Vec<u8>) -> (tempfile::TempDir, Arc<Probe>, Arc<MediaService>) {
    let tmp = tempfile::tempdir().unwrap();
    let cam = camera(
        &tmp.path().join("camera"),
        vec![(name.to_owned(), bytes)],
        MockOptions::default(),
    );
    let media = media(&tmp.path().join("cache"));
    (tmp, cam, media)
}

#[tokio::test]
async fn every_raw_kind_shows_its_preview_without_a_download() {
    for kind in RawKind::ALL {
        let name = format!("SD card/DCIM/100MEDIA/IMG_0001.{}", kind.extension());
        let raw = synthetic_raw(kind, 2000, 1500, 3, &exif(8));
        let (_tmp, cam, media) = one_raw(&name, raw.file);
        let file = cam.file(&name);
        assert_eq!(file.format, FileFormat::Raw, "{kind:?}");

        let thumb = media.thumbnail(cam.as_ref(), &file).await.unwrap();
        let (width, height) = size(&thumb.expect("a thumbnail"));
        assert!(height > width, "{kind:?}: the tile is upright");
        assert_eq!(cam.calls.reads(), 1, "{kind:?}: one head read");

        let preview = media.preview(cam.as_ref(), &file).await.unwrap();
        let img = decode_rgb(&preview);
        assert_eq!((img.width(), img.height()), (1500, 2000), "{kind:?}");
        assert_eq!(markers(&img), expected_markers(8, 0, false), "{kind:?}");
        assert_eq!(cam.calls.reads(), 3, "{kind:?}: then the head, the preview");
        assert_eq!(cam.calls.downloads(), 0, "{kind:?}");
    }
}

#[tokio::test]
async fn a_preview_the_first_read_misses_is_found_by_a_longer_one() {
    const NAME: &str = "SD card/DCIM/100MEDIA/IMG_0001.NEF";
    let preview = synthetic_jpeg(1200, 900, 3, &exif(1));
    let (_tmp, cam, media) = one_raw(NAME, tiff_with_ifd_at(400_000, Some(8), &preview));
    let shown = media.preview(cam.as_ref(), &cam.file(NAME)).await.unwrap();
    let img = decode_rgb(&shown);
    assert_eq!((img.width(), img.height()), (900, 1200));
    assert_eq!(markers(&img), expected_markers(8, 0, false));
    assert_eq!(cam.calls.downloads(), 0);
}

#[tokio::test]
async fn a_preview_turns_by_its_own_exif_when_the_raw_file_says_nothing() {
    const NAME: &str = "SD card/DCIM/100MEDIA/IMG_0001.ERF";
    let preview = synthetic_jpeg(1200, 900, 3, &exif(6));
    let file = tiff_with_ifd_at(8, None, &preview);
    // What a crop is cut from is turned the same way as what the viewer shows.
    let whole = raw_preview(&file).unwrap();
    assert_eq!(whole.orientation, 6);
    assert_eq!(crop_source_size(&file, FileFormat::Raw), Some((900, 1200)));
    let (_tmp, cam, media) = one_raw(NAME, file);
    let shown = media.preview(cam.as_ref(), &cam.file(NAME)).await.unwrap();
    let img = decode_rgb(&shown);
    assert_eq!((img.width(), img.height()), (900, 1200));
    assert_eq!(markers(&img), expected_markers(6, 0, false));
    assert_eq!(cam.calls.downloads(), 0);
}

#[tokio::test]
async fn a_raw_file_that_says_nothing_is_searched_once_it_is_downloaded() {
    const NAME: &str = "SD card/DCIM/100MEDIA/IMG_0001.X3F";
    let mut file = b"FOVb".to_vec();
    file.extend_from_slice(&bytes(1_200_000, 7));
    file.extend_from_slice(&synthetic_jpeg(800, 600, 3, &exif(6)));
    let (_tmp, cam, media) = one_raw(NAME, file);
    let shown = media.preview(cam.as_ref(), &cam.file(NAME)).await.unwrap();
    assert_eq!(size(&shown), (600, 800), "as the JPEG's own EXIF says");
    assert_eq!(cam.calls.downloads(), 1);

    let (_tmp, cam, media) = one_raw(NAME, bytes(5000, 7));
    let err = media
        .preview(cam.as_ref(), &cam.file(NAME))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(
        err.message,
        "This RAW file has no preview OpenPTP can show."
    );
}

#[tokio::test]
async fn full_size_is_the_picture_itself() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(PORTRAIT);
    f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    let full = f.media.full_size(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(size(&full), (640, 480), "as stored");
    assert_eq!(orientation_of(&full), Some(6), "and how to turn it");
    assert_eq!(f.cam.calls.downloads(), 1, "the preview's original is used");

    let png = f.cam.file(GRAPHIC);
    let full = f.media.full_size(f.cam.as_ref(), &png).await.unwrap();
    assert_eq!(&full[..2], &[0xFF, 0xD8]);
    assert_eq!(size(&full), (300, 200));

    let err = f
        .media
        .full_size(f.cam.as_ref(), &f.cam.file(MOVIE))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
}

#[tokio::test]
async fn full_size_of_a_raw_file_is_the_jpeg_inside_it() {
    let f = fixture(MockOptions::default());
    for (name, reads, downloads) in [(RAW, 2, 0), (BROKEN_RAW, 4, 1)] {
        let full = f
            .media
            .full_size(f.cam.as_ref(), &f.cam.file(name))
            .await
            .unwrap();
        assert_eq!(size(&full), RAW_PREVIEW, "{name}");
        assert_eq!(orientation_of(&full), Some(8), "{name}: the DNG's");
        assert_eq!(f.cam.calls.reads(), reads, "{name}");
        assert_eq!(f.cam.calls.downloads(), downloads, "{name}");
    }
}

#[tokio::test]
async fn other_formats_have_no_preview() {
    let f = fixture(MockOptions::default());
    let err = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(MOVIE))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(err.message, "Preview isn't available for this file type.");
    assert_eq!(f.cam.calls.downloads() + f.cam.calls.reads(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_callers_share_one_download() {
    let f = fixture(MockOptions {
        latency: Duration::from_millis(5),
        ..MockOptions::default()
    });
    let file = f.cam.file(BIG);
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let (cam, media, file) = (f.cam.clone(), f.media.clone(), file.clone());
        tasks.push(tokio::spawn(async move {
            media
                .original(cam.as_ref(), &file, &CancelToken::new())
                .await
        }));
    }
    let mut paths = Vec::new();
    for task in tasks {
        paths.push(task.await.unwrap().unwrap());
    }
    assert!(paths.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(f.cam.calls.downloads(), 1, "16 callers, one download");
    assert_eq!(
        fs::read(&paths[0]).unwrap(),
        fs::read(f.cam.mock.root().join(BIG)).unwrap()
    );
    assert_no_temp_files(&f.cache_dir);
}

#[tokio::test]
async fn downloads_that_dont_match_the_catalogue_are_discarded() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(LANDSCAPE);
    // The file changes on the camera after it was listed.
    let mut changed = fs::read(f.cam.mock.root().join(LANDSCAPE)).unwrap();
    changed.extend_from_slice(b"more");
    fs::write(f.cam.mock.root().join(LANDSCAPE), changed).unwrap();

    let err = f
        .media
        .original(f.cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Protocol);
    assert!(err.detail.unwrap().contains("expected"));
    assert!(
        files_under(&f.cache_dir).is_empty(),
        "nothing cached, no temp file"
    );
}

#[tokio::test]
async fn cancelling_a_download_removes_its_temp_file() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(BIG);
    let cancel = CancelToken::new();
    let trigger = cancel.clone();
    f.cam.on_chunk(move |_, chunk| {
        if chunk == 2 {
            trigger.cancel();
        }
        Ok(())
    });
    let err = f
        .media
        .original(f.cam.as_ref(), &file, &cancel)
        .await
        .unwrap_err();
    assert!(err.is_cancelled());
    assert!(
        files_under(&f.cache_dir).is_empty(),
        "{:?}",
        files_under(&f.cache_dir)
    );

    // A later caller starts afresh and succeeds.
    let path = f
        .media
        .original(f.cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    assert_eq!(fs::metadata(path).unwrap().len(), file.size);
    assert_eq!(f.cam.calls.downloads(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_caller_can_give_up_without_stopping_the_download() {
    // Slow enough that the download takes about half a second.
    let f = fixture(MockOptions {
        latency: Duration::from_millis(50),
        ..MockOptions::default()
    });
    let file = f.cam.file(BIG);
    let spawn_original = |cancel: CancelToken| {
        let (cam, media, file) = (f.cam.clone(), f.media.clone(), file.clone());
        tokio::spawn(async move { media.original(cam.as_ref(), &file, &cancel).await })
    };
    let leader = spawn_original(CancelToken::new());
    tokio::time::sleep(Duration::from_millis(30)).await;
    let impatient = CancelToken::new();
    let waiter = spawn_original(impatient.clone());
    // Let it join the download in progress, then change its mind.
    tokio::time::sleep(Duration::from_millis(30)).await;
    impatient.cancel();
    let err = waiter.await.unwrap().unwrap_err();
    assert!(err.is_cancelled());
    assert!(
        !leader.is_finished(),
        "the waiter left while the download carried on"
    );
    let path = leader.await.unwrap().unwrap();
    assert_eq!(fs::metadata(path).unwrap().len(), file.size);
    assert_eq!(f.cam.calls.downloads(), 1);
}

#[tokio::test]
async fn a_camera_error_mid_download_leaves_nothing_behind() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(BIG);
    f.cam.on_chunk(|_, chunk| {
        if chunk == 3 {
            Err(openptp_core::CoreError::new(
                ErrorKind::Protocol,
                "The camera reported an error.",
            ))
        } else {
            Ok(())
        }
    });
    let err = f
        .media
        .original(f.cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Protocol);
    assert!(files_under(&f.cache_dir).is_empty());
}

#[tokio::test]
async fn metadata_reads_the_head_once() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(LANDSCAPE);
    let meta = f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    let exif = meta.exif.expect("EXIF");
    assert_eq!(exif.make.as_deref(), Some("OpenPTP"));
    assert_eq!((exif.width, exif.height), (Some(640), Some(480)));
    assert_eq!(exif.iso, Some(200));
    assert_eq!(f.cam.calls.reads(), 1);
    f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(f.cam.calls.reads(), 1, "the second time from the cache");
}

#[tokio::test]
async fn metadata_gives_the_size_a_crop_is_cut_from() {
    let f = fixture(MockOptions::default());
    let crop_source = |meta: &openptp_core::model::ItemMetadata| {
        meta.crop_source_width.zip(meta.crop_source_height)
    };
    for (path, expected) in [
        (LANDSCAPE, Some((640, 480))),
        (PORTRAIT, Some((480, 640))),
        // The preview inside the DNG, shown portrait by the DNG's orientation 8.
        (RAW, Some((RAW_PREVIEW.1, RAW_PREVIEW.0))),
        (GRAPHIC, Some((300, 200))),
        (MOVIE, None),
    ] {
        let meta = f
            .media
            .metadata(f.cam.as_ref(), &f.cam.file(path))
            .await
            .unwrap();
        assert_eq!(crop_source(&meta), expected, "{path}");
    }

    // The thumbnail pipeline stores the same for the info panel.
    let f = fixture(MockOptions::default());
    let file = f.cam.file(RAW);
    f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap();
    let reads = f.cam.calls.reads();
    let meta = f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(crop_source(&meta), Some((RAW_PREVIEW.1, RAW_PREVIEW.0)));
    assert_eq!(f.cam.calls.reads(), reads, "from the cached head facts");
}

#[tokio::test]
async fn metadata_uses_a_cached_original_without_asking_the_camera() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(PORTRAIT);
    f.media
        .original(f.cam.as_ref(), &file, &CancelToken::new())
        .await
        .unwrap();
    let meta = f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(meta.exif.unwrap().orientation, Some(6));
    assert_eq!(f.cam.calls.reads(), 0);
}

#[tokio::test]
async fn metadata_falls_back_to_file_info() {
    let f = fixture(MockOptions {
        can_partial_read: false,
        ..MockOptions::default()
    });
    let file = f.cam.file(LANDSCAPE);
    let meta = f.media.metadata(f.cam.as_ref(), &file).await.unwrap();
    assert_eq!(meta.file, file);
    assert_eq!(meta.exif, None);
    assert_eq!(
        f.cam.calls.downloads(),
        0,
        "no download just for the info panel"
    );

    let movie = f.cam.file(MOVIE);
    let meta = f.media.metadata(f.cam.as_ref(), &movie).await.unwrap();
    assert_eq!(meta.exif, None);
}

#[tokio::test]
async fn a_failed_ranged_read_falls_back_to_the_camera_thumbnail() {
    let f = fixture(MockOptions::default());
    f.cam.fail_reads(openptp_core::CoreError::new(
        ErrorKind::Protocol,
        "The camera reported an error.",
    ));
    let thumb = f
        .media
        .thumbnail(f.cam.as_ref(), &f.cam.file(LANDSCAPE))
        .await
        .unwrap();
    assert!(thumb.is_some());
    assert_eq!(f.cam.calls.thumbnails(), 1);

    // The DNG preview goes to the whole file instead.
    let preview = f
        .media
        .preview(f.cam.as_ref(), &f.cam.file(RAW))
        .await
        .unwrap();
    assert_eq!(size(&preview), (RAW_PREVIEW.1, RAW_PREVIEW.0));
    assert_eq!(f.cam.calls.downloads(), 1);
}

#[tokio::test]
async fn a_camera_that_stopped_answering_isnt_asked_again_and_again() {
    let f = fixture(MockOptions::default());
    f.cam.fail_reads(openptp_core::CoreError::new(
        ErrorKind::Timeout,
        "The camera didn't respond in time.",
    ));
    let err = f
        .media
        .thumbnail(f.cam.as_ref(), &f.cam.file(LANDSCAPE))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert_eq!(
        f.cam.calls.thumbnails() + f.cam.calls.downloads(),
        0,
        "no second and third wait for the same timeout"
    );
    // Not remembered as "no thumbnail": it is tried again later.
    assert_eq!(f.cam.calls.reads(), 1);
    assert!(f
        .media
        .thumbnail(f.cam.as_ref(), &f.cam.file(LANDSCAPE))
        .await
        .is_err());
    assert_eq!(f.cam.calls.reads(), 2);
}

#[tokio::test]
async fn a_disconnected_camera_is_an_error_not_a_placeholder() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(LANDSCAPE);
    f.cam.mock.simulate_disconnect();
    let err = f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    let err = f.media.preview(f.cam.as_ref(), &file).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    let err = f.media.metadata(f.cam.as_ref(), &file).await.unwrap_err();
    assert_eq!(err.kind, ErrorKind::Disconnected);
    assert!(files_under(&f.cache_dir).is_empty());
}

#[tokio::test]
async fn forgetting_a_file_clears_its_entries() {
    let f = fixture(MockOptions::default());
    let file = f.cam.file(LANDSCAPE);
    f.media.thumbnail(f.cam.as_ref(), &file).await.unwrap();
    f.media.preview(f.cam.as_ref(), &file).await.unwrap();
    assert!(!files_under(&f.cache_dir).is_empty());
    f.media
        .forget(
            &openptp_core::camera::Camera::cache_key(f.cam.as_ref()),
            &file,
        )
        .await;
    assert!(
        files_under(&f.cache_dir).is_empty(),
        "{:?}",
        files_under(&f.cache_dir)
    );
    assert!(Path::new(&f.cache_dir).is_dir());
}
