//! The catalogue walk: every file on one storage, rebuilt from each object's ParentObject so it
//! works whichever way the camera reads GetObjectHandles' parent argument.
//!
//! By the PTP spec a parent of 0 lists every object in the store and 0xFFFFFFFF lists the root
//! only, while Android reads 0 as the root. Cameras that follow the spec answer with one flat
//! listing of all their objects, and some report 0xFFFFFFFF as the ParentObject of root
//! objects (the Ricoh GR IV does both). So the walk starts from one listing with 0
//! ([`list_root`], taken first so the reconnect cache can fingerprint it) and reads the
//! ObjectInfo of everything it lists newest first: in descending handle order, since cameras
//! hand out handles as files are written (on the Ricoh GR IV a handle carries the file
//! number). Each file goes to the sink as soon as it is read, with its folder path: a parent
//! folder that hasn't been read yet is read right then.
//!
//! Then it lists each folder that no listed object names as its parent, and reads what that
//! listing adds, until there is none left. On a flat-listing camera every folder with
//! something in it is named by a listed object, so the first listing is the only one (an
//! empty folder costs one GetObjectHandles more); on a camera that lists the root only, the
//! same loop recurses one level at a time. Handles already read are never read again, and a
//! folder is listed at most once.
//!
//! With GetObjectPropList (MTP) the camera can describe every object in a few transactions
//! (`ObjectSource::bulk`, see `prop_list`); an object that answer leaves out is read with
//! GetObjectInfo as usual.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use mtp_rs::ptp::{DateTime, ObjectInfo, ProtectionStatus};
use tracing::{debug, warn};

use crate::camera::ListSink;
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
/// Files described without a transaction in between (a bulk answer) reach the sink in groups
/// of at most this many.
const SINK_BATCH: usize = 50;

/// The PTP operations the walk needs. Implemented over a live session, and by fakes in tests.
#[async_trait]
pub(crate) trait ObjectSource: Send + Sync {
    /// GetObjectHandles(storage, any format, parent), with `parent` sent exactly as given.
    async fn handles(&self, storage_id: u32, parent: u32) -> CoreResult<Vec<u32>>;

    /// GetObjectInfo for one object, with the real size of objects over 4 GiB when the camera
    /// can report it.
    async fn info(&self, handle: u32) -> CoreResult<ObjectInfo>;

    /// Every object's description on `storage_id`, by handle, in a few transactions when the
    /// camera can give them that way. `Ok(None)` when it can't or the answer isn't usable;
    /// only errors that end the walk ([`is_fatal`]) are errors.
    async fn bulk(&self, _storage_id: u32) -> CoreResult<Option<HashMap<u32, ObjectInfo>>> {
        Ok(None)
    }
}

/// Counters for the debug log and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct WalkStats {
    /// GetObjectHandles calls that succeeded.
    pub listings: u32,
    /// Handles returned by all listings, repeats included.
    pub handles_listed: u32,
    /// Handles a listing returned that an earlier one (or the same one) had already returned.
    pub duplicates: u32,
    /// Objects whose description was read.
    pub objects: u32,
    pub folders: u32,
    pub files: u32,
    /// Objects described by the bulk answer instead of their own GetObjectInfo.
    pub bulk: u32,
    /// Objects read that the first listing didn't return: listed in a folder, or read as a
    /// parent no listing named.
    pub outside_root: u32,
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
    /// In the order they were read.
    pub files: Vec<CameraFile>,
    /// Handles of the folders (associations) found, so a delete can refuse them.
    pub folders: Vec<u32>,
    pub stats: WalkStats,
}

impl Walked {
    /// Whether the first listing returned everything the walk found and every object was
    /// described: a fingerprint of that listing then covers the whole storage, so the result
    /// may be saved for the next connection.
    pub fn complete(&self) -> bool {
        self.stats.outside_root == 0 && self.stats.skipped == 0 && self.stats.depth_limited == 0
    }
}

/// The first listing of a storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RootListing {
    /// As the camera returned them.
    pub handles: Vec<u32>,
    /// The parent argument that gave them.
    pub parent: u32,
    /// GetObjectHandles calls it took.
    pub listings: u32,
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

/// List the storage with parent 0. An empty answer may be a camera that only understands
/// 0xFFFFFFFF, and so may a refusal: either way the root sentinel is tried next.
pub(crate) async fn list_root(source: &dyn ObjectSource, storage: u32) -> CoreResult<RootListing> {
    match source.handles(storage, PARENT_ANY).await {
        Ok(handles) if !handles.is_empty() => Ok(RootListing {
            handles,
            parent: PARENT_ANY,
            listings: 1,
        }),
        Ok(_) => match source.handles(storage, PARENT_ROOT).await {
            Ok(handles) => Ok(RootListing {
                parent: if handles.is_empty() {
                    PARENT_ANY
                } else {
                    PARENT_ROOT
                },
                handles,
                listings: 2,
            }),
            Err(err) if is_fatal(&err) => Err(err),
            Err(err) => {
                debug!(
                    error = %err,
                    detail = ?err.detail,
                    "root listing with 0xFFFFFFFF failed; the storage is empty"
                );
                Ok(RootListing {
                    handles: Vec::new(),
                    parent: PARENT_ANY,
                    listings: 1,
                })
            }
        },
        Err(err) if is_fatal(&err) => Err(err),
        Err(err) => {
            debug!(
                error = %err,
                detail = ?err.detail,
                "the camera refused parent 0; listing the root with 0xFFFFFFFF"
            );
            let handles = source.handles(storage, PARENT_ROOT).await?;
            Ok(RootListing {
                handles,
                parent: PARENT_ROOT,
                listings: 1,
            })
        }
    }
}

/// Every file (not folder) on `storage_id`, starting from `root` ([`list_root`]), reported
/// to `sink` as it is read. See the module docs for the algorithm.
pub(crate) async fn walk_storage(
    source: &dyn ObjectSource,
    storage_id: u32,
    root: RootListing,
    sink: &dyn ListSink,
) -> CoreResult<Walked> {
    Walker {
        source,
        storage_id,
        sink,
        nodes: HashMap::new(),
        order: Vec::new(),
        attempted: HashSet::new(),
        listed: HashSet::new(),
        in_root: HashSet::new(),
        covered: HashSet::new(),
        expanded: HashSet::new(),
        unlisted_reads: 0,
        bulk: None,
        pending: Vec::new(),
        first_failure: None,
        listing_folder: None,
        stats: WalkStats::default(),
    }
    .run(root)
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
    sink: &'a dyn ListSink,
    nodes: HashMap<u32, Node>,
    /// Handles in the order their ObjectInfo was read, so output order is stable.
    order: Vec<u32>,
    /// Handles whose description was asked for, successfully or not.
    attempted: HashSet<u32>,
    /// Handles any listing returned.
    listed: HashSet<u32>,
    /// Handles the first listing returned.
    in_root: HashSet<u32>,
    /// Folders a listed object names as its parent: a listing has reached inside them.
    covered: HashSet<u32>,
    /// Folders whose listing was decided on (listed, or too deep to list).
    expanded: HashSet<u32>,
    /// Objects read that no listing returned (parents), for the total.
    unlisted_reads: u32,
    /// What the bulk answer described and the walk hasn't used yet.
    bulk: Option<HashMap<u32, ObjectInfo>>,
    /// Files read and not yet passed to the sink.
    pending: Vec<CameraFile>,
    first_failure: Option<CoreError>,
    /// Path of the folder being listed, for progress (None for the root listing).
    listing_folder: Option<String>,
    stats: WalkStats,
}

impl Walker<'_> {
    async fn run(mut self, root: RootListing) -> CoreResult<Walked> {
        self.stats.listings = root.listings;
        self.stats.root_parent = root.parent;
        self.stats.handles_listed = u32::try_from(root.handles.len()).unwrap_or(u32::MAX);
        let handles = self.note_listed(&root.handles);
        self.in_root = handles.iter().copied().collect();
        self.emit(None).await;
        if !handles.is_empty() {
            self.bulk = self.source.bulk(self.storage_id).await?;
        }
        self.ingest(handles).await?;

        loop {
            let folders = self.folders_to_list();
            if folders.is_empty() {
                break;
            }
            for folder in folders {
                self.expand(folder).await?;
            }
        }
        self.flush().await;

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
        self.emit(None).await;
        Ok(self.finish())
    }

    /// Note what a listing returned: the handles not listed before, newest (highest) first.
    /// Repeats count as duplicates; the two sentinels are never object handles.
    fn note_listed(&mut self, handles: &[u32]) -> Vec<u32> {
        let mut fresh = Vec::with_capacity(handles.len());
        for &handle in handles {
            if handle == PARENT_ANY || handle == PARENT_ROOT {
                continue;
            }
            if self.listed.insert(handle) {
                fresh.push(handle);
            } else {
                self.stats.duplicates += 1;
            }
        }
        fresh.sort_unstable_by(|a, b| b.cmp(a));
        fresh
    }

    /// Read and record every handle not read before, in the order given.
    async fn ingest(&mut self, handles: Vec<u32>) -> CoreResult<()> {
        for handle in handles {
            // Read already as the parent of an object before it.
            if !self.attempted.insert(handle) {
                continue;
            }
            if let Some(info) = self.read(handle).await? {
                self.add(handle, info).await?;
            }
        }
        Ok(())
    }

    /// The description of one object: from the bulk answer, else GetObjectInfo. `None` when the
    /// camera couldn't describe it or it belongs to another storage.
    async fn read(&mut self, handle: u32) -> CoreResult<Option<ObjectInfo>> {
        if !self.listed.contains(&handle) {
            self.unlisted_reads += 1;
        }
        let described = self.bulk.as_mut().and_then(|bulk| bulk.remove(&handle));
        let info = match described {
            Some(info) => {
                self.stats.bulk += 1;
                info
            }
            None => {
                // The sink hears about every file read before the next transaction.
                self.flush().await;
                match self.source.info(handle).await {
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
                        return Ok(None);
                    }
                }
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
            return Ok(None);
        }
        Ok(Some(info))
    }

    /// Record an object, read the folders above it that haven't been read (nearest first), so
    /// its path is complete, and pass the files among them to the sink.
    async fn add(&mut self, handle: u32, info: ObjectInfo) -> CoreResult<()> {
        let mut parent = self.record(handle, info);
        let mut chain = vec![handle];
        let mut steps = 0;
        while parent != ROOT && steps < MAX_DEPTH && self.attempted.insert(parent) {
            steps += 1;
            let Some(info) = self.read(parent).await? else {
                break;
            };
            chain.push(parent);
            parent = self.record(parent, info);
        }
        for handle in chain {
            self.publish(handle).await;
        }
        Ok(())
    }

    /// Remember one object; returns its normalised parent.
    fn record(&mut self, handle: u32, info: ObjectInfo) -> u32 {
        let parent = normalise_parent(info.parent.0, handle, self.storage_id);
        let folder = info.is_folder();
        self.stats.objects += 1;
        if folder {
            self.stats.folders += 1;
        } else {
            self.stats.files += 1;
        }
        if !self.in_root.contains(&handle) {
            self.stats.outside_root += 1;
        }
        if parent != ROOT && self.listed.contains(&handle) {
            self.covered.insert(parent);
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
        parent
    }

    /// Pass a file to the sink (soon), and report progress per folder and every few objects.
    async fn publish(&mut self, handle: u32) {
        let Some(node) = self.nodes.get(&handle) else {
            return;
        };
        let path = folder_path(&self.nodes, node.parent, &mut HashMap::new());
        let folder = node.folder;
        if !folder {
            self.pending.push(camera_file(
                handle,
                self.storage_id,
                node.parent,
                path.clone(),
                &node.info,
            ));
            if self.pending.len() >= SINK_BATCH {
                self.flush().await;
            }
        }
        if folder || self.stats.objects.is_multiple_of(PROGRESS_EVERY) {
            let current = if path.is_empty() {
                self.listing_folder.clone()
            } else {
                Some(path)
            };
            self.emit(current).await;
        }
    }

    /// Folders to list next: those read but neither listed nor covered by a listing, newest
    /// first. Each is decided on once; one nested too deep is never listed.
    fn folders_to_list(&mut self) -> Vec<u32> {
        let mut folders: Vec<u32> = self
            .nodes
            .iter()
            .filter(|(handle, node)| {
                node.folder && !self.expanded.contains(handle) && !self.covered.contains(handle)
            })
            .map(|(handle, _)| *handle)
            .collect();
        folders.sort_unstable_by(|a, b| b.cmp(a));
        let mut list = Vec::with_capacity(folders.len());
        for folder in folders {
            self.expanded.insert(folder);
            let depth = self.depth(folder);
            if depth < MAX_DEPTH {
                list.push(folder);
            } else {
                self.stats.depth_limited += 1;
                warn!(
                    handle = format_args!("{folder:#010x}"),
                    "not expanding a folder nested {depth} levels deep"
                );
            }
        }
        list
    }

    /// How deep a folder is: 1 for one in the root. Stops at an unknown parent or a cycle.
    fn depth(&self, folder: u32) -> u32 {
        let mut depth = 0;
        let mut seen = HashSet::new();
        let mut current = folder;
        while current != ROOT && depth <= MAX_DEPTH && seen.insert(current) {
            depth += 1;
            match self.nodes.get(&current) {
                Some(node) => current = node.parent,
                None => break,
            }
        }
        depth
    }

    /// List the children of `folder` and read the new ones.
    async fn expand(&mut self, folder: u32) -> CoreResult<()> {
        self.flush().await;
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
        self.stats.handles_listed += u32::try_from(children.len()).unwrap_or(u32::MAX);
        let fresh = self.note_listed(&children);
        // Objects read before a listing returned them (as parents) cover their folders now.
        for child in &children {
            if let Some(node) = self.nodes.get(child) {
                if node.parent != ROOT {
                    self.covered.insert(node.parent);
                }
            }
        }
        let path = folder_path(&self.nodes, folder, &mut HashMap::new());
        self.listing_folder = (!path.is_empty()).then_some(path);
        self.emit(self.listing_folder.clone()).await;
        self.ingest(fresh).await
    }

    /// Pass the files read so far to the sink.
    async fn flush(&mut self) {
        if !self.pending.is_empty() {
            let files = std::mem::take(&mut self.pending);
            self.sink.files(files, false).await;
        }
    }

    async fn emit(&self, current_folder: Option<String>) {
        let scanned = self.stats.objects + self.stats.skipped + self.stats.other_storage;
        let listed = u32::try_from(self.listed.len()).unwrap_or(u32::MAX);
        let total = listed.saturating_add(self.unlisted_reads).max(scanned);
        self.sink
            .progress(CatalogProgress::scanning(
                self.storage_id,
                scanned,
                self.stats.folders,
                current_folder,
                Some(total),
            ))
            .await;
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
        /// What a bulk read answers.
        bulk: Option<HashMap<u32, ObjectInfo>>,
        bulk_fails: bool,
        info_calls: Mutex<Vec<u32>>,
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
                .iter()
                .filter(|h| **h == handle)
                .count() as u32
        }

        fn total_info_reads(&self) -> u32 {
            self.info_calls.lock().unwrap().len() as u32
        }

        fn info_order(&self) -> Vec<u32> {
            self.info_calls.lock().unwrap().clone()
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
            self.info_calls.lock().unwrap().push(handle);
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

        async fn bulk(&self, _storage_id: u32) -> CoreResult<Option<HashMap<u32, ObjectInfo>>> {
            if self.bulk_fails {
                return Err(CoreError::new(
                    ErrorKind::Disconnected,
                    "The camera was disconnected.",
                ));
            }
            Ok(self.bulk.clone())
        }
    }

    /// What the walk told the sink.
    #[derive(Default)]
    struct Recorder {
        progress: Mutex<Vec<CatalogProgress>>,
        /// Each call's files.
        files: Mutex<Vec<Vec<CameraFile>>>,
    }

    impl Recorder {
        fn progress(&self) -> Vec<CatalogProgress> {
            self.progress.lock().unwrap().clone()
        }

        fn files(&self) -> Vec<CameraFile> {
            self.files
                .lock()
                .unwrap()
                .iter()
                .flatten()
                .cloned()
                .collect()
        }
    }

    #[async_trait]
    impl ListSink for Recorder {
        async fn progress(&self, progress: CatalogProgress) {
            self.progress.lock().unwrap().push(progress);
        }

        async fn files(&self, files: Vec<CameraFile>, from_cache: bool) {
            assert!(!from_cache, "the walk reads the camera");
            self.files.lock().unwrap().push(files);
        }
    }

    async fn walk_with(camera: &FakeCamera, storage: u32) -> (CoreResult<Walked>, Recorder) {
        let recorder = Recorder::default();
        let result = match list_root(camera, storage).await {
            Ok(root) => walk_storage(camera, storage, root, &recorder).await,
            Err(err) => Err(err),
        };
        (result, recorder)
    }

    async fn walk(camera: &FakeCamera, storage: u32) -> (CoreResult<Walked>, Vec<CatalogProgress>) {
        let (result, recorder) = walk_with(camera, storage).await;
        (result, recorder.progress())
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
        assert_eq!(walked.folders.len(), 2);

        // Every ObjectInfo read exactly once, and the one listing was all: both folders have
        // listed objects in them.
        assert_eq!(cam.total_info_reads(), FLAT_FILES + 2);
        assert_eq!(cam.info_reads(FIRST_FILE), 1);
        assert_eq!(cam.list_calls(), vec![PARENT_ANY]);
        assert_eq!(walked.stats.listings, 1);
        assert_eq!(walked.stats.duplicates, 0);
        assert_eq!(walked.stats.folders, 2);
        assert_eq!(walked.stats.root_parent, PARENT_ANY);
        assert!(walked.complete());

        // Newest (highest handle) first.
        let first = &walked.files[0];
        assert_eq!(first.handle, FIRST_FILE + FLAT_FILES - 1);
        assert_eq!(first.filename, "IMG_1954.DNG");
        assert_eq!(first.format, FileFormat::Dng);
        assert_eq!(walked.files[1].format, FileFormat::Jpeg);

        // Progress: per folder and every 50 objects, ending with the full count, and the total
        // known from the start.
        assert!(progress.len() as u32 >= (FLAT_FILES + 2) / PROGRESS_EVERY);
        assert!(progress.iter().all(|p| p.total == Some(FLAT_FILES + 2)));
        let last = progress.last().unwrap();
        assert_eq!(last.scanned, FLAT_FILES + 2);
        assert_eq!(last.folders_scanned, 2);
        assert_eq!(last.storage_id, INTERNAL);
        assert!(progress
            .iter()
            .any(|p| p.current_folder.as_deref() == Some("DCIM/100MEDIA")));
        assert!(progress.windows(2).all(|w| w[0].scanned <= w[1].scanned));
    }

    #[tokio::test]
    async fn files_reach_the_sink_newest_first_with_their_folders() {
        let cam = flat_listing_camera();
        let (result, recorder) = walk_with(&cam, INTERNAL).await;
        let walked = result.unwrap();
        let streamed = recorder.files();
        assert_eq!(streamed, walked.files, "every file, once, as read");
        // The folders are read right after the first file, out of handle order, so that file
        // already has its path.
        let order = cam.info_order();
        assert_eq!(
            order[..4],
            [
                FIRST_FILE + FLAT_FILES - 1,
                MEDIA_100,
                DCIM,
                FIRST_FILE + FLAT_FILES - 2
            ]
        );
        assert_eq!(streamed[0].folder, "DCIM/100MEDIA");
        // One file per call: each goes out before the next ObjectInfo is asked for.
        let calls = recorder.files.lock().unwrap();
        assert!(calls.iter().all(|batch| batch.len() == 1));
        assert!(order.windows(2).skip(3).all(|w| w[0] > w[1]));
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

        let (result, progress) = walk(&cam, SD_CARD).await;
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
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, 11, 10, 15, 12]);
        // The total grows as folders are listed; a listing that recursed isn't saved.
        assert_eq!(progress.first().unwrap().total, Some(3));
        assert_eq!(progress.last().unwrap().total, Some(8));
        assert!(!walked.complete());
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
        // Each folder listed at most once (B is named by the listed A), each object read once.
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, 3, 1]);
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
        assert_eq!(cam.info_reads(FIRST_FILE + 7), 1);
        assert_eq!(progress.last().unwrap().scanned, FLAT_FILES + 2);
        assert!(
            !walked.complete(),
            "not saved, so the next connection tries again"
        );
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
        let (result, recorder) = walk_with(&cam, INTERNAL).await;
        assert!(result.err().unwrap().is_disconnect());
        // Nothing after the failure was asked for (the walk goes down from the newest).
        assert_eq!(cam.info_reads(FIRST_FILE + 99), 0);
        // What was read before reached the sink.
        assert_eq!(recorder.files().len(), FLAT_FILES as usize - 101);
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
        assert_eq!(walked.stats.listings, 2);

        let empty = FakeCamera::default();
        let (result, progress) = walk(&empty, SD_CARD).await;
        assert!(result.unwrap().files.is_empty());
        let last = progress.last().unwrap();
        assert_eq!((last.scanned, last.total), (0, Some(0)));
    }

    #[tokio::test]
    async fn parents_missing_from_listings_are_read() {
        // A flat listing that leaves the folders out: the walk reads them from ParentObject.
        let mut cam = FakeCamera::default();
        cam.add(1, folder(SD_CARD, 0, "DCIM"));
        cam.add(2, folder(SD_CARD, 1, "100MEDIA"));
        cam.add(3, file(SD_CARD, 2, "IMG_0001.JPG", 5));
        cam.list(PARENT_ANY, vec![3]);
        let (result, progress) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 1);
        assert_eq!(walked.files[0].folder, "DCIM/100MEDIA");
        assert_eq!(walked.files[0].parent, 2);
        assert_eq!(walked.stats.outside_root, 2);
        assert!(!walked.complete(), "the listing didn't cover everything");
        let last = progress.last().unwrap();
        assert!(last.total >= Some(last.scanned), "{last:?}");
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
        let mut cam = FakeCamera::default();
        cam.add(10, folder(SD_CARD, 0, "DCIM"));
        cam.add(11, folder(SD_CARD, 0, "MISC"));
        cam.add(12, file(SD_CARD, 10, "IMG_0001.JPG", 5));
        cam.list(PARENT_ANY, vec![10, 11]);
        cam.list(10, vec![12]);
        cam.refused_parents.insert(11);
        let (result, _) = walk(&cam, SD_CARD).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), 1);
        assert_eq!(cam.list_calls(), vec![PARENT_ANY, 11, 10]);
    }

    #[tokio::test]
    async fn a_bulk_answer_stands_in_for_object_reads() {
        let mut cam = flat_listing_camera();
        // The answer describes everything but two files, which are read one by one.
        let mut bulk = cam.objects.clone();
        bulk.remove(&(FIRST_FILE + 5));
        bulk.remove(&MEDIA_100);
        cam.bulk = Some(bulk);
        let (result, recorder) = walk_with(&cam, INTERNAL).await;
        let walked = result.unwrap();
        assert_eq!(walked.files.len(), FLAT_FILES as usize);
        assert_eq!(cam.info_order(), [MEDIA_100, FIRST_FILE + 5]);
        assert_eq!(walked.stats.bulk, FLAT_FILES);
        assert!(walked.files.iter().all(|f| f.folder == "DCIM/100MEDIA"));
        // Without transactions in between, files reach the sink in groups.
        let sizes: Vec<usize> = recorder
            .files
            .lock()
            .unwrap()
            .iter()
            .map(Vec::len)
            .collect();
        assert!(sizes.len() < 60, "{} calls", sizes.len());
        assert!(sizes.iter().all(|size| *size <= SINK_BATCH));

        // A bulk read that fails fatally ends the walk.
        let mut cam = flat_listing_camera();
        cam.bulk_fails = true;
        let (result, _) = walk(&cam, INTERNAL).await;
        assert!(result.err().unwrap().is_disconnect());
        assert_eq!(cam.total_info_reads(), 0);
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
