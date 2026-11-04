//! Generated demo photos so the app can be tried (and screenshotted, and tested) without a
//! camera. Synthetic images only: no third-party pictures in the repo.

mod mov;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use filetime::FileTime;

use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::imaging::fixtures::{synthetic_dng, synthetic_jpeg, FixtureExif};

/// Fill `dir` with a demo camera layout if it has no storages yet:
/// - `Internal memory/DCIM/100RICOH/`: 19 shots over three days, five RAW+JPEG pairs and
///   one RAW-only shot (DNGs carry a ~1600 px JPEG preview of the same picture), one
///   portrait (EXIF orientation 6), one protected (read-only) JPEG, crop-mode and 1:1 shots,
///   and one small `.MOV` (a single-frame QuickTime movie).
/// - `SD card/DCIM/101RICOH/`: 6 JPEGs, one of them 16:9.
///
/// Files are named like a GR IV's (`R0001001.JPG`), carry EXIF (Make
/// "RICOH IMAGING COMPANY, LTD.", Model "RICOH GR IV", exposure values, DateTimeOriginal)
/// and have matching file modification times. The shots are spread over the three days
/// before today at varied times of day. Images are ~3000x2000 so crops and previews are
/// realistic, generated in parallel (well under 5 s total in release builds).
///
/// Returns `Ok(())` without touching anything when demo content already exists. The content
/// is built in a hidden folder and moved into place when complete, so an interrupted run
/// never leaves a half-filled camera behind.
pub fn ensure_demo_assets(dir: &Path) -> CoreResult<()> {
    let encoders = Encoders {
        jpeg: &synthetic_jpeg,
        dng: &synthetic_dng,
    };
    ensure_with(dir, Local::now().date_naive(), 1, &encoders)
}

const MAKE: &str = "RICOH IMAGING COMPANY, LTD.";
const MODEL: &str = "RICOH GR IV";
/// The GR IV lens (28 mm equivalent). Crop modes keep it and report a longer equivalent.
const FOCAL_LENGTH_MM: f32 = 18.3;
/// Long edge of the JPEG preview inside each DNG.
const DNG_PREVIEW_LONG_EDGE: u32 = 1600;
/// The movie is one 16:9 frame held for a few seconds.
const MOVIE_FRAME: (u32, u32) = (320, 180);
const MOVIE_SECONDS: u32 = 3;

const INTERNAL_MEMORY: &str = "Internal memory";
const SD_CARD: &str = "SD card";

/// Demo content is generated in a hidden folder inside `dir` (invisible to `MockCamera`) and
/// renamed into place when complete. Folders left by an interrupted run are removed once
/// they are clearly not in use any more.
const STAGING_PREFIX: &str = ".openptp-demo-staging-";
const STALE_STAGING_AGE: Duration = Duration::from_secs(10 * 60);

type JpegEncoder<'a> = dyn Fn(u32, u32, u32, &FixtureExif) -> Vec<u8> + Sync + 'a;
type DngEncoder<'a> = dyn Fn(&[u8], u32, u32, &FixtureExif) -> Vec<u8> + Sync + 'a;

/// Image makers with the signatures of `fixtures::synthetic_jpeg` / `synthetic_dng`, swapped
/// for cheap stand-ins in the layout tests.
struct Encoders<'a> {
    jpeg: &'a JpegEncoder<'a>,
    dng: &'a DngEncoder<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Files {
    Jpeg,
    JpegAndDng,
    Dng,
    Movie,
}

impl Files {
    fn has_jpeg(self) -> bool {
        matches!(self, Files::Jpeg | Files::JpegAndDng)
    }

    fn has_dng(self) -> bool {
        matches!(self, Files::JpegAndDng | Files::Dng)
    }
}

#[derive(Debug, Clone, Copy)]
struct Shot {
    storage: &'static str,
    folder: &'static str,
    /// File number: 1001 is `R0001001`. Also the image seed.
    number: u32,
    /// Taken this many days before today, at `time` (hours, minutes, seconds).
    days_ago: u64,
    time: (u32, u32, u32),
    files: Files,
    /// Stored pixel size (sensor orientation), before any test downscaling.
    size: (u32, u32),
    orientation: u16,
    f_number: f32,
    /// Seconds.
    shutter: f64,
    iso: u32,
    focal_35mm: u32,
    /// Read-only on disk, which `MockCamera` reports as the camera's protect flag.
    protected: bool,
}

const fn internal(number: u32, days_ago: u64, time: (u32, u32, u32), files: Files) -> Shot {
    Shot {
        storage: INTERNAL_MEMORY,
        folder: "DCIM/100RICOH",
        number,
        days_ago,
        time,
        files,
        size: (3000, 2000),
        orientation: 1,
        f_number: 5.6,
        shutter: 1.0 / 250.0,
        iso: 200,
        focal_35mm: 28,
        protected: false,
    }
}

const fn sd_card(number: u32, days_ago: u64, time: (u32, u32, u32)) -> Shot {
    Shot {
        storage: SD_CARD,
        folder: "DCIM/101RICOH",
        ..internal(number, days_ago, time, Files::Jpeg)
    }
}

const SHOTS: &[Shot] = &[
    Shot {
        shutter: 1.0 / 500.0,
        ..internal(1001, 3, (7, 42, 10), Files::Jpeg)
    },
    Shot {
        f_number: 8.0,
        iso: 100,
        ..internal(1002, 3, (7, 44, 31), Files::JpegAndDng)
    },
    Shot {
        size: (2400, 1600),
        f_number: 4.0,
        shutter: 1.0 / 1000.0,
        focal_35mm: 35,
        ..internal(1003, 3, (8, 15, 2), Files::Jpeg)
    },
    Shot {
        f_number: 11.0,
        shutter: 1.0 / 320.0,
        iso: 100,
        ..internal(1004, 3, (11, 3, 47), Files::Jpeg)
    },
    Shot {
        f_number: 2.8,
        shutter: 1.0 / 2000.0,
        iso: 100,
        ..internal(1005, 3, (16, 48, 20), Files::JpegAndDng)
    },
    // Camera held upright: pixels stored landscape, displayed portrait.
    Shot {
        orientation: 6,
        f_number: 2.8,
        shutter: 1.0 / 125.0,
        iso: 400,
        ..internal(1006, 3, (17, 20, 5), Files::JpegAndDng)
    },
    Shot {
        shutter: 1.0 / 400.0,
        ..internal(1007, 2, (9, 5, 33), Files::Jpeg)
    },
    Shot {
        f_number: 8.0,
        shutter: 1.0 / 800.0,
        iso: 100,
        ..internal(1008, 2, (12, 10, 12), Files::Jpeg)
    },
    // Protected in the camera: it can be copied but not deleted or moved.
    Shot {
        f_number: 8.0,
        shutter: 1.0 / 800.0,
        iso: 100,
        protected: true,
        ..internal(1009, 2, (12, 10, 14), Files::Jpeg)
    },
    Shot {
        shutter: 1.0 / 60.0,
        ..internal(1010, 2, (13, 30, 0), Files::Movie)
    },
    Shot {
        f_number: 4.0,
        ..internal(1011, 2, (18, 31, 45), Files::JpegAndDng)
    },
    Shot {
        f_number: 2.8,
        shutter: 1.0 / 60.0,
        iso: 800,
        ..internal(1012, 2, (19, 5, 9), Files::Dng)
    },
    Shot {
        shutter: 1.0 / 160.0,
        iso: 400,
        ..internal(1013, 1, (6, 58, 40), Files::Jpeg)
    },
    Shot {
        size: (1680, 1120),
        f_number: 4.0,
        shutter: 1.0 / 640.0,
        focal_35mm: 50,
        ..internal(1014, 1, (9, 20, 18), Files::Jpeg)
    },
    Shot {
        f_number: 11.0,
        shutter: 1.0 / 500.0,
        iso: 100,
        ..internal(1015, 1, (13, 47, 51), Files::Jpeg)
    },
    Shot {
        shutter: 1.0 / 1000.0,
        ..internal(1016, 1, (15, 2, 26), Files::JpegAndDng)
    },
    Shot {
        f_number: 2.8,
        shutter: 1.0 / 30.0,
        iso: 3200,
        ..internal(1017, 1, (21, 16, 3), Files::Jpeg)
    },
    Shot {
        f_number: 2.8,
        shutter: 1.0 / 15.0,
        iso: 6400,
        ..internal(1018, 1, (21, 18, 44), Files::Jpeg)
    },
    Shot {
        size: (2000, 2000),
        f_number: 2.8,
        shutter: 1.0 / 20.0,
        iso: 5000,
        ..internal(1019, 1, (21, 40, 27), Files::Jpeg)
    },
    Shot {
        f_number: 8.0,
        shutter: 1.0 / 400.0,
        iso: 100,
        ..sd_card(2001, 3, (10, 12, 0))
    },
    Shot {
        size: (3000, 1688),
        f_number: 8.0,
        shutter: 1.0 / 400.0,
        iso: 100,
        ..sd_card(2002, 3, (10, 14, 30))
    },
    sd_card(2003, 2, (15, 40, 12)),
    Shot {
        size: (2400, 1600),
        f_number: 4.0,
        shutter: 1.0 / 500.0,
        focal_35mm: 35,
        ..sd_card(2004, 2, (15, 41, 2))
    },
    Shot {
        f_number: 4.0,
        shutter: 1.0 / 1250.0,
        iso: 100,
        ..sd_card(2005, 1, (11, 11, 11))
    },
    Shot {
        f_number: 2.8,
        shutter: 1.0 / 200.0,
        ..sd_card(2006, 1, (17, 55, 40))
    },
];

impl Shot {
    fn stem(&self) -> String {
        format!("R{:07}", self.number)
    }

    fn taken(&self, today: NaiveDate) -> NaiveDateTime {
        let day = today
            .checked_sub_days(Days::new(self.days_ago))
            .unwrap_or(today);
        let (hour, minute, second) = self.time;
        day.and_time(NaiveTime::from_hms_opt(hour, minute, second).unwrap_or(NaiveTime::MIN))
    }

    fn exif(&self, taken: NaiveDateTime) -> FixtureExif {
        FixtureExif {
            make: MAKE.into(),
            model: MODEL.into(),
            date_time_original: taken.format("%Y:%m:%d %H:%M:%S").to_string(),
            orientation: self.orientation,
            f_number: self.f_number,
            exposure_time: self.shutter,
            iso: self.iso,
            focal_length_mm: FOCAL_LENGTH_MM,
            focal_length_35mm: self.focal_35mm,
            with_thumbnail: true,
        }
    }
}

/// The storages in the order they first appear in `SHOTS`.
fn storage_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for shot in SHOTS {
        if !names.contains(&shot.storage) {
            names.push(shot.storage);
        }
    }
    names
}

/// `ensure_demo_assets` with the date, the image size (`divisor` 1 is full size) and the
/// encoders chosen by the caller.
fn ensure_with(
    dir: &Path,
    today: NaiveDate,
    divisor: u32,
    encoders: &Encoders<'_>,
) -> CoreResult<()> {
    fs::create_dir_all(dir).map_err(|err| failed(dir, err))?;
    if has_storages(dir)? {
        return Ok(());
    }
    remove_stale_staging(dir);
    let staging = Staging::create(dir)?;
    generate(&staging.0, today, divisor.max(1), encoders)?;
    publish(&staging.0, dir)
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

/// Whether `dir` already has a storage folder (any visible sub-directory).
fn has_storages(dir: &Path) -> CoreResult<bool> {
    for entry in fs::read_dir(dir).map_err(|err| failed(dir, err))? {
        let entry = entry.map_err(|err| failed(dir, err))?;
        if !is_hidden(&entry.file_name()) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn remove_stale_staging(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(STAGING_PREFIX) {
            continue;
        }
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok());
        if age.is_some_and(|age| age > STALE_STAGING_AGE) {
            let path = entry.path();
            if let Err(err) = fs::remove_dir_all(&path) {
                let path = path.display();
                tracing::warn!(%path, %err, "couldn't remove an old demo staging folder");
            }
        }
    }
}

/// A hidden work folder, removed with everything in it when dropped (also on panic).
struct Staging(PathBuf);

impl Staging {
    fn create(dir: &Path) -> CoreResult<Staging> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "{STAGING_PREFIX}{}-{nanos}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&path).map_err(|err| failed(&path, err))?;
        Ok(Staging(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0) {
            if err.kind() != io::ErrorKind::NotFound {
                let path = self.0.display();
                tracing::warn!(%path, %err, "couldn't remove the demo staging folder");
            }
        }
    }
}

/// Write every shot below `staging`, spreading the work over a few threads.
fn generate(
    staging: &Path,
    today: NaiveDate,
    divisor: u32,
    encoders: &Encoders<'_>,
) -> CoreResult<()> {
    for shot in SHOTS {
        let folder = staging.join(shot.storage).join(shot.folder);
        fs::create_dir_all(&folder).map_err(|err| failed(&folder, err))?;
    }
    let next = AtomicUsize::new(0);
    let failure: Mutex<Option<CoreError>> = Mutex::new(None);
    let workers = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8)
        .min(SHOTS.len());
    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    while let Some(shot) = SHOTS.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if failure
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_some()
                        {
                            return;
                        }
                        if let Err(err) = write_shot(staging, shot, today, divisor, encoders) {
                            failure
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .get_or_insert(err);
                            return;
                        }
                    }
                })
            })
            .collect();
        for handle in handles {
            if let Err(panic) = handle.join() {
                // Keep the original message (e.g. from an image encoder) for the caller.
                std::panic::resume_unwind(panic);
            }
        }
    });
    match failure.into_inner().unwrap_or_else(PoisonError::into_inner) {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn write_shot(
    staging: &Path,
    shot: &Shot,
    today: NaiveDate,
    divisor: u32,
    encoders: &Encoders<'_>,
) -> CoreResult<()> {
    let taken = shot.taken(today);
    let exif = shot.exif(taken);
    let modified = local_system_time(taken);
    let stem = shot.stem();
    let (width, height) = (
        (shot.size.0 / divisor).max(1),
        (shot.size.1 / divisor).max(1),
    );

    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(2);
    if shot.files.has_jpeg() {
        files.push((
            format!("{stem}.JPG"),
            (encoders.jpeg)(width, height, shot.number, &exif),
        ));
    }
    if shot.files.has_dng() {
        let long_edge = (DNG_PREVIEW_LONG_EDGE / divisor).max(1);
        let (preview_width, preview_height) = fit_long_edge(width, height, long_edge);
        let preview = without_app1((encoders.jpeg)(
            preview_width,
            preview_height,
            shot.number,
            &embedded_exif(&exif),
        ));
        files.push((
            format!("{stem}.DNG"),
            (encoders.dng)(&preview, preview_width, preview_height, &exif),
        ));
    }
    if shot.files == Files::Movie {
        let (frame_width, frame_height) = (
            (MOVIE_FRAME.0 / divisor).max(16),
            (MOVIE_FRAME.1 / divisor).max(9),
        );
        let frame = without_app1((encoders.jpeg)(
            frame_width,
            frame_height,
            shot.number,
            &embedded_exif(&exif),
        ));
        let movie = mov::photo_jpeg_movie(
            &frame,
            u16::try_from(frame_width).unwrap_or(u16::MAX),
            u16::try_from(frame_height).unwrap_or(u16::MAX),
            MOVIE_SECONDS,
            modified,
        );
        files.push((format!("{stem}.MOV"), movie));
    }

    let folder = staging.join(shot.storage).join(shot.folder);
    for (name, bytes) in files {
        let path = folder.join(name);
        fs::write(&path, bytes).map_err(|err| failed(&path, err))?;
        filetime::set_file_mtime(&path, FileTime::from_system_time(modified))
            .map_err(|err| failed(&path, err))?;
        if shot.protected {
            let mut perms = fs::metadata(&path)
                .map_err(|err| failed(&path, err))?
                .permissions();
            perms.set_readonly(true);
            fs::set_permissions(&path, perms).map_err(|err| failed(&path, err))?;
        }
    }
    Ok(())
}

/// EXIF for a JPEG embedded in another file (DNG preview, movie frame): upright pixels and
/// no thumbnail. The APP1 segment is stripped afterwards anyway; orientation and the rest
/// live in the container.
fn embedded_exif(exif: &FixtureExif) -> FixtureExif {
    FixtureExif {
        orientation: 1,
        with_thumbnail: false,
        ..exif.clone()
    }
}

/// Scale `width` x `height` down so the long edge is `long_edge`; never scales up.
fn fit_long_edge(width: u32, height: u32, long_edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= long_edge {
        return (width, height);
    }
    let scale = |side: u32| {
        ((u64::from(side) * u64::from(long_edge) + u64::from(long) / 2) / u64::from(long)).max(1)
    };
    (scale(width) as u32, scale(height) as u32)
}

/// `jpeg` without its APP1 (EXIF/XMP) segments: DNG previews have no EXIF of their own, so
/// readers must take orientation from the DNG. Anything that isn't a well-formed JPEG
/// header is returned unchanged.
fn without_app1(jpeg: Vec<u8>) -> Vec<u8> {
    const SOI: [u8; 2] = [0xFF, 0xD8];
    const APP1: u8 = 0xE1;
    const SOS: u8 = 0xDA;
    const EOI: u8 = 0xD9;
    if !jpeg.starts_with(&SOI) {
        return jpeg;
    }
    let mut out = Vec::with_capacity(jpeg.len());
    out.extend_from_slice(&SOI);
    let mut pos = 2;
    loop {
        // Fill bytes (0xFF) may precede a marker.
        while jpeg.get(pos) == Some(&0xFF) && jpeg.get(pos + 1) == Some(&0xFF) {
            pos += 1;
        }
        let (Some(&0xFF), Some(&marker)) = (jpeg.get(pos), jpeg.get(pos + 1)) else {
            return jpeg;
        };
        if marker == SOS || marker == EOI {
            // Entropy-coded data follows: copy the rest as is.
            out.extend_from_slice(&jpeg[pos..]);
            return out;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            // Markers without a length.
            out.extend_from_slice(&jpeg[pos..pos + 2]);
            pos += 2;
            continue;
        }
        let (Some(&hi), Some(&lo)) = (jpeg.get(pos + 2), jpeg.get(pos + 3)) else {
            return jpeg;
        };
        let end = pos + 2 + usize::from(u16::from_be_bytes([hi, lo]));
        if end < pos + 4 || end > jpeg.len() {
            return jpeg;
        }
        if marker != APP1 {
            out.extend_from_slice(&jpeg[pos..end]);
        }
        pos = end;
    }
}

/// `when` on the computer's clock. A local time skipped by a daylight saving change (never
/// the case for the planned shots) falls back to the same wall time in UTC.
fn local_system_time(when: NaiveDateTime) -> SystemTime {
    match Local.from_local_datetime(&when).earliest() {
        Some(local) => SystemTime::from(local),
        None => SystemTime::from(when.and_utc()),
    }
}

fn publish(staging: &Path, dir: &Path) -> CoreResult<()> {
    for storage in storage_names() {
        let from = staging.join(storage);
        let to = dir.join(storage);
        if let Err(err) = fs::rename(&from, &to) {
            // Another process filling the same folder may have finished first; its copy is
            // as good as this one.
            if !to.is_dir() {
                return Err(failed(&to, err));
            }
        }
    }
    Ok(())
}

fn failed(path: &Path, err: io::Error) -> CoreError {
    CoreError::new(ErrorKind::Io, "Couldn't create the demo photos.")
        .with_detail(format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests;
