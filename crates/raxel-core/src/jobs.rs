// SPDX-License-Identifier: GPL-3.0-or-later

//! Long-running file operations executed on worker threads with progress,
//! cancellation and interactive name-conflict resolution.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, Sender, bounded};
use raxel_vfs::{EntryKind, Registry, VPath, Vfs, split_ext};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Overwrite,
    Skip,
    /// Keep both: the new item gets a free name like `name (1).ext`.
    KeepBoth,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Preparing,
    Running,
    Done,
    Cancelled,
    Failed(String),
}

impl Phase {
    pub fn finished(&self) -> bool {
        matches!(self, Phase::Done | Phase::Cancelled | Phase::Failed(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    Delete,
    Compress,
    Extract,
    Other,
}

#[derive(Clone, Debug)]
pub struct JobStatus {
    pub kind: JobKind,
    pub phase: Phase,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub total_items: u64,
    pub done_items: u64,
    pub current: String,
    /// Name of the item waiting for a conflict decision.
    pub conflict: Option<String>,
    pub errors: Vec<String>,
    /// Destination paths of everything written (for media scanning, "go to destination").
    pub created: Vec<VPath>,
    /// Destination directory, if the job has one.
    pub dest: Option<VPath>,
}

impl JobStatus {
    fn new(kind: JobKind, dest: Option<VPath>) -> Self {
        Self {
            kind,
            phase: Phase::Preparing,
            total_bytes: 0,
            done_bytes: 0,
            total_items: 0,
            done_items: 0,
            current: String::new(),
            conflict: None,
            errors: Vec::new(),
            created: Vec::new(),
            dest,
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.total_bytes > 0 {
            self.done_bytes as f32 / self.total_bytes as f32
        } else if self.total_items > 0 {
            self.done_items as f32 / self.total_items as f32
        } else {
            0.0
        }
    }
}

/// Handle the UI keeps for a running job.
#[derive(Clone)]
pub struct Job {
    pub id: u64,
    status: Arc<Mutex<JobStatus>>,
    cancel: Arc<AtomicBool>,
    reply: Sender<(ConflictChoice, bool)>,
}

impl Job {
    pub fn status(&self) -> JobStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        // Unblock a pending conflict question.
        let _ = self.reply.try_send((ConflictChoice::Cancel, true));
    }

    /// Answers the pending conflict question; `all` applies it to further conflicts.
    pub fn resolve(&self, choice: ConflictChoice, all: bool) {
        let _ = self.reply.try_send((choice, all));
    }
}

pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Context passed to job bodies.
pub struct JobCtx {
    pub registry: Arc<Registry>,
    status: Arc<Mutex<JobStatus>>,
    cancel: Arc<AtomicBool>,
    replies: Receiver<(ConflictChoice, bool)>,
    sticky: Mutex<Option<ConflictChoice>>,
    notify: Notify,
    last_notify: AtomicU64,
}

fn cancelled_err() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

impl JobCtx {
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> io::Result<()> {
        if self.is_cancelled() { Err(cancelled_err()) } else { Ok(()) }
    }

    pub fn update(&self, f: impl FnOnce(&mut JobStatus)) {
        f(&mut self.status.lock().unwrap());
        // Throttle UI wakeups to ~30 per second.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let last = self.last_notify.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 33 {
            self.last_notify.store(now, Ordering::Relaxed);
            (self.notify)();
        }
    }

    fn force_notify(&self) {
        (self.notify)();
    }

    pub fn add_progress(&self, bytes: u64) {
        self.update(|s| s.done_bytes += bytes);
    }

    pub fn item_done(&self) {
        self.update(|s| s.done_items += 1);
    }

    pub fn error(&self, msg: String) {
        log::warn!("job error: {msg}");
        self.update(|s| s.errors.push(msg));
    }

    pub fn created(&self, p: VPath) {
        self.status.lock().unwrap().created.push(p);
    }

    /// Asks the user what to do about an existing destination item.
    pub fn ask_conflict(&self, name: &str) -> ConflictChoice {
        if let Some(c) = *self.sticky.lock().unwrap() {
            return c;
        }
        self.status.lock().unwrap().conflict = Some(name.to_owned());
        self.force_notify();
        let (choice, all) = self.replies.recv().unwrap_or((ConflictChoice::Cancel, true));
        self.status.lock().unwrap().conflict = None;
        if all {
            *self.sticky.lock().unwrap() = Some(choice);
        }
        if choice == ConflictChoice::Cancel {
            self.cancel.store(true, Ordering::Relaxed);
        }
        choice
    }

    /// Streams `reader` into `writer`, reporting progress and honouring cancellation.
    pub fn pump(&self, reader: &mut dyn Read, writer: &mut dyn Write) -> io::Result<u64> {
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            self.check()?;
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            writer.write_all(&buf[..n])?;
            total += n as u64;
            self.add_progress(n as u64);
        }
        writer.flush()?;
        Ok(total)
    }
}

pub struct JobManager {
    registry: Arc<Registry>,
    jobs: Mutex<Vec<Job>>,
    next_id: AtomicU64,
    notify: Notify,
}

impl JobManager {
    pub fn new(registry: Arc<Registry>, notify: Notify) -> Self {
        Self { registry, jobs: Mutex::new(Vec::new()), next_id: AtomicU64::new(1), notify }
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.jobs.lock().unwrap().clone()
    }

    pub fn remove(&self, id: u64) {
        self.jobs.lock().unwrap().retain(|j| j.id != id);
    }

    /// Runs `body` on a worker thread.
    pub fn spawn(
        &self,
        kind: JobKind,
        dest: Option<VPath>,
        body: impl FnOnce(&JobCtx) -> io::Result<()> + Send + 'static,
    ) -> Job {
        let (tx, rx) = bounded(1);
        let job = Job {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            status: Arc::new(Mutex::new(JobStatus::new(kind, dest))),
            cancel: Arc::new(AtomicBool::new(false)),
            reply: tx,
        };
        let ctx = JobCtx {
            registry: self.registry.clone(),
            status: job.status.clone(),
            cancel: job.cancel.clone(),
            replies: rx,
            sticky: Mutex::new(None),
            notify: self.notify.clone(),
            last_notify: AtomicU64::new(0),
        };
        self.jobs.lock().unwrap().push(job.clone());
        std::thread::Builder::new()
            .name(format!("job-{}", job.id))
            .spawn(move || {
                let res = body(&ctx);
                let phase = match res {
                    Ok(()) if ctx.is_cancelled() => Phase::Cancelled,
                    Ok(()) => Phase::Done,
                    Err(_) if ctx.is_cancelled() => Phase::Cancelled,
                    Err(e) => Phase::Failed(e.to_string()),
                };
                ctx.status.lock().unwrap().phase = phase;
                ctx.force_notify();
            })
            .expect("spawn job thread");
        job
    }

    pub fn copy(&self, sources: Vec<VPath>, dest_dir: VPath) -> Job {
        self.spawn(JobKind::Copy, Some(dest_dir.clone()), move |ctx| transfer(ctx, &sources, &dest_dir, false))
    }

    pub fn move_to(&self, sources: Vec<VPath>, dest_dir: VPath) -> Job {
        self.spawn(JobKind::Move, Some(dest_dir.clone()), move |ctx| transfer(ctx, &sources, &dest_dir, true))
    }

    pub fn delete(&self, targets: Vec<VPath>) -> Job {
        self.spawn(JobKind::Delete, None, move |ctx| delete_all(ctx, &targets))
    }
}

// ---- Tree walking -------------------------------------------------------------

/// Total bytes and item count below `path` (including itself).
pub fn measure(ctx: &JobCtx, fs: &dyn Vfs, path: &str) -> io::Result<(u64, u64)> {
    ctx.check()?;
    let e = fs.stat(path)?;
    if e.kind != EntryKind::Dir || e.symlink {
        return Ok((e.size, 1));
    }
    let mut bytes = 0;
    let mut items = 1;
    for child in fs.list(path)? {
        let (b, n) = measure(ctx, fs, &raxel_vfs::join(path, &child.name))?;
        bytes += b;
        items += n;
    }
    Ok((bytes, items))
}

/// Returns a free name in `dir` based on `name`: `a.txt` → `a (1).txt`.
pub fn free_name(fs: &dyn Vfs, dir: &str, name: &str) -> String {
    let (stem, ext) = split_ext(name);
    for i in 1.. {
        let candidate = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        if !fs.exists(&raxel_vfs::join(dir, &candidate)) {
            return candidate;
        }
    }
    unreachable!()
}

fn is_inside(child: &VPath, parent: &VPath) -> bool {
    child.fs == parent.fs
        && (child.path == parent.path || child.path.starts_with(&format!("{}/", parent.path.trim_end_matches('/'))))
}

fn transfer(ctx: &JobCtx, sources: &[VPath], dest_dir: &VPath, is_move: bool) -> io::Result<()> {
    let dst_fs = ctx.registry.get(&dest_dir.fs)?;

    // Fast path for moves inside one file system: plain renames, no measuring.
    let mut remaining = Vec::new();
    for src in sources {
        if is_inside(dest_dir, src) {
            ctx.error(format!("{}: cannot copy a folder into itself", src.name()));
            continue;
        }
        if is_move && src.fs == dest_dir.fs {
            if src.parent().as_ref() == Some(dest_dir) {
                continue; // already there
            }
            let target = raxel_vfs::join(&dest_dir.path, src.name());
            if !dst_fs.exists(&target) {
                match dst_fs.rename(&src.path, &target) {
                    Ok(()) => {
                        ctx.created(VPath::new(dest_dir.fs.clone(), target));
                        continue;
                    }
                    Err(e) => log::info!("rename failed, falling back to copy: {e}"),
                }
            }
        }
        remaining.push(src.clone());
    }

    ctx.update(|s| s.phase = Phase::Preparing);
    let (mut total_b, mut total_n) = (0, 0);
    for src in &remaining {
        let fs = ctx.registry.get(&src.fs)?;
        match measure(ctx, &*fs, &src.path) {
            Ok((b, n)) => {
                total_b += b;
                total_n += n;
            }
            Err(e) if ctx.is_cancelled() => return Err(e),
            Err(e) => ctx.error(format!("{}: {e}", src.name())),
        }
    }
    ctx.update(|s| {
        s.total_bytes = total_b;
        s.total_items = total_n;
        s.phase = Phase::Running;
    });

    for src in &remaining {
        ctx.check()?;
        let src_fs = ctx.registry.get(&src.fs)?;
        match copy_item(ctx, &*src_fs, &src.path, &*dst_fs, &dest_dir.path, src.name(), is_move) {
            Ok(Some(p)) => ctx.created(VPath::new(dest_dir.fs.clone(), p)),
            Ok(None) => {}
            Err(e) if ctx.is_cancelled() => return Err(e),
            Err(e) => ctx.error(format!("{}: {e}", src.name())),
        }
    }
    Ok(())
}

/// Copies one item (recursively). Returns the destination path, or `None` if skipped.
fn copy_item(
    ctx: &JobCtx,
    src_fs: &dyn Vfs,
    src: &str,
    dst_fs: &dyn Vfs,
    dst_dir: &str,
    name: &str,
    is_move: bool,
) -> io::Result<Option<String>> {
    ctx.check()?;
    let meta = src_fs.stat(src)?;
    let mut target_name = name.to_owned();
    let mut target = raxel_vfs::join(dst_dir, &target_name);
    ctx.update(|s| s.current = name.to_owned());

    let existing = dst_fs.stat(&target).ok();
    let merge_dirs = meta.is_dir() && existing.as_ref().is_some_and(|e| e.is_dir());
    if let Some(existing) = existing.filter(|_| !merge_dirs) {
        match ctx.ask_conflict(name) {
            ConflictChoice::Skip => {
                ctx.update(|s| {
                    s.done_items += 1;
                    s.done_bytes += meta.size;
                });
                return Ok(None);
            }
            ConflictChoice::Cancel => return Err(cancelled_err()),
            ConflictChoice::KeepBoth => {
                target_name = free_name(dst_fs, dst_dir, name);
                target = raxel_vfs::join(dst_dir, &target_name);
            }
            ConflictChoice::Overwrite => {
                if existing.is_dir() {
                    remove_tree(ctx, dst_fs, &target)?;
                } else {
                    dst_fs.remove_file(&target)?;
                }
            }
        }
    }

    if meta.is_dir() && !meta.symlink {
        if !merge_dirs {
            dst_fs.mkdir(&target)?;
        }
        ctx.item_done();
        let mut all_ok = true;
        for child in src_fs.list(src)? {
            let child_src = raxel_vfs::join(src, &child.name);
            if let Err(e) = copy_item(ctx, src_fs, &child_src, dst_fs, &target, &child.name, is_move) {
                if ctx.is_cancelled() {
                    return Err(e);
                }
                all_ok = false;
                ctx.error(format!("{}: {e}", child.name));
            }
        }
        if let Some(t) = meta.mtime {
            let _ = dst_fs.set_mtime(&target, t);
        }
        if is_move && all_ok {
            src_fs.remove_dir(src)?;
        }
    } else if try_fast_copy(src_fs, src, dst_fs, &target) {
        ctx.update(|s| s.done_bytes += meta.size);
    } else {
        let mut reader = src_fs.open_read(src)?;
        let mut writer = dst_fs.create(&target)?;
        if let Err(e) = ctx.pump(&mut reader, &mut writer) {
            drop(writer);
            let _ = dst_fs.remove_file(&target);
            return Err(e);
        }
        drop(writer);
        // Keep the original modification date so sorting by date survives copies.
        if let Some(t) = meta.mtime {
            let _ = dst_fs.set_mtime(&target, t);
        }
        ctx.item_done();
        if is_move {
            src_fs.remove_file(src)?;
        }
    }
    Ok(Some(target))
}

/// Lets a shell-backed fs copy on the device (`cp`) instead of streaming the
/// bytes through the app. Falls back to a normal copy on any failure.
fn try_fast_copy(src_fs: &dyn Vfs, src: &str, dst_fs: &dyn Vfs, dst: &str) -> bool {
    let local = raxel_vfs::LocalFs::ID;
    let (s, d) = (src_fs.id(), dst_fs.id());
    let fs = if s == d {
        src_fs
    } else if &*s == local {
        dst_fs
    } else if &*d == local {
        src_fs
    } else {
        return false;
    };
    match fs.fast_copy(src, dst) {
        Ok(done) => done,
        Err(e) => {
            log::debug!("fast copy {src} -> {dst}: {e}");
            let _ = dst_fs.remove_file(dst);
            false
        }
    }
}

fn remove_tree(ctx: &JobCtx, fs: &dyn Vfs, path: &str) -> io::Result<()> {
    ctx.check()?;
    let e = fs.stat(path)?;
    if e.is_dir() && !e.symlink {
        for child in fs.list(path)? {
            remove_tree(ctx, fs, &raxel_vfs::join(path, &child.name))?;
        }
        fs.remove_dir(path)?;
    } else {
        fs.remove_file(path)?;
    }
    ctx.update(|s| {
        s.done_items += 1;
        s.current = e.name.clone();
    });
    Ok(())
}

fn delete_all(ctx: &JobCtx, targets: &[VPath]) -> io::Result<()> {
    let mut total = 0;
    for t in targets {
        let fs = ctx.registry.get(&t.fs)?;
        total += measure(ctx, &*fs, &t.path).map(|(_, n)| n).unwrap_or(1);
    }
    ctx.update(|s| {
        s.total_items = total;
        s.phase = Phase::Running;
    });
    for t in targets {
        let fs = ctx.registry.get(&t.fs)?;
        if let Err(e) = remove_tree(ctx, &*fs, &t.path) {
            if ctx.is_cancelled() {
                return Err(e);
            }
            ctx.error(format!("{}: {e}", t.name()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    fn wait(job: &Job) -> JobStatus {
        for _ in 0..500 {
            let s = job.status();
            if s.phase.finished() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("job timed out");
    }

    fn manager() -> JobManager {
        JobManager::new(Arc::new(Registry::with_local()), Arc::new(|| {}))
    }

    fn p(path: &std::path::Path) -> VPath {
        VPath::local(path.to_str().unwrap())
    }

    #[test]
    fn copy_move_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("sub/x.txt"), b"hello").unwrap();
        fs::write(a.join("y.bin"), vec![7u8; 600_000]).unwrap();
        let old = filetime::FileTime::from_unix_time(1_000_000_000, 0);
        filetime::set_file_mtime(a.join("y.bin"), old).unwrap();

        let m = manager();
        let s = wait(&m.copy(vec![p(&a)], p(&b)));
        assert_eq!(s.phase, Phase::Done, "{:?}", s.errors);
        assert_eq!(fs::read(b.join("a/sub/x.txt")).unwrap(), b"hello");
        assert_eq!(s.done_bytes, 600_005);
        let mt = filetime::FileTime::from_last_modification_time(&fs::metadata(b.join("a/y.bin")).unwrap());
        assert_eq!(mt.unix_seconds(), 1_000_000_000);

        // Copy again: conflict on the directory merges, the file conflicts.
        let job = m.copy(vec![p(&a.join("y.bin"))], p(&b.join("a")));
        for _ in 0..500 {
            if job.status().conflict.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        job.resolve(ConflictChoice::KeepBoth, false);
        assert_eq!(wait(&job).phase, Phase::Done);
        assert!(b.join("a/y (1).bin").exists());

        // Copy into itself is refused.
        let s = wait(&m.copy(vec![p(&a)], p(&a.join("sub"))));
        assert_eq!(s.errors.len(), 1);

        let s = wait(&m.move_to(vec![p(&b.join("a/sub"))], p(&b)));
        assert_eq!(s.phase, Phase::Done);
        assert!(b.join("sub/x.txt").exists());
        assert!(!b.join("a/sub").exists());

        let s = wait(&m.delete(vec![p(&b.join("a"))]));
        assert_eq!(s.phase, Phase::Done);
        assert!(!b.join("a").exists());
    }

    #[test]
    fn cancel_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("f"), b"1").unwrap();
        fs::create_dir(tmp.path().join("d")).unwrap();
        fs::write(tmp.path().join("d/f"), b"2").unwrap();
        let m = manager();
        let job = m.copy(vec![p(&tmp.path().join("f"))], p(&tmp.path().join("d")));
        for _ in 0..500 {
            if job.status().conflict.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        job.cancel();
        assert_eq!(wait(&job).phase, Phase::Cancelled);
        assert_eq!(fs::read(tmp.path().join("d/f")).unwrap(), b"2");
    }
}
