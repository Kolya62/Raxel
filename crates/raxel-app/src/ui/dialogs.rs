// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Id, RichText, Ui, vec2};
use raxel_core::archive::{Method, ZipOptions};
use raxel_core::jobs::{ConflictChoice, Phase};
use raxel_vfs::{Entry, VPath};

use super::theme::{self, Palette};
use super::widgets;
use crate::app::{Core, Msg, Page};
use crate::i18n::s;

pub enum Dialog {
    NewItem { dir: VPath, folder: bool, name: String, error: Option<String> },
    Rename { target: VPath, name: String, error: Option<String> },
    ConfirmDelete { targets: Vec<VPath> },
    Properties(Properties),
    SortView,
    Job(u64),
    Extract { archive: VPath, password: String, error: Option<String> },
    Compress(Box<CompressForm>),
    Password { target: PasswordTarget, value: String, error: Option<String> },
}

/// What a password is being asked for.
pub enum PasswordTarget {
    /// An archive whose listing needs the password (encrypted RAR headers).
    OpenArchive(String),
    /// A member of a mounted archive that is being opened.
    Member(VPath),
}

pub struct CompressForm {
    pub sources: Vec<VPath>,
    pub dir: VPath,
    pub name: String,
    pub error: Option<String>,
    pub method: Method,
    /// 1 (fastest) … 9 (smallest).
    pub level: i64,
    pub password: String,
    pub split: bool,
    pub split_mb: String,
}

impl CompressForm {
    pub fn new(sources: Vec<VPath>, dir: VPath, name: String) -> Self {
        Self {
            sources,
            dir,
            name,
            error: None,
            method: Method::Deflate,
            level: 6,
            password: String::new(),
            split: false,
            split_mb: "100".into(),
        }
    }
}

impl Dialog {
    pub fn extract(archive: VPath) -> Self {
        Dialog::Extract { archive, password: String::new(), error: None }
    }

    pub fn password(target: PasswordTarget) -> Self {
        Dialog::Password { target, value: String::new(), error: None }
    }

    pub fn rename(target: VPath) -> Self {
        let name = target.name().to_owned();
        Dialog::Rename { target, name, error: None }
    }

    pub fn new_item(dir: VPath, folder: bool) -> Self {
        let name = if folder { s().new_folder.to_owned() } else { format!("{}.txt", s().new_file) };
        Dialog::NewItem { dir, folder, name, error: None }
    }
}

pub struct Properties {
    pub req: u64,
    pub targets: Vec<VPath>,
    pub entry: Option<Entry>,
    /// (bytes, files, folders) once computed.
    pub total: Option<(u64, u64, u64)>,
}

impl Properties {
    pub fn start(targets: Vec<VPath>, core: &mut Core) -> Self {
        let req = core.next_req();
        let entry = if targets.len() == 1 {
            core.registry.get(&targets[0].fs).ok().and_then(|fs| fs.stat(&targets[0].path).ok())
        } else {
            None
        };
        let reg = core.registry.clone();
        let tx = core.tx.clone();
        let ctx = core.ctx.clone();
        let list = targets.clone();
        std::thread::spawn(move || {
            let (mut bytes, mut files, mut dirs) = (0u64, 0u64, 0u64);
            fn walk(fs: &dyn raxel_vfs::Vfs, path: &str, acc: &mut (u64, u64, u64)) {
                let Ok(e) = fs.stat(path) else { return };
                if e.is_dir() && !e.symlink {
                    acc.2 += 1;
                    if let Ok(children) = fs.list(path) {
                        for c in children {
                            walk(fs, &raxel_vfs::join(path, &c.name), acc);
                        }
                    }
                } else {
                    acc.0 += e.size;
                    acc.1 += 1;
                }
            }
            for t in &list {
                if let Ok(fs) = reg.get(&t.fs) {
                    let mut acc = (0, 0, 0);
                    walk(&*fs, &t.path, &mut acc);
                    bytes += acc.0;
                    files += acc.1;
                    dirs += acc.2;
                }
            }
            Core::send(&tx, &ctx, Msg::DirSize { req, bytes, files, dirs });
        });
        Self { req, targets, entry, total: None }
    }
}

fn valid_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\0')
}

fn dialog_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(20))
}

fn dialog_width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 48.0).clamp(240.0, 420.0)
}

fn title(ui: &mut Ui, text: &str, p: &Palette) {
    ui.label(RichText::new(text).font(theme::medium(18.0)).color(p.text));
    ui.add_space(10.0);
}

fn actions(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    ui.add_space(12.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        f(ui);
    });
}

fn reload_page(page: Option<&mut Page>, core: &mut Core) {
    if let Some(Page::Browser(b)) = page {
        b.reload(core);
    }
}

pub fn show(ctx: &egui::Context, core: &mut Core, mut page: Option<&mut Page>) {
    let Some(mut dialog) = core.dialog.take() else { return };
    let p = core.p;
    let mut keep = true;
    let width = dialog_width(ctx);

    let modal = egui::Modal::new(Id::new("dialog")).frame(dialog_frame(&p)).backdrop_color(p.scrim);
    let resp = modal.show(ctx, |ui| {
        ui.set_width(width);
        match &mut dialog {
            Dialog::NewItem { dir, folder, name, error } => {
                title(ui, if *folder { s().new_folder } else { s().new_file }, &p);
                let id = Id::new("new-item-name");
                let r = widgets::text_field(ui, id, name, s().name, &p);
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                if let Some(e) = error {
                    ui.label(RichText::new(e.as_str()).color(p.danger).small());
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let mut submit = enter;
                actions(ui, |ui| {
                    submit |= widgets::text_button(ui, s().create, p.accent).clicked();
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
                if submit {
                    let n = name.trim().to_owned();
                    if !valid_name(&n) {
                        *error = Some(s().invalid_name.into());
                    } else if let Ok(fs) = core.registry.get(&dir.fs) {
                        let path = raxel_vfs::join(&dir.path, &n);
                        if fs.exists(&path) {
                            *error = Some(s().name_exists.into());
                        } else {
                            let res = if *folder { fs.mkdir(&path) } else { fs.create(&path).map(drop) };
                            match res {
                                Ok(()) => {
                                    keep = false;
                                    reload_page(page.as_deref_mut(), core);
                                }
                                Err(e) => *error = Some(e.to_string()),
                            }
                        }
                    }
                }
            }
            Dialog::Rename { target, name, error } => {
                title(ui, s().rename, &p);
                let id = Id::new("rename-name");
                let r = widgets::text_field(ui, id, name, s().name, &p);
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                    // Select the stem so typing replaces the name but keeps the extension.
                    let stem_len = raxel_vfs::split_ext(name).0.chars().count();
                    let mut st = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(stem_len),
                    )));
                    st.store(ui.ctx(), id);
                }
                if let Some(e) = error {
                    ui.label(RichText::new(e.as_str()).color(p.danger).small());
                }
                let mut submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                actions(ui, |ui| {
                    submit |= widgets::text_button(ui, s().ok, p.accent).clicked();
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
                if submit {
                    let n = name.trim().to_owned();
                    if n == target.name() {
                        keep = false;
                    } else if !valid_name(&n) {
                        *error = Some(s().invalid_name.into());
                    } else if let (Ok(fs), Some(parent)) = (core.registry.get(&target.fs), target.parent()) {
                        let to = raxel_vfs::join(&parent.path, &n);
                        // Allow case-only renames on case-insensitive storage.
                        if fs.exists(&to) && !n.eq_ignore_ascii_case(target.name()) {
                            *error = Some(s().name_exists.into());
                        } else {
                            match fs.rename(&target.path, &to) {
                                Ok(()) => {
                                    keep = false;
                                    crate::platform::scan_files(&[target.path.clone(), to]);
                                    if let Some(Page::Browser(b)) = page.as_deref_mut() {
                                        b.selected.clear();
                                    }
                                    reload_page(page.as_deref_mut(), core);
                                }
                                Err(e) => *error = Some(e.to_string()),
                            }
                        }
                    }
                }
            }
            Dialog::ConfirmDelete { targets } => {
                title(ui, s().delete, &p);
                let names: Vec<&str> = targets.iter().take(5).map(|t| t.name()).collect();
                let mut text = names.join("\n");
                if targets.len() > 5 {
                    text.push_str(&format!("\n… (+{})", targets.len() - 5));
                }
                ui.label(RichText::new(s().delete_confirm).color(p.text));
                ui.add_space(6.0);
                ui.label(RichText::new(text).color(p.text_dim).small());
                actions(ui, |ui| {
                    if widgets::text_button(ui, s().delete, p.danger).clicked() {
                        let t = std::mem::take(targets);
                        if let Some(Page::Browser(b)) = page.as_deref_mut() {
                            b.selected.clear();
                        }
                        core.delete(t);
                        keep = false;
                    }
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
            }
            Dialog::Extract { archive, password, error } => {
                title(ui, s().extract, &p);
                ui.label(RichText::new(archive.name()).small().color(p.text_dim));
                ui.add_space(6.0);
                widgets::password_field(ui, Id::new("extract-pass"), password, s().password_if_any, &p);
                if let Some(e) = error {
                    ui.label(RichText::new(e.as_str()).color(p.danger).small());
                }
                ui.add_space(4.0);
                let logical = raxel_core::archive::volumes::logical_name(archive.name());
                let stem = raxel_vfs::split_ext(&logical).0.trim_end_matches(".tar").to_owned();
                let parent = archive.parent().unwrap_or_else(|| VPath::local("/"));
                if widgets::menu_row(ui, Some(super::icons::UNARCHIVE), s().extract_here, &p).clicked() {
                    core.extract(archive.clone(), parent.clone(), password.clone());
                    keep = false;
                }
                let label = format!("{} «{stem}/»", s().extract_to);
                if widgets::menu_row(ui, Some(super::icons::NEW_FOLDER), &label, &p).clicked() {
                    core.extract(archive.clone(), parent.join(&stem), password.clone());
                    keep = false;
                }
                if widgets::menu_row(ui, Some(super::icons::FOLDER_OPEN), s().choose_folder, &p).clicked() {
                    core.pick_extract = Some(crate::app::ExtractRequest { archive: archive.clone(), password: password.clone() });
                    core.nav.push(crate::app::Nav::OpenDir(parent.clone()));
                    keep = false;
                }
                actions(ui, |ui| {
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
            }
            Dialog::Password { target, value, error } => {
                title(ui, s().password_needed, &p);
                let name = match target {
                    PasswordTarget::OpenArchive(a) => raxel_vfs::file_name(a).to_owned(),
                    PasswordTarget::Member(m) => m.name().to_owned(),
                };
                ui.label(RichText::new(name).small().color(p.text_dim));
                ui.add_space(6.0);
                let r = widgets::password_field(ui, Id::new("archive-pass"), value, s().password, &p);
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                if let Some(e) = error {
                    ui.label(RichText::new(e.as_str()).color(p.danger).small());
                }
                let mut submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                actions(ui, |ui| {
                    submit |= widgets::text_button(ui, s().ok, p.accent).clicked();
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
                if submit && !value.is_empty() {
                    match target {
                        PasswordTarget::OpenArchive(a) => core.open_archive(a, Some(value.clone())),
                        PasswordTarget::Member(m) => {
                            if let Some(afs) = core.archives.get(&*m.fs) {
                                afs.set_password(Some(value.clone()));
                            }
                            core.materialize_and_open(m.clone());
                        }
                    }
                    keep = false;
                }
            }
            Dialog::Compress(form) => compress_form(ui, form, core, &p, &mut keep),
            Dialog::Properties(pr) => properties(ui, pr, core, &p, &mut keep),
            Dialog::SortView => sort_view(ui, core, page.as_deref_mut(), &p, &mut keep),
            Dialog::Job(id) => job(ui, *id, core, &p, &mut keep),
        }
    });

    // Tapping outside closes everything except progress dialogs.
    if resp.should_close() && !matches!(dialog, Dialog::Job(_)) {
        keep = false;
    }
    // A dialog body may have opened a different dialog (e.g. job after delete).
    if keep && core.dialog.is_none() {
        core.dialog = Some(dialog);
    }
}

fn kv(ui: &mut Ui, k: &str, v: &str, p: &Palette) {
    ui.label(RichText::new(k).small().color(p.text_dim));
    ui.add(egui::Label::new(RichText::new(v).color(p.text)).wrap());
    ui.add_space(6.0);
}

fn properties(ui: &mut Ui, pr: &Properties, core: &Core, p: &Palette, keep: &mut bool) {
    title(ui, s().properties, p);
    egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.6).show(ui, |ui| {
        if let (Some(e), Some(t)) = (&pr.entry, pr.targets.first()) {
            kv(ui, s().name, &e.name, p);
            kv(ui, s().path, t.parent().map(|p| p.path).as_deref().unwrap_or("/"), p);
            let kind = if e.is_dir() { s().folder.to_owned() } else {
                let ext = raxel_core::filetype::extension(&e.name).unwrap_or_default();
                if ext.is_empty() { s().file.to_owned() } else { format!("{} ({})", s().file, ext.to_uppercase()) }
            };
            kv(ui, s().type_, &kind, p);
            if let Some(m) = e.mtime {
                kv(ui, s().modified, &core.settings.format_datetime(m), p);
            }
            if e.is_dir() {
                if let Some(v) = core.volume_of(&t.path).filter(|v| v.path == t.path) {
                    if let Some(sp) = core.volume_space.get(&v.path) {
                        kv(ui, s().used, &format!("{} / {}", s().size(sp.used()), s().size(sp.total)), p);
                        kv(ui, s().free, &s().size(sp.free), p);
                    }
                }
            }
        } else {
            kv(ui, s().selected, &s().items(pr.targets.len() as u64), p);
        }
        let size = match pr.total {
            Some((bytes, files, dirs)) => {
                let multi = pr.targets.len() > 1 || pr.entry.as_ref().is_some_and(|e| e.is_dir());
                if multi {
                    format!("{} ({} B)\n{}: {} · {}: {}", s().size(bytes), bytes, s().file, files, s().folder, dirs.saturating_sub(pr.entry.as_ref().map_or(0, |e| e.is_dir() as u64)))
                } else {
                    format!("{} ({} B)", s().size(bytes), bytes)
                }
            }
            None => s().calculating.to_owned(),
        };
        kv(ui, s().size, &size, p);
    });
    actions(ui, |ui| {
        if widgets::text_button(ui, s().close, p.accent).clicked() {
            *keep = false;
        }
    });
}

fn sort_view(ui: &mut Ui, core: &mut Core, page: Option<&mut Page>, p: &Palette, keep: &mut bool) {
    let mut changed = false;
    let st = &mut core.settings;
    title(ui, s().view_mode, p);
    ui.horizontal(|ui| {
        for (grid, label) in [(false, s().list), (true, s().grid)] {
            let on = st.grid == grid;
            let text = RichText::new(label).color(if on { egui::Color32::WHITE } else { p.text });
            let b = egui::Button::new(text).fill(if on { p.accent } else { p.divider }).corner_radius(18).min_size(vec2(96.0, 36.0));
            if ui.add(b).clicked() && !on {
                st.grid = grid;
                changed = true;
            }
        }
    });
    ui.add_space(12.0);
    title(ui, s().sort_by, p);
    for (k, label) in [(0u8, s().by_name), (1, s().by_date), (2, s().by_size), (3, s().by_type)] {
        if widgets::choice_row(ui, label, st.sort_key == k, true, p).clicked() {
            st.sort_key = k;
            changed = true;
        }
    }
    ui.add_space(4.0);
    for (desc, label) in [(false, s().ascending), (true, s().descending)] {
        if widgets::choice_row(ui, label, st.sort_desc == desc, true, p).clicked() {
            st.sort_desc = desc;
            changed = true;
        }
    }
    ui.add_space(4.0);
    if widgets::choice_row(ui, s().folders_first, st.folders_first, false, p).clicked() {
        st.folders_first = !st.folders_first;
        changed = true;
    }
    if widgets::choice_row(ui, s().show_hidden, st.show_hidden, false, p).clicked() {
        st.show_hidden = !st.show_hidden;
        changed = true;
    }
    actions(ui, |ui| {
        if widgets::text_button(ui, s().close, p.accent).clicked() {
            *keep = false;
        }
    });
    if changed {
        core.save_settings();
        if let Some(Page::Browser(b)) = page {
            b.apply_view(&core.settings);
        }
    }
}

fn job(ui: &mut Ui, id: u64, core: &mut Core, p: &Palette, keep: &mut bool) {
    let Some(job) = core.job(id) else {
        *keep = false;
        return;
    };
    let st = job.status();
    title(ui, Core::job_title(st.kind), p);
    if let Some(name) = &st.conflict {
        ui.label(RichText::new(s().conflict_title).color(p.text));
        ui.add_space(4.0);
        ui.label(RichText::new(name.as_str()).font(theme::medium(15.0)).color(p.text));
        ui.add_space(8.0);
        let all_id = Id::new(("conflict-all", id));
        let mut all = ui.data(|d| d.get_temp::<bool>(all_id)).unwrap_or(false);
        if widgets::choice_row(ui, s().apply_to_all, all, false, p).clicked() {
            all = !all;
            ui.data_mut(|d| d.insert_temp(all_id, all));
        }
        ui.add_space(4.0);
        for (choice, label) in [
            (ConflictChoice::Overwrite, s().overwrite),
            (ConflictChoice::KeepBoth, s().keep_both),
            (ConflictChoice::Skip, s().skip),
        ] {
            if widgets::menu_row(ui, None, label, p).clicked() {
                job.resolve(choice, all);
            }
        }
        actions(ui, |ui| {
            if widgets::text_button(ui, s().cancel, p.danger).clicked() {
                job.cancel();
            }
        });
        return;
    }
    let preparing = st.phase == Phase::Preparing;
    ui.add(egui::Label::new(RichText::new(if preparing { s().preparing } else { st.current.as_str() }).color(p.text_dim)).truncate());
    ui.add_space(10.0);
    widgets::progress_bar(ui, if preparing { None } else { Some(st.fraction()) }, p);
    ui.add_space(6.0);
    let detail = if st.total_bytes > 0 {
        format!("{} / {}", s().size(st.done_bytes), s().size(st.total_bytes))
    } else {
        format!("{} / {}", st.done_items, st.total_items)
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(detail).small().color(p.text_dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("{}%", (st.fraction() * 100.0) as u32)).small().color(p.text_dim));
        });
    });
    actions(ui, |ui| {
        if widgets::text_button(ui, s().cancel, p.danger).clicked() {
            job.cancel();
        }
        if widgets::text_button(ui, s().background, p.accent).clicked() {
            *keep = false;
        }
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
}

fn compress_form(ui: &mut Ui, f: &mut CompressForm, core: &mut Core, p: &Palette, keep: &mut bool) {
    title(ui, s().compress, p);
    egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.62).show(ui, |ui| {
        let id = Id::new("compress-name");
        let r = widgets::text_field(ui, id, &mut f.name, s().name, p);
        if !r.has_focus() && ui.memory(|m| m.focused().is_none()) && f.error.is_none() {
            r.request_focus();
        }
        if let Some(e) = &f.error {
            ui.label(RichText::new(e.as_str()).color(p.danger).small());
        }
        ui.add_space(8.0);
        ui.label(RichText::new(s().method).small().color(p.text_dim));
        ui.horizontal_wrapped(|ui| {
            for m in Method::ALL {
                let label = match m {
                    Method::Store => s().method_store,
                    Method::Deflate => "Deflate",
                    Method::Bzip2 => "BZip2",
                    Method::Xz => "XZ (LZMA2)",
                };
                let on = f.method == m;
                let text = RichText::new(label).color(if on { egui::Color32::WHITE } else { p.text });
                if ui.add(egui::Button::new(text).fill(if on { p.accent } else { p.divider }).corner_radius(16)).clicked() {
                    f.method = m;
                }
            }
        });
        if let Some((lo, hi)) = f.method.levels() {
            ui.add_space(6.0);
            let label = match f.level {
                l if l <= 2 => s().level_fast,
                l if l >= 8 => s().level_max,
                _ => s().level_normal,
            };
            ui.label(RichText::new(format!("{}: {} ({})", s().level, f.level, label)).small().color(p.text_dim));
            f.level = f.level.clamp(lo.max(1), hi);
            ui.spacing_mut().slider_width = ui.available_width() - 60.0;
            ui.add(egui::Slider::new(&mut f.level, lo.max(1)..=hi).show_value(false));
        }
        ui.add_space(8.0);
        ui.label(RichText::new(s().password_aes).small().color(p.text_dim));
        widgets::password_field(ui, Id::new("compress-pass"), &mut f.password, s().password_optional, p);
        ui.add_space(4.0);
        if widgets::choice_row(ui, s().split_volumes, f.split, false, p).clicked() {
            f.split = !f.split;
        }
        if f.split {
            ui.label(RichText::new(s().volume_size_mb).small().color(p.text_dim));
            widgets::text_field(ui, Id::new("compress-split"), &mut f.split_mb, "100", p);
        }
    });
    let mut submit = false;
    actions(ui, |ui| {
        submit = widgets::text_button(ui, s().create, p.accent).clicked();
        if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
            *keep = false;
        }
    });
    if !submit {
        return;
    }
    let mut n = f.name.trim().to_owned();
    if !n.to_ascii_lowercase().ends_with(".zip") {
        n.push_str(".zip");
    }
    let dest = f.dir.join(&n);
    let split_bytes = if f.split {
        match f.split_mb.trim().replace(',', ".").parse::<f64>() {
            Ok(mb) if mb >= 0.1 => Some((mb * 1024.0 * 1024.0) as u64),
            _ => {
                f.error = Some(s().invalid_volume_size.into());
                return;
            }
        }
    } else {
        None
    };
    let exists = core.registry.get(&f.dir.fs).is_ok_and(|fs| {
        fs.exists(&dest.path) || (split_bytes.is_some() && fs.exists(&format!("{}.001", dest.path)))
    });
    if !valid_name(&n) {
        f.error = Some(s().invalid_name.into());
    } else if exists {
        f.error = Some(s().name_exists.into());
    } else {
        let opts = ZipOptions {
            method: f.method,
            level: f.method.levels().map(|_| f.level),
            password: (!f.password.is_empty()).then(|| f.password.clone()),
            split_bytes,
        };
        core.compress(std::mem::take(&mut f.sources), dest, opts);
        *keep = false;
    }
}
