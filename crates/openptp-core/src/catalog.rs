//! Turning a flat list of camera files into grid items, all at once ([`build_items`]) or as a
//! walk of the camera finds them ([`CatalogStream`]).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use tracing::debug;

use crate::model::{CameraFile, CatalogOptions, CatalogProgress, FileFormat, ItemKind, PhotoItem};

/// Streamed items go out in batches of about this many files...
pub const STREAM_BATCH_FILES: usize = 50;
/// ...or at least this often while items are waiting, whichever comes first.
pub const STREAM_BATCH_INTERVAL: Duration = Duration::from_millis(250);
/// How many more files a photo that could be half of a RAW+JPEG pair waits for its partner
/// before it goes out alone. A camera writes both files of a shot together, so their handles,
/// and their places in a walk in handle order, are close.
pub const PAIR_LOOKAHEAD: u64 = 8;

/// Group files into items and sort newest first (capture date, then modified date, then
/// filename descending; undated items last).
///
/// With `pair_raw_jpeg`, files in the same storage + folder whose stems match
/// case-insensitively ("IMG_1234.JPG" + "IMG_1234.DNG") become one item whose primary is
/// the JPEG. Videos and other files are never paired with photos. Every input file appears
/// in exactly one item.
///
/// Within an item the primary is the JPEG if there is one, else the RAW, else the first file
/// by name; the other files follow in filename order. Ties in the item order are broken by
/// folder (descending), storage id and primary handle (descending), so the result does not
/// depend on the order of `files`.
pub fn build_items(files: &[CameraFile], opts: CatalogOptions) -> Vec<PhotoItem> {
    let mut items: Vec<PhotoItem> = group_files(files, opts.pair_raw_jpeg)
        .into_iter()
        .map(make_item)
        .collect();
    items.sort_by(compare_items);
    items
}

/// Item id for a storage + primary handle: "<storage_id>:<handle>".
pub fn item_id(storage_id: u32, primary: u32) -> String {
    format!("{storage_id}:{primary}")
}

/// Shots keyed by storage, folder and lower-cased stem. Only image files are grouped: a
/// video or any other file is always an item of its own, whatever its name.
fn group_files(files: &[CameraFile], pair_raw_jpeg: bool) -> Vec<Vec<&CameraFile>> {
    let mut groups: Vec<Vec<&CameraFile>> = Vec::with_capacity(files.len());
    let mut by_key: HashMap<(u32, &str, String), usize> = HashMap::new();
    for file in files {
        if !(pair_raw_jpeg && file.format.is_image()) {
            groups.push(vec![file]);
            continue;
        }
        let key = (
            file.storage_id,
            file.folder.as_str(),
            file.stem().to_lowercase(),
        );
        match by_key.get(&key) {
            Some(&index) => groups[index].push(file),
            None => {
                by_key.insert(key, groups.len());
                groups.push(vec![file]);
            }
        }
    }
    groups
}

fn make_item(mut files: Vec<&CameraFile>) -> PhotoItem {
    files.sort_by(|a, b| a.filename.cmp(&b.filename).then(a.handle.cmp(&b.handle)));
    let primary_index = files
        .iter()
        .position(|f| f.format == FileFormat::Jpeg)
        .or_else(|| files.iter().position(|f| f.format.is_raw()))
        .unwrap_or(0);
    let primary = files.remove(primary_index);
    files.insert(0, primary);

    let kind = if files.iter().any(|f| f.format.is_image()) {
        ItemKind::Photo
    } else if files.iter().any(|f| f.format == FileFormat::Video) {
        ItemKind::Video
    } else {
        ItemKind::Other
    };
    let captured_at = first_date(files.iter().copied(), captured).map(str::to_owned);

    PhotoItem {
        id: item_id(primary.storage_id, primary.handle),
        storage_id: primary.storage_id,
        folder: primary.folder.clone(),
        base_name: primary.stem().to_owned(),
        kind,
        captured_at,
        primary: primary.handle,
        total_size: files.iter().fold(0u64, |sum, f| sum.saturating_add(f.size)),
        protected: files.iter().any(|f| f.protected),
        has_raw: files.iter().any(|f| f.format.is_raw()),
        has_jpeg: files.iter().any(|f| f.format == FileFormat::Jpeg),
        files: files.into_iter().cloned().collect(),
    }
}

fn captured(file: &CameraFile) -> &Option<String> {
    &file.captured_at
}

fn modified(file: &CameraFile) -> &Option<String> {
    &file.modified_at
}

/// The first non-blank date among `files`. Item files are primary first, so the primary's
/// date wins and any other file's date is the fallback.
fn first_date<'a>(
    mut files: impl Iterator<Item = &'a CameraFile>,
    field: fn(&CameraFile) -> &Option<String>,
) -> Option<&'a str> {
    files.find_map(|f| field(f).as_deref().filter(|d| !d.trim().is_empty()))
}

/// Newest first. Dates are "YYYY-MM-DDTHH:MM:SS[offset]" strings in camera local time, so
/// comparing them as text orders them by the camera clock. A missing date sorts after every
/// date.
fn newest_first(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => b.cmp(a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_items(a: &PhotoItem, b: &PhotoItem) -> Ordering {
    fn date(item: &PhotoItem, field: fn(&CameraFile) -> &Option<String>) -> Option<&str> {
        first_date(item.files.iter(), field)
    }
    fn filename(item: &PhotoItem) -> &str {
        item.files
            .first()
            .map(|f| f.filename.as_str())
            .unwrap_or("")
    }
    newest_first(date(a, captured), date(b, captured))
        .then_with(|| newest_first(date(a, modified), date(b, modified)))
        .then_with(|| filename(b).cmp(filename(a)))
        .then_with(|| b.folder.cmp(&a.folder))
        .then_with(|| a.storage_id.cmp(&b.storage_id))
        .then_with(|| b.primary.cmp(&a.primary))
}

/// Sort items newest first, as [`build_items`] does.
pub fn sort_items(items: &mut [PhotoItem]) {
    items.sort_by(compare_items);
}

/// A shot: storage, folder and lower-cased stem, as `group_files` pairs files.
type ShotKey = (u32, String, String);

/// A shot waiting for the other half of a RAW+JPEG pair.
struct Held {
    files: Vec<CameraFile>,
    /// The walk position of its first file.
    since: u64,
}

/// Turns the files a catalogue walk reports, as it reports them, into the messages streamed
/// to the UI: progress, with the items completed since the previous message, newest first.
///
/// Items are released in batches of about [`STREAM_BATCH_FILES`] files, or after
/// [`STREAM_BATCH_INTERVAL`] while any are waiting. With RAW+JPEG pairing, a photo that could
/// be half of a pair is held back until its partner arrives (a shot with a JPEG and a RAW is
/// complete) or the walk has moved [`PAIR_LOOKAHEAD`] files past it, so a pair goes out as one
/// item once both files are known. A file that turns up after its shot went out (the camera
/// numbered the two files far apart) goes out on its own; the catalogue built from every file
/// at the end pairs it. Files from a saved listing go out at once, fully paired.
///
/// No I/O and no clock of its own: the caller passes the time, and sends what comes back.
/// Call [`CatalogStream::finish`] when a storage is done.
pub struct CatalogStream {
    pair_raw_jpeg: bool,
    /// The latest progress of the storage being listed, repeated in every message.
    latest: Option<CatalogProgress>,
    /// Files seen on the storage so far.
    position: u64,
    held: HashMap<ShotKey, Held>,
    /// Shots of the storage already released.
    released: HashSet<ShotKey>,
    /// Items released and not sent yet, and how many files they hold.
    ready: Vec<PhotoItem>,
    ready_files: usize,
    last_sent: Instant,
    /// Files that came after their shot had gone out, on this storage.
    late: u32,
}

impl CatalogStream {
    pub fn new(opts: CatalogOptions, now: Instant) -> CatalogStream {
        CatalogStream {
            pair_raw_jpeg: opts.pair_raw_jpeg,
            latest: None,
            position: 0,
            held: HashMap::new(),
            released: HashSet::new(),
            ready: Vec::new(),
            ready_files: 0,
            last_sent: now,
            late: 0,
        }
    }

    /// Progress from the walk: the message to send, with the items whose batch is due.
    pub fn progress(&mut self, progress: CatalogProgress, now: Instant) -> Vec<CatalogProgress> {
        let mut out = self.switch_storage(progress.storage_id, now);
        self.latest = Some(CatalogProgress {
            new_items: Vec::new(),
            from_cache: false,
            ..progress
        });
        if self.due(now) {
            out.extend(self.flush(now));
        } else {
            out.push(self.message(Vec::new(), false));
        }
        out
    }

    /// Files from the walk, in the order it read them: the messages due now, if any.
    pub fn files(
        &mut self,
        files: Vec<CameraFile>,
        from_cache: bool,
        now: Instant,
    ) -> Vec<CatalogProgress> {
        let Some(first) = files.first() else {
            return Vec::new();
        };
        let mut out = self.switch_storage(first.storage_id, now);
        if from_cache {
            // A saved listing is complete: everything at once, paired as the catalogue will be.
            out.extend(self.flush(now));
            let items = build_items(
                &files,
                CatalogOptions {
                    pair_raw_jpeg: self.pair_raw_jpeg,
                },
            );
            out.push(self.message(items, true));
            self.last_sent = now;
            return out;
        }
        for file in files {
            self.position += 1;
            self.take(file);
        }
        self.release_passed();
        if self.due(now) {
            out.extend(self.flush(now));
        }
        out
    }

    /// The items whose batch is due by `now`, if any: call it now and then, so items go out
    /// on time while the walk is busy elsewhere.
    pub fn tick(&mut self, now: Instant) -> Vec<CatalogProgress> {
        if self.due(now) {
            self.flush(now)
        } else {
            Vec::new()
        }
    }

    /// The storage is done: everything held and ready goes out.
    pub fn finish(&mut self, now: Instant) -> Vec<CatalogProgress> {
        let mut held: Vec<(ShotKey, Held)> = self.held.drain().collect();
        held.sort_by_key(|(_, shot)| shot.since);
        for (key, shot) in held {
            self.release(key, shot.files);
        }
        if self.late > 0 {
            let storage = self.latest.as_ref().map_or(0, |p| p.storage_id);
            debug!(
                storage = format_args!("{storage:#010x}"),
                late = self.late,
                "some files came after their shot was streamed; the catalogue pairs them"
            );
        }
        let out = self.flush(now);
        self.position = 0;
        self.released.clear();
        self.late = 0;
        out
    }

    /// Finish the storage being listed when the walk has moved on to another one.
    fn switch_storage(&mut self, storage_id: u32, now: Instant) -> Vec<CatalogProgress> {
        match &self.latest {
            Some(latest) if latest.storage_id != storage_id => {
                let out = self.finish(now);
                self.latest = None;
                out
            }
            _ => Vec::new(),
        }
    }

    fn take(&mut self, file: CameraFile) {
        if !(self.pair_raw_jpeg && file.format.is_image()) {
            self.ready_item(make_item(vec![&file]));
            return;
        }
        let key = (
            file.storage_id,
            file.folder.clone(),
            file.stem().to_lowercase(),
        );
        if let Some(shot) = self.held.get_mut(&key) {
            shot.files.push(file);
            if is_complete_pair(&shot.files) {
                if let Some(shot) = self.held.remove(&key) {
                    self.release(key, shot.files);
                }
            }
        } else if self.released.contains(&key) {
            // Its shot has gone out already; the catalogue at the end pairs them.
            self.late += 1;
            self.ready_item(make_item(vec![&file]));
        } else {
            self.held.insert(
                key,
                Held {
                    files: vec![file],
                    since: self.position,
                },
            );
        }
    }

    /// Release the shots the walk has moved far enough past.
    fn release_passed(&mut self) {
        let position = self.position;
        let mut passed: Vec<(ShotKey, u64)> = self
            .held
            .iter()
            .filter(|(_, shot)| position - shot.since >= PAIR_LOOKAHEAD)
            .map(|(key, shot)| (key.clone(), shot.since))
            .collect();
        passed.sort_by_key(|(_, since)| *since);
        for (key, _) in passed {
            if let Some(shot) = self.held.remove(&key) {
                self.release(key, shot.files);
            }
        }
    }

    fn release(&mut self, key: ShotKey, files: Vec<CameraFile>) {
        self.released.insert(key);
        self.ready_item(make_item(files.iter().collect()));
    }

    fn ready_item(&mut self, item: PhotoItem) {
        self.ready_files += item.files.len();
        self.ready.push(item);
    }

    fn due(&self, now: Instant) -> bool {
        !self.ready.is_empty()
            && (self.ready_files >= STREAM_BATCH_FILES
                || now.saturating_duration_since(self.last_sent) >= STREAM_BATCH_INTERVAL)
    }

    /// Everything ready, newest first, in messages of about [`STREAM_BATCH_FILES`] files.
    fn flush(&mut self, now: Instant) -> Vec<CatalogProgress> {
        if self.ready.is_empty() {
            return Vec::new();
        }
        let mut ready = std::mem::take(&mut self.ready);
        self.ready_files = 0;
        self.last_sent = now;
        sort_items(&mut ready);
        let mut out = Vec::new();
        let mut batch = Vec::new();
        let mut batch_files = 0;
        for item in ready {
            batch_files += item.files.len();
            batch.push(item);
            if batch_files >= STREAM_BATCH_FILES {
                out.push(self.message(std::mem::take(&mut batch), false));
                batch_files = 0;
            }
        }
        if !batch.is_empty() {
            out.push(self.message(batch, false));
        }
        out
    }

    fn message(&self, new_items: Vec<PhotoItem>, from_cache: bool) -> CatalogProgress {
        let base = self.latest.clone().unwrap_or_else(|| {
            let storage_id = new_items.first().map_or(0, |item| item.storage_id);
            CatalogProgress::scanning(storage_id, 0, 0, None, None)
        });
        CatalogProgress {
            new_items,
            from_cache,
            ..base
        }
    }
}

/// A shot with a JPEG and a RAW file has both halves of its pair.
fn is_complete_pair(files: &[CameraFile]) -> bool {
    files.iter().any(|f| f.format == FileFormat::Jpeg) && files.iter().any(|f| f.format.is_raw())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const INTERNAL: u32 = 0x0001_0001;
    const SD: u32 = 0x0002_0001;

    fn file(handle: u32, storage_id: u32, folder: &str, filename: &str) -> CameraFile {
        CameraFile {
            handle,
            storage_id,
            parent: 0,
            folder: folder.into(),
            filename: filename.into(),
            format: FileFormat::from_filename(filename),
            size: 1000 + u64::from(handle),
            captured_at: Some("2026-11-01T09:00:00".into()),
            modified_at: Some("2026-11-01T09:00:00".into()),
            width: None,
            height: None,
            protected: false,
            has_thumbnail: true,
        }
    }

    fn dated(mut f: CameraFile, captured: Option<&str>, modified: Option<&str>) -> CameraFile {
        f.captured_at = captured.map(Into::into);
        f.modified_at = modified.map(Into::into);
        f
    }

    fn paired() -> CatalogOptions {
        CatalogOptions {
            pair_raw_jpeg: true,
        }
    }

    fn unpaired() -> CatalogOptions {
        CatalogOptions {
            pair_raw_jpeg: false,
        }
    }

    fn handles(item: &PhotoItem) -> Vec<u32> {
        item.files.iter().map(|f| f.handle).collect()
    }

    fn names(items: &[PhotoItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| {
                i.files
                    .iter()
                    .map(|f| f.filename.as_str())
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .collect()
    }

    #[test]
    fn empty_input_gives_no_items() {
        assert!(build_items(&[], paired()).is_empty());
        assert!(build_items(&[], unpaired()).is_empty());
    }

    #[test]
    fn raw_and_jpeg_with_the_same_stem_become_one_item() {
        let files = [
            file(11, INTERNAL, "DCIM/100MEDIA", "IMG_1234.DNG"),
            file(10, INTERNAL, "DCIM/100MEDIA", "IMG_1234.JPG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.id, format!("{INTERNAL}:10"));
        assert_eq!(item.id, item_id(INTERNAL, 10));
        assert_eq!(item.primary, 10);
        assert_eq!(handles(item), vec![10, 11]);
        assert_eq!(item.base_name, "IMG_1234");
        assert_eq!(item.folder, "DCIM/100MEDIA");
        assert_eq!(item.storage_id, INTERNAL);
        assert_eq!(item.kind, ItemKind::Photo);
        assert!(item.has_raw);
        assert!(item.has_jpeg);
        assert_eq!(item.total_size, 1010 + 1011);
        assert!(!item.protected);
    }

    #[test]
    fn pairing_ignores_case_of_stem_and_extension() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "img_0001.dng"),
            file(2, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].primary, 2);
        assert_eq!(
            items[0].base_name, "IMG_0001",
            "base name comes from the primary"
        );
        assert_eq!(handles(&items[0]), vec![2, 1]);
    }

    #[test]
    fn same_stem_in_other_folders_or_storages_is_not_paired() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(2, INTERNAL, "DCIM/101MEDIA", "IMG_0001.DNG"),
            file(3, SD, "DCIM/100MEDIA", "IMG_0001.DNG"),
            file(4, INTERNAL, "", "IMG_0001.DNG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 4);
        assert!(items.iter().all(|i| i.files.len() == 1));
    }

    #[test]
    fn videos_and_other_files_are_never_paired() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(2, INTERNAL, "DCIM/100MEDIA", "IMG_0001.MOV"),
            file(3, INTERNAL, "DCIM/100MEDIA", "IMG_0001.WAV"),
            file(4, INTERNAL, "DCIM/100MEDIA", "IMG_0001.XMP"),
            file(5, INTERNAL, "DCIM/100MEDIA", "IMG_0001.MP4"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 5);
        let kind_of = |h: u32| items.iter().find(|i| i.primary == h).unwrap().kind;
        assert_eq!(kind_of(1), ItemKind::Photo);
        assert_eq!(kind_of(2), ItemKind::Video);
        assert_eq!(kind_of(3), ItemKind::Other);
        assert_eq!(kind_of(4), ItemKind::Other);
        assert_eq!(kind_of(5), ItemKind::Video);
        let video = items.iter().find(|i| i.primary == 2).unwrap();
        assert!(!video.has_jpeg && !video.has_raw);
        assert_eq!(video.base_name, "IMG_0001");
    }

    #[test]
    fn without_pairing_every_file_is_its_own_item() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(2, INTERNAL, "DCIM/100MEDIA", "IMG_0001.DNG"),
            file(3, INTERNAL, "DCIM/100MEDIA", "IMG_0002.JPG"),
        ];
        let items = build_items(&files, unpaired());
        assert_eq!(items.len(), 3);
        for item in &items {
            assert_eq!(item.files.len(), 1);
            assert_eq!(item.primary, item.files[0].handle);
            assert_eq!(item.id, item_id(item.storage_id, item.primary));
        }
        let dng = items.iter().find(|i| i.primary == 2).unwrap();
        assert!(dng.has_raw && !dng.has_jpeg);
        // Same date: filename descending keeps the two halves of a shot next to each other.
        assert_eq!(
            names(&items),
            vec!["IMG_0002.JPG", "IMG_0001.JPG", "IMG_0001.DNG"]
        );
    }

    #[test]
    fn raw_is_primary_when_there_is_no_jpeg() {
        let files = [
            file(7, INTERNAL, "DCIM", "IMG_0001.HEIC"),
            file(8, INTERNAL, "DCIM", "IMG_0001.DNG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].primary, 8);
        assert_eq!(handles(&items[0]), vec![8, 7]);
        assert!(items[0].has_raw && !items[0].has_jpeg);

        let raw_only = build_items(&[file(9, INTERNAL, "DCIM", "IMG_0009.DNG")], paired());
        assert_eq!(raw_only[0].primary, 9);
        assert_eq!(raw_only[0].kind, ItemKind::Photo);
    }

    #[test]
    fn first_file_by_name_is_primary_when_there_is_no_jpeg_or_raw() {
        let files = [
            file(3, INTERNAL, "DCIM", "IMG_0001.TIF"),
            file(2, INTERNAL, "DCIM", "IMG_0001.PNG"),
            file(1, INTERNAL, "DCIM", "IMG_0001.HEIC"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].primary, 1, "HEIC sorts first by name");
        assert_eq!(handles(&items[0]), vec![1, 2, 3]);
    }

    #[test]
    fn jpeg_is_primary_over_raw_and_other_images() {
        let files = [
            file(1, INTERNAL, "DCIM", "IMG_0001.DNG"),
            file(2, INTERNAL, "DCIM", "IMG_0001.HEIC"),
            file(3, INTERNAL, "DCIM", "IMG_0001.PEF"),
            file(4, INTERNAL, "DCIM", "IMG_0001.JPG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].primary, 4);
        assert_eq!(
            names(&items),
            vec!["IMG_0001.JPG+IMG_0001.DNG+IMG_0001.HEIC+IMG_0001.PEF"]
        );
    }

    #[test]
    fn several_jpegs_with_one_stem_pick_the_first_by_name() {
        let files = [
            file(5, INTERNAL, "DCIM", "img_0001.jpg"),
            file(6, INTERNAL, "DCIM", "IMG_0001.JPG"),
            file(7, INTERNAL, "DCIM", "IMG_0001.DNG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].primary, 6, "\"R...\" sorts before \"r...\"");
        assert_eq!(handles(&items[0]), vec![6, 7, 5]);
    }

    #[test]
    fn protected_and_sizes_cover_every_file() {
        let mut dng = file(2, INTERNAL, "DCIM", "IMG_0001.DNG");
        dng.protected = true;
        dng.size = u64::MAX;
        let files = [file(1, INTERNAL, "DCIM", "IMG_0001.JPG"), dng];
        let items = build_items(&files, paired());
        assert!(items[0].protected);
        assert_eq!(
            items[0].total_size,
            u64::MAX,
            "sizes saturate instead of overflowing"
        );
    }

    #[test]
    fn captured_at_comes_from_the_primary_or_any_file() {
        let jpeg = dated(
            file(1, INTERNAL, "DCIM", "IMG_0001.JPG"),
            Some("2026-11-02T10:00:00"),
            None,
        );
        let dng = dated(
            file(2, INTERNAL, "DCIM", "IMG_0001.DNG"),
            Some("2026-11-02T10:00:01"),
            None,
        );
        let items = build_items(&[dng.clone(), jpeg.clone()], paired());
        assert_eq!(items[0].captured_at.as_deref(), Some("2026-11-02T10:00:00"));

        let undated_jpeg = dated(jpeg, None, None);
        let items = build_items(&[undated_jpeg.clone(), dng], paired());
        assert_eq!(items[0].primary, 1);
        assert_eq!(items[0].captured_at.as_deref(), Some("2026-11-02T10:00:01"));

        let blank = dated(undated_jpeg, Some(" "), None);
        let items = build_items(&[blank], paired());
        assert_eq!(items[0].captured_at, None, "a blank date is no date");
    }

    #[test]
    fn sorts_newest_first_by_capture_date() {
        let files = [
            dated(
                file(1, INTERNAL, "DCIM", "IMG_0001.JPG"),
                Some("2026-11-01T09:00:00"),
                None,
            ),
            dated(
                file(2, INTERNAL, "DCIM", "IMG_0002.JPG"),
                Some("2026-11-03T07:00:00"),
                None,
            ),
            dated(
                file(3, INTERNAL, "DCIM", "IMG_0003.JPG"),
                Some("2026-11-02T23:59:59"),
                None,
            ),
            dated(
                file(4, SD, "DCIM", "IMG_0004.JPG"),
                Some("2026-11-03T07:00:01"),
                None,
            ),
        ];
        let items = build_items(&files, paired());
        let order: Vec<u32> = items.iter().map(|i| i.primary).collect();
        assert_eq!(order, vec![4, 2, 3, 1]);
    }

    #[test]
    fn modified_date_breaks_capture_date_ties() {
        let same = Some("2026-11-01T09:00:00");
        let files = [
            dated(
                file(1, INTERNAL, "DCIM", "A.JPG"),
                same,
                Some("2026-11-01T09:00:05"),
            ),
            dated(
                file(2, INTERNAL, "DCIM", "B.JPG"),
                same,
                Some("2026-11-01T09:00:09"),
            ),
            dated(file(3, INTERNAL, "DCIM", "C.JPG"), same, None),
        ];
        let items = build_items(&files, paired());
        assert_eq!(names(&items), vec!["B.JPG", "A.JPG", "C.JPG"]);
    }

    #[test]
    fn filename_descending_breaks_date_ties() {
        let files = [
            file(1, INTERNAL, "DCIM", "IMG_0001.JPG"),
            file(3, INTERNAL, "DCIM", "IMG_0003.JPG"),
            file(2, INTERNAL, "DCIM", "IMG_0002.JPG"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(
            names(&items),
            vec!["IMG_0003.JPG", "IMG_0002.JPG", "IMG_0001.JPG"]
        );
    }

    #[test]
    fn undated_items_go_last() {
        let files = [
            dated(file(1, INTERNAL, "DCIM", "IMG_0001.JPG"), None, None),
            dated(
                file(2, INTERNAL, "DCIM", "IMG_0002.JPG"),
                Some("2000-01-01T00:00:00"),
                None,
            ),
            dated(
                file(3, INTERNAL, "DCIM", "IMG_0003.JPG"),
                None,
                Some("2030-01-01T00:00:00"),
            ),
            dated(file(4, INTERNAL, "DCIM", "IMG_0004.JPG"), None, None),
            dated(
                file(5, INTERNAL, "DCIM", "IMG_0005.JPG"),
                Some("2026-11-04T08:00:00"),
                None,
            ),
        ];
        let items = build_items(&files, paired());
        let order: Vec<u32> = items.iter().map(|i| i.primary).collect();
        // Dated by capture first; then capture-less items by modified date; then fully undated
        // items by filename descending.
        assert_eq!(order, vec![5, 2, 3, 4, 1]);
    }

    #[test]
    fn identical_items_in_different_places_have_a_fixed_order() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(2, SD, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(3, INTERNAL, "DCIM/101MEDIA", "IMG_0001.JPG"),
            file(4, SD, "DCIM/100MEDIA", "IMG_0001.jpg.JPG"),
        ];
        let forward = build_items(&files, paired());
        let mut reversed_input = files.to_vec();
        reversed_input.reverse();
        let backward = build_items(&reversed_input, paired());
        assert_eq!(forward, backward);
        let order: Vec<u32> = forward.iter().map(|i| i.primary).collect();
        // Filename desc, then folder desc, then storage asc.
        assert_eq!(order, vec![4, 3, 1, 2]);
    }

    #[test]
    fn mixed_formats_in_a_folder_group_correctly() {
        let files = [
            file(1, INTERNAL, "DCIM/100MEDIA", "IMG_0001.JPG"),
            file(2, INTERNAL, "DCIM/100MEDIA", "IMG_0001.DNG"),
            file(3, INTERNAL, "DCIM/100MEDIA", "IMG_0002.JPG"),
            file(4, INTERNAL, "DCIM/100MEDIA", "IMG_0003.DNG"),
            file(5, INTERNAL, "DCIM/100MEDIA", "IMG_0004.MOV"),
            file(6, INTERNAL, "DCIM/100MEDIA", "README"),
        ];
        let items = build_items(&files, paired());
        assert_eq!(
            names(&items),
            vec![
                "README",
                "IMG_0004.MOV",
                "IMG_0003.DNG",
                "IMG_0002.JPG",
                "IMG_0001.JPG+IMG_0001.DNG"
            ]
        );
        let readme = &items[0];
        assert_eq!(readme.kind, ItemKind::Other);
        assert_eq!(readme.base_name, "README");
    }

    /// Small deterministic generator so the invariant test needs no extra dependency.
    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn pick<'a>(&mut self, options: &[&'a str]) -> &'a str {
            options[(self.next() % options.len() as u64) as usize]
        }
    }

    fn random_files(rng: &mut XorShift, count: u32) -> Vec<CameraFile> {
        let storages = [INTERNAL, SD];
        let folders = ["", "DCIM/100MEDIA", "DCIM/101MEDIA"];
        let stems = ["IMG_0001", "img_0001", "IMG_0002", "DSC_0003", "IMG_0004"];
        let extensions = [
            "JPG", "jpg", "DNG", "dng", "PEF", "HEIC", "MOV", "MP4", "WAV", "XMP", "TIF",
        ];
        let dates = [
            None,
            Some("2026-11-01T09:00:00"),
            Some("2026-11-02T18:30:00"),
            Some("2026-11-03T21:15:00"),
        ];
        (0..count)
            .map(|i| {
                let storage = storages[(rng.next() % 2) as usize];
                let folder = rng.pick(&folders);
                let name = format!("{}.{}", rng.pick(&stems), rng.pick(&extensions));
                let mut f = file(1000 + i, storage, folder, &name);
                f.captured_at = dates[(rng.next() % 4) as usize].map(Into::into);
                f.modified_at = dates[(rng.next() % 4) as usize].map(Into::into);
                f.protected = rng.next().is_multiple_of(5);
                f
            })
            .collect()
    }

    fn check_invariants(files: &[CameraFile], items: &[PhotoItem], pairing: bool) {
        // Every file appears in exactly one item.
        let mut seen = HashSet::new();
        for item in items {
            for f in &item.files {
                assert!(seen.insert(f.handle), "handle {} appears twice", f.handle);
            }
        }
        let all: HashSet<u32> = files.iter().map(|f| f.handle).collect();
        assert_eq!(seen, all);

        let ids: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids.len(), items.len(), "item ids are unique");

        for item in items {
            let primary = &item.files[0];
            assert_eq!(item.primary, primary.handle, "primary comes first");
            assert_eq!(item.id, item_id(item.storage_id, item.primary));
            assert!(item.files[1..]
                .windows(2)
                .all(|w| w[0].filename <= w[1].filename));
            for f in &item.files {
                assert_eq!(f.storage_id, item.storage_id);
                assert_eq!(f.folder, item.folder);
                assert_eq!(f.stem().to_lowercase(), item.base_name.to_lowercase());
            }
            if item.files.len() > 1 {
                assert!(pairing);
                assert!(
                    item.files.iter().all(|f| f.format.is_image()),
                    "only images pair: {item:?}"
                );
            }
            if item.files.iter().any(|f| f.format == FileFormat::Jpeg) {
                assert_eq!(primary.format, FileFormat::Jpeg);
            } else if item.files.iter().any(|f| f.format.is_raw()) {
                assert!(primary.format.is_raw());
            }
            assert_eq!(item.protected, item.files.iter().any(|f| f.protected));
            assert_eq!(
                item.total_size,
                item.files.iter().map(|f| f.size).sum::<u64>()
            );
            let expected_kind = match primary.format {
                f if f.is_image() => ItemKind::Photo,
                FileFormat::Video => ItemKind::Video,
                _ => ItemKind::Other,
            };
            assert_eq!(item.kind, expected_kind);
        }

        for pair in items.windows(2) {
            assert_ne!(
                compare_items(&pair[0], &pair[1]),
                Ordering::Greater,
                "items are sorted"
            );
        }
        let first_undated = items
            .iter()
            .position(|i| i.captured_at.is_none())
            .unwrap_or(items.len());
        assert!(
            items[first_undated..]
                .iter()
                .all(|i| i.captured_at.is_none()),
            "undated items are last"
        );
    }

    // -----------------------------------------------------------------------------------------
    // Streaming
    // -----------------------------------------------------------------------------------------

    fn stream(pairing: bool) -> (CatalogStream, Instant) {
        let start = Instant::now();
        let opts = CatalogOptions {
            pair_raw_jpeg: pairing,
        };
        (CatalogStream::new(opts, start), start)
    }

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    /// The items of `messages`, as file names joined like `names`.
    fn streamed(messages: &[CatalogProgress]) -> Vec<String> {
        messages.iter().flat_map(|m| names(&m.new_items)).collect()
    }

    /// Photo `n` of a folder, newer for higher `n`, as a camera numbers them.
    fn shot(handle: u32, name: &str, n: u32) -> CameraFile {
        dated(
            file(handle, INTERNAL, "DCIM/100MEDIA", name),
            Some(&format!("2026-11-05T12:{:02}:{:02}", n / 60, n % 60)),
            None,
        )
    }

    #[test]
    fn a_pair_goes_out_once_both_files_are_known() {
        let (mut s, start) = stream(true);
        let progress = CatalogProgress::scanning(INTERNAL, 2, 1, None, Some(4));
        assert!(s.progress(progress, start)[0].new_items.is_empty());
        let jpeg = shot(11, "IMG_0002.JPG", 2);
        let dng = shot(12, "IMG_0002.DNG", 2);
        assert!(s.files(vec![dng], false, at(start, 1)).is_empty());
        // The partner completes the shot; it goes out with the next batch.
        assert!(s.files(vec![jpeg], false, at(start, 2)).is_empty());
        let sent = s.progress(
            CatalogProgress::scanning(INTERNAL, 4, 1, None, Some(4)),
            at(start, 300),
        );
        assert_eq!(sent.len(), 1);
        assert_eq!(streamed(&sent), ["IMG_0002.JPG+IMG_0002.DNG"]);
        let message = &sent[0];
        assert_eq!((message.scanned, message.total), (4, Some(4)));
        assert!(!message.from_cache);
        assert!(s.finish(at(start, 301)).is_empty(), "nothing left");
    }

    #[test]
    fn a_lone_photo_waits_until_the_walk_has_moved_past_it() {
        let (mut s, start) = stream(true);
        assert!(s
            .files(vec![shot(100, "IMG_0100.JPG", 100)], false, start)
            .is_empty());
        // Other shots follow, one file each, as on a camera shooting JPEG only.
        for n in 1..PAIR_LOOKAHEAD {
            let handle = 100 - n as u32;
            let name = format!("IMG_{handle:04}.JPG");
            assert!(s
                .files(vec![shot(handle, &name, handle)], false, at(start, 300))
                .is_empty());
        }
        let sent = s.files(vec![shot(92, "IMG_0092.JPG", 92)], false, at(start, 301));
        assert_eq!(streamed(&sent), ["IMG_0100.JPG"], "released once passed");
        let rest = streamed(&s.finish(at(start, 302)));
        assert_eq!(rest.len(), PAIR_LOOKAHEAD as usize);
        assert_eq!(rest[0], "IMG_0099.JPG", "newest first");
    }

    #[test]
    fn videos_and_other_files_go_out_without_waiting() {
        let (mut s, start) = stream(true);
        let files = vec![
            shot(3, "MVI_0003.MOV", 3),
            shot(2, "IMG_0002.WAV", 2),
            shot(1, "IMG_0001.JPG", 1),
        ];
        let sent = s.files(files, false, at(start, 250));
        assert_eq!(streamed(&sent), ["MVI_0003.MOV", "IMG_0002.WAV"]);
        assert_eq!(streamed(&s.finish(at(start, 251))), ["IMG_0001.JPG"]);

        // Without pairing nothing waits either.
        let (mut s, start) = stream(false);
        let sent = s.files(
            vec![shot(5, "IMG_0005.JPG", 5), shot(6, "IMG_0005.DNG", 5)],
            false,
            at(start, 250),
        );
        assert_eq!(streamed(&sent), ["IMG_0005.JPG", "IMG_0005.DNG"]);
    }

    #[test]
    fn batches_of_about_fifty_files_newest_first() {
        let (mut s, start) = stream(false);
        let files: Vec<CameraFile> = (0..120)
            .map(|n| shot(1_000 + n, &format!("IMG_{n:04}.JPG"), n))
            .collect();
        // All at once, as a bulk listing delivers them, well inside the interval.
        let sent = s.files(files, false, at(start, 10));
        let sizes: Vec<usize> = sent.iter().map(|m| m.new_items.len()).collect();
        assert_eq!(sizes, [50, 50, 20]);
        let all = streamed(&sent);
        assert_eq!(all[0], "IMG_0119.JPG");
        assert_eq!(all[119], "IMG_0000.JPG");
        assert!(s.finish(at(start, 11)).is_empty());

        // Fewer than fifty wait for the interval, then go out with the next call.
        let (mut s, start) = stream(false);
        assert!(s
            .files(vec![shot(1, "IMG_0001.JPG", 1)], false, at(start, 100))
            .is_empty());
        assert!(s
            .files(vec![shot(2, "IMG_0002.JPG", 2)], false, at(start, 249))
            .is_empty());
        let sent = s.files(vec![shot(3, "IMG_0003.JPG", 3)], false, at(start, 250));
        assert_eq!(
            streamed(&sent),
            ["IMG_0003.JPG", "IMG_0002.JPG", "IMG_0001.JPG"]
        );
        // The interval starts again from that batch.
        assert!(s
            .files(vec![shot(4, "IMG_0004.JPG", 4)], false, at(start, 400))
            .is_empty());
        let sent = s.progress(
            CatalogProgress::scanning(INTERNAL, 4, 1, None, Some(4)),
            at(start, 500),
        );
        assert_eq!(streamed(&sent), ["IMG_0004.JPG"]);

        // A walk that goes quiet still gets its items out on time.
        assert!(s
            .files(vec![shot(5, "IMG_0005.JPG", 5)], false, at(start, 510))
            .is_empty());
        assert!(s.tick(at(start, 700)).is_empty(), "not due yet");
        assert_eq!(streamed(&s.tick(at(start, 750))), ["IMG_0005.JPG"]);
        assert!(s.tick(at(start, 2_000)).is_empty(), "nothing waiting");
    }

    #[test]
    fn a_partner_that_comes_too_late_goes_out_alone() {
        let (mut s, start) = stream(true);
        let mut sent = s.files(vec![shot(500, "IMG_0500.DNG", 500)], false, start);
        for n in 0..PAIR_LOOKAHEAD as u32 {
            let handle = 400 - n;
            let name = format!("IMG_{handle:04}.JPG");
            sent.extend(s.files(vec![shot(handle, &name, handle)], false, start));
        }
        sent.extend(s.files(vec![shot(10, "IMG_0500.JPG", 500)], false, start));
        sent.extend(s.finish(start));
        let all = streamed(&sent);
        assert!(all.contains(&"IMG_0500.DNG".to_string()), "{all:?}");
        assert!(all.contains(&"IMG_0500.JPG".to_string()), "{all:?}");
        assert_eq!(all.len(), PAIR_LOOKAHEAD as usize + 2, "every file once");
    }

    #[test]
    fn a_saved_listing_goes_out_at_once_and_paired() {
        let (mut s, start) = stream(true);
        let files = vec![
            shot(1, "IMG_0001.JPG", 1),
            shot(9, "IMG_0002.JPG", 2),
            shot(2, "IMG_0001.DNG", 1),
        ];
        let sent = s.files(files, true, start);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].from_cache);
        assert_eq!(
            streamed(&sent),
            ["IMG_0002.JPG", "IMG_0001.JPG+IMG_0001.DNG"]
        );
        assert!(s.finish(start).is_empty());
    }

    #[test]
    fn a_new_storage_finishes_the_one_before() {
        let (mut s, start) = stream(true);
        s.progress(
            CatalogProgress::scanning(INTERNAL, 1, 0, None, Some(1)),
            start,
        );
        assert!(s
            .files(vec![shot(1, "IMG_0001.JPG", 1)], false, start)
            .is_empty());
        let sent = s.progress(CatalogProgress::scanning(SD, 0, 0, None, Some(3)), start);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].storage_id, INTERNAL);
        assert_eq!(streamed(&sent[..1]), ["IMG_0001.JPG"]);
        assert_eq!(
            (sent[1].storage_id, sent[1].total, sent[1].new_items.len()),
            (SD, Some(3), 0)
        );
    }

    #[test]
    fn streamed_items_match_the_catalogue_for_adjacent_pairs() {
        // A camera that numbers handles in shooting order: each RAW right after its JPEG,
        // the walk going from the newest handle down.
        let mut files = Vec::new();
        for n in 0..40u32 {
            let raw_too = n % 3 != 0;
            files.push(shot(1_000 + 2 * n, &format!("IMG_{n:04}.JPG"), n));
            if raw_too {
                files.push(shot(1_001 + 2 * n, &format!("IMG_{n:04}.DNG"), n));
            }
        }
        files.reverse();
        let (mut s, start) = stream(true);
        let mut sent = Vec::new();
        for (i, f) in files.iter().enumerate() {
            sent.extend(s.files(vec![f.clone()], false, at(start, i as u64 * 13)));
        }
        sent.extend(s.finish(at(start, 1_000)));
        let mut streamed_items: Vec<PhotoItem> =
            sent.into_iter().flat_map(|m| m.new_items).collect();
        sort_items(&mut streamed_items);
        assert_eq!(streamed_items, build_items(&files, paired()));
    }

    #[test]
    fn invariants_hold_for_random_catalogues() {
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for round in 0..200 {
            let files = random_files(&mut rng, 1 + round % 60);
            for pairing in [true, false] {
                let items = build_items(
                    &files,
                    CatalogOptions {
                        pair_raw_jpeg: pairing,
                    },
                );
                check_invariants(&files, &items, pairing);
                if !pairing {
                    assert_eq!(items.len(), files.len());
                }
                let mut shuffled = files.clone();
                for i in (1..shuffled.len()).rev() {
                    shuffled.swap(i, (rng.next() % (i as u64 + 1)) as usize);
                }
                let again = build_items(
                    &shuffled,
                    CatalogOptions {
                        pair_raw_jpeg: pairing,
                    },
                );
                assert_eq!(items, again, "input order doesn't change the result");
            }
        }
    }
}
