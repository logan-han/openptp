//! Where files go on the computer. Pure functions, no I/O except `resolve_conflict`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate};

use crate::model::{CameraFile, ConflictPolicy, FolderLayout};

/// Longest file name `sanitise_filename` returns, in bytes. Most filesystems allow 255; the
/// margin leaves room for "-N" suffixes and the `.<name>.openptp-part` temp name.
pub const MAX_FILENAME_BYTES: usize = 200;

/// Used when nothing usable is left of a camera-supplied name.
const FALLBACK_NAME: &str = "unnamed";

/// Extensions longer than this are treated as part of the stem when a name is shortened.
const MAX_EXTENSION_BYTES: usize = 16;

/// "name.ext", "name-1.ext", ... are tried up to this many times before giving up.
const MAX_CANDIDATES: u32 = 10_000;

/// Destination directory for `file` under `base` according to `layout`.
/// Dates come from `captured_at`, then `modified_at`, then `today` ("YYYY-MM-DD").
/// Camera folder names are sanitised (no separators, no "..").
///
/// Dates are the camera's local calendar date (the first ten characters of the timestamp),
/// so a shot taken at 23:30 on the camera's clock lands in that day's folder whatever the
/// computer's time zone. A malformed `today` falls back to the computer's current date.
/// `CameraFolders` keeps the last component of the camera folder ("DCIM/102RICOH" gives
/// "102RICOH"); files at the storage root go straight into `base`.
pub fn destination_dir(
    base: &Path,
    layout: FolderLayout,
    file: &CameraFile,
    today: &str,
) -> PathBuf {
    match layout {
        FolderLayout::Flat => base.to_path_buf(),
        FolderLayout::ByDate => base.join(folder_date(file, today).format("%Y-%m-%d").to_string()),
        FolderLayout::ByYearThenDate => {
            let date = folder_date(file, today);
            base.join(format!("{:04}", date.year()))
                .join(date.format("%Y-%m-%d").to_string())
        }
        FolderLayout::CameraFolders => match camera_folder_name(&file.folder) {
            Some(name) => base.join(name),
            None => base.to_path_buf(),
        },
    }
}

/// Make a camera-supplied filename safe for macOS/Linux filesystems (strip separators,
/// control characters, leading dots; never empty).
///
/// Separators and the characters FAT/exFAT/SMB volumes reject (`/ \ : * ? " < > |`) become
/// `_`; control characters and invisible bidirectional formatting characters (which can
/// disguise an extension) are removed; leading dots and spaces go (no hidden files, no "."
/// or ".."), and so do trailing dots and spaces, which Windows-formatted disks can't store.
/// Names longer than `MAX_FILENAME_BYTES` are shortened, keeping the extension.
pub fn sanitise_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter_map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => Some('_'),
            c if c.is_control() || is_bidi_control(c) => None,
            c => Some(c),
        })
        .collect();
    let trimmed = cleaned
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return FALLBACK_NAME.to_owned();
    }
    shorten(trimmed, MAX_FILENAME_BYTES)
}

/// "name.ext" with "-n" before the extension: `numbered_filename("R0001234.JPG", 2)` is
/// "R0001234-2.JPG". `n == 0` returns the name unchanged; a name without an extension gets
/// the suffix at the end ("README-1"), and so does a name whose only dot is its first
/// character (".profile-1").
pub fn numbered_filename(filename: &str, n: u32) -> String {
    if n == 0 {
        return filename.to_owned();
    }
    match split_extension(filename) {
        Some((stem, ext)) => format!("{stem}-{n}.{ext}"),
        None => format!("{filename}-{n}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Write to this path (it does not exist, or policy is Overwrite).
    Write(PathBuf),
    /// A file with the same name and size already exists here.
    Identical(PathBuf),
}

/// Decide the final path for `dir/filename` given what's on disk.
/// `Rename` and the different-size case of `SkipIdentical` pick "name-1.ext", "name-2.ext", ...
///
/// Candidates are tried in order ("name.ext", "name-1.ext", ...). With `SkipIdentical` the
/// first candidate that is a regular file of `incoming_size` bytes is `Identical`, so a file
/// saved earlier as "name-1.ext" is recognised instead of being imported a third time.
/// `Overwrite` replaces "name.ext" unless a folder has that name, in which case it takes the
/// first free numbered name. Folders, symlinks and other non-files are never `Identical`.
/// `filename` must be a plain name (see `sanitise_filename`); names with separators, or "."
/// and "..", are rejected with `InvalidInput`.
pub fn resolve_conflict(
    dir: &Path,
    filename: &str,
    incoming_size: u64,
    policy: ConflictPolicy,
) -> std::io::Result<ConflictResolution> {
    if !is_plain_name(filename) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{filename:?} is not a plain file name"),
        ));
    }
    if policy == ConflictPolicy::Overwrite {
        let target = dir.join(filename);
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(ConflictResolution::Write(target)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(ConflictResolution::Write(target))
            }
            Err(err) => return Err(err),
        }
    }
    for n in 0..MAX_CANDIDATES {
        let candidate = dir.join(numbered_filename(filename, n));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(ConflictResolution::Write(candidate));
            }
            Err(err) => return Err(err),
            Ok(meta)
                if policy == ConflictPolicy::SkipIdentical
                    && meta.is_file()
                    && meta.len() == incoming_size =>
            {
                return Ok(ConflictResolution::Identical(candidate));
            }
            Ok(_) => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "{MAX_CANDIDATES} files named like {filename:?} already exist in {}",
            dir.display()
        ),
    ))
}

/// The upper bound on numbered candidates, for callers that walk them themselves.
pub(crate) const fn max_candidates() -> u32 {
    MAX_CANDIDATES
}

/// True for a name that stays inside its folder: not empty, no separators, not "." or "..".
pub(crate) fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn folder_date(file: &CameraFile, today: &str) -> NaiveDate {
    [
        file.captured_at.as_deref(),
        file.modified_at.as_deref(),
        Some(today),
    ]
    .into_iter()
    .flatten()
    .find_map(calendar_date)
    .unwrap_or_else(|| Local::now().date_naive())
}

/// The calendar date at the start of a "YYYY-MM-DD..." timestamp, when it is a real date.
/// Years before 1900 are rejected: cameras with a flat clock battery report nonsense.
fn calendar_date(timestamp: &str) -> Option<NaiveDate> {
    let day = timestamp.trim().get(..10)?;
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    (1900..=9999).contains(&date.year()).then_some(date)
}

fn camera_folder_name(folder: &str) -> Option<String> {
    let last = folder
        .split(['/', '\\'])
        .rev()
        .find(|part| !part.trim().is_empty())?;
    let name = sanitise_filename(last);
    (name != FALLBACK_NAME || last.trim() == FALLBACK_NAME).then_some(name)
}

/// Unicode formatting characters that reorder text (LRE, RLE, PDF, LRO, RLO, LRI, RLI, FSI,
/// PDI, LRM, RLM, ALM). "R0001234\u{202E}GPJ.exe" would otherwise display as "R0001234exe.JPG".
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

/// The name and extension around the last dot, when there is a non-empty stem and extension.
fn split_extension(name: &str) -> Option<(&str, &str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some((stem, ext))
}

/// Cut `name` to at most `max` bytes on a character boundary, keeping a short extension.
fn shorten(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_owned();
    }
    match split_extension(name).filter(|(_, ext)| ext.len() <= MAX_EXTENSION_BYTES) {
        Some((stem, ext)) => {
            let stem = truncate_at_char(stem, max - ext.len() - 1)
                .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
            if stem.is_empty() {
                format!("{FALLBACK_NAME}.{ext}")
            } else {
                format!("{stem}.{ext}")
            }
        }
        None => truncate_at_char(name, max)
            .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
            .to_owned(),
    }
}

fn truncate_at_char(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileFormat;

    fn file(folder: &str, captured: Option<&str>, modified: Option<&str>) -> CameraFile {
        CameraFile {
            handle: 7,
            storage_id: 0x0001_0001,
            parent: 3,
            folder: folder.into(),
            filename: "R0001234.JPG".into(),
            format: FileFormat::Jpeg,
            size: 100,
            captured_at: captured.map(Into::into),
            modified_at: modified.map(Into::into),
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        }
    }

    fn base() -> PathBuf {
        PathBuf::from("/Users/me/Pictures/OpenPTP")
    }

    #[test]
    fn layouts() {
        let f = file(
            "DCIM/102RICOH",
            Some("2026-11-04T09:30:00"),
            Some("2026-11-05T10:00:00"),
        );
        let today = "2027-01-01";
        assert_eq!(
            destination_dir(&base(), FolderLayout::Flat, &f, today),
            base()
        );
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &f, today),
            base().join("2026-11-04")
        );
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByYearThenDate, &f, today),
            base().join("2026").join("2026-11-04")
        );
        assert_eq!(
            destination_dir(&base(), FolderLayout::CameraFolders, &f, today),
            base().join("102RICOH")
        );
    }

    #[test]
    fn dates_fall_back_from_capture_to_modified_to_today() {
        let modified_only = file("DCIM/100RICOH", None, Some("2026-10-31T23:59:59"));
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &modified_only, "2027-01-01"),
            base().join("2026-10-31")
        );
        let undated = file("DCIM/100RICOH", None, None);
        assert_eq!(
            destination_dir(
                &base(),
                FolderLayout::ByYearThenDate,
                &undated,
                "2027-01-02"
            ),
            base().join("2027").join("2027-01-02")
        );
        // Garbage and impossible dates are skipped, not used as folder names.
        let garbage = file(
            "DCIM/100RICOH",
            Some("0000-00-00T00:00:00"),
            Some("not a date"),
        );
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &garbage, "2027-01-03"),
            base().join("2027-01-03")
        );
        let impossible = file("DCIM", Some("2026-02-30T10:00:00"), None);
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &impossible, "2027-01-04"),
            base().join("2027-01-04")
        );
        let ancient = file(
            "DCIM",
            Some("1801-01-01T00:00:00"),
            Some("2026-06-01T08:00:00"),
        );
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &ancient, "2027-01-05"),
            base().join("2026-06-01")
        );
    }

    #[test]
    fn dates_use_the_camera_clock_and_ignore_offsets() {
        let late = file("DCIM", Some("2026-11-04T23:59:59+10:00"), None);
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &late, "2027-01-01"),
            base().join("2026-11-04")
        );
        let fractional = file("DCIM", Some("2026-03-01T00:00:00.250"), None);
        assert_eq!(
            destination_dir(&base(), FolderLayout::ByDate, &fractional, "2027-01-01"),
            base().join("2026-03-01")
        );
    }

    #[test]
    fn malformed_today_uses_the_computer_date() {
        let undated = file("DCIM", None, None);
        let dir = destination_dir(&base(), FolderLayout::ByDate, &undated, "../../etc");
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(calendar_date(&name).is_some(), "{name} is a date");
        assert_eq!(dir.parent(), Some(base().as_path()));
    }

    #[test]
    fn camera_folders_are_sanitised() {
        let cases = [
            ("DCIM/102RICOH", Some("102RICOH")),
            ("DCIM/102RICOH/", Some("102RICOH")),
            ("102RICOH", Some("102RICOH")),
            ("DCIM/..", None),
            ("DCIM/.", None),
            ("..", None),
            ("", None),
            ("DCIM/.hidden", Some("hidden")),
            ("DCIM/a:b*c", Some("a_b_c")),
            ("DCIM\\WIN", Some("WIN")),
            ("DCIM/unnamed", Some("unnamed")),
        ];
        for (folder, expected) in cases {
            let f = file(folder, Some("2026-11-04T09:30:00"), None);
            let dir = destination_dir(&base(), FolderLayout::CameraFolders, &f, "2027-01-01");
            match expected {
                Some(name) => assert_eq!(dir, base().join(name), "{folder:?}"),
                None => assert_eq!(dir, base(), "{folder:?}"),
            }
            assert!(dir.starts_with(base()), "{folder:?} stays under the base");
        }
    }

    #[test]
    fn sanitising_keeps_normal_names() {
        for name in [
            "R0001234.JPG",
            "R0001234.DNG",
            "IMG_0001.HEIC",
            "Photo 1.jpeg",
            "写真.jpg",
            "café-crème.png",
            "a.b.c.tar.gz",
        ] {
            assert_eq!(sanitise_filename(name), name);
        }
    }

    #[test]
    fn sanitising_strips_separators_controls_and_dots() {
        let cases = [
            ("a/b.JPG", "a_b.JPG"),
            ("a\\b.JPG", "a_b.JPG"),
            ("../../etc/passwd", "_.._etc_passwd"),
            ("..", FALLBACK_NAME),
            (".", FALLBACK_NAME),
            ("....", FALLBACK_NAME),
            ("", FALLBACK_NAME),
            ("   ", FALLBACK_NAME),
            ("\0\n\t", FALLBACK_NAME),
            (".hidden", "hidden"),
            ("..JPG", "JPG"),
            (". .x.JPG", "x.JPG"),
            ("name.", "name"),
            ("name. . ", "name"),
            ("  spaced  .JPG  ", "spaced  .JPG"),
            ("line\nbreak.JPG", "linebreak.JPG"),
            ("tab\there.JPG", "tabhere.JPG"),
            ("nul\0.JPG", "nul.JPG"),
            ("del\u{7f}.JPG", "del.JPG"),
            ("c1\u{85}.JPG", "c1.JPG"),
            ("what?.JPG", "what_.JPG"),
            ("a:b*c\"d<e>f|g.JPG", "a_b_c_d_e_f_g.JPG"),
            ("R0001234\u{202E}GPJ.exe", "R0001234GPJ.exe"),
            ("\u{2066}x\u{2069}.JPG", "x.JPG"),
        ];
        for (input, expected) in cases {
            assert_eq!(sanitise_filename(input), expected, "{input:?}");
        }
    }

    #[test]
    fn sanitised_names_are_plain_and_never_hidden() {
        for input in ["..", "/", "\\", ".", "./x", "x/..", ".DS_Store", "\u{0}"] {
            let name = sanitise_filename(input);
            assert!(is_plain_name(&name), "{input:?} -> {name:?}");
            assert!(!name.starts_with('.'), "{input:?} -> {name:?}");
        }
    }

    #[test]
    fn long_names_are_shortened_keeping_the_extension() {
        let long = format!("{}.JPG", "a".repeat(400));
        let short = sanitise_filename(&long);
        assert_eq!(short.len(), MAX_FILENAME_BYTES);
        assert!(short.ends_with(".JPG"));

        // Multi-byte characters are never split.
        let wide = format!("{}.jpg", "写".repeat(100));
        let short = sanitise_filename(&wide);
        assert!(short.len() <= MAX_FILENAME_BYTES);
        assert!(short.ends_with(".jpg"));
        assert!(short.trim_end_matches(".jpg").chars().all(|c| c == '写'));

        // No usable extension: cut the whole name.
        let no_ext = "b".repeat(300);
        assert_eq!(sanitise_filename(&no_ext).len(), MAX_FILENAME_BYTES);
        let huge_ext = format!("x.{}", "e".repeat(300));
        assert_eq!(sanitise_filename(&huge_ext).len(), MAX_FILENAME_BYTES);

        // The temp name used while writing still fits a 255-byte filesystem limit.
        let part = format!(".{}.openptp-part", numbered_filename(&short, 9_999));
        assert!(part.len() <= 255);
    }

    #[test]
    fn numbered_names_go_before_the_extension() {
        assert_eq!(numbered_filename("R0001234.JPG", 0), "R0001234.JPG");
        assert_eq!(numbered_filename("R0001234.JPG", 1), "R0001234-1.JPG");
        assert_eq!(numbered_filename("R0001234.JPG", 12), "R0001234-12.JPG");
        assert_eq!(numbered_filename("archive.tar.gz", 2), "archive.tar-2.gz");
        assert_eq!(numbered_filename("README", 1), "README-1");
        assert_eq!(numbered_filename(".profile", 1), ".profile-1");
        assert_eq!(numbered_filename("trailing.", 1), "trailing.-1");
    }

    fn write(dir: &Path, name: &str, len: usize) {
        fs::write(dir.join(name), vec![7u8; len]).unwrap();
    }

    #[test]
    fn free_names_are_written_whatever_the_policy() {
        let tmp = tempfile::tempdir().unwrap();
        for policy in [
            ConflictPolicy::SkipIdentical,
            ConflictPolicy::Rename,
            ConflictPolicy::Overwrite,
        ] {
            assert_eq!(
                resolve_conflict(tmp.path(), "R0001234.JPG", 10, policy).unwrap(),
                ConflictResolution::Write(tmp.path().join("R0001234.JPG"))
            );
        }
    }

    #[test]
    fn skip_identical_compares_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, "R0001234.JPG", 10);
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 10, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Identical(dir.join("R0001234.JPG"))
        );
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 11, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Write(dir.join("R0001234-1.JPG"))
        );
        // A copy kept earlier under a numbered name is recognised, not imported again.
        write(dir, "R0001234-1.JPG", 11);
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 11, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Identical(dir.join("R0001234-1.JPG"))
        );
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 12, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Write(dir.join("R0001234-2.JPG"))
        );
    }

    #[test]
    fn rename_always_keeps_both() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, "R0001234.JPG", 10);
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 10, ConflictPolicy::Rename).unwrap(),
            ConflictResolution::Write(dir.join("R0001234-1.JPG"))
        );
        write(dir, "R0001234-1.JPG", 10);
        write(dir, "R0001234-2.JPG", 3);
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 10, ConflictPolicy::Rename).unwrap(),
            ConflictResolution::Write(dir.join("R0001234-3.JPG"))
        );
        write(dir, "README", 1);
        assert_eq!(
            resolve_conflict(dir, "README", 1, ConflictPolicy::Rename).unwrap(),
            ConflictResolution::Write(dir.join("README-1"))
        );
    }

    #[test]
    fn overwrite_replaces_files_but_not_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        write(dir, "R0001234.JPG", 10);
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", 99, ConflictPolicy::Overwrite).unwrap(),
            ConflictResolution::Write(dir.join("R0001234.JPG"))
        );
        fs::create_dir(dir.join("FOLDER.JPG")).unwrap();
        write(dir, "FOLDER-1.JPG", 5);
        assert_eq!(
            resolve_conflict(dir, "FOLDER.JPG", 5, ConflictPolicy::Overwrite).unwrap(),
            ConflictResolution::Write(dir.join("FOLDER-2.JPG")),
            "a folder in the way is never replaced, and neither is the next file"
        );
    }

    #[test]
    fn folders_and_links_are_never_identical() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("R0001234.JPG")).unwrap();
        let size = fs::symlink_metadata(dir.join("R0001234.JPG"))
            .unwrap()
            .len();
        assert_eq!(
            resolve_conflict(dir, "R0001234.JPG", size, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Write(dir.join("R0001234-1.JPG"))
        );
        #[cfg(unix)]
        {
            write(dir, "target.bin", 4);
            std::os::unix::fs::symlink(dir.join("target.bin"), dir.join("LINK.JPG")).unwrap();
            assert_eq!(
                resolve_conflict(dir, "LINK.JPG", 4, ConflictPolicy::SkipIdentical).unwrap(),
                ConflictResolution::Write(dir.join("LINK-1.JPG"))
            );
            // A dangling link still occupies its name.
            std::os::unix::fs::symlink(dir.join("missing"), dir.join("DANGLING.JPG")).unwrap();
            assert_eq!(
                resolve_conflict(dir, "DANGLING.JPG", 4, ConflictPolicy::Rename).unwrap(),
                ConflictResolution::Write(dir.join("DANGLING-1.JPG"))
            );
        }
    }

    #[test]
    fn dot_files_and_unsafe_names_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", ".", "..", "a/b", "..\\x", "nul\0"] {
            let err =
                resolve_conflict(tmp.path(), bad, 1, ConflictPolicy::SkipIdentical).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
        // A sanitised dot file is a normal name.
        let name = sanitise_filename(".DS_Store");
        assert_eq!(
            resolve_conflict(tmp.path(), &name, 1, ConflictPolicy::Rename).unwrap(),
            ConflictResolution::Write(tmp.path().join("DS_Store"))
        );
    }

    #[test]
    fn missing_folders_mean_every_name_is_free() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("not-yet");
        assert_eq!(
            resolve_conflict(&dir, "R0001234.JPG", 1, ConflictPolicy::SkipIdentical).unwrap(),
            ConflictResolution::Write(dir.join("R0001234.JPG"))
        );
    }
}
