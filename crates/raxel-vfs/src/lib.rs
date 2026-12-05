// SPDX-License-Identifier: GPL-3.0-or-later

//! Virtual file system layer: every storage backend (local disk, root shell,
//! archives, network protocols) implements [`Vfs`], and the rest of the app
//! talks only to this trait.

mod local;
mod root;
mod path;

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

pub use local::LocalFs;
pub use root::{ProcessShell, RootFs, ShellBackend, sh_quote, shell_error};
pub use path::{file_name, join, parent, split_ext};

/// Identifier of a registered file system, e.g. `"local"`.
pub type FsId = Arc<str>;

/// A location inside one of the registered file systems.
/// `path` is always absolute and `/`-separated.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VPath {
    pub fs: FsId,
    pub path: String,
}

impl VPath {
    pub fn new(fs: impl Into<FsId>, path: impl Into<String>) -> Self {
        Self { fs: fs.into(), path: path.into() }
    }

    pub fn local(path: impl Into<String>) -> Self {
        Self::new(LocalFs::ID, path)
    }

    pub fn join(&self, name: &str) -> Self {
        Self { fs: self.fs.clone(), path: join(&self.path, name) }
    }

    pub fn parent(&self) -> Option<Self> {
        parent(&self.path).map(|p| Self { fs: self.fs.clone(), path: p.to_owned() })
    }

    pub fn name(&self) -> &str {
        file_name(&self.path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Other,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub hidden: bool,
    pub symlink: bool,
    /// Number of direct children, for directories when cheaply available.
    pub child_count: Option<u32>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Space {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { self.used() as f32 / self.total as f32 }
    }
}

pub type Reader = Box<dyn Read + Send>;
pub type Writer = Box<dyn Write + Send>;

pub trait Vfs: Send + Sync {
    fn id(&self) -> FsId;

    fn list(&self, path: &str) -> io::Result<Vec<Entry>>;
    fn stat(&self, path: &str) -> io::Result<Entry>;

    fn open_read(&self, path: &str) -> io::Result<Reader>;
    /// Creates (or truncates) a file for writing.
    fn create(&self, path: &str) -> io::Result<Writer>;

    fn mkdir(&self, path: &str) -> io::Result<()>;
    /// Renames within the same file system. May fail with
    /// [`io::ErrorKind::CrossesDevices`]; callers then fall back to copy+delete.
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn remove_file(&self, path: &str) -> io::Result<()>;
    /// Removes an empty directory.
    fn remove_dir(&self, path: &str) -> io::Result<()>;

    fn set_mtime(&self, _path: &str, _mtime: SystemTime) -> io::Result<()> {
        Ok(())
    }

    fn space(&self, _path: &str) -> Option<Space> {
        None
    }

    /// Real path on the device, if this backend is backed by the local disk.
    fn local_path(&self, _path: &str) -> Option<PathBuf> {
        None
    }

    /// Folder to open first (e.g. the user's home on a server).
    fn home(&self) -> Option<String> {
        None
    }

    /// Number of entries in a folder (for "N objects"); backends may answer
    /// without listing everything.
    fn child_count(&self, path: &str) -> Option<u32> {
        self.list(path).ok().map(|v| v.len() as u32)
    }

    /// Copies a file without streaming it through the app, if the backend can
    /// (paths are device paths; the other side is this fs or the local disk).
    /// `Ok(false)` = not supported, use a normal copy.
    fn fast_copy(&self, _from: &str, _to: &str) -> io::Result<bool> {
        Ok(false)
    }

    fn exists(&self, path: &str) -> bool {
        self.stat(path).is_ok()
    }
}

/// Registry of all mounted file systems.
#[derive(Default)]
pub struct Registry {
    fs: RwLock<Vec<Arc<dyn Vfs>>>,
}

impl Registry {
    pub fn with_local() -> Self {
        let r = Self::default();
        r.mount(Arc::new(LocalFs));
        r
    }

    pub fn mount(&self, fs: Arc<dyn Vfs>) {
        let mut v = self.fs.write().unwrap();
        v.retain(|f| f.id() != fs.id());
        v.push(fs);
    }

    pub fn unmount(&self, id: &str) {
        self.fs.write().unwrap().retain(|f| &*f.id() != id);
    }

    pub fn get(&self, id: &str) -> io::Result<Arc<dyn Vfs>> {
        self.fs
            .read()
            .unwrap()
            .iter()
            .find(|f| &*f.id() == id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("fs not mounted: {id}")))
    }
}
