// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::Key;
use raxel_core::filetype::{self, FileKind};
use raxel_core::jobs::{Job, JobKind, JobManager, Phase};
use raxel_core::archive::ArchiveFs;
use raxel_core::index::MediaIndex;
use raxel_vfs::{Entry, Registry, Space, VPath};

use crate::i18n::{self, s};
use crate::platform::{self, Volume};
use crate::settings::{Settings, ThemeMode};
use crate::thumbs::Thumbs;
use crate::ui::albums::Albums;
use crate::ui::browser::{Browser, Item, Source};
use crate::ui::viewer::ImageViewer;
use crate::ui::dialogs::Dialog;
use crate::ui::theme::{self, Palette};
use crate::ui::{self, home, widgets};

/// Registry id of the file system that runs through the ADB shell user.
pub const ADB_FS: &str = "adb";

/// `/storage/emulated/<user>/Android/{data,obb}` and below (also via `/sdcard`).
pub fn is_protected_android_dir(path: &str) -> bool {
    let rest = if let Some(r) = path.strip_prefix("/sdcard/") {
        r
    } else if let Some(r) = path.strip_prefix("/storage/emulated/") {
        match r.split_once('/') {
            Some((user, r)) if user.chars().all(|c| c.is_ascii_digit()) => r,
            _ => return false,
        }
    } else {
        return false;
    };
    let rest = rest.trim_end_matches('/');
    ["Android/data", "Android/obb"].iter().any(|p| rest == *p || rest.starts_with(&format!("{p}/")))
}

/// Results delivered from background threads.
pub enum Msg {
    Listing { req: u64, result: io::Result<Vec<Item>>, space: Option<Space> },
    Batch { req: u64, items: Vec<Item>, done: bool },
    Index(Arc<MediaIndex>),
    /// An archive was opened, or failed (`true` = a password is needed / was wrong).
    Archive { path: String, res: Result<Arc<ArchiveFs>, (String, bool)> },
    /// A file inside an encrypted archive needs a password.
    NeedPassword(VPath),
    Toast(String),
    /// Cloud sign-in finished.
    CloudAdded(Result<raxel_net::cloud::CloudAccount, String>),
    /// A cloud token was refreshed; persist it.
    CloudTokens(raxel_net::cloud::CloudAccount),
    /// Result of probing `su`; `true` in the second field = asked by the user.
    RootChecked(bool, bool),
    /// Result of connecting to Wireless debugging; `true` in the second field = asked by the user.
    AdbChecked(bool, bool),
    /// A file from a non-local source was materialized; open it.
    /// A file from an archive or a server was copied locally; open it like a local file.
    OpenLocal { path: String },
    /// A remote connection attempt finished.
    Mounted(raxel_net::Remote, Result<Arc<dyn raxel_vfs::Vfs>, String>),
    VolumeSpace { path: String, space: Space },
    DirSize { req: u64, bytes: u64, files: u64, dirs: u64 },
}

pub enum Page {
    Home,
    Browser(Box<Browser>),
    Albums(Albums),
    Image(Box<ImageViewer>),
    Settings,
    Analyzer,
    Apps(Box<crate::ui::apps::Apps>),
    Audio(crate::ui::audio::AudioPage),
    Video(Box<crate::ui::video::VideoPage>),
    Remotes(crate::ui::remote::RemotesPage),
    PcAccess(crate::ui::pc_access::PcAccessPage),
    Cloud(crate::ui::cloud::CloudPage),
    Pdf(Box<crate::ui::pdf::PdfPage>),
    Text(Box<crate::ui::text::TextPage>),
}

/// Navigation requests collected while drawing and applied afterwards.
pub enum Nav {
    Push(Page),
    Pop,
    /// Opens a directory: in the current browser if there is one, else in a new page.
    OpenDir(VPath),
    /// Opens a category list, album or search in a new browser page.
    Open(Source),
    Home,
}

#[derive(Clone)]
pub struct Clipboard {
    pub items: Vec<VPath>,
    pub cut: bool,
    pub source: VPath,
}

/// Remembered after a paste for "copy again" / "back to source".
#[derive(Clone)]
pub struct LastPaste {
    pub clip: Clipboard,
}

#[derive(Clone)]
pub enum SnackAction {
    CopyAgain,
    GoTo(VPath),
}

pub struct Snack {
    pub text: String,
    pub until: f64,
    pub actions: Vec<(String, SnackAction)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    HomeOverflow,
    BrowserOverflow,
    SelectionMore,
}

/// An extraction that still needs a destination.
#[derive(Clone)]
pub struct ExtractRequest {
    pub archive: VPath,
    pub password: String,
}

/// Follow-up work once a job finishes.
struct Watched {
    job: Job,
    refresh: Vec<VPath>,
    paste: Option<LastPaste>,
    /// Archive to ask a password for again if extraction fails with a password error.
    extract: Option<VPath>,
}

/// Everything except the page stack; screens get `&mut Core`.
pub struct Core {
    pub p: Palette,
    pub ctx: egui::Context,
    pub registry: Arc<Registry>,
    pub jobs: Arc<JobManager>,
    pub settings: Settings,
    pub tx: Sender<Msg>,
    pub dialog: Option<Dialog>,
    pub menu: Option<Menu>,
    pub drawer_open: bool,
    pub clipboard: Option<Clipboard>,
    pub last_paste: Option<LastPaste>,
    pub snack: Option<Snack>,
    pub volumes: Vec<Volume>,
    pub volume_space: HashMap<String, Space>,
    pub has_access: bool,
    /// Number of pages on the stack (1 = home); screens show "back" instead of the drawer button when > 1.
    pub depth: usize,
    /// System bar insets in points (top, bottom).
    pub inset_top: f32,
    /// Screen size class for the current frame.
    pub layout: crate::ui::widgets::Layout,
    pub inset_bottom: f32,
    pub index: Option<Arc<MediaIndex>>,
    index_scanning: bool,
    index_dirty: bool,
    pub thumbs: Thumbs,
    /// Mounted archives by file-system id (to set passwords later).
    pub archives: HashMap<String, Arc<ArchiveFs>>,
    /// Extraction waiting for the user to pick a destination folder.
    pub pick_extract: Option<ExtractRequest>,
    pub remotes: Vec<raxel_net::Remote>,
    pub clouds: crate::ui::cloud::CloudStore,
    pub pending_auth: Option<raxel_net::cloud::PendingAuth>,
    pub ftp_server: Option<raxel_ftpd::FtpServer>,
    /// Text of the keep-alive notification currently shown, if any.
    keep_alive: Option<String>,
    /// Name of the connection being established.
    pub connecting: Option<String>,
    pub player: Option<Arc<raxel_media::Player>>,
    /// Waiting for Wireless debugging pairing to finish.
    pub adb_pairing: bool,
    /// egui's GL context (for the video texture).
    pub gl: Option<Arc<eframe::glow::Context>>,
    /// Incremented whenever a job finishes; views use it to notice file changes.
    pub fs_generation: u64,
    pub nav: Vec<Nav>,
    next_req: u64,
    watched: Vec<Watched>,
    back_armed_at: Option<f64>,
}

impl Core {
    pub fn next_req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    pub fn send(tx: &Sender<Msg>, ctx: &egui::Context, msg: Msg) {
        let _ = tx.send(msg);
        ctx.request_repaint();
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        let now = self.ctx.input(|i| i.time);
        self.snack = Some(Snack { text: text.into(), until: now + 3.0, actions: Vec::new() });
    }

    pub fn save_settings(&self) {
        self.settings.save();
    }

    pub fn refresh_volumes(&mut self) {
        self.volumes = platform::storage_volumes();
        for v in self.volumes.clone() {
            let tx = self.tx.clone();
            let ctx = self.ctx.clone();
            let reg = self.registry.clone();
            std::thread::spawn(move || {
                if let Some(space) = reg.get(raxel_vfs::LocalFs::ID).ok().and_then(|fs| fs.space(&v.path)) {
                    Core::send(&tx, &ctx, Msg::VolumeSpace { path: v.path, space });
                }
            });
        }
    }

    pub fn volume_label(&self, v: &Volume) -> String {
        if v.primary {
            s().main_storage.to_owned()
        } else if v.usb {
            if v.label.is_empty() { s().usb.to_owned() } else { v.label.clone() }
        } else if v.label.is_empty() {
            s().sd_card.to_owned()
        } else {
            v.label.clone()
        }
    }

    /// Volume that contains `path`.
    pub fn volume_of(&self, path: &str) -> Option<&Volume> {
        self.volumes
            .iter()
            .filter(|v| path == v.path || path.starts_with(&format!("{}/", v.path)))
            .max_by_key(|v| v.path.len())
    }

    pub fn primary_volume(&self) -> String {
        self.volumes
            .iter()
            .find(|v| v.primary)
            .or(self.volumes.first())
            .map(|v| v.path.clone())
            .unwrap_or_else(|| "/storage/emulated/0".into())
    }

    // ---- Opening ----------------------------------------------------------

    /// Scans the volumes in the background unless an up-to-date index exists.
    pub fn ensure_index(&mut self) {
        if self.index_scanning || (self.index.is_some() && !self.index_dirty) {
            return;
        }
        self.index_scanning = true;
        self.index_dirty = false;
        let roots: Vec<String> = self.volumes.iter().map(|v| v.path.clone()).collect();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::Builder::new()
            .name("indexer".into())
            .spawn(move || {
                let t = std::time::Instant::now();
                let idx = MediaIndex::scan(&roots, &std::sync::atomic::AtomicBool::new(false));
                log::info!("indexed {} files in {:?}", idx.files.len(), t.elapsed());
                Core::send(&tx, &ctx, Msg::Index(Arc::new(idx)));
            })
            .expect("spawn indexer");
    }

    /// Marks the index stale after file changes; it is rebuilt in the background.
    pub fn invalidate_index(&mut self) {
        self.index_dirty = true;
        if self.index.is_some() {
            self.ensure_index();
        }
    }

    /// Opens a file or folder. `siblings` are files of the same kind (viewer / playlist order).
    pub fn open_entry(&mut self, dir: &VPath, e: &Entry, siblings: Vec<VPath>) {
        let path = dir.join(&e.name);
        if e.is_dir() {
            self.nav.push(Nav::OpenDir(path));
            return;
        }
        let kind = filetype::kind_of(&e.name, false);
        if &*path.fs != raxel_vfs::LocalFs::ID {
            self.materialize_and_open(path);
            return;
        }
        if kind == FileKind::Image && &*path.fs == raxel_vfs::LocalFs::ID {
            let start = siblings.iter().position(|p| *p == path).unwrap_or(0);
            let list = if siblings.is_empty() { vec![path] } else { siblings };
            self.nav.push(Nav::Push(Page::Image(Box::new(ImageViewer::new(list, start)))));
            return;
        }
        if kind == FileKind::Video && &*path.fs == raxel_vfs::LocalFs::ID && cfg!(target_os = "android") {
            if let Some(p) = &self.player {
                p.pause();
            }
            self.nav.push(Nav::Push(Page::Video(Box::new(crate::ui::video::VideoPage::new(path)))));
            return;
        }
        if kind == FileKind::Audio && &*path.fs == raxel_vfs::LocalFs::ID {
            let start = siblings.iter().position(|p| *p == path).unwrap_or(0);
            let list = if siblings.is_empty() { vec![path] } else { siblings };
            crate::ui::audio::play(self, list, start);
            return;
        }
        let is_local = &*path.fs == raxel_vfs::LocalFs::ID;
        if kind == FileKind::Apk && is_local {
            platform::install_apk(&path.path);
            return;
        }
        if is_local && raxel_core::archive::detect(&e.name).is_some() {
            self.open_archive(&path.path, None);
            return;
        }
        if kind == FileKind::Pdf && filetype::extension(&e.name).as_deref() == Some("pdf") && cfg!(target_os = "android") {
            self.nav.push(Nav::Push(Page::Pdf(Box::new(crate::ui::pdf::PdfPage::new(path, &self.ctx)))));
            return;
        }
        if matches!(kind, FileKind::Text | FileKind::Code) {
            let page = crate::ui::text::TextPage::new(path, self);
            self.nav.push(Nav::Push(Page::Text(Box::new(page))));
            return;
        }
        let ext = filetype::extension(&e.name).unwrap_or_default();
        let mut mime = platform::mime_type(&ext);
        if mime == "application/octet-stream" && matches!(kind, FileKind::Code | FileKind::Text) {
            mime = "text/plain".into();
        }
        if !platform::open_file(&path.path, &mime, false) {
            self.toast(s().no_app_to_open);
        }
    }

    /// Copies a file from an archive or server to local storage, then opens it.
    pub fn materialize_and_open(&mut self, path: VPath) {
        let reg = self.registry.clone();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let cache = platform::data_dir().join("cache").join("remote");
        self.toast(s().downloading);
        std::thread::spawn(move || {
            let res = (|| -> std::io::Result<String> {
                let fs = reg.get(&path.fs)?;
                if let Some(local) = fs.local_path(&path.path) {
                    return Ok(local.to_string_lossy().into_owned());
                }
                let dir = cache.join(path.fs.replace([':', '/'], "_"));
                std::fs::create_dir_all(&dir)?;
                let target = dir.join(path.name());
                let mut r = fs.open_read(&path.path)?;
                let mut w = std::fs::File::create(&target)?;
                std::io::copy(&mut r, &mut w)?;
                Ok(target.to_string_lossy().into_owned())
            })();
            match res {
                Ok(local) => Core::send(&tx, &ctx, Msg::OpenLocal { path: local }),
                Err(e) if raxel_core::archive::is_password_error(&e) => Core::send(&tx, &ctx, Msg::NeedPassword(path)),
                Err(e) => Core::send(&tx, &ctx, Msg::Toast(format!("{}: {e}", s().failed))),
            }
        });
    }

    /// Mounts an archive in the background and opens it as a folder.
    pub fn open_archive(&mut self, archive: &str, password: Option<String>) {
        let id = ArchiveFs::id_for(archive);
        if self.registry.get(&id).is_ok() {
            self.nav.push(Nav::Open(Source::Dir { dir: VPath::new(id, "/"), only: None }));
            return;
        }
        let path = std::path::PathBuf::from(archive);
        let cache = platform::data_dir().join("cache").join("archives");
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let p = archive.to_owned();
        std::thread::spawn(move || {
            let res = ArchiveFs::open(&path, &cache, password)
                .map(Arc::new)
                .map_err(|e| (e.to_string(), raxel_core::archive::is_password_error(&e)));
            Core::send(&tx, &ctx, Msg::Archive { path: p, res });
        });
    }

    pub fn extract(&mut self, archive: VPath, dest: VPath, password: String) {
        let refresh = vec![dest.clone(), archive.parent().unwrap_or_else(|| dest.clone())];
        let arc = archive.clone();
        let job = self.jobs.spawn(JobKind::Extract, Some(dest.clone()), move |ctx| {
            let pw = (!password.is_empty()).then_some(password.as_str());
            raxel_core::archive::extract(ctx, std::path::Path::new(&arc.path), &dest, pw)
        });
        self.watch(job, refresh, None);
        if let Some(w) = self.watched.last_mut() {
            w.extract = Some(archive);
        }
    }

    pub fn compress(&mut self, sources: Vec<VPath>, dest: VPath, opts: raxel_core::archive::ZipOptions) {
        let refresh: Vec<VPath> = dest.parent().into_iter().collect();
        let job = self.jobs.spawn(JobKind::Compress, dest.parent(), move |ctx| {
            raxel_core::archive::compress(ctx, &sources, std::path::Path::new(&dest.path), &opts)
        });
        self.watch(job, refresh, None);
    }

    /// Probes `su` in the background (the root manager may show a prompt).
    pub fn check_root(&mut self, interactive: bool) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let ok = raxel_vfs::RootFs::su().available();
            Core::send(&tx, &ctx, Msg::RootChecked(ok, interactive));
        });
    }

    /// Connects to Wireless debugging in the background and mounts the ADB shell file system.
    pub fn check_adb(&mut self, interactive: bool) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let ok = platform::adb_connect();
            Core::send(&tx, &ctx, Msg::AdbChecked(ok, interactive));
        });
    }

    /// Starts pairing with Wireless debugging; [`Core::poll_adb_pairing`] finishes it.
    pub fn start_adb_pairing(&mut self) {
        platform::adb_start_pairing();
        self.adb_pairing = true;
        self.toast(s().adb_pairing);
    }

    /// Mounts the ADB file system once pairing (driven by the notification) succeeds.
    fn poll_adb_pairing(&mut self) {
        if !self.adb_pairing {
            return;
        }
        if platform::adb_pairing_state() != 0 {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
            return;
        }
        if platform::adb_connected() {
            self.adb_pairing = false;
            self.mount_adb();
            self.toast(s().adb_connected);
        } else if !platform::adb_last_error().is_empty() {
            self.adb_pairing = false;
            self.toast(format!("{}: {}", s().failed, platform::adb_last_error()));
        } else {
            // Still waiting for the user to type the code in the notification.
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn mount_adb(&mut self) {
        #[cfg(target_os = "android")]
        self.registry.mount(Arc::new(raxel_vfs::RootFs::with_backend(ADB_FS, Box::new(platform::AdbShell))));
        if !self.settings.adb {
            self.settings.adb = true;
            self.save_settings();
        }
    }

    pub fn forget_adb(&mut self) {
        self.registry.unmount(ADB_FS);
        platform::adb_disconnect();
        self.settings.adb = false;
        self.save_settings();
    }

    /// Android/data and Android/obb go through the ADB shell (apps cannot read them on Android 11+);
    /// everything else stays on the local file system.
    pub fn route_dir(&mut self, dir: VPath) -> VPath {
        let protected = is_protected_android_dir(&dir.path);
        if &*dir.fs == raxel_vfs::LocalFs::ID && protected {
            if self.registry.get(ADB_FS).is_ok() {
                return VPath::new(ADB_FS, dir.path);
            }
            if self.registry.get(raxel_vfs::RootFs::ID).is_err() && std::fs::read_dir(&dir.path).is_err() {
                self.toast(s().adb_needed);
            }
        } else if &*dir.fs == ADB_FS && !protected {
            return VPath::local(dir.path);
        }
        dir
    }

    /// Runs a shell command as root (requires root mode).
    pub fn root_shell(&mut self, script: String) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let ok = std::process::Command::new("su").arg("-c").arg(&script).status().is_ok_and(|s| s.success());
            Core::send(&tx, &ctx, Msg::Toast(if ok { s().done.to_owned() } else { s().failed.to_owned() }));
        });
    }

    pub fn open_with(&mut self, path: &VPath) {
        if let Some(local) = self.registry.get(&path.fs).ok().and_then(|fs| fs.local_path(&path.path)) {
            let ext = filetype::extension(path.name()).unwrap_or_default();
            let mime = platform::mime_type(&ext);
            if !platform::open_file(&local.to_string_lossy(), &mime, true) {
                self.toast(s().no_app_to_open);
            }
        }
    }

    pub fn share(&mut self, paths: &[VPath]) {
        let locals: Vec<String> = paths
            .iter()
            .filter_map(|p| self.registry.get(&p.fs).ok()?.local_path(&p.path))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if locals.is_empty() {
            return;
        }
        let mimes: Vec<String> = locals
            .iter()
            .map(|p| platform::mime_type(&filetype::extension(p).unwrap_or_default()))
            .collect();
        let mime = if mimes.iter().all(|m| *m == mimes[0]) {
            mimes[0].clone()
        } else if mimes.iter().all(|m| m.split('/').next() == mimes[0].split('/').next()) {
            format!("{}/*", mimes[0].split('/').next().unwrap_or("*"))
        } else {
            "*/*".into()
        };
        platform::share_files(&locals, &mime);
    }

    // ---- Jobs -------------------------------------------------------------

    fn watch(&mut self, job: Job, refresh: Vec<VPath>, paste: Option<LastPaste>) {
        self.dialog = Some(Dialog::Job(job.id));
        self.watched.push(Watched { job, refresh, paste, extract: None });
    }

    /// Shows progress for an externally created job and refreshes `refresh` when it ends.
    pub fn watch_job(&mut self, job: Job, refresh: Vec<VPath>) {
        self.watch(job, refresh, None);
    }

    pub fn paste(&mut self, dest: VPath) {
        let Some(clip) = self.clipboard.take() else { return };
        let job = if clip.cut {
            self.jobs.move_to(clip.items.clone(), dest.clone())
        } else {
            self.jobs.copy(clip.items.clone(), dest.clone())
        };
        let refresh = vec![dest.clone(), clip.source.clone()];
        self.watch(job, refresh, Some(LastPaste { clip }));
    }

    pub fn delete(&mut self, targets: Vec<VPath>) {
        let refresh: Vec<VPath> = targets.iter().filter_map(|t| t.parent()).collect();
        let scan: Vec<VPath> = targets.clone();
        let job = self.jobs.delete(targets);
        self.watch(job, refresh, None);
        self.scan(&scan);
    }

    fn scan(&self, paths: &[VPath]) {
        let locals: Vec<String> = paths
            .iter()
            .filter(|p| &*p.fs == raxel_vfs::LocalFs::ID)
            .map(|p| p.path.clone())
            .collect();
        if !locals.is_empty() {
            platform::scan_files(&locals);
        }
    }

    pub fn job(&self, id: u64) -> Option<Job> {
        self.jobs.jobs().into_iter().find(|j| j.id == id)
    }

    pub fn job_title(kind: JobKind) -> &'static str {
        match kind {
            JobKind::Copy => s().copying,
            JobKind::Move => s().moving,
            JobKind::Delete => s().deleting,
            JobKind::Compress => s().compressing,
            JobKind::Extract => s().extracting,
            JobKind::Other => s().preparing,
        }
    }

    /// Runs follow-ups of finished jobs; returns directories to refresh.
    fn poll_jobs(&mut self) -> Vec<VPath> {
        let mut refresh = Vec::new();
        let mut i = 0;
        while i < self.watched.len() {
            let st = self.watched[i].job.status();
            if !st.phase.finished() {
                i += 1;
                continue;
            }
            let w = self.watched.remove(i);
            self.jobs.remove(w.job.id);
            if let (Phase::Failed(msg), Some(archive)) = (&st.phase, &w.extract) {
                if msg.contains("password") {
                    if matches!(self.dialog, Some(Dialog::Job(id)) if id == w.job.id) {
                        self.dialog = None;
                    }
                    let mut d = Dialog::extract(archive.clone());
                    if let Dialog::Extract { error, .. } = &mut d {
                        *error = Some(s().wrong_password.into());
                    }
                    self.dialog = Some(d);
                    continue;
                }
            }
            if matches!(self.dialog, Some(Dialog::Job(id)) if id == w.job.id) {
                self.dialog = None;
            }
            refresh.extend(w.refresh);
            self.scan(&st.created);
            self.invalidate_index();
            self.fs_generation += 1;
            let now = self.ctx.input(|i| i.time);
            let mut text = match &st.phase {
                Phase::Done => s().done.to_owned(),
                Phase::Cancelled => s().cancelled.to_owned(),
                Phase::Failed(e) => format!("{}: {e}", s().failed),
                _ => String::new(),
            };
            if !st.errors.is_empty() {
                text = format!("{} · {}: {}", text, s().errors, st.errors.len());
                log::warn!("job errors: {:?}", st.errors);
            }
            let mut actions = Vec::new();
            if let Some(lp) = w.paste {
                if st.phase == Phase::Done {
                    if !lp.clip.cut {
                        actions.push((s().copy_again.to_owned(), SnackAction::CopyAgain));
                    }
                    actions.push((s().go_to_source.to_owned(), SnackAction::GoTo(lp.clip.source.clone())));
                    self.last_paste = Some(lp);
                }
            }
            self.snack = Some(Snack { text, until: now + if actions.is_empty() { 3.0 } else { 6.0 }, actions });
        }
        refresh
    }

    pub fn run_snack_action(&mut self, a: SnackAction) {
        match a {
            SnackAction::CopyAgain => {
                if let Some(lp) = &self.last_paste {
                    self.clipboard = Some(lp.clip.clone());
                }
            }
            SnackAction::GoTo(dir) => self.nav.push(Nav::OpenDir(dir)),
        }
        self.snack = None;
    }

    /// Starts/stops the foreground service so background work survives app switches.
    fn update_keep_alive(&mut self) {
        // While a track is loaded the player itself keeps the media notification current.
        if self.player.as_ref().is_some_and(|p| p.state().track.is_some()) {
            self.keep_alive = Some("media".into());
            return;
        }
        let want = if let Some(srv) = &self.ftp_server {
            let ip = raxel_ftpd::local_ipv4().first().map(|i| i.to_string()).unwrap_or_default();
            Some((format!("{} ftp://{ip}:{}", s().pc_access, srv.config.port), true))
        } else if !self.watched.is_empty() {
            Some((s().bg_work.to_owned(), false))
        } else {
            None
        };
        let text = want.as_ref().map(|w| w.0.clone());
        if text == self.keep_alive {
            return;
        }
        match want {
            Some((t, wifi)) => platform::start_keep_alive(s().app_name, &t, wifi),
            None => platform::stop_keep_alive(),
        }
        self.keep_alive = text;
    }

    /// Small floating indicator for jobs running in the background.
    fn background_jobs_indicator(&mut self, ctx: &egui::Context) {
        let running: Vec<Job> = self.watched.iter().map(|w| w.job.clone()).collect();
        if running.is_empty() || matches!(self.dialog, Some(Dialog::Job(_))) {
            return;
        }
        let p = self.p;
        let content = ctx.content_rect();
        egui::Area::new(egui::Id::new("jobs-fab"))
            .fixed_pos(content.right_bottom() - egui::vec2(76.0, 140.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(60.0, 60.0), egui::Sense::click());
                ui.painter().circle_filled(rect.center(), 28.0, p.surface);
                let f = running[0].status().fraction();
                ui::icons::paint_ring(ui.painter(), rect.center(), 22.0, 4.0, f, p.divider, p.accent);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}%", (f * 100.0) as u32),
                    theme::medium(11.0),
                    p.text,
                );
                if resp.clicked() {
                    self.dialog = Some(Dialog::Job(running[0].id));
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            });
    }
}

pub struct RaxelApp {
    core: Core,
    pages: Vec<Page>,
    rx: Receiver<Msg>,
    insets: platform::Insets,
    insets_checked: f64,
    access_checked: f64,
    system_dark: bool,
}

impl RaxelApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        i18n::set_language(&platform::language());
        theme::install_fonts(&cc.egui_ctx);
        platform::set_egui_context(&cc.egui_ctx);
        let settings = Settings::load();
        let system_dark = cc.egui_ctx.system_theme() == Some(egui::Theme::Dark);
        let p = Self::palette_for(&settings, system_dark);
        theme::apply(&cc.egui_ctx, &p);
        platform::set_light_status_bar(false);

        let (tx, rx) = unbounded();
        let registry = Arc::new(Registry::with_local());
        let repaint_ctx = cc.egui_ctx.clone();
        let jobs = Arc::new(JobManager::new(registry.clone(), Arc::new(move || repaint_ctx.request_repaint())));
        let mut core = Core {
            p,
            ctx: cc.egui_ctx.clone(),
            registry,
            jobs,
            settings,
            tx,
            dialog: None,
            menu: None,
            drawer_open: false,
            clipboard: None,
            last_paste: None,
            snack: None,
            volumes: Vec::new(),
            volume_space: HashMap::new(),
            has_access: platform::has_all_files_access(),
            depth: 1,
            inset_top: 0.0,
            layout: Default::default(),
            inset_bottom: 0.0,
            index: None,
            index_scanning: false,
            index_dirty: false,
            thumbs: Thumbs::new(&cc.egui_ctx),
            archives: HashMap::new(),
            pick_extract: None,
            remotes: crate::ui::remote::load(),
            clouds: crate::ui::cloud::CloudStore::load(),
            pending_auth: None,
            ftp_server: None,
            keep_alive: None,
            connecting: None,
            player: None,
            adb_pairing: false,
            gl: cc.gl.clone(),
            fs_generation: 0,
            nav: Vec::new(),
            next_req: 0,
            watched: Vec::new(),
            back_armed_at: None,
        };
        core.refresh_volumes();
        if core.has_access {
            core.ensure_index();
        }
        if core.settings.root {
            core.check_root(false);
        }
        if core.settings.adb {
            core.check_adb(false);
        }
        #[cfg(not(target_os = "android"))]
        crate::devtools::start_page(&mut core);
        Self {
            core,
            pages: vec![Page::Home],
            rx,
            insets: Default::default(),
            insets_checked: -1.0,
            access_checked: 0.0,
            system_dark,
        }
    }

    fn palette_for(settings: &Settings, system_dark: bool) -> Palette {
        let dark = match settings.theme {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        if dark { theme::DARK } else { theme::LIGHT }
    }

    fn handle_msgs(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Listing { req, result, space } => {
                    let settings = self.core.settings.clone();
                    if let Some(b) = self.browser_by_req(req) {
                        b.on_listing(result, space, &settings);
                    }
                }
                Msg::Batch { req, items, done } => {
                    let settings = self.core.settings.clone();
                    if let Some(b) = self.browser_by_req(req) {
                        b.on_batch(items, done, &settings);
                    }
                }
                Msg::Archive { res: Ok(afs), .. } => {
                    let id = raxel_vfs::Vfs::id(&*afs);
                    self.core.archives.insert(id.to_string(), afs.clone());
                    self.core.registry.mount(afs);
                    self.core.nav.push(Nav::Open(Source::Dir { dir: VPath::new(id, "/"), only: None }));
                    self.apply_nav();
                }
                Msg::Archive { path, res: Err((_, true)) } => {
                    self.core.dialog = Some(Dialog::password(crate::ui::dialogs::PasswordTarget::OpenArchive(path)));
                }
                Msg::Archive { res: Err((e, false)), .. } => self.core.toast(format!("{}: {e}", s().failed)),
                Msg::NeedPassword(path) => {
                    self.core.dialog = Some(Dialog::password(crate::ui::dialogs::PasswordTarget::Member(path)));
                }
                Msg::Toast(t) => self.core.toast(t),
                Msg::CloudAdded(res) => {
                    self.core.connecting = None;
                    match res {
                        Ok(acc) => {
                            self.core.clouds.accounts.push(acc.clone());
                            self.core.clouds.save();
                            crate::ui::cloud::open(&mut self.core, &acc);
                            self.apply_nav();
                        }
                        Err(e) => self.core.toast(format!("{}: {e}", s().failed)),
                    }
                }
                Msg::CloudTokens(acc) => {
                    if let Some(a) = self.core.clouds.accounts.iter_mut().find(|a| a.id == acc.id) {
                        *a = acc;
                        self.core.clouds.save();
                    }
                }
                Msg::AdbChecked(ok, interactive) => {
                    if ok {
                        self.core.mount_adb();
                        if interactive {
                            self.core.toast(s().adb_connected);
                        }
                    } else if interactive {
                        // Not paired yet (or the old key was revoked): pair now.
                        self.core.start_adb_pairing();
                    }
                }
                Msg::RootChecked(ok, interactive) => {
                    if ok {
                        self.core.registry.mount(Arc::new(raxel_vfs::RootFs::su()));
                        if !self.core.settings.root {
                            self.core.settings.root = true;
                            self.core.save_settings();
                        }
                        if interactive {
                            self.core.toast(s().root_granted);
                        }
                    } else if interactive {
                        self.core.toast(s().root_denied);
                    }
                }
                Msg::Mounted(remote, res) => {
                    self.core.connecting = None;
                    match res {
                        Ok(fs) => {
                            self.core.registry.mount(fs);
                            crate::ui::remote::open(&mut self.core, &remote);
                            self.apply_nav();
                        }
                        Err(e) => self.core.toast(format!("{}: {e}", remote.display())),
                    }
                }
                Msg::OpenLocal { path } => {
                    let p = VPath::local(path);
                    let dir = p.parent().unwrap_or_else(|| VPath::local("/"));
                    if let Ok(e) = self.core.registry.get(raxel_vfs::LocalFs::ID).and_then(|fs| fs.stat(&p.path)) {
                        self.core.open_entry(&dir, &e, Vec::new());
                        self.apply_nav();
                    }
                }
                Msg::Index(idx) => {
                    self.core.index = Some(idx);
                    self.core.index_scanning = false;
                    if self.core.index_dirty {
                        self.core.ensure_index();
                    }
                    for page in &mut self.pages {
                        match page {
                            Page::Browser(b) if matches!(b.source, Source::List { .. }) => b.needs_load = true,
                            Page::Albums(a) => a.refresh(&self.core),
                            _ => {}
                        }
                    }
                    self.reload_top();
                }
                Msg::VolumeSpace { path, space } => {
                    self.core.volume_space.insert(path, space);
                }
                Msg::DirSize { req, bytes, files, dirs } => {
                    if let Some(Dialog::Properties(pr)) = &mut self.core.dialog {
                        if pr.req == req {
                            pr.total = Some((bytes, files, dirs));
                        }
                    }
                }
            }
        }
    }

    /// Removes the top page, releasing what it holds.
    fn pop_page(&mut self) {
        if self.pages.len() <= 1 {
            return;
        }
        if let Some(Page::Video(mut v)) = self.pages.pop() {
            v.close(self.core.gl.as_ref());
            platform::set_keep_screen_on(false);
            if v.external {
                // Return to the app that asked us to play the video.
                platform::system_back();
            }
        }
    }

    fn browser_by_req(&mut self, req: u64) -> Option<&mut Browser> {
        self.pages.iter_mut().find_map(|p| match p {
            Page::Browser(b) if b.req == req => Some(&mut **b),
            _ => None,
        })
    }

    fn apply_nav(&mut self) {
        let navs = std::mem::take(&mut self.core.nav);
        for nav in navs {
            match nav {
                Nav::Push(page) => {
                    self.pages.push(page);
                    self.reload_top();
                }
                Nav::Pop => self.pop_page(),
                Nav::Home => {
                    while self.pages.len() > 1 {
                        self.pop_page();
                    }
                }
                Nav::OpenDir(dir) => {
                    let dir = self.core.route_dir(dir);
                    match self.pages.last_mut() {
                        Some(Page::Browser(b)) if b.current_dir().is_some() => b.navigate(dir, &mut self.core),
                        _ => {
                            self.pages.push(Page::Browser(Box::new(Browser::dir(dir))));
                            self.reload_top();
                        }
                    }
                }
                Nav::Open(source) => {
                    self.pages.push(Page::Browser(Box::new(Browser::new(source))));
                    self.reload_top();
                }
            }
        }
    }

    fn reload_top(&mut self) {
        if let Some(Page::Browser(b)) = self.pages.last_mut() {
            if b.needs_load {
                b.load(&mut self.core);
            }
        }
    }

    fn refresh_dirs(&mut self, dirs: &[VPath]) {
        for page in &mut self.pages {
            if let Page::Browser(b) = page {
                if dirs.iter().any(|d| b.shows_dir(d)) {
                    b.needs_load = true;
                }
            }
        }
        if let Some(Page::Browser(b)) = self.pages.last_mut() {
            if b.needs_load {
                b.reload(&mut self.core);
            }
        }
    }

    /// Back key / gesture handling, innermost first.
    fn on_back(&mut self) {
        let c = &mut self.core;
        if c.dialog.take().is_some() {
            // A running job keeps going in the background.
            return;
        }
        if c.menu.take().is_some() {
            return;
        }
        if c.drawer_open {
            c.drawer_open = false;
            return;
        }
        if let Some(Page::Browser(b)) = self.pages.last_mut() {
            if b.back(c) {
                return;
            }
        }
        if self.pages.len() > 1 {
            self.pop_page();
            let c = &mut self.core;
            if let Some(Page::Browser(b)) = self.pages.last_mut() {
                if b.needs_load {
                    b.reload(c);
                }
            }
            return;
        }
        let now = c.ctx.input(|i| i.time);
        if c.back_armed_at.is_some_and(|t| now - t < 2.5) {
            platform::system_back();
            c.back_armed_at = None;
        } else {
            c.back_armed_at = Some(now);
            c.toast(s().press_back_again);
        }
    }

    fn update_insets(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now - self.insets_checked > 0.5 {
            self.insets_checked = now;
            self.insets = platform::insets();
        }
        if now - self.access_checked > 1.0 {
            self.access_checked = now;
            let had = self.core.has_access;
            self.core.has_access = platform::has_all_files_access();
            if !had && self.core.has_access {
                self.core.refresh_volumes();
                self.core.index_dirty = true;
                self.core.ensure_index();
                if let Some(Page::Browser(b)) = self.pages.last_mut() {
                    b.reload(&mut self.core);
                }
            }
            // Pick up system theme changes.
            let dark = ctx.system_theme() == Some(egui::Theme::Dark);
            if dark != self.system_dark {
                self.system_dark = dark;
                self.apply_theme(ctx);
            }
        }
    }

    pub fn apply_theme(&mut self, ctx: &egui::Context) {
        self.core.p = Self::palette_for(&self.core.settings, self.system_dark);
        theme::apply(ctx, &self.core.p);
    }
}

impl eframe::App for RaxelApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.core.p.bg.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.update_insets(&ctx);
        self.handle_msgs();
        self.core.thumbs.poll(&ctx);
        crate::ui::cloud::poll_redirect(&mut self.core);
        self.core.update_keep_alive();
        let refresh = self.core.poll_jobs();
        if !refresh.is_empty() {
            self.refresh_dirs(&refresh);
        }
        if Self::palette_for(&self.core.settings, self.system_dark).dark != self.core.p.dark {
            self.apply_theme(&ctx);
        }

        // On Android Back arrives through MainActivity's OnBackPressedCallback; the key
        // event winit also delivers is dropped to avoid handling it twice.
        let key_back = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, Key::BrowserBack) | i.consume_key(egui::Modifiers::NONE, Key::Escape)
        });
        if key_back && !cfg!(target_os = "android") {
            self.on_back();
        }
        self.core.poll_adb_pairing();
        for _ in 0..platform::take_back_presses() {
            self.on_back();
        }
        if let Some((uri, title)) = platform::take_external_video() {
            if let Some(p) = &self.core.player {
                p.pause();
            }
            // Replace a video that is already playing.
            if matches!(self.pages.last(), Some(Page::Video(_))) {
                if let Some(Page::Video(mut v)) = self.pages.pop() {
                    v.close(self.core.gl.as_ref());
                }
            }
            self.core.nav.push(Nav::Push(Page::Video(Box::new(crate::ui::video::VideoPage::external(uri, title)))));
        }
        // Long-press detection needs frames while a finger rests on the screen.
        if ctx.input(|i| i.any_touches() && i.pointer.any_down()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        let p = self.core.p;
        let ppp = ctx.pixels_per_point();
        let ins = self.insets;
        let top = ins.top as f32 / ppp;
        let bottom = ins.bottom as f32 / ppp;
        self.core.inset_top = top;
        self.core.inset_bottom = bottom;
        let side = egui::Margin {
            left: (ins.left as f32 / ppp) as i8,
            right: (ins.right as f32 / ppp) as i8,
            top: 0,
            bottom: 0,
        };

        if top > 0.0 {
            egui::Panel::top("status-bar")
                .exact_size(top)
                .frame(egui::Frame::new().fill(p.bar))
                .show_separator_line(false)
                .show(ui, |_| {});
        }
        if bottom > 0.0 {
            egui::Panel::bottom("nav-bar")
                .exact_size(bottom)
                .frame(egui::Frame::new().fill(p.surface))
                .show_separator_line(false)
                .show(ui, |_| {});
        }

        self.core.depth = self.pages.len();
        let content = ui.available_rect_before_wrap();
        let inner_w = content.width() - side.left as f32 - side.right as f32;
        self.core.layout = ui::widgets::Layout::from_size(egui::vec2(inner_w, content.height()));
        if self.core.layout.wide {
            self.core.drawer_open = false;
        }
        // Side insets (display cutout, landscape nav bar): continue the toolbar
        // and the page background into them instead of leaving a light strip.
        let immersive = matches!(self.pages.last(), Some(Page::Image(_) | Page::Video(_)));
        let page_bg = if immersive { egui::Color32::BLACK } else { p.bg };
        let docked = self.core.layout.wide && self.core.has_access && !immersive && !matches!(self.pages.last(), Some(Page::Audio(_)));
        for (w, left) in [(side.left as f32, true), (side.right as f32, false)] {
            if w > 0.0 {
                let x0 = if left { content.left() } else { content.right() - w };
                let strip = egui::Rect::from_min_size(egui::pos2(x0, content.top()), egui::vec2(w, content.height()));
                // The docked navigation panel continues into the left inset.
                ui.painter().rect_filled(strip, 0, if left && docked { p.surface } else { page_bg });
                if !immersive {
                    let bar = egui::Rect::from_min_size(strip.min, egui::vec2(w, ui::widgets::bar_height()));
                    ui.painter().rect_filled(bar, 0, p.bar);
                }
            }
        }
        let core = &mut self.core;
        let show_docked = docked;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().inner_margin(side)).show(ui, |ui| {
            ui.painter().rect_filled(ui.max_rect(), 0, page_bg);
            if show_docked {
                ui::drawer::docked(ui, core);
            }
            if !core.has_access {
                ui::permission::show(ui, core);
                return;
            }
            if !matches!(self.pages.last(), Some(Page::Audio(_) | Page::Image(_) | Page::Video(_))) {
                ui::audio::mini_player(ui, core);
            }
            match self.pages.last_mut() {
                Some(Page::Home) | None => home::show(ui, core),
                Some(Page::Browser(b)) => b.show(ui, core),
                Some(Page::Albums(a)) => a.show(ui, core),
                Some(Page::Image(v)) => v.show(ui, core),
                Some(Page::Settings) => ui::settings_page::show(ui, core),
                Some(Page::Analyzer) => ui::analyzer::show(ui, core),
                Some(Page::Apps(a)) => a.show(ui, core),
                Some(Page::Audio(a)) => a.show(ui, core),
                Some(Page::Video(v)) => v.show(ui, core),
                Some(Page::Remotes(r)) => r.show(ui, core),
                Some(Page::PcAccess(pa)) => pa.show(ui, core),
                Some(Page::Cloud(c)) => c.show(ui, core),
                Some(Page::Pdf(pd)) => pd.show(ui, core),
                Some(Page::Text(t)) => t.show(ui, core),
            }
        });

        let core = &mut self.core;
        ui::drawer::show(&ctx, core);
        ui::menus::show(&ctx, core, self.pages.last_mut());
        ui::dialogs::show(&ctx, core, self.pages.last_mut());
        core.background_jobs_indicator(&ctx);
        ui::snackbar(&ctx, core, bottom);

        widgets::end_frame_ime(&ctx);
        self.apply_nav();
        #[cfg(not(target_os = "android"))]
        crate::devtools::tick(&ctx);
    }
}
