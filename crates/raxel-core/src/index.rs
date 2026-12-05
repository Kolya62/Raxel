// SPDX-License-Identifier: GPL-3.0-or-later

//! In-memory index of files on local volumes, used by the home-screen
//! categories, albums, "new files", storage analysis and search.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::filetype::{self, Category, FileKind};

#[derive(Clone, Debug)]
pub struct IndexedFile {
    pub path: String,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    pub kind: FileKind,
}

impl IndexedFile {
    pub fn parent(&self) -> &str {
        raxel_vfs::parent(&self.path).unwrap_or("/")
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub bytes: u64,
    pub count: u64,
}

#[derive(Clone, Debug)]
pub struct Album {
    pub dir: String,
    pub count: u64,
    pub bytes: u64,
    /// Newest file, used as the cover.
    pub cover: String,
    pub newest: Option<SystemTime>,
}

#[derive(Default)]
pub struct MediaIndex {
    pub files: Vec<IndexedFile>,
    pub stats: HashMap<Category, Stat>,
    pub scanned_at: Option<SystemTime>,
}

/// Directories that are skipped: app-private data and caches nobody browses.
fn skip_dir(path: &Path, name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let p = path.to_string_lossy();
    p.ends_with("/Android/data") || p.ends_with("/Android/obb") || p.ends_with("/Android/media/com.whatsapp/WhatsApp/.Statuses")
}

impl MediaIndex {
    /// Walks `roots` and indexes every regular file. Hidden folders and
    /// `.nomedia` folders still count for size, but not for media categories.
    pub fn scan(roots: &[String], cancel: &AtomicBool) -> Self {
        let mut files = Vec::new();
        for root in roots {
            walk(Path::new(root), false, &mut files, cancel);
        }
        let mut stats: HashMap<Category, Stat> = HashMap::new();
        for f in &files {
            let st = stats.entry(f.kind.category()).or_default();
            st.bytes += f.size;
            st.count += 1;
        }
        Self { files, stats, scanned_at: Some(SystemTime::now()) }
    }

    pub fn stat(&self, cat: Category) -> Stat {
        self.stats.get(&cat).copied().unwrap_or_default()
    }

    pub fn of_category(&self, cat: Category) -> impl Iterator<Item = &IndexedFile> {
        self.files.iter().filter(move |f| f.kind.category() == cat)
    }

    /// Folders containing files of `cat`, newest first.
    pub fn albums(&self, cat: Category) -> Vec<Album> {
        let mut map: HashMap<&str, Album> = HashMap::new();
        for f in self.of_category(cat) {
            let a = map.entry(f.parent()).or_insert_with(|| Album {
                dir: f.parent().to_owned(),
                count: 0,
                bytes: 0,
                cover: f.path.clone(),
                newest: f.mtime,
            });
            a.count += 1;
            a.bytes += f.size;
            if f.mtime > a.newest {
                a.newest = f.mtime;
                a.cover = f.path.clone();
            }
        }
        let mut v: Vec<Album> = map.into_values().collect();
        v.sort_by(|a, b| b.newest.cmp(&a.newest));
        v
    }

    /// Files modified within `days`, newest first.
    pub fn recent(&self, days: u64, limit: usize) -> Vec<&IndexedFile> {
        let cutoff = SystemTime::now() - std::time::Duration::from_secs(days * 86400);
        let mut v: Vec<&IndexedFile> = self.files.iter().filter(|f| f.mtime.is_some_and(|t| t >= cutoff)).collect();
        v.sort_by(|a, b| b.mtime.cmp(&a.mtime));
        v.truncate(limit);
        v
    }

    /// Largest files first.
    pub fn largest(&self, min_size: u64, limit: usize) -> Vec<&IndexedFile> {
        let mut v: Vec<&IndexedFile> = self.files.iter().filter(|f| f.size >= min_size).collect();
        v.sort_by(|a, b| b.size.cmp(&a.size));
        v.truncate(limit);
        v
    }

    /// Bytes and count under a directory prefix (e.g. the Downloads folder).
    pub fn under(&self, dir: &str) -> Stat {
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        let mut st = Stat::default();
        for f in self.files.iter().filter(|f| f.path.starts_with(&prefix)) {
            st.bytes += f.size;
            st.count += 1;
        }
        st
    }
}

fn walk(dir: &Path, no_media: bool, out: &mut Vec<IndexedFile>, cancel: &AtomicBool) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let entries: Vec<_> = rd.flatten().collect();
    let no_media = no_media || entries.iter().any(|e| e.file_name() == ".nomedia");
    for de in entries {
        let Ok(ft) = de.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = de.file_name().to_string_lossy().into_owned();
        let path = de.path();
        if ft.is_dir() {
            if !skip_dir(&path, &name) {
                walk(&path, no_media, out, cancel);
            }
        } else if ft.is_file() {
            let Ok(meta) = de.metadata() else { continue };
            let mut kind = filetype::kind_of(&name, false);
            if no_media && kind.is_media() {
                kind = FileKind::Other;
            }
            out.push(IndexedFile {
                path: path.to_string_lossy().into_owned(),
                size: meta.len(),
                mtime: meta.modified().ok(),
                kind,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_and_group() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("DCIM/Camera")).unwrap();
        fs::create_dir_all(root.join("Hidden")).unwrap();
        fs::create_dir_all(root.join(".thumbs")).unwrap();
        fs::write(root.join("DCIM/Camera/a.jpg"), [0u8; 10]).unwrap();
        fs::write(root.join("DCIM/Camera/b.png"), [0u8; 20]).unwrap();
        fs::write(root.join("Hidden/c.jpg"), [0u8; 5]).unwrap();
        fs::write(root.join("Hidden/.nomedia"), []).unwrap();
        fs::write(root.join(".thumbs/t.jpg"), [0u8; 5]).unwrap();
        fs::write(root.join("doc.pdf"), [0u8; 7]).unwrap();

        let idx = MediaIndex::scan(&[root.to_string_lossy().into_owned()], &AtomicBool::new(false));
        assert_eq!(idx.stat(Category::Images).count, 2);
        assert_eq!(idx.stat(Category::Images).bytes, 30);
        assert_eq!(idx.stat(Category::Documents).count, 1);
        let albums = idx.albums(Category::Images);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].count, 2);
        assert_eq!(idx.recent(1, 10).len(), 5);
        assert_eq!(idx.under(&root.join("DCIM").to_string_lossy()).count, 2);
    }
}
