//! The catalogue walk: every file on one storage, rebuilt from each object's ParentObject so it
//! works whichever way the camera reads GetObjectHandles' parent argument.
//!
//! By the PTP spec a parent of 0 lists every object in the store and 0xFFFFFFFF lists the root
//! only, while Android reads 0 as the root. Cameras that follow the spec answer with one flat
//! listing of all their objects, and some report 0xFFFFFFFF as the ParentObject of root
//! objects (the Ricoh GR IV does both). So the walk lists with 0, reads every ObjectInfo once,
//! then lists each folder it hasn't expanded yet. Handles it has already read are skipped, so
//! on a flat-listing camera each folder costs one GetObjectHandles and no extra ObjectInfo
//! reads, and on Android the same loop does the recursion.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use async_trait::async_trait;
use mtp_rs::ptp::{DateTime, ObjectInfo, ProtectionStatus};
use tracing::{debug, warn};

use crate::camera::ProgressFn;
use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::{CameraFile, CatalogProgress, FileFormat};

/// GetObjectHandles parent argument: every object in the store (PTP) or the root (Android).
pub(crate) const PARENT_ANY: u32 = 0x0000_0000;
/// GetObjectHandles parent argument: objects in the root of the store (PTP).
pub(crate) const PARENT_ROOT: u32 = 0xFFFF_FFFF;
/// `CameraFile::parent` for objects in the storage root.
const ROOT: u32 = 0;
/// Folders nested deeper than this are not expanded and paths stop growing. Real cameras use
/// two levels (DCIM/100MEDIA); this only stops a confused device from recursing forever.
pub(crate) const MAX_DEPTH: u32 = 32;
/// Report progress at least this often while reading ObjectInfos.
const PROGRESS_EVERY: u32 = 50;

/// The two PTP operations the walk needs. Implemented over a live session, and by fakes in tests.
#[async_trait]
pub(crate) trait ObjectSource: Send + Sync {
    /// GetObjectHandles(storage, any format, parent), with `parent` sent exactly as given.
    async fn handles(&self, storage_id: u32, parent: u32) -> CoreResult<Vec<u32>>;
    /// GetObjectInfo for one object, with the real size of objects over 4 GiB when the camera
    /// can report it.
    async fn info(&self, handle: u32) -> CoreResult<ObjectInfo>;
}

/// Counters for the debug log and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct WalkStats {
    /// GetObjectHandles calls that succeeded.
    pub listings: u32,
    /// Handles returned by all listings, duplicates included.
    pub handles_listed: u32,
    /// Handles seen again after their ObjectInfo was already read (or tried).
    pub duplicates: u32,
    /// Objects whose ObjectInfo was read.
    pub objects: u32,
    pub folders: u32,
    pub files: u32,
    /// Objects skipped because the camera couldn't describe them.
    pub skipped: u32,
    /// Objects the camera listed that belong to another storage.
    pub other_storage: u32,
    /// Folders not expanded because they were nested too deep.
    pub depth_limited: u32,
    /// The parent argument the root listing ended up using.
    pub root_parent: u32,
}

pub(crate) struct Walked {
    pub files: Vec<CameraFile>,
    /// Handles of the folders (associations) found, so a delete can refuse them.
    pub folders: Vec<u32>,
    pub stats: WalkStats,
}

/// Errors that end the walk instead of skipping one object: the camera is gone, wedged or
/// claimed, or the user cancelled.
pub(crate) fn is_fatal(err: &CoreError) -> bool {
    matches!(
        err.kind,
        ErrorKind::Disconnected
            | ErrorKind::NotConnected
            | ErrorKind::Timeout
            | ErrorKind::Cancelled
            | ErrorKind::Busy
            | ErrorKind::ExclusiveAccess
            | ErrorKind::PermissionDenied
    )
}

/// Every file (not folder) on `storage_id`. See the module docs for the algorithm.
pub(crate) async fn walk_storage(
    source: &dyn ObjectSource,
    storage_id: u32,
    progress: ProgressFn<'_>,
) -> CoreResult<Walked> {
    Walker {
        source,
        storage_id,
        progress,
        nodes: HashMap::new(),
        order: Vec::new(),
        attempted: HashSet::new(),
        expanded: HashSet::new(),
        queue: VecDeque::new(),
        first_failure: None,
        listing_folder: None,
        stats: WalkStats::default(),
    }
    .run()
    .await
}

/// ParentObject as `CameraFile::parent`: the storage root is always 0. Cameras report the root
/// as 0, 0xFFFFFFFF (the Ricoh GR IV, for one), the storage id, or the object's own handle.
pub(crate) fn normalise_parent(raw: u32, handle: u32, storage_id: u32) -> u32 {
    if raw == PARENT_ANY || raw == PARENT_ROOT || raw == storage_id || raw == handle {
        ROOT
    } else {
        raw
    }
}

struct Node {
    info: ObjectInfo,
    /// Normalised parent handle.
    parent: u32,
    folder: bool,
}

struct Walker<'a> {
    source: &'a dyn ObjectSource,
    storage_id: u32,
    progress: ProgressFn<'a>,
    nodes: HashMap<u32, Node>,
    /// Handles in the order their ObjectInfo was read, so output order is stable.
    order: Vec<u32>,
    /// Handles whose ObjectInfo was requested, successfully or not.
    attempted: HashSet<u32>,
    /// Folders whose children have been listed.
    expanded: HashSet<u32>,
    /// Folders to list, with the depth their children will have.
    queue: VecDeque<(u32, u32)>,
    first_failure: Option<CoreError>,
    /// Path of the folder being listed, for progress (None for the root listing).
    listing_folder: Option<String>,
    stats: WalkStats,
}

impl Walker<'_> {
    async fn run(mut self) -> CoreResult<Walked> {
        let root = self.list_root().await?;
        self.stats.handles_listed += root.len() as u32;
        self.emit(None);
        self.ingest(root, 1).await?;

        loop {
            while let Some((folder, depth)) = self.queue.pop_front() {
                self.expand(folder, depth).await?;
            }
            // Folders some objects name as their parent but no listing returned.
            let missing = self.missing_parents();
            if missing.is_empty() {
                break;
            }
            debug!(
                count = missing.len(),
                "reading parent folders the listings left out"
            );
            self.ingest(missing, 1).await?;
        }

        if self.nodes.is_empty() {
            if let Some(err) = self.first_failure.take() {
                // Every object failed: report why instead of showing an empty camera.
                return Err(err);
            }
        }
        if self.stats.skipped > 0 {
            warn!(
                storage = format_args!("{:#010x}", self.storage_id),
                skipped = self.stats.skipped,
                "some objects were left out because the camera couldn't describe them"
            );
        }
        self.listing_folder = None;
        self.emit(None);
        Ok(self.finish())
    }

    async fn list_root(&mut self) -> CoreResult<Vec<u32>> {
        let storage = self.storage_id;
        match self.source.handles(storage, PARENT_ANY).await {
            Ok(handles) if !handles.is_empty() => {
                self.stats.listings += 1;
                self.stats.root_parent = PARENT_ANY;
                Ok(handles)
            }
            Ok(_) => {
                self.stats.listings += 1;
                self.stats.root_parent = PARENT_ANY;
                // An empty answer may be a camera that only understands 0xFFFFFFFF.
                match self.source.handles(storage, PARENT_ROOT).await {
                    Ok(handles) => {
                        self.stats.listings += 1;
                        if !handles.is_empty() {
                            self.stats.root_parent = PARENT_ROOT;
                        }
                        Ok(handles)
                    }
                    Err(err) if is_fatal(&err) => Err(err),
                    Err(err) => {
                        debug!(
                            error = %err,
                            detail = ?err.detail,
                            "root listing with 0xFFFFFFFF failed; the storage is empty"
                        );
                        Ok(Vec::new())
                    }
                }
            }
            Err(err) if is_fatal(&err) => Err(err),
            Err(err) => {
                debug!(
                    error = %err,
                    detail = ?err.detail,
                    "the camera refused parent 0; listing the root with 0xFFFFFFFF"
                );
                let handles = self.source.handles(storage, PARENT_ROOT).await?;
                self.stats.listings += 1;
                self.stats.root_parent = PARENT_ROOT;
                Ok(handles)
            }
        }
    }

    /// Read the ObjectInfo of every handle not seen before. Children found at `depth`.
    async fn ingest(&mut self, handles: Vec<u32>, depth: u32) -> CoreResult<()> {
        for handle in handles {
            // Neither sentinel is a real object handle.
            if handle == PARENT_ANY || handle == PARENT_ROOT {
                continue;
            }
            if !self.attempted.insert(handle) {
                self.stats.duplicates += 1;
                continue;
            }
            let info = match self.source.info(handle).await {
                Ok(info) => info,
                Err(err) if is_fatal(&err) => return Err(err),
                Err(err) => {
                    self.stats.skipped += 1;
                    warn!(
                        handle = format_args!("{handle:#010x}"),
                        error = %err,
                        detail = ?err.detail,
                        "skipping an object the camera couldn't describe"
                    );
                    self.first_failure.get_or_insert(err);
                    continue;
                }
            };
            let owner = info.storage_id.0;
            if owner != 0 && owner != self.storage_id {
                self.stats.other_storage += 1;
                debug!(
                    handle = format_args!("{handle:#010x}"),
                    storage = format_args!("{owner:#010x}"),
                    "skipping an object from another storage"
                );
                continue;
            }

            let parent = normalise_parent(info.parent.0, handle, self.storage_id);
            let folder = info.is_folder();
            self.stats.objects += 1;
            if folder {
                self.stats.folders += 1;
                if depth < MAX_DEPTH {
                    self.queue.push_back((handle, depth + 1));
                } else {
                    self.stats.depth_limited += 1;
                    warn!(
                        handle = format_args!("{handle:#010x}"),
                        "not expanding a folder nested {depth} levels deep"
                    );
                }
            } else {
                self.stats.files += 1;
            }
            self.nodes.insert(
                handle,
                Node {
                    info,
                    parent,
                    folder,
                },
            );
            self.order.push(handle);

            if folder || self.stats.objects.is_multiple_of(PROGRESS_EVERY) {
                let path = folder_path(&self.nodes, parent, &mut HashMap::new());
                let current = if path.is_empty() {
                    self.listing_folder.clone()
                } else {
                    Some(path)
                };
                self.emit(current);
            }
        }
        Ok(())
    }

    /// List the children of `folder` (once) and read the new ones.
    async fn expand(&mut self, folder: u32, depth: u32) -> CoreResult<()> {
        if !self.expanded.insert(folder) {
            return Ok(());
        }
        let children = match self.source.handles(self.storage_id, folder).await {
            Ok(children) => children,
            Err(err) if is_fatal(&err) => return Err(err),
            Err(err) => {
                warn!(
                    folder = format_args!("{folder:#010x}"),
                    error = %err,
                    detail = ?err.detail,
                    "couldn't list a folder; keeping what the other listings found"
                );
                return Ok(());
            }
        };
        self.stats.listings += 1;
        self.stats.handles_listed += children.len() as u32;
        let path = folder_path(&self.nodes, folder, &mut HashMap::new());
        self.listing_folder = (!path.is_empty()).then_some(path);
        self.emit(self.listing_folder.clone());
        self.ingest(children, depth).await
    }

    fn missing_parents(&self) -> Vec<u32> {
        self.nodes
            .values()
            .map(|node| node.parent)
            .filter(|parent| *parent != ROOT && !self.attempted.contains(parent))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn emit(&self, current_folder: Option<String>) {
        (self.progress)(CatalogProgress {
            storage_id: self.storage_id,
            scanned: self.stats.objects + self.stats.skipped + self.stats.other_storage,
            folders_scanned: self.stats.folders,
            current_folder,
        });
    }

    fn finish(self) -> Walked {
        let mut memo = HashMap::new();
        let mut files = Vec::with_capacity(self.stats.files as usize);
        let mut folders = Vec::with_capacity(self.stats.folders as usize);
        for handle in &self.order {
            let node = &self.nodes[handle];
            if node.folder {
                folders.push(*handle);
                continue;
            }
            let folder = folder_path(&self.nodes, node.parent, &mut memo);
            files.push(camera_file(
                *handle,
                self.storage_id,
                node.parent,
                folder,
                &node.info,
            ));
        }
        Walked {
            files,
            folders,
            stats: self.stats,
        }
    }
}

/// "DCIM/100MEDIA" for the folder `parent`, built from folder names up to the root. Stops at an
/// unknown parent, a cycle or `MAX_DEPTH`, so a confused device can't hang it. `memo` caches
/// finished folder paths; pass a fresh map while the tree is still being read.
fn folder_path(nodes: &HashMap<u32, Node>, parent: u32, memo: &mut HashMap<u32, String>) -> String {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut base = String::new();
    let mut current = parent;
    while current != ROOT {
        if let Some(known) = memo.get(&current) {
            base.clone_from(known);
            break;
        }
        let Some(node) = nodes.get(&current).filter(|node| node.folder) else {
            break;
        };
        if !seen.insert(current) || chain.len() as u32 >= MAX_DEPTH {
            warn!(
                folder = format_args!("{current:#010x}"),
                "folder parents loop or nest too deep; cutting the path short"
            );
            break;
        }
        chain.push(current);
        current = node.parent;
    }

    let mut path = base;
    for handle in chain.iter().rev() {
        let name = path_segment(&nodes[handle].info.filename);
        if !name.is_empty() {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(&name);
        }
        memo.insert(*handle, path.clone());
    }
    path
}

/// A folder name as one path segment: separators inside a name must not create levels.
fn path_segment(name: &str) -> String {
    name.replace(['/', '\\'], "_")
}

/// Map one ObjectInfo to the app's file record.
pub(crate) fn camera_file(
    handle: u32,
    storage_id: u32,
    parent: u32,
    folder: String,
    info: &ObjectInfo,
) -> CameraFile {
    let filename = if info.filename.is_empty() {
        format!("object-{handle:08x}")
    } else {
        info.filename.clone()
    };
    let created = info.created.as_ref().and_then(format_datetime);
    let modified = info.modified.as_ref().and_then(format_datetime);
    CameraFile {
        handle,
        storage_id,
        parent,
        folder,
        format: file_format(&filename, u16::from(info.format)),
        filename,
        size: info.size,
        captured_at: created.or_else(|| modified.clone()),
        modified_at: modified,
        width: (info.image_width > 0).then_some(info.image_width),
        height: (info.image_height > 0).then_some(info.image_height),
        protected: info.protection_status != ProtectionStatus::None,
        has_thumbnail: info.thumb_size > 0,
    }
}

/// The extension wins (PTP codes are unreliable for RAW files); the PTP code fills in when the
/// name says nothing.
pub(crate) fn file_format(filename: &str, ptp_format: u16) -> FileFormat {
    match FileFormat::from_filename(filename) {
        FileFormat::Other => format_from_code(ptp_format),
        known => known,
    }
}

/// PTP / MTP object format codes, numbered as in the PTP 1.1 and MTP 1.1 specs.
fn format_from_code(code: u16) -> FileFormat {
    match code {
        // EXIF/JPEG, JFIF
        0x3801 | 0x3808 => FileFormat::Jpeg,
        // TIFF/EP, TIFF, TIFF/IT
        0x3802 | 0x380D | 0x380E => FileFormat::Tiff,
        0x380B => FileFormat::Png,
        0x3811 => FileFormat::Dng,
        0x3812 => FileFormat::Heif,
        // AVI, MPEG, ASF, QuickTime, WMV, MP4, MP2, 3GP
        0x300A | 0x300B | 0x300C | 0x300D | 0xB981 | 0xB982 | 0xB983 | 0xB984 => FileFormat::Video,
        // AIFF, WAV, MP3, WMA, OGG, AAC, Audible, FLAC
        0x3007 | 0x3008 | 0x3009 | 0xB901 | 0xB902 | 0xB903 | 0xB904 | 0xB906 => FileFormat::Audio,
        _ => FileFormat::Other,
    }
}

/// "2026-11-04T10:15:30", plus "+10:00" when the camera gave an offset.
pub(crate) fn format_datetime(dt: &DateTime) -> Option<String> {
    if !dt.is_valid() {
        return None;
    }
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
    );
    if let Some(offset) = dt.offset {
        let minutes = offset.minutes();
        let sign = if minutes < 0 { '-' } else { '+' };
        let abs = minutes.unsigned_abs();
        text.push_str(&format!("{sign}{:02}:{:02}", abs / 60, abs % 60));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use mtp_rs::ptp::{AssociationType, ObjectFormatCode, ObjectHandle, StorageId, UtcOffset};

    use super::*;

    const INTERNAL: u32 = 0x0008_0001;
    const SD_CARD: u32 = 0x0001_0001;

    fn folder(storage: u32, parent: u32, name: &str) -> ObjectInfo {
        let mut info = ObjectInfo::default();
        info.storage_id = StorageId(storage);
        info.format = ObjectFormatCode::Association;
        info.association_type = AssociationType::GenericFolder;
        info.parent = ObjectHandle(parent);
        info.filename = name.to_string();
        info
    }

    fn file(storage: u32, parent: u32, name: &str, size: u64) -> ObjectInfo {
        let mut info = ObjectInfo::default();
        info.storage_id = StorageId(storage);
        info.format = ObjectFormatCode::from_extension(name.rsplit('.').next().unwrap_or(""));
        info.parent = ObjectHandle(parent);
        info.filename = name.to_string();
        info.size = size;
        info.thumb_size = 8_000;
        info.image_width = 6_000;
        info.image_height = 4_000;
        info.created = DateTime::new(2026, 11, 4, 10, 15, 30);
        info
    }

    /// A camera in memory: ObjectInfos by handle and GetObjectHandles answers by parent argument.
    #[derive(Default)]
    struct FakeCamera {
        objects: HashMap<u32, ObjectInfo>,
        listings: HashMap<u32, Vec<u32>>,
        refused_parents: HashSet<u32>,
        unreadable: HashSet<u32>,
        unplug_at: Option<u32>,
        info_calls: Mutex<HashMap<u32, u32>>,
        list_calls: Mutex<Vec<u32>>,
    }

    impl FakeCamera {
        fn add(&mut self, handle: u32, info: ObjectInfo) {
            self.objects.insert(handle, info);
        }

        fn list(&mut self, parent: u32, handles: Vec<u32>) {
            self.listings.insert(parent, handles);
        }

        fn info_reads(&self, handle: u32) -> u32 {
            self.info_calls
                .lock()
                .unwrap()
                .get(&handle)
                .copied()
                .unwrap_or(0)
        }

        fn total_info_reads(&self) -> u32 {
            self.info_calls.lock().unwrap().values().sum()
        }

        fn list_calls(&self) -> Vec<u32> {
            self.list_calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ObjectSource for FakeCamera {
        async fn handles(&self, _storage_id: u32, parent: u32) -> CoreResult<Vec<u32>> {
            self.list_calls.lock().unwrap().push(parent);
            if self.refused_parents.contains(&parent) {
                return Err(
                    CoreError::new(ErrorKind::Protocol, "The camera reported an error.")
                        .with_detail(
                            "InvalidParentObject (0x201A) during GetObjectHandles (0x1007)",
                        ),
                );
            }
            Ok(self.listings.get(&parent).cloned().unwrap_or_default())
        }

        async fn info(&self, handle: u32) -> CoreResult<ObjectInfo> {
            *self.info_calls.lock().unwrap().entry(handle).or_default() += 1;
            if self.unplug_at == Some(handle) {
                return Err(CoreError::new(
                    ErrorKind::Disconnected,
                    "The camera was disconnected.",
                ));
            }
            if self.unreadable.contains(&handle) {
                return Err(
                    CoreError::new(ErrorKind::Protocol, "The camera reported an error.")
                        .with_detail("GeneralError (0x2002) during GetObjectInfo (0x1008)"),
                );
            }
            self.objects.get(&handle).cloned().ok_or_else(|| {
                CoreError::new(ErrorKind::NotFound, "The file is no longer on the camera.")
            })
        }
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<CatalogProgress>>);

    impl Recorder {
        fn events(&self) -> Vec<CatalogProgress> {
            self.0.lock().unwrap().clone()
        }
    }

    async fn walk(camera: &FakeCamera, storage: u32) -> (CoreResult<Walked>, Vec<CatalogProgress>) {
        let recorder = Recorder::default();
        let progress = |p: CatalogProgress| recorder.0.lock().unwrap().push(p);
        let result = walk_storage(camera, storage, &progress).await;
        (result, recorder.events())
    }

    const DCIM: u32 = 0x0000_0001;
    const MEDIA_100: u32 = 0x0000_0002;
    const FIRST_FILE: u32 = 0x0000_1000;
    const FLAT_FILES: u32 = 1_910;

    /// A camera that follows the spec: parent 0 returns all 1,912 objects at once, DCIM reports
    /// ParentObject 0xFFFFFFFF, and 1,910 files live in DCIM/100MEDIA. Device note: this is
    /// what a Ricoh GR IV with 1,910 files gave through ptpcamerad.
    fn flat_listing_camera() -> FakeCamera {
        let mut cam = FakeCamera::default();
        cam.add(DCIM, folder(INTERNAL, PARENT_ROOT, "DCIM"));
        cam.add(MEDIA_100, folder(INTERNAL, DCIM, "100MEDIA"));
        let files: Vec<u32> = (0..FLAT_FILES).map(|i| FIRST_FILE + i).collect();
        for (i, handle) in files.iter().enumerate() {
            let ext = if i % 2 == 0 { "JPG" } else { "DNG" };
            let name = format!("IMG_{:04}.{ext}", 1_000 + i / 2);
            cam.add(
                *handle,
                file(INTERNAL, MEDIA_100, &name, 12_000_000 + i as u64),
            );
        }
        let mut everything = vec![DCIM, MEDIA_100];
        everything.extend(&files);
        cam.list(PARENT_ANY, everything);
        cam.list(PARENT_ROOT, vec![DCIM]);
        cam.list(DCIM, vec![MEDIA_100]);
        cam.list(MEDIA_100, files);
        cam
    }

    #[tokio::test]
    async fn one_flat_listing_of_the_whole_store() {
        let cam = flat_listing_camera();
        let (result, progress) = walk(&cam, INTERNAL).await;
        let walked = result.unwrap();

        assert_eq!(walked.files.len(), FLAT_FILES as usize);
        assert!(walked.files.iter().all(|f| f.folder == "DCIM/100MEDIA"));
        assert!(walked.files.iter().all(|f| f.parent == MEDIA_100));
        assert!(walked.files.iter().all(|f| f.storage_id == INTERNAL));
        assert!(!walked
            .files
            .iter()
            .any(|f| f.handle == DCIM || f.handle == MEDIA_100));

        // Every ObjectInfo read exactly once, despite each file showing up in two listings.
        assert_eq!(cam.total_info_reads(), FLAT_FILES + 2);
        assert_eq!(cam.info_reads(FIRST_FILE), 1);
        // Root listing, then one listing per folder.
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, DCIM, MEDIA_100]);
        assert_eq!(walked.stats.duplicates, FLAT_FILES + 1);
        assert_eq!(walked.stats.folders, 2);
        assert_eq!(walked.stats.root_parent, PARENT_ANY);

        let first = &walked.files[0];
        assert_eq!(first.filename, "IMG_1000.JPG");
        assert_eq!(first.format, FileFormat::Jpeg);
        assert_eq!(walked.files[1].format, FileFormat::Dng);

        // Progress: per folder and every 50 objects, ending with the full count.
        assert!(progress.len() as u32 >= (FLAT_FILES + 2) / PROGRESS_EVERY);
        let last = progress.last().unwrap();
        assert_eq!(last.scanned, FLAT_FILES + 2);
        assert_eq!(last.folders_scanned, 2);
        assert_eq!(last.storage_id, INTERNAL);
        assert!(progress
            .iter()
            .any(|p| p.current_folder.as_deref() == Some("DCIM/100MEDIA")));
        assert!(progress.windows(2).all(|w| w[0].scanned <= w[1].scanned));
    }

    /// Android style: parent 0 lists only the root, so the walk has to recurse.
    #[tokio::test]
    async fn android_style_recursion() {
        let mut cam = FakeCamera::default();
        cam.add(10, folder(SD_CARD, 0, "DCIM"));
        cam.add(11, folder(SD_CARD, 0, "Pictures"));
        cam.add(12, folder(SD_CARD, 10, "Camera"));
        cam.add(13, file(SD_CARD, 12, "IMG_0001.jpg", 1_000));
        cam.add(14, file(SD_CARD, 12, "IMG_0002.jpg", 2_000));
        cam.add(15, folder(SD_CARD, 11, "Screenshots"));
        cam.add(16, file(SD_CARD, 15, "shot.png", 300));
        cam.add(17, file(SD_CARD, 0, "notes.txt", 10));
        cam.list(PARENT_ANY, vec![10, 11, 17]);
        cam.list(10, vec![12]);
        cam.list(11, vec![15]);
        cam.list(12, vec![13, 14]);
        cam.list(15, vec![16]);

        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        let mut found: Vec<(String, String)> = walked
            .files
            .iter()
            .map(|f| (f.folder.clone(), f.filename.clone()))
            .collect();
        found.sort();
        assert_eq!(
            found,
            vec![
                (String::new(), "notes.txt".to_string()),
                ("DCIM/Camera".to_string(), "IMG_0001.jpg".to_string()),
                ("DCIM/Camera".to_string(), "IMG_0002.jpg".to_string()),
                ("Pictures/Screenshots".to_string(), "shot.png".to_string()),
            ]
        );
        let notes = walked
            .files
            .iter()
            .find(|f| f.filename == "notes.txt")
            .unwrap();
        assert_eq!(notes.parent, 0);
        assert_eq!(notes.format, FileFormat::Other);
        assert_eq!(walked.stats.duplicates, 0);
        assert_eq!(cam.total_info_reads(), 8);
    }

    #[tokio::test]
    async fn folder_cycles_terminate() {
        let mut cam = FakeCamera::default();
        // A and B claim each other as parent; C is its own parent.
        cam.add(1, folder(SD_CARD, 2, "A"));
        cam.add(2, folder(SD_CARD, 1, "B"));
        cam.add(3, folder(SD_CARD, 3, "C"));
        cam.add(4, file(SD_CARD, 1, "in-a.jpg", 1));
        cam.add(5, file(SD_CARD, 3, "in-c.jpg", 1));
        cam.list(PARENT_ANY, vec![1, 3]);
        cam.list(1, vec![2, 4]);
        cam.list(2, vec![1]);
        cam.list(3, vec![3, 5]);

        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 2);
        let in_a = walked
            .files
            .iter()
            .find(|f| f.filename == "in-a.jpg")
            .unwrap();
        assert_eq!(in_a.folder, "B/A");
        let in_c = walked
            .files
            .iter()
            .find(|f| f.filename == "in-c.jpg")
            .unwrap();
        // A folder that is its own parent sits in the root.
        assert_eq!(in_c.folder, "C");
        // Each folder listed once, each object read once.
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, 1, 3, 2]);
        assert_eq!(cam.total_info_reads(), 5);
    }

    #[tokio::test]
    async fn endless_nesting_is_cut_off() {
        // Every folder listing hands back one new, deeper folder.
        let mut cam = FakeCamera::default();
        let levels = MAX_DEPTH + 10;
        for level in 1..=levels {
            cam.add(level, folder(SD_CARD, level - 1, &format!("L{level}")));
            cam.list(if level == 1 { PARENT_ANY } else { level - 1 }, vec![level]);
        }
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert!(walked.files.is_empty());
        assert_eq!(walked.stats.folders, MAX_DEPTH);
        assert_eq!(walked.stats.depth_limited, 1);
        assert!(cam.list_calls().len() as u32 <= MAX_DEPTH);
    }

    #[tokio::test]
    async fn unreadable_objects_are_skipped() {
        let mut cam = flat_listing_camera();
        cam.unreadable.insert(FIRST_FILE + 7);
        cam.unreadable.insert(FIRST_FILE + 8);
        let (result, progress) = walk(&cam, INTERNAL).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), FLAT_FILES as usize - 2);
        assert_eq!(walked.stats.skipped, 2);
        assert!(!walked.files.iter().any(|f| f.handle == FIRST_FILE + 7));
        // Failed objects aren't retried when later listings name them again.
        assert_eq!(cam.info_reads(FIRST_FILE + 7), 1);
        assert_eq!(progress.last().unwrap().scanned, FLAT_FILES + 2);
    }

    #[tokio::test]
    async fn every_object_failing_is_an_error() {
        let mut cam = FakeCamera::default();
        cam.add(1, file(SD_CARD, 0, "a.jpg", 1));
        cam.unreadable.insert(1);
        cam.list(PARENT_ANY, vec![1]);
        let (result, _) = walk(&cam, SD_CARD).await;
        let err = result.err().unwrap();
        assert_eq!(err.kind, ErrorKind::Protocol);
    }

    #[tokio::test]
    async fn disconnect_mid_walk_stops_it() {
        let mut cam = flat_listing_camera();
        cam.unplug_at = Some(FIRST_FILE + 100);
        let (result, _) = walk(&cam, INTERNAL).await;
        assert!(result.err().unwrap().is_disconnect());
        // Nothing after the failure was asked for.
        assert_eq!(cam.info_reads(FIRST_FILE + 101), 0);
    }

    #[tokio::test]
    async fn refused_parent_zero_falls_back_to_root_sentinel() {
        let mut cam = FakeCamera::default();
        cam.refused_parents.insert(PARENT_ANY);
        cam.add(1, folder(SD_CARD, PARENT_ROOT, "DCIM"));
        cam.add(2, file(SD_CARD, 1, "IMG_0001.JPG", 5));
        cam.list(PARENT_ROOT, vec![1]);
        cam.list(1, vec![2]);
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.stats.root_parent, PARENT_ROOT);
        assert_eq!(walked.files.len(), 1);
        assert_eq!(walked.files[0].folder, "DCIM");
    }

    #[tokio::test]
    async fn empty_parent_zero_listing_tries_root_sentinel() {
        let mut cam = FakeCamera::default();
        cam.add(1, file(SD_CARD, PARENT_ROOT, "IMG_0001.JPG", 5));
        cam.list(PARENT_ROOT, vec![1]);
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 1);
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, PARENT_ROOT]);

        let empty = FakeCamera::default();
        let (result, progress) = walk(&empty, SD_CARD).await;
        assert!(result.unwrap().files.is_empty());
        assert_eq!(progress.last().unwrap().scanned, 0);
    }

    #[tokio::test]
    async fn parents_missing_from_listings_are_read() {
        // A flat listing that leaves the folders out: the walk reads them from ParentObject.
        let mut cam = FakeCamera::default();
        cam.add(1, folder(SD_CARD, 0, "DCIM"));
        cam.add(2, folder(SD_CARD, 1, "100MEDIA"));
        cam.add(3, file(SD_CARD, 2, "IMG_0001.JPG", 5));
        cam.list(PARENT_ANY, vec![3]);
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 1);
        assert_eq!(walked.files[0].folder, "DCIM/100MEDIA");
        assert_eq!(walked.files[0].parent, 2);
    }

    #[tokio::test]
    async fn duplicates_sentinels_and_foreign_objects() {
        let mut cam = FakeCamera::default();
        cam.add(1, file(SD_CARD, 0, "a.jpg", 1));
        cam.add(2, file(INTERNAL, 0, "other-storage.jpg", 1));
        cam.list(PARENT_ANY, vec![1, 1, PARENT_ANY, PARENT_ROOT, 2]);
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 1);
        assert_eq!(walked.stats.duplicates, 1);
        assert_eq!(walked.stats.other_storage, 1);
        assert_eq!(cam.info_reads(1), 1);
        assert_eq!(cam.info_reads(PARENT_ROOT), 0);
    }

    #[tokio::test]
    async fn folder_listing_failures_are_not_fatal() {
        let mut cam = flat_listing_camera();
        cam.refused_parents.insert(DCIM);
        let (result, _) = walk(&cam, INTERNAL).await;
        assert_eq!(result.unwrap().files.len(), FLAT_FILES as usize);
    }

    #[test]
    fn parent_normalisation() {
        assert_eq!(normalise_parent(0, 5, SD_CARD), 0);
        assert_eq!(normalise_parent(0xFFFF_FFFF, 5, SD_CARD), 0);
        assert_eq!(normalise_parent(SD_CARD, 5, SD_CARD), 0);
        assert_eq!(normalise_parent(5, 5, SD_CARD), 0);
        assert_eq!(normalise_parent(7, 5, SD_CARD), 7);
    }

    #[test]
    fn camera_file_mapping() {
        let mut info = file(SD_CARD, 2, "IMG_1234.DNG", 25_000_000);
        info.format = ObjectFormatCode::Undefined;
        info.modified = DateTime::new(2026, 11, 5, 8, 0, 0)
            .map(|dt| dt.with_offset(UtcOffset::from_minutes(600).unwrap()));
        info.protection_status = ProtectionStatus::ReadOnly;
        let mapped = camera_file(9, SD_CARD, 2, "DCIM/100MEDIA".into(), &info);
        assert_eq!(mapped.format, FileFormat::Dng);
        assert_eq!(mapped.size, 25_000_000);
        assert_eq!(mapped.captured_at.as_deref(), Some("2026-11-04T10:15:30"));
        assert_eq!(
            mapped.modified_at.as_deref(),
            Some("2026-11-05T08:00:00+10:00")
        );
        assert_eq!((mapped.width, mapped.height), (Some(6_000), Some(4_000)));
        assert!(mapped.protected);
        assert!(mapped.has_thumbnail);

        // No created date: captured falls back to modified. Zero sizes become None.
        info.created = None;
        info.image_width = 0;
        info.image_height = 0;
        info.thumb_size = 0;
        info.protection_status = ProtectionStatus::None;
        let mapped = camera_file(9, SD_CARD, 2, String::new(), &info);
        assert_eq!(
            mapped.captured_at.as_deref(),
            Some("2026-11-05T08:00:00+10:00")
        );
        assert_eq!((mapped.width, mapped.height), (None, None));
        assert!(!mapped.protected);
        assert!(!mapped.has_thumbnail);

        // A nameless object still gets a usable file name.
        info.filename.clear();
        assert_eq!(
            camera_file(0xAB, SD_CARD, 0, String::new(), &info).filename,
            "object-000000ab"
        );
    }

    #[test]
    fn format_falls_back_to_ptp_code() {
        assert_eq!(file_format("IMG_1234.JPG", 0x3000), FileFormat::Jpeg);
        // The extension wins over a misleading code.
        assert_eq!(file_format("IMG_1234.DNG", 0x3801), FileFormat::Dng);
        assert_eq!(file_format("IMG", 0x3801), FileFormat::Jpeg);
        assert_eq!(file_format("IMG", 0x3811), FileFormat::Dng);
        assert_eq!(file_format("CLIP", 0x300D), FileFormat::Video);
        assert_eq!(file_format("MEMO", 0x3008), FileFormat::Audio);
        assert_eq!(file_format("SCAN", 0x380D), FileFormat::Tiff);
        assert_eq!(file_format("MISC", 0x3000), FileFormat::Other);
    }

    #[test]
    fn datetime_formatting() {
        let plain = DateTime::new(2026, 1, 2, 3, 4, 5).unwrap();
        assert_eq!(
            format_datetime(&plain).as_deref(),
            Some("2026-01-02T03:04:05")
        );
        let west = plain.with_offset(UtcOffset::from_minutes(-(3 * 60 + 30)).unwrap());
        assert_eq!(
            format_datetime(&west).as_deref(),
            Some("2026-01-02T03:04:05-03:30")
        );
        let utc = plain.with_offset(UtcOffset::UTC);
        assert_eq!(
            format_datetime(&utc).as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
        let mut invalid = plain;
        invalid.month = 13;
        assert_eq!(format_datetime(&invalid), None);
    }

    #[test]
    fn folder_names_cannot_add_levels() {
        assert_eq!(path_segment("100/MEDIA"), "100_MEDIA");
        assert_eq!(path_segment("a\\b"), "a_b");
    }
}
