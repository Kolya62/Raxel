// SPDX-License-Identifier: GPL-3.0-or-later

//! Archives: browsing as a read-only file system, extraction and zip creation.
//!
//! Reads zip (incl. ZipCrypto/AES passwords), rar (incl. passwords, via UnRAR),
//! tar, tar.gz/xz/bz2 and single-file gz/xz/bz2. Split volumes (`.001`, `.z01`,
//! `.partN.rar`, `.r00`) are handled transparently.

#[cfg(feature = "rar")]
mod rar;
pub mod volumes;

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use chrono::{Local, TimeZone};
use raxel_vfs::{Entry, EntryKind, FsId, Reader, VPath, Vfs, Writer};

use crate::jobs::{ConflictChoice, JobCtx, Phase, free_name};
use volumes::MultiFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    Rar,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    Gz,
    Xz,
    Bz2,
}

impl Format {
    fn is_single(self) -> bool {
        matches!(self, Format::Gz | Format::Xz | Format::Bz2)
    }
}

/// Detects the format from a file name (volume suffixes are understood).
pub fn detect(name: &str) -> Option<Format> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".rar") || is_rar_volume(&lower) {
        return if cfg!(feature = "rar") { Some(Format::Rar) } else { None };
    }
    let n = volumes::logical_name(&lower);
    Some(if n.ends_with(".zip") || n.ends_with(".zipx") || n.ends_with(".jar") || n.ends_with(".apk") || n.ends_with(".cbz") {
        Format::Zip
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Format::TarGz
    } else if n.ends_with(".tar.xz") || n.ends_with(".txz") {
        Format::TarXz
    } else if n.ends_with(".tar.bz2") || n.ends_with(".tbz2") || n.ends_with(".tbz") {
        Format::TarBz2
    } else if n.ends_with(".tar") {
        Format::Tar
    } else if n.ends_with(".gz") {
        Format::Gz
    } else if n.ends_with(".xz") {
        Format::Xz
    } else if n.ends_with(".bz2") {
        Format::Bz2
    } else {
        return None;
    })
}

fn is_rar_volume(lower: &str) -> bool {
    lower.len() > 4 && lower[lower.len() - 4..].starts_with(".r") && lower[lower.len() - 2..].bytes().all(|b| b.is_ascii_digit())
}

const NEED_PASSWORD: &str = "password required";
const BAD_PASSWORD: &str = "wrong password";

pub(crate) fn need_password() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, NEED_PASSWORD)
}

pub(crate) fn bad_password() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, BAD_PASSWORD)
}

/// True if the error means "ask the user for a (different) password".
pub fn is_password_error(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied && {
        let s = e.to_string();
        s.contains(NEED_PASSWORD) || s.contains(BAD_PASSWORD)
    }
}

pub(crate) fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn zip_err(e: zip::result::ZipError) -> io::Error {
    match e {
        zip::result::ZipError::UnsupportedArchive(m) if m == zip::result::ZipError::PASSWORD_REQUIRED => need_password(),
        zip::result::ZipError::InvalidPassword => bad_password(),
        zip::result::ZipError::Io(e) => e,
        e => other(e),
    }
}

fn read_only() -> io::Error {
    io::Error::new(io::ErrorKind::ReadOnlyFilesystem, "archive is read-only")
}

fn zip_time(t: Option<zip::DateTime>) -> Option<SystemTime> {
    let naive: chrono::NaiveDateTime = t?.try_into().ok()?;
    Local.from_local_datetime(&naive).single().map(SystemTime::from)
}

fn to_zip_time(t: SystemTime) -> zip::DateTime {
    let local: chrono::DateTime<Local> = t.into();
    zip::DateTime::try_from(local.naive_local()).unwrap_or_default()
}

/// Decompressing reader over (possibly multi-volume) tar-family and single-file archives.
fn stream(parts: &[PathBuf], fmt: Format) -> io::Result<Box<dyn Read + Send>> {
    let f = BufReader::with_capacity(256 * 1024, MultiFile::open(parts)?);
    wrap(Box::new(f), fmt)
}

fn wrap(r: Box<dyn Read + Send>, fmt: Format) -> io::Result<Box<dyn Read + Send>> {
    Ok(match fmt {
        Format::Tar => r,
        Format::TarGz | Format::Gz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Format::TarBz2 | Format::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Format::TarXz | Format::Xz => Box::new(XzReader::new(r)?),
        Format::Zip | Format::Rar => return Err(other("not a stream format")),
    })
}

/// lzma-rs decompresses into a writer; run it on a thread and read through a channel.
struct XzReader {
    rx: crossbeam_channel::Receiver<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
}

impl XzReader {
    fn new(mut input: impl Read + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = crossbeam_channel::bounded::<io::Result<Vec<u8>>>(4);
        std::thread::spawn(move || {
            struct ChanWriter(crossbeam_channel::Sender<io::Result<Vec<u8>>>);
            impl Write for ChanWriter {
                fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                    self.0.send(Ok(b.to_vec())).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                    Ok(b.len())
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            let mut w = BufWriter::with_capacity(256 * 1024, ChanWriter(tx.clone()));
            let mut r = io::BufReader::new(&mut input);
            if let Err(e) = lzma_rs::xz_decompress(&mut r, &mut w) {
                let _ = tx.send(Err(other(e)));
            }
            let _ = w.flush();
        });
        Ok(Self { rx, buf: Vec::new(), pos: 0 })
    }
}

impl Read for XzReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(Ok(b)) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Ok(Err(e)) => return Err(e),
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Normalizes a member name to an absolute `/a/b` path; rejects `..`.
pub(crate) fn clean(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for p in name.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| format!("/{}", parts.join("/")))
}

/// One archive member found while listing.
pub(crate) struct Member {
    pub path: String,
    pub entry: Entry,
    /// Zip member index.
    pub index: Option<usize>,
    pub encrypted: bool,
}

#[derive(Clone, Debug)]
struct Node {
    entry: Entry,
    index: Option<usize>,
}

/// A mounted archive. Its id is `arc:<local path>`.
pub struct ArchiveFs {
    id: FsId,
    archive: PathBuf,
    /// Volume files (zip/tar/single) or the first RAR volume.
    parts: Vec<PathBuf>,
    format: Format,
    password: Mutex<Option<String>>,
    /// Some members are encrypted.
    encrypted: bool,
    tree: HashMap<String, BTreeMap<String, Node>>,
    cache_dir: PathBuf,
}

impl ArchiveFs {
    pub fn id_for(archive: &str) -> String {
        format!("arc:{archive}")
    }

    /// Reads the table of contents. `cache_dir` holds members extracted on demand.
    /// `password` is needed up front only for RAR archives with encrypted headers.
    pub fn open(archive: &Path, cache_dir: &Path, password: Option<String>) -> io::Result<Self> {
        let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let format = detect(&name).ok_or_else(|| other("unsupported archive"))?;
        let parts = if format == Format::Rar {
            vec![volumes::rar_first_volume(archive)]
        } else {
            volumes::parts(archive)
        };
        let members = list_members(format, &parts, &volumes::logical_name(&name), password.as_deref())?;
        let encrypted = members.iter().any(|m| m.encrypted);

        let mut tree: HashMap<String, BTreeMap<String, Node>> = HashMap::new();
        tree.entry("/".into()).or_default();
        for m in members {
            let mut cur = String::from("/");
            let segs: Vec<&str> = m.path.trim_start_matches('/').split('/').collect();
            for (i, seg) in segs.iter().enumerate() {
                let child = raxel_vfs::join(&cur, seg);
                let last = i + 1 == segs.len();
                let node = if last {
                    Node { entry: m.entry.clone(), index: m.index }
                } else {
                    Node {
                        entry: Entry {
                            name: (*seg).to_owned(),
                            kind: EntryKind::Dir,
                            size: 0,
                            mtime: None,
                            hidden: seg.starts_with('.'),
                            symlink: false,
                            child_count: None,
                        },
                        index: None,
                    }
                };
                let siblings = tree.entry(cur.clone()).or_default();
                match siblings.get_mut(*seg) {
                    Some(existing) if last => *existing = node,
                    Some(_) => {}
                    None => {
                        siblings.insert((*seg).to_owned(), node);
                    }
                }
                if tree.get(&cur).and_then(|c| c.get(*seg)).is_some_and(|n| n.entry.is_dir()) {
                    tree.entry(child.clone()).or_default();
                }
                cur = child;
            }
        }
        let counts: HashMap<String, u32> = tree.iter().map(|(k, v)| (k.clone(), v.len() as u32)).collect();
        for (dir, children) in tree.iter_mut() {
            for (name, node) in children.iter_mut() {
                if node.entry.is_dir() {
                    node.entry.child_count = counts.get(&raxel_vfs::join(dir, name)).copied();
                }
            }
        }

        let archive_str = archive.to_string_lossy().into_owned();
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            archive_str.hash(&mut h);
            fs::metadata(archive).and_then(|m| m.modified()).ok().hash(&mut h);
            h.finish()
        };
        Ok(Self {
            id: Self::id_for(&archive_str).into(),
            archive: archive.to_path_buf(),
            parts,
            format,
            password: Mutex::new(password),
            encrypted,
            tree,
            cache_dir: cache_dir.join(format!("{hash:016x}")),
        })
    }

    pub fn archive_path(&self) -> &Path {
        &self.archive
    }

    pub fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    pub fn set_password(&self, password: Option<String>) {
        *self.password.lock().unwrap() = password;
    }

    fn node(&self, path: &str) -> io::Result<&Node> {
        let parent = raxel_vfs::parent(path).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.tree
            .get(parent)
            .and_then(|c| c.get(raxel_vfs::file_name(path)))
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    /// Extracts a member into the cache (once) and returns the cached file.
    pub fn cached(&self, path: &str) -> io::Result<PathBuf> {
        let target = self.cache_dir.join(path.trim_start_matches('/'));
        if target.exists() {
            return Ok(target);
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = target.with_extension("part");
        let pw = self.password.lock().unwrap().clone();
        let res = (|| {
            match self.format {
                #[cfg(feature = "rar")]
                Format::Rar => rar::extract_member(&self.parts[0], path, &tmp, pw.as_deref()),
                #[cfg(not(feature = "rar"))]
                Format::Rar => Err(other("RAR support is disabled")),
                Format::Zip => {
                    let idx = self.node(path)?.index.ok_or_else(|| other("not a file"))?;
                    let mut z = zip::ZipArchive::new(BufReader::new(MultiFile::open(&self.parts)?)).map_err(zip_err)?;
                    let mut f = match &pw {
                        Some(p) => z.by_index_decrypt(idx, p.as_bytes()),
                        None => z.by_index(idx),
                    }
                    .map_err(zip_err)?;
                    let mut out = BufWriter::new(File::create(&tmp)?);
                    io::copy(&mut f, &mut out)?;
                    out.flush()
                }
                f if f.is_single() => {
                    let mut out = BufWriter::new(File::create(&tmp)?);
                    io::copy(&mut stream(&self.parts, f)?, &mut out)?;
                    out.flush()
                }
                f => {
                    let mut ar = tar::Archive::new(stream(&self.parts, f)?);
                    for e in ar.entries()? {
                        let mut e = e?;
                        let raw = e.path()?.to_string_lossy().into_owned();
                        if clean(&raw).as_deref() == Some(path) {
                            let mut out = BufWriter::new(File::create(&tmp)?);
                            io::copy(&mut e, &mut out)?;
                            return out.flush();
                        }
                    }
                    Err(io::Error::from(io::ErrorKind::NotFound))
                }
            }
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, &target)?;
        Ok(target)
    }
}

fn list_members(format: Format, parts: &[PathBuf], logical: &str, password: Option<&str>) -> io::Result<Vec<Member>> {
    let mut out = Vec::new();
    match format {
        #[cfg(feature = "rar")]
        Format::Rar => out = rar::list(&parts[0], password)?,
        #[cfg(not(feature = "rar"))]
        Format::Rar => return Err(other("RAR support is disabled")),
        Format::Zip => {
            let _ = password;
            let mut z = zip::ZipArchive::new(BufReader::new(MultiFile::open(parts)?)).map_err(zip_err)?;
            for i in 0..z.len() {
                let f = z.by_index_raw(i).map_err(zip_err)?;
                let Some(path) = clean(f.name()) else { continue };
                let name = raxel_vfs::file_name(&path).to_owned();
                out.push(Member {
                    entry: Entry {
                        hidden: name.starts_with('.'),
                        name,
                        kind: if f.is_dir() { EntryKind::Dir } else { EntryKind::File },
                        size: f.size(),
                        mtime: zip_time(f.last_modified()),
                        symlink: false,
                        child_count: None,
                    },
                    path,
                    index: Some(i),
                    encrypted: f.encrypted(),
                });
            }
        }
        f if f.is_single() => {
            let inner = raxel_vfs::split_ext(logical).0.to_owned();
            let mtime = parts.first().and_then(|p| fs::metadata(p).ok()).and_then(|m| m.modified().ok());
            out.push(Member {
                path: format!("/{inner}"),
                entry: Entry { name: inner, kind: EntryKind::File, size: 0, mtime, hidden: false, symlink: false, child_count: None },
                index: None,
                encrypted: false,
            });
        }
        f => {
            let mut ar = tar::Archive::new(stream(parts, f)?);
            for e in ar.entries()? {
                let e = e?;
                let raw = e.path()?.to_string_lossy().into_owned();
                let Some(path) = clean(&raw) else { continue };
                let h = e.header();
                let kind = if h.entry_type().is_dir() {
                    EntryKind::Dir
                } else if h.entry_type().is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                let name = raxel_vfs::file_name(&path).to_owned();
                out.push(Member {
                    entry: Entry {
                        hidden: name.starts_with('.'),
                        name,
                        kind,
                        size: h.size().unwrap_or(0),
                        mtime: h.mtime().ok().map(|s| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s)),
                        symlink: h.entry_type().is_symlink(),
                        child_count: None,
                    },
                    path,
                    index: None,
                    encrypted: false,
                });
            }
        }
    }
    Ok(out)
}

impl Vfs for ArchiveFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        self.tree
            .get(path)
            .map(|c| c.values().map(|n| n.entry.clone()).collect())
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(Entry {
                name: "/".into(),
                kind: EntryKind::Dir,
                size: 0,
                mtime: None,
                hidden: false,
                symlink: false,
                child_count: self.tree.get("/").map(|c| c.len() as u32),
            });
        }
        self.node(path).map(|n| n.entry.clone())
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        Ok(Box::new(BufReader::new(File::open(self.cached(path)?)?)))
    }

    fn create(&self, _path: &str) -> io::Result<Writer> {
        Err(read_only())
    }

    fn mkdir(&self, _path: &str) -> io::Result<()> {
        Err(read_only())
    }

    fn rename(&self, _from: &str, _to: &str) -> io::Result<()> {
        Err(read_only())
    }

    fn remove_file(&self, _path: &str) -> io::Result<()> {
        Err(read_only())
    }

    fn remove_dir(&self, _path: &str) -> io::Result<()> {
        Err(read_only())
    }

    fn local_path(&self, path: &str) -> Option<PathBuf> {
        self.cached(path).ok()
    }
}

// ---- Extraction -----------------------------------------------------------------

/// Byte counter over the compressed input, used for progress and cancellation.
struct Counting<'a, R> {
    inner: R,
    ctx: &'a JobCtx,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.ctx.check()?;
        let n = self.inner.read(b)?;
        self.ctx.add_progress(n as u64);
        Ok(n)
    }
}

impl<R: Seek> Seek for Counting<'_, R> {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// `'static` byte counter for readers that are moved to decoder threads;
/// the extraction loop transfers the count into the job after each member.
struct SharedCount<R> {
    inner: R,
    n: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl<R: Read> Read for SharedCount<R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(b)?;
        self.n.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}

/// Writes extracted members below `dest`, creating parents and handling conflicts.
pub(crate) struct Sink<'a> {
    pub ctx: &'a JobCtx,
    pub fs: std::sync::Arc<dyn Vfs>,
    pub dest: VPath,
}

impl Sink<'_> {
    /// Resolves the target path for `member` (creating parents). `None` = skip.
    pub fn prepare(&self, member: &str, is_dir: bool) -> io::Result<Option<String>> {
        self.ctx.check()?;
        let rel = member.trim_start_matches('/');
        let mut cur = self.dest.path.clone();
        let segs: Vec<&str> = rel.split('/').collect();
        for seg in &segs[..segs.len().saturating_sub(1)] {
            cur = raxel_vfs::join(&cur, seg);
            if !self.fs.exists(&cur) {
                self.fs.mkdir(&cur)?;
            }
        }
        let mut target = raxel_vfs::join(&self.dest.path, rel);
        if is_dir {
            if !self.fs.exists(&target) {
                self.fs.mkdir(&target)?;
            }
            return Ok(None);
        }
        let name = raxel_vfs::file_name(member).to_owned();
        self.ctx.update(|s| s.current = name.clone());
        if self.fs.exists(&target) {
            match self.ctx.ask_conflict(&name) {
                ConflictChoice::Skip => return Ok(None),
                ConflictChoice::Cancel => return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
                ConflictChoice::KeepBoth => {
                    let parent = raxel_vfs::parent(&target).unwrap_or("/").to_owned();
                    target = raxel_vfs::join(&parent, &free_name(&*self.fs, &parent, &name));
                }
                ConflictChoice::Overwrite => self.fs.remove_file(&target)?,
            }
        }
        Ok(Some(target))
    }

    pub fn write(&self, member: &str, is_dir: bool, mtime: Option<SystemTime>, data: &mut dyn Read) -> io::Result<()> {
        let Some(target) = self.prepare(member, is_dir)? else { return Ok(()) };
        let mut w = self.fs.create(&target)?;
        let res = io::copy(data, &mut w).and_then(|_| w.flush());
        drop(w);
        if let Err(e) = res {
            let _ = self.fs.remove_file(&target);
            return Err(e);
        }
        self.done(target, mtime);
        Ok(())
    }

    pub fn done(&self, target: String, mtime: Option<SystemTime>) {
        if let Some(t) = mtime {
            let _ = self.fs.set_mtime(&target, t);
        }
        self.ctx.item_done();
        self.ctx.created(VPath::new(self.dest.fs.clone(), target));
    }
}

/// Extracts the whole archive into `dest` (a directory on any writable Vfs).
pub fn extract(ctx: &JobCtx, archive: &Path, dest: &VPath, password: Option<&str>) -> io::Result<()> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let format = detect(&name).ok_or_else(|| other("unsupported archive"))?;
    let fs = ctx.registry.get(&dest.fs)?;
    if !fs.exists(&dest.path) {
        fs.mkdir(&dest.path)?;
    }
    let sink = Sink { ctx, fs, dest: dest.clone() };

    if format == Format::Rar {
        #[cfg(feature = "rar")]
        return rar::extract_all(&sink, &volumes::rar_first_volume(archive), password);
        #[cfg(not(feature = "rar"))]
        return Err(other("RAR support is disabled"));
    }

    let parts = volumes::parts(archive);
    let multi = MultiFile::open(&parts)?;
    let total = multi.len();
    ctx.update(|s| {
        s.total_bytes = total;
        s.phase = Phase::Running;
    });

    match format {
        Format::Zip => {
            let reader = Counting { inner: BufReader::new(multi), ctx };
            let mut z = zip::ZipArchive::new(reader).map_err(zip_err)?;
            ctx.update(|s| s.total_items = z.len() as u64);
            for i in 0..z.len() {
                let mut f = match password {
                    Some(p) => z.by_index_decrypt(i, p.as_bytes()),
                    None => z.by_index(i),
                }
                .map_err(zip_err)?;
                let Some(path) = clean(f.name()) else { continue };
                let (is_dir, mtime) = (f.is_dir(), zip_time(f.last_modified()));
                sink.write(&path, is_dir, mtime, &mut f)?;
            }
        }
        f if f.is_single() => {
            let inner = raxel_vfs::split_ext(&volumes::logical_name(&name)).0.to_owned();
            let n = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let mut r = wrap(Box::new(SharedCount { inner: BufReader::new(multi), n: n.clone() }), f)?;
            sink.write(&format!("/{inner}"), false, None, &mut r)?;
            ctx.add_progress(n.swap(0, std::sync::atomic::Ordering::Relaxed));
        }
        f => {
            let n = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let r = wrap(Box::new(SharedCount { inner: BufReader::new(multi), n: n.clone() }), f)?;
            let mut ar = tar::Archive::new(r);
            for e in ar.entries()? {
                let mut e = e?;
                let raw = e.path()?.to_string_lossy().into_owned();
                let Some(path) = clean(&raw) else { continue };
                let et = e.header().entry_type();
                if !(et.is_dir() || et.is_file()) {
                    continue;
                }
                let mtime = e.header().mtime().ok().map(|s| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s));
                sink.write(&path, et.is_dir(), mtime, &mut e)?;
                ctx.add_progress(n.swap(0, std::sync::atomic::Ordering::Relaxed));
            }
        }
    }
    Ok(())
}

// ---- Compression ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Store,
    Deflate,
    Bzip2,
    Xz,
}

impl Method {
    pub const ALL: [Method; 4] = [Method::Store, Method::Deflate, Method::Bzip2, Method::Xz];

    fn zip(self) -> zip::CompressionMethod {
        match self {
            Method::Store => zip::CompressionMethod::Stored,
            Method::Deflate => zip::CompressionMethod::Deflated,
            Method::Bzip2 => zip::CompressionMethod::Bzip2,
            Method::Xz => zip::CompressionMethod::Xz,
        }
    }

    /// Valid level range for the method.
    pub fn levels(self) -> Option<(i64, i64)> {
        match self {
            Method::Store => None,
            Method::Deflate => Some((1, 9)),
            Method::Bzip2 => Some((1, 9)),
            Method::Xz => Some((0, 9)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ZipOptions {
    pub method: Method,
    /// `None` = method default.
    pub level: Option<i64>,
    /// AES-256 encryption when set.
    pub password: Option<String>,
    /// Split into `name.zip.001`, `.002`, … of this size.
    pub split_bytes: Option<u64>,
}

impl Default for ZipOptions {
    fn default() -> Self {
        Self { method: Method::Deflate, level: None, password: None, split_bytes: None }
    }
}

/// Creates a zip at `dest` (local path) from `sources` on any Vfs.
pub fn compress(ctx: &JobCtx, sources: &[VPath], dest: &Path, opts: &ZipOptions) -> io::Result<()> {
    let mut total = 0;
    let mut items = 0;
    for s in sources {
        let fs = ctx.registry.get(&s.fs)?;
        let (b, n) = crate::jobs::measure(ctx, &*fs, &s.path)?;
        total += b;
        items += n;
    }
    ctx.update(|s| {
        s.total_bytes = total;
        s.total_items = items;
        s.phase = Phase::Running;
    });
    let tmp = dest.with_extension("zip.part");
    let result = (|| {
        let file = BufWriter::with_capacity(256 * 1024, File::create(&tmp)?);
        let mut z = zip::ZipWriter::new(file);
        for s in sources {
            let fs = ctx.registry.get(&s.fs)?;
            add_to_zip(ctx, &*fs, &s.path, s.name(), &mut z, opts)?;
        }
        z.finish().map_err(other)?.flush()?;
        match opts.split_bytes.filter(|n| *n > 0) {
            Some(n) => {
                for p in split_file(&tmp, dest, n)? {
                    ctx.created(VPath::local(p.to_string_lossy().into_owned()));
                }
                fs::remove_file(&tmp)
            }
            None => {
                fs::rename(&tmp, dest)?;
                ctx.created(VPath::local(dest.to_string_lossy().into_owned()));
                Ok(())
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Splits `src` into `dest.001`, `dest.002`, … of `size` bytes.
fn split_file(src: &Path, dest: &Path, size: u64) -> io::Result<Vec<PathBuf>> {
    let mut r = BufReader::new(File::open(src)?);
    let mut out = Vec::new();
    for i in 1.. {
        let name = format!("{}.{i:03}", dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let path = dest.with_file_name(name);
        let mut w = BufWriter::new(File::create(&path)?);
        let n = io::copy(&mut (&mut r).take(size), &mut w)?;
        w.flush()?;
        if n == 0 {
            drop(w);
            fs::remove_file(&path)?;
            break;
        }
        out.push(path);
        if n < size {
            break;
        }
    }
    Ok(out)
}

fn add_to_zip<W: Write + Seek>(
    ctx: &JobCtx,
    fs: &dyn Vfs,
    path: &str,
    name: &str,
    z: &mut zip::ZipWriter<W>,
    opts: &ZipOptions,
) -> io::Result<()> {
    ctx.check()?;
    let e = fs.stat(path)?;
    let mut fo = zip::write::SimpleFileOptions::default()
        .compression_method(opts.method.zip())
        .compression_level(if opts.method == Method::Store { None } else { opts.level })
        .large_file(e.size >= 0xFFFF_FFFF)
        .last_modified_time(e.mtime.map(to_zip_time).unwrap_or_default());
    if e.is_dir() && !e.symlink {
        z.add_directory(format!("{name}/"), fo).map_err(other)?;
        ctx.item_done();
        for c in fs.list(path)? {
            add_to_zip(ctx, fs, &raxel_vfs::join(path, &c.name), &format!("{name}/{}", c.name), z, opts)?;
        }
    } else {
        ctx.update(|s| s.current = e.name.clone());
        if let Some(pw) = opts.password.as_deref().filter(|p| !p.is_empty()) {
            let enc = fo.with_aes_encryption(zip::AesMode::Aes256, pw);
            z.start_file(name, enc).map_err(other)?;
        } else {
            fo = fo.compression_method(opts.method.zip());
            z.start_file(name, fo).map_err(other)?;
        }
        let mut r = fs.open_read(path)?;
        ctx.pump(&mut r, z)?;
        ctx.item_done();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{JobKind, JobManager};
    use raxel_vfs::Registry;
    use std::sync::Arc;
    use std::time::Duration;

    fn wait(job: &crate::jobs::Job) -> crate::jobs::JobStatus {
        for _ in 0..2000 {
            let s = job.status();
            if s.phase.finished() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timeout");
    }

    fn setup() -> (tempfile::TempDir, JobManager) {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("inner/deep")).unwrap();
        fs::write(src.join("a.txt"), b"alpha").unwrap();
        // Pseudo-random so compression cannot shrink it below the split size.
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let big: Vec<u8> = (0..400_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        fs::write(src.join("inner/deep/b.bin"), big).unwrap();
        let reg = Arc::new(Registry::with_local());
        (tmp, JobManager::new(reg, Arc::new(|| {})))
    }

    fn make_zip(m: &JobManager, tmp: &Path, name: &str, opts: ZipOptions) -> PathBuf {
        let out = tmp.join(name);
        let srcs = vec![VPath::local(tmp.join("src").to_str().unwrap())];
        let o = out.clone();
        let s = wait(&m.spawn(JobKind::Compress, None, move |ctx| compress(ctx, &srcs, &o, &opts)));
        assert_eq!(s.phase, Phase::Done, "{s:?}");
        out
    }

    #[test]
    fn zip_methods_roundtrip() {
        let (tmp, m) = setup();
        for (i, method) in Method::ALL.into_iter().enumerate() {
            let z = make_zip(&m, tmp.path(), &format!("m{i}.zip"), ZipOptions { method, level: Some(6), ..Default::default() });
            let afs = ArchiveFs::open(&z, &tmp.path().join(format!("cache{i}")), None).unwrap();
            let mut s = String::new();
            afs.open_read("/src/a.txt").unwrap().read_to_string(&mut s).unwrap();
            assert_eq!(s, "alpha", "{method:?}");
            let mut b = Vec::new();
            afs.open_read("/src/inner/deep/b.bin").unwrap().read_to_end(&mut b).unwrap();
            assert_eq!(b.len(), 400_000, "{method:?}");
        }
    }

    #[test]
    fn zip_password_and_split() {
        let (tmp, m) = setup();
        let opts = ZipOptions { password: Some("секрет".into()), split_bytes: Some(100_000), ..Default::default() };
        let z = make_zip(&m, tmp.path(), "p.zip", opts);
        let first = PathBuf::from(format!("{}.001", z.display()));
        assert!(first.exists());
        assert!(PathBuf::from(format!("{}.002", z.display())).exists());

        // Listing works without a password; reading needs it.
        let afs = ArchiveFs::open(&first, &tmp.path().join("cache"), None).unwrap();
        assert!(afs.is_encrypted());
        let err = afs.open_read("/src/a.txt").err().expect("password needed");
        assert!(is_password_error(&err), "{err}");
        afs.set_password(Some("wrong".into()));
        assert!(afs.open_read("/src/a.txt").err().is_some_and(|e| is_password_error(&e)));
        afs.set_password(Some("секрет".into()));
        let mut s = String::new();
        afs.open_read("/src/a.txt").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "alpha");

        // Extract a split, encrypted archive from a middle volume.
        let out = tmp.path().join("out");
        let dest = VPath::local(out.to_str().unwrap());
        let second = PathBuf::from(format!("{}.002", z.display()));
        let s = wait(&m.spawn(JobKind::Extract, None, move |ctx| extract(ctx, &second, &dest, Some("секрет"))));
        assert_eq!(s.phase, Phase::Done, "{s:?}");
        assert_eq!(fs::read(out.join("src/inner/deep/b.bin")).unwrap().len(), 400_000);
    }

    #[test]
    fn tar_variants() {
        let tmp = tempfile::tempdir().unwrap();
        let data = b"hello tar";
        let build = |w: Box<dyn Write>| {
            let mut b = tar::Builder::new(w);
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_mtime(1_000_000_000);
            h.set_cksum();
            b.append_data(&mut h, "dir/file.txt", &data[..]).unwrap();
            b.into_inner().unwrap().flush().unwrap();
        };
        let gz = tmp.path().join("x.tar.gz");
        build(Box::new(flate2::write::GzEncoder::new(File::create(&gz).unwrap(), flate2::Compression::default())));
        let bz = tmp.path().join("x.tar.bz2");
        {
            let enc = bzip2::write::BzEncoder::new(File::create(&bz).unwrap(), bzip2::Compression::default());
            let mut b = tar::Builder::new(enc);
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, "dir/file.txt", &data[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        for p in [gz, bz] {
            let afs = ArchiveFs::open(&p, &tmp.path().join("c"), None).unwrap();
            assert_eq!(afs.list("/dir").unwrap()[0].name, "file.txt");
            let mut s = String::new();
            afs.open_read("/dir/file.txt").unwrap().read_to_string(&mut s).unwrap();
            assert_eq!(s, "hello tar");
        }
        assert!(clean("../evil").is_none());
    }

    #[cfg(feature = "rar")]
    #[test]
    fn rar_files() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        let tmp = tempfile::tempdir().unwrap();

        // Plain listing, and a volume set with missing later parts (shows what is present).
        let afs = ArchiveFs::open(&data.join("unicode.rar"), tmp.path(), None).unwrap();
        assert!(!afs.list("/").unwrap().is_empty());
        let afs = ArchiveFs::open(&data.join("archive.part1.rar"), &tmp.path().join("c0"), None).unwrap();
        assert!(!afs.list("/").unwrap().is_empty());

        // Encrypted data, plain headers: list without password, read with it.
        let afs = ArchiveFs::open(&data.join("crypted.rar"), &tmp.path().join("c1"), None).unwrap();
        assert!(afs.is_encrypted());
        let file = afs.list("/").unwrap().into_iter().find(|e| !e.is_dir()).unwrap();
        let path = format!("/{}", file.name);
        assert!(afs.open_read(&path).err().is_some_and(|e| is_password_error(&e)));
        afs.set_password(Some("unrar".into()));
        let mut b = Vec::new();
        afs.open_read(&path).unwrap().read_to_end(&mut b).unwrap();
        assert!(!b.is_empty());

        // Encrypted headers: listing itself needs the password.
        let err = ArchiveFs::open(&data.join("comment-hpw-password.rar"), tmp.path(), None).err().unwrap();
        assert!(is_password_error(&err), "{err}");
        let afs = ArchiveFs::open(&data.join("comment-hpw-password.rar"), &tmp.path().join("c2"), Some("password".into())).unwrap();
        assert!(!afs.list("/").unwrap().is_empty());

        // Full extraction with a password.
        let (_t, m) = setup();
        let out = tmp.path().join("out");
        let dest = VPath::local(out.to_str().unwrap());
        let arc = data.join("crypted.rar");
        let s = wait(&m.spawn(JobKind::Extract, None, move |ctx| extract(ctx, &arc, &dest, Some("unrar"))));
        assert_eq!(s.phase, Phase::Done, "{s:?}");
        assert!(fs::read_dir(&out).unwrap().count() > 0);
    }
}
