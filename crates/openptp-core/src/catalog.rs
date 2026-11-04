//! Turning a flat list of camera files into grid items.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::model::{CameraFile, CatalogOptions, FileFormat, ItemKind, PhotoItem};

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
