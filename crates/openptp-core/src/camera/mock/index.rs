//! What the mock camera found under its root at open time: the storages and the handle table.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, CoreResult, ErrorKind};
use crate::model::StorageKind;

/// Folders nested deeper than this below a storage are listed but not entered. Cameras use
/// two or three levels (`DCIM/100MEDIA`); the limit only guards against pathological trees.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone)]
pub(super) struct Storage {
    pub id: u32,
    pub label: String,
    pub kind: StorageKind,
    pub dir: PathBuf,
}

#[derive(Debug, Clone)]
pub(super) struct Object {
    pub handle: u32,
    pub storage_id: u32,
    /// Parent folder handle; 0 for objects at the storage root.
    pub parent: u32,
    /// Folder holding the object, below the storage root: "DCIM/100MEDIA" ("" at the root).
    pub folder: String,
    pub name: String,
    /// Location on disk.
    pub path: PathBuf,
    /// Path below the camera root, starting with the storage directory.
    pub relative: PathBuf,
    pub is_folder: bool,
}

impl Object {
    /// Path of the object itself below its storage root: "DCIM/100MEDIA" for that folder.
    pub fn path_in_storage(&self) -> String {
        if self.folder.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.folder, self.name)
        }
    }
}

/// Handle table. Handles are unique across storages and never reused within a session.
#[derive(Debug, Default)]
pub(super) struct Index {
    objects: BTreeMap<u32, Object>,
    by_path: HashMap<PathBuf, u32>,
}

impl Index {
    pub fn get(&self, handle: u32) -> Option<&Object> {
        self.objects.get(&handle)
    }

    /// Handle of a path below the camera root ("SD card/DCIM/100MEDIA/IMG_0001.JPG").
    pub fn handle_of(&self, relative: &Path) -> Option<u32> {
        self.by_path.get(&normalise(relative)?).copied()
    }

    /// Objects in handle order, which is a depth-first walk: every folder comes before its
    /// contents.
    pub fn objects(&self) -> impl Iterator<Item = &Object> {
        self.objects.values()
    }

    pub fn remove(&mut self, handle: u32) -> Option<Object> {
        let object = self.objects.remove(&handle)?;
        self.by_path.remove(&object.relative);
        Some(object)
    }

    fn insert(&mut self, object: Object) {
        self.by_path.insert(object.relative.clone(), object.handle);
        self.objects.insert(object.handle, object);
    }
}

/// PTP-style storage id for the storage at `position` (0-based): 0x00010001, 0x00020001, ...
pub(super) fn storage_id(position: usize) -> u32 {
    let physical = u32::try_from(position + 1).unwrap_or(u32::MAX).min(0xFFFF);
    (physical << 16) | 0x0001
}

/// "SD card", "microSD" and the like are removable; anything else is internal memory.
pub(super) fn storage_kind(name: &str) -> StorageKind {
    if name.to_ascii_uppercase().contains("SD") {
        StorageKind::Removable
    } else {
        StorageKind::Internal
    }
}

/// `relative` as a clean path of plain components, or `None` when it is absolute or tries
/// to leave the root with "..".
pub(super) fn normalise(relative: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

/// Walk `root`: each visible sub-directory (sorted by name) is a storage, and everything in
/// it gets a handle in depth-first, name-sorted order, so the same tree always gets the
/// same handles. Dot files and dot folders are skipped. A storage may be a symlink (handy
/// for pointing the mock at a folder of real photos), but symlinked folders inside a
/// storage are skipped so the walk can't loop; symlinked files are served like regular ones.
pub(super) fn scan(root: &Path) -> CoreResult<(Vec<Storage>, Index)> {
    match fs::metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(
                CoreError::invalid_input("The demo camera needs a folder, not a file.")
                    .with_detail(format!("{} is not a directory", root.display())),
            )
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(CoreError::new(
                ErrorKind::NotFound,
                "The demo camera's folder couldn't be found.",
            )
            .with_detail(format!("{}: {err}", root.display())))
        }
        Err(err) => return Err(read_failed(root, err)),
    }

    let mut storages = Vec::new();
    let mut walker = Walker {
        index: Index::default(),
        next_handle: 1,
    };
    let storage_dirs = entries(root, FolderLinks::Follow)?
        .into_iter()
        .filter(|e| e.is_folder);
    for (position, entry) in storage_dirs.enumerate() {
        let label = entry.name.to_string_lossy().into_owned();
        let storage = Storage {
            id: storage_id(position),
            kind: storage_kind(&label),
            label,
            dir: entry.path,
        };
        walker.walk(&storage, &storage.dir, 0, "", Path::new(&entry.name), 0)?;
        storages.push(storage);
    }
    Ok((storages, walker.index))
}

struct Entry {
    name: OsString,
    path: PathBuf,
    is_folder: bool,
}

fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderLinks {
    Follow,
    Skip,
}

/// Visible files and folders of `dir`, sorted by name. Anything else (sockets, broken
/// links, and folder links unless `links` is `Follow`) is left out.
fn entries(dir: &Path, links: FolderLinks) -> CoreResult<Vec<Entry>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(|err| read_failed(dir, err))? {
        let entry = entry.map_err(|err| read_failed(dir, err))?;
        let name = entry.file_name();
        if is_hidden(&name) {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type().map_err(|err| read_failed(&path, err))?;
        let is_folder = if file_type.is_symlink() {
            match fs::metadata(&path) {
                Ok(target) if target.is_file() => false,
                Ok(target) if target.is_dir() && links == FolderLinks::Follow => true,
                _ => continue,
            }
        } else if file_type.is_dir() || file_type.is_file() {
            file_type.is_dir()
        } else {
            continue;
        };
        out.push(Entry {
            name,
            path,
            is_folder,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn read_failed(path: &Path, err: io::Error) -> CoreError {
    CoreError::new(ErrorKind::Io, "Couldn't read the demo camera's folder.")
        .with_detail(format!("{}: {err}", path.display()))
}

struct Walker {
    index: Index,
    next_handle: u32,
}

impl Walker {
    fn walk(
        &mut self,
        storage: &Storage,
        dir: &Path,
        parent: u32,
        folder: &str,
        relative: &Path,
        depth: usize,
    ) -> CoreResult<()> {
        for entry in entries(dir, FolderLinks::Skip)? {
            // 0 and 0xFFFFFFFF mean "root" in PTP, so neither is ever a handle.
            let handle = self.next_handle;
            if handle == u32::MAX {
                return Err(CoreError::internal("The demo camera has too many files.")
                    .with_detail("Ran out of 32-bit object handles"));
            }
            self.next_handle += 1;
            let name = entry.name.to_string_lossy().into_owned();
            let object = Object {
                handle,
                storage_id: storage.id,
                parent,
                folder: folder.to_owned(),
                name,
                relative: relative.join(&entry.name),
                path: entry.path,
                is_folder: entry.is_folder,
            };
            let descend = object.is_folder && depth < MAX_DEPTH;
            let (sub_path, sub_folder, sub_relative) = (
                object.path.clone(),
                object.path_in_storage(),
                object.relative.clone(),
            );
            self.index.insert(object);
            if descend {
                self.walk(
                    storage,
                    &sub_path,
                    handle,
                    &sub_folder,
                    &sub_relative,
                    depth + 1,
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_ids_follow_ptp_numbering() {
        assert_eq!(storage_id(0), 0x0001_0001);
        assert_eq!(storage_id(1), 0x0002_0001);
        assert_eq!(storage_id(7), 0x0008_0001);
    }

    #[test]
    fn sd_in_the_name_means_removable() {
        assert_eq!(storage_kind("SD card"), StorageKind::Removable);
        assert_eq!(storage_kind("sd"), StorageKind::Removable);
        assert_eq!(storage_kind("microSD 2"), StorageKind::Removable);
        assert_eq!(storage_kind("Internal memory"), StorageKind::Internal);
        assert_eq!(storage_kind("Card"), StorageKind::Internal);
    }

    #[test]
    fn normalise_keeps_plain_relative_paths_only() {
        assert_eq!(
            normalise(Path::new("SD card/DCIM/R1.JPG")),
            Some(PathBuf::from("SD card/DCIM/R1.JPG"))
        );
        assert_eq!(
            normalise(Path::new("./SD card//DCIM/./R1.JPG")),
            Some(PathBuf::from("SD card/DCIM/R1.JPG"))
        );
        assert_eq!(normalise(Path::new("SD card/../R1.JPG")), None);
        assert_eq!(normalise(Path::new("/SD card/R1.JPG")), None);
        assert_eq!(normalise(Path::new("")), None);
        assert_eq!(normalise(Path::new(".")), None);
    }

    #[test]
    fn hidden_names_start_with_a_dot() {
        assert!(is_hidden(OsStr::new(".DS_Store")));
        assert!(is_hidden(OsStr::new(".openptp-demo")));
        assert!(!is_hidden(OsStr::new("IMG_0001.JPG")));
    }
}
