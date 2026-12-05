// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::{Entry, EntryKind, FsId, Reader, Space, Vfs, Writer};

/// The device's own file system, accessed through `std::fs`.
pub struct LocalFs;

impl LocalFs {
    pub const ID: &'static str = "local";
}

fn entry_from(name: String, meta: &Metadata, symlink: bool, path: &Path) -> Entry {
    let kind = if meta.is_dir() {
        EntryKind::Dir
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let child_count = if kind == EntryKind::Dir {
        fs::read_dir(path).ok().map(|rd| rd.count() as u32)
    } else {
        None
    };
    Entry {
        hidden: name.starts_with('.'),
        name,
        kind,
        size: if kind == EntryKind::File { meta.len() } else { 0 },
        mtime: meta.modified().ok(),
        symlink,
        child_count,
    }
}

fn stat_path(path: &Path) -> io::Result<Entry> {
    let lmeta = fs::symlink_metadata(path)?;
    let symlink = lmeta.file_type().is_symlink();
    // Follow symlinks for type/size, but keep broken links visible.
    let meta = if symlink { fs::metadata(path).unwrap_or(lmeta) } else { lmeta };
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    Ok(entry_from(name, &meta, symlink, path))
}

impl Vfs for LocalFs {
    fn id(&self) -> FsId {
        Self::ID.into()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for de in fs::read_dir(path)? {
            let de = match de {
                Ok(de) => de,
                Err(e) => {
                    log::warn!("read_dir {path}: {e}");
                    continue;
                }
            };
            match stat_path(&de.path()) {
                Ok(e) => out.push(e),
                Err(e) => log::warn!("stat {:?}: {e}", de.path()),
            }
        }
        Ok(out)
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        stat_path(Path::new(path))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        Ok(Box::new(BufReader::with_capacity(256 * 1024, File::open(path)?)))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        Ok(Box::new(BufWriter::with_capacity(256 * 1024, File::create(path)?)))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        fs::create_dir(path)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        fs::remove_dir(path)
    }

    fn set_mtime(&self, path: &str, mtime: SystemTime) -> io::Result<()> {
        filetime::set_file_mtime(path, filetime::FileTime::from_system_time(mtime))
    }

    fn space(&self, path: &str) -> Option<Space> {
        statvfs(path)
    }

    fn local_path(&self, path: &str) -> Option<PathBuf> {
        Some(PathBuf::from(path))
    }
}

#[cfg(unix)]
fn statvfs(path: &str) -> Option<Space> {
    use std::ffi::CString;
    let c = CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated string and `st` is a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    Some(Space { total: st.f_blocks as u64 * frsize, free: st.f_bavail as u64 * frsize })
}

#[cfg(not(unix))]
fn statvfs(_path: &str) -> Option<Space> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let fs = LocalFs;
        fs.mkdir(&format!("{root}/sub")).unwrap();
        let mut w = fs.create(&format!("{root}/sub/a.txt")).unwrap();
        w.write_all(b"hello").unwrap();
        drop(w);

        let list = fs.list(root).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].is_dir());
        assert_eq!(list[0].child_count, Some(1));

        let mut s = String::new();
        fs.open_read(&format!("{root}/sub/a.txt")).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
        assert_eq!(fs.stat(&format!("{root}/sub/a.txt")).unwrap().size, 5);
        assert!(fs.space(root).unwrap().total > 0);
    }
}
