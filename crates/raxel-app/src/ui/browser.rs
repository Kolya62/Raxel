// SPDX-License-Identifier: GPL-3.0-or-later

//! File browser: a folder, a media category, "new files" or search results.
//! Breadcrumbs, list/grid, selection and the bottom action bars.

use std::collections::BTreeSet;
use std::io;

use egui::{FontId, Id, Rect, Sense, Ui, pos2, vec2};
use raxel_core::filetype::{self, Category, FileKind};
use raxel_core::sort;
use raxel_vfs::{Entry, EntryKind, Space, VPath};

use super::dialogs::{Dialog, Properties};
use super::icons;
use super::theme::{self, Palette};
use super::widgets::{self, bar_height};
use crate::app::{Clipboard, Core, Menu, Msg, Nav};
use crate::i18n::s;
use crate::settings::Settings;

pub enum Load {
    Loading,
    Ready,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListKind {
    Category(Category),
    Recent,
    Search { root: VPath, query: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A real folder, optionally showing only files of one category (album view).
    Dir { dir: VPath, only: Option<Category> },
    /// Files from many folders.
    List { title: String, icon: char, kind: ListKind },
}

#[derive(Clone, Debug)]
pub struct Item {
    pub dir: VPath,
    pub e: Entry,
}

impl Item {
    pub fn path(&self) -> VPath {
        self.dir.join(&self.e.name)
    }

    pub fn key(&self) -> String {
        raxel_vfs::join(&self.dir.path, &self.e.name)
    }
}

pub struct Browser {
    pub source: Source,
    history: Vec<(Source, f32)>,
    raw: Vec<Item>,
    pub items: Vec<Item>,
    pub state: Load,
    pub req: u64,
    pub needs_load: bool,
    /// Full paths of selected items.
    pub selected: BTreeSet<String>,
    space: Option<Space>,
    pub filter: Option<String>,
    restore_scroll: Option<f32>,
    scroll_offset: f32,
}

const ROW_H: f32 = 64.0;

impl Browser {
    pub fn new(source: Source) -> Self {
        Self {
            source,
            history: Vec::new(),
            raw: Vec::new(),
            items: Vec::new(),
            state: Load::Loading,
            req: 0,
            needs_load: true,
            selected: BTreeSet::new(),
            space: None,
            filter: None,
            restore_scroll: Some(0.0),
            scroll_offset: 0.0,
        }
    }

    pub fn dir(dir: VPath) -> Self {
        Self::new(Source::Dir { dir, only: None })
    }

    /// The folder being shown, if this is a folder view.
    pub fn current_dir(&self) -> Option<&VPath> {
        match &self.source {
            Source::Dir { dir, .. } => Some(dir),
            Source::List { .. } => None,
        }
    }

    /// Archives and other read-only sources.
    pub fn read_only(&self) -> bool {
        match &self.source {
            Source::Dir { dir, .. } => dir.fs.starts_with("arc:"),
            Source::List { .. } => false,
        }
    }

    pub fn shows_dir(&self, d: &VPath) -> bool {
        self.current_dir() == Some(d) || matches!(self.source, Source::List { .. })
    }

    pub fn load(&mut self, core: &mut Core) {
        self.needs_load = false;
        self.state = Load::Loading;
        self.req = core.next_req();
        let req = self.req;
        let tx = core.tx.clone();
        let ctx = core.ctx.clone();
        match self.source.clone() {
            Source::Dir { dir, .. } => {
                let reg = core.registry.clone();
                std::thread::spawn(move || {
                    let t0 = std::time::Instant::now();
                    let (mut result, space) = match reg.get(&dir.fs) {
                        Ok(fs) => (fs.list(&dir.path), fs.space(&dir.path)),
                        Err(e) => (Err(e), None),
                    };
                    // Android/data and obb are unreadable for the app: count them through the shell FS.
                    if let (Ok(list), Ok(shell)) = (&mut result, reg.get(crate::app::ADB_FS)) {
                        for e in list.iter_mut().filter(|e| e.is_dir() && e.child_count.is_none()) {
                            let p = raxel_vfs::join(&dir.path, &e.name);
                            if crate::app::is_protected_android_dir(&p) {
                                e.child_count = shell.child_count(&p);
                            }
                        }
                    }
                    if &*dir.fs != raxel_vfs::LocalFs::ID || crate::app::is_protected_android_dir(&format!("{}/data", dir.path)) {
                        log::info!("listed {}:{} in {:?}", dir.fs, dir.path, t0.elapsed());
                    }
                    let result = result.map(|v| v.into_iter().map(|e| Item { dir: dir.clone(), e }).collect());
                    Core::send(&tx, &ctx, Msg::Listing { req, result, space });
                });
            }
            Source::List { kind: ListKind::Search { root, query }, .. } => {
                let reg = core.registry.clone();
                std::thread::spawn(move || search(reg, root, query, req, tx, ctx));
            }
            Source::List { kind, .. } => {
                let Some(index) = core.index.clone() else {
                    // Loaded when the index arrives.
                    self.needs_load = true;
                    core.ensure_index();
                    return;
                };
                std::thread::spawn(move || {
                    let files: Vec<&raxel_core::index::IndexedFile> = match &kind {
                        ListKind::Category(c) => index.of_category(*c).collect(),
                        ListKind::Recent => index.recent(30, 2000),
                        ListKind::Search { .. } => Vec::new(),
                    };
                    let items = files
                        .into_iter()
                        .map(|f| Item {
                            dir: VPath::local(f.parent()),
                            e: Entry {
                                name: raxel_vfs::file_name(&f.path).to_owned(),
                                kind: EntryKind::File,
                                size: f.size,
                                mtime: f.mtime,
                                hidden: false,
                                symlink: false,
                                child_count: None,
                            },
                        })
                        .collect();
                    Core::send(&tx, &ctx, Msg::Listing { req, result: Ok(items), space: None });
                });
            }
        }
    }

    /// Reloads keeping scroll position and still-existing selection.
    pub fn reload(&mut self, core: &mut Core) {
        self.restore_scroll = Some(self.scroll_offset);
        self.load(core);
    }

    pub fn navigate(&mut self, dir: VPath, core: &mut Core) {
        let dir = core.route_dir(dir);
        let src = Source::Dir { dir, only: None };
        if src == self.source {
            self.reload(core);
            return;
        }
        self.history.push((std::mem::replace(&mut self.source, src), self.scroll_offset));
        self.reset_view();
        self.load(core);
    }

    fn reset_view(&mut self) {
        self.selected.clear();
        self.filter = None;
        self.raw.clear();
        self.items.clear();
        self.restore_scroll = Some(0.0);
    }

    /// Handles Back inside the browser. Returns false when the page itself should close.
    pub fn back(&mut self, core: &mut Core) -> bool {
        if !self.selected.is_empty() {
            self.selected.clear();
            return true;
        }
        if self.filter.is_some() {
            self.filter = None;
            self.apply_view(&core.settings);
            return true;
        }
        if let Some((src, scroll)) = self.history.pop() {
            self.source = src;
            self.reset_view();
            self.restore_scroll = Some(scroll);
            self.load(core);
            return true;
        }
        false
    }

    pub fn on_listing(&mut self, result: io::Result<Vec<Item>>, space: Option<Space>, settings: &Settings) {
        match result {
            Ok(list) => {
                self.raw = list;
                self.state = Load::Ready;
            }
            Err(e) => {
                self.raw.clear();
                self.state = Load::Error(e.to_string());
            }
        }
        if space.is_some() {
            self.space = space;
        }
        self.apply_view(settings);
        let keys: BTreeSet<String> = self.items.iter().map(Item::key).collect();
        self.selected.retain(|k| keys.contains(k));
    }

    /// Appends streamed search results.
    pub fn on_batch(&mut self, mut batch: Vec<Item>, done: bool, settings: &Settings) {
        self.raw.append(&mut batch);
        if done {
            self.state = Load::Ready;
        }
        self.apply_view(settings);
    }

    /// Re-filters and re-sorts `raw` into `items`.
    pub fn apply_view(&mut self, settings: &Settings) {
        let filter = self.filter.as_ref().map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
        let only = match &self.source {
            Source::Dir { only, .. } => *only,
            Source::List { .. } => None,
        };
        let is_list = matches!(self.source, Source::List { .. });
        self.items = self
            .raw
            .iter()
            .filter(|it| settings.show_hidden || !it.e.hidden || is_list)
            .filter(|it| only.is_none_or(|c| !it.e.is_dir() && filetype::kind_of(&it.e.name, false).category() == c))
            .filter(|it| filter.as_ref().is_none_or(|f| it.e.name.to_lowercase().contains(f)))
            .cloned()
            .collect();
        let mut order = settings.sort_order();
        // Category and "new files" lists default to newest first.
        if matches!(&self.source, Source::List { kind: ListKind::Recent, .. }) {
            order = sort::SortOrder { key: sort::SortKey::Date, descending: true, folders_first: false };
        }
        self.items.sort_by(|a, b| sort::compare(&a.e, &b.e, order));
    }

    pub fn selected_items(&self) -> Vec<&Item> {
        self.items.iter().filter(|it| self.selected.contains(&it.key())).collect()
    }

    pub fn selected_paths(&self) -> Vec<VPath> {
        self.selected_items().into_iter().map(Item::path).collect()
    }

    fn toggle(&mut self, key: String) {
        if !self.selected.remove(&key) {
            self.selected.insert(key);
        }
    }

    pub fn select_all(&mut self) {
        if self.selected.len() == self.items.len() {
            self.selected.clear();
        } else {
            self.selected = self.items.iter().map(Item::key).collect();
        }
    }

    pub fn copy_selection(&mut self, cut: bool, core: &mut Core) {
        let items = self.selected_paths();
        if items.is_empty() {
            return;
        }
        let source = self.current_dir().cloned().or_else(|| items[0].parent()).unwrap_or_else(|| VPath::local("/"));
        core.clipboard = Some(Clipboard { items, cut, source });
        self.selected.clear();
    }

    pub fn properties(&self, core: &mut Core) {
        let mut targets = self.selected_paths();
        if targets.is_empty() {
            if let Some(d) = self.current_dir() {
                targets.push(d.clone());
            } else {
                return;
            }
        }
        let pr = Properties::start(targets, core);
        core.dialog = Some(Dialog::Properties(pr));
    }

    // ---- Drawing ----------------------------------------------------------

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        self.top_bar(ui, core);
        self.breadcrumbs(ui, core);

        let can_write_here = self.current_dir().is_some_and(|d| &*d.fs == raxel_vfs::LocalFs::ID) && !self.read_only();
        if !self.selected.is_empty() {
            self.selection_bar(ui, core);
        } else if core.pick_extract.is_some() && can_write_here {
            self.extract_bar(ui, core);
        } else if core.clipboard.is_some() && self.current_dir().is_some() && !self.read_only() {
            self.paste_bar(ui, core);
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Load::Loading = self.state {
                widgets::progress_bar(ui, None, &p);
            }
            if let Load::Error(e) = &self.state {
                let e = e.clone();
                empty_state(ui, icons::WARNING, &e, &p);
                return;
            }
            if self.items.is_empty() {
                if let Load::Ready = self.state {
                    empty_state(ui, icons::FOLDER_OPEN, s().empty_folder, &p);
                }
                return;
            }
            if core.settings.grid {
                self.grid(ui, core);
            } else {
                self.list(ui, core);
            }
        });
    }

    fn top_bar(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("browser-bar")
            .exact_size(bar_height())
            .frame(widgets::bar_frame(&p))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if !self.selected.is_empty() {
                        if widgets::icon_button(ui, icons::CLOSE, p.bar_text).clicked() {
                            self.selected.clear();
                        }
                        let title = format!("{}: {}", s().selected, self.selected.len());
                        ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH, bar_height()), |ui| {
                            widgets::bar_title(ui, &title, &p);
                        });
                        if widgets::icon_button(ui, icons::SELECT_ALL, p.bar_text).clicked() {
                            self.select_all();
                        }
                        return;
                    }
                    if self.filter.is_some() {
                        if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                            self.filter = None;
                            self.apply_view(&core.settings);
                            return;
                        }
                        let id = Id::new("browser-filter");
                        let mut text = self.filter.clone().unwrap_or_default();
                        let mut submit = false;
                        ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH - 4.0, bar_height()), |ui| {
                            ui.centered_and_justified(|ui| {
                                let r = widgets::text_field(ui, id, &mut text, s().search, &p);
                                if ui.memory(|m| m.focused().is_none()) && text.is_empty() {
                                    r.request_focus();
                                }
                                submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            });
                        });
                        // Deep search from the current folder.
                        let deep = widgets::icon_button(ui, icons::SEARCH, p.bar_text).clicked() || submit;
                        if Some(&text) != self.filter.as_ref() {
                            self.filter = Some(text.clone());
                            self.apply_view(&core.settings);
                        }
                        if deep && !text.trim().is_empty() {
                            self.start_search(text.trim().to_owned(), core);
                        }
                        return;
                    }
                    let can_go_back = !self.history.is_empty() || core.depth > 1;
                    if can_go_back {
                        if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                            if !self.back(core) {
                                core.nav.push(Nav::Pop);
                            }
                        }
                    } else if core.layout.wide {
                        ui.add_space(12.0);
                    } else if widgets::icon_button(ui, icons::MENU, p.bar_text).clicked() {
                        core.drawer_open = true;
                    }
                    let title = self.title(core);
                    ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH * 3.0, bar_height()), |ui| {
                        widgets::bar_title(ui, &title, &p);
                    });
                    if widgets::icon_button(ui, icons::SEARCH, p.bar_text).clicked() {
                        self.filter = Some(String::new());
                    }
                    if widgets::icon_button(ui, if core.settings.grid { icons::LIST } else { icons::GRID }, p.bar_text)
                        .clicked()
                    {
                        core.dialog = Some(Dialog::SortView);
                    }
                    if widgets::icon_button(ui, icons::MORE_VERT, p.bar_text).clicked() {
                        core.menu = Some(Menu::BrowserOverflow);
                    }
                });
            });
    }

    fn start_search(&mut self, query: String, core: &mut Core) {
        let root = match &self.source {
            Source::Dir { dir, .. } => dir.clone(),
            Source::List { kind: ListKind::Search { root, .. }, .. } => root.clone(),
            Source::List { .. } => VPath::local(core.primary_volume()),
        };
        let src = Source::List {
            title: format!("{}: {query}", s().search),
            icon: icons::SEARCH,
            kind: ListKind::Search { root, query },
        };
        self.history.push((std::mem::replace(&mut self.source, src), self.scroll_offset));
        self.reset_view();
        self.load(core);
    }

    fn title(&self, core: &Core) -> String {
        match &self.source {
            Source::List { title, .. } => title.clone(),
            Source::Dir { dir, .. } if dir.fs.starts_with("arc:") && dir.path == "/" => {
                raxel_vfs::file_name(&dir.fs[4..]).to_owned()
            }
            Source::Dir { dir, .. } if dir.fs.starts_with("arc:") => dir.name().to_owned(),
            Source::Dir { dir, .. } if dir.fs.starts_with("cloud:") && dir.path == "/" => core
                .clouds
                .accounts
                .iter()
                .find(|a| a.fs_id() == *dir.fs)
                .map(|a| a.provider.label().to_owned())
                .unwrap_or_default(),
            Source::Dir { dir, .. } if dir.fs.starts_with("net:") => {
                let home = core.registry.get(&dir.fs).ok().and_then(|f| f.home());
                if dir.path == "/" || Some(&dir.path) == home.as_ref() {
                    core.remotes.iter().find(|r| r.fs_id() == *dir.fs).map(|r| r.display()).unwrap_or_default()
                } else {
                    dir.name().to_owned()
                }
            }
            Source::Dir { dir, .. } => match core.volume_of(&dir.path) {
                Some(v) if v.path == dir.path => core.volume_label(v),
                _ if dir.path == "/" => s().root.to_owned(),
                _ => dir.name().to_owned(),
            },
        }
    }

    fn breadcrumbs(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("browser-crumbs")
            .exact_size(48.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(6, 0)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let full = ui.max_rect();
                ui.painter().line_segment(
                    [full.left_bottom() + vec2(-6.0, 0.0), full.right_bottom() + vec2(6.0, 0.0)],
                    egui::Stroke::new(1.0, p.divider),
                );
                let space = if self.current_dir().is_some() { self.space } else { None };
                let chip_w = if space.is_some() { 118.0 } else { 0.0 };
                let mut chip_clicked = false;
                if let Some(space) = space {
                    let pct = (space.used_fraction() * 100.0).round() as u32;
                    let label = format!("{pct}% {}", s().used);
                    let chip_rect = Rect::from_min_max(pos2(full.right() - chip_w, full.top()), full.right_bottom());
                    let mut cui = ui.new_child(
                        egui::UiBuilder::new().max_rect(chip_rect).layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    chip_clicked = widgets::usage_chip(&mut cui, space.used_fraction(), &label, &p).clicked();
                }
                if chip_clicked {
                    if let Some(d) = self.current_dir().cloned() {
                        let pr = Properties::start(vec![d], core);
                        core.dialog = Some(Dialog::Properties(pr));
                    }
                }

                let crumbs_rect = Rect::from_min_max(full.min, pos2(full.right() - chip_w - 4.0, full.bottom()));
                let mut cui = ui.new_child(
                    egui::UiBuilder::new().max_rect(crumbs_rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                egui::ScrollArea::horizontal()
                    .id_salt("crumbs")
                    .stick_to_right(true)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(&mut cui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if crumb_icon(ui, icons::HOME, &p).clicked() {
                                core.nav.push(Nav::Home);
                            }
                            chevron(ui, &p);
                            match self.source.clone() {
                                Source::List { title, icon, .. } => {
                                    crumb_icon(ui, icon, &p);
                                    crumb_text(ui, &title, true, &p);
                                }
                                Source::Dir { dir, only } => self.dir_crumbs(ui, core, &dir, only, &p),
                            }
                        });
                    });
            });
    }

    fn dir_crumbs(&mut self, ui: &mut Ui, core: &mut Core, dir: &VPath, only: Option<Category>, p: &Palette) {
        if let Some(cat) = only {
            crumb_icon(ui, category_icon(cat), p);
            chevron(ui, p);
            crumb_text(ui, dir.name(), true, p);
            return;
        }
        let (root, root_icon) = if dir.fs.starts_with("arc:") {
            ("/".to_owned(), icons::FOLDER_ZIP)
        } else if dir.fs.starts_with("net:") {
            ("/".to_owned(), icons::DNS)
        } else if dir.fs.starts_with("cloud:") {
            ("/".to_owned(), icons::CLOUD)
        } else {
            match core.volume_of(&dir.path) {
                Some(v) => (v.path.clone(), volume_icon(v)),
                None => ("/".to_owned(), icons::STORAGE),
            }
        };
        let at_root = dir.path == root;
        if crumb_icon(ui, root_icon, p).clicked() && !at_root {
            self.navigate(VPath::new(dir.fs.clone(), root.clone()), core);
        }
        let rest = dir.path.strip_prefix(&root).unwrap_or("").trim_matches('/').to_owned();
        let mut acc = root.trim_end_matches('/').to_owned();
        let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        for (i, seg) in segs.iter().enumerate() {
            acc = format!("{acc}/{seg}");
            chevron(ui, p);
            let last = i + 1 == segs.len();
            if crumb_text(ui, seg, last, p).clicked() && !last {
                self.navigate(VPath::new(dir.fs.clone(), acc.clone()), core);
            }
        }
    }

    fn selection_bar(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        let sel = self.selected_items();
        let any_dir = sel.iter().any(|it| it.e.is_dir());
        let single = sel.len() == 1;
        egui::Panel::bottom("selection-bar")
            .exact_size(64.0)
            .frame(egui::Frame::new().fill(p.surface))
            .show_separator_line(false)
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment([r.left_top(), r.right_top()], egui::Stroke::new(1.0, p.divider));
                let ro = self.read_only();
                let mut items: Vec<(char, &str, u8)> = vec![(icons::COPY, s().copy, 0)];
                if !ro {
                    items.push((icons::CUT, s().cut, 1));
                    items.push((icons::DELETE, s().delete, 2));
                }
                if single && !ro {
                    items.push((icons::RENAME, s().rename, 3));
                }
                if !any_dir {
                    items.push((icons::SHARE, s().share, 4));
                }
                items.push((icons::MORE_VERT, s().more, 5));
                let w = r.width() / items.len() as f32;
                for (i, (g, label, action)) in items.into_iter().enumerate() {
                    let cell = Rect::from_min_size(pos2(r.left() + w * i as f32, r.top()), vec2(w, r.height()));
                    let resp = ui.interact(cell, Id::new(("selbar", i)), Sense::click());
                    if resp.is_pointer_button_down_on() || resp.hovered() {
                        ui.painter().rect_filled(cell.shrink(4.0), 10, p.accent_soft);
                    }
                    icons::glyph(ui.painter(), cell.center() - vec2(0.0, 9.0), g, 22.0, p.text);
                    widgets::action_label(ui, cell.center() + vec2(0.0, 14.0), label, 11.5, p.text_dim, cell.width() - 6.0);
                    if resp.clicked() {
                        match action {
                            0 => self.copy_selection(false, core),
                            1 => self.copy_selection(true, core),
                            2 => core.dialog = Some(Dialog::ConfirmDelete { targets: self.selected_paths() }),
                            3 => {
                                if let Some(path) = self.selected_paths().into_iter().next() {
                                    core.dialog = Some(Dialog::rename(path));
                                }
                            }
                            4 => {
                                let paths = self.selected_paths();
                                core.share(&paths);
                            }
                            _ => core.menu = Some(Menu::SelectionMore),
                        }
                    }
                }
            });
    }

    fn paste_bar(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        let n = core.clipboard.as_ref().map(|c| c.items.len()).unwrap_or(0);
        let cut = core.clipboard.as_ref().is_some_and(|c| c.cut);
        let Some(dest) = self.current_dir().cloned() else { return };
        egui::Panel::bottom("paste-bar")
            .exact_size(64.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(12, 0)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [r.left_top() - vec2(12.0, 0.0), r.right_top() + vec2(12.0, 0.0)],
                    egui::Stroke::new(1.0, p.divider),
                );
                ui.horizontal_centered(|ui| {
                    icons::glyph(
                        ui.painter(),
                        pos2(r.left() + 14.0, r.center().y),
                        if cut { icons::CUT } else { icons::COPY },
                        22.0,
                        p.text_dim,
                    );
                    ui.add_space(34.0);
                    ui.label(egui::RichText::new(s().items(n as u64)).color(p.text_dim));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, s().paste_here, &p).clicked() {
                            core.paste(dest.clone());
                        }
                        if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                            core.clipboard = None;
                        }
                    });
                });
            });
    }

    /// Bottom bar while choosing where to extract an archive.
    fn extract_bar(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        let Some(dest) = self.current_dir().cloned() else { return };
        egui::Panel::bottom("extract-bar")
            .exact_size(64.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(12, 0)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [r.left_top() - vec2(12.0, 0.0), r.right_top() + vec2(12.0, 0.0)],
                    egui::Stroke::new(1.0, p.divider),
                );
                ui.horizontal_centered(|ui| {
                    icons::glyph(ui.painter(), pos2(r.left() + 14.0, r.center().y), icons::UNARCHIVE, 22.0, p.text_dim);
                    ui.add_space(34.0);
                    let w = (ui.available_width() - 250.0).max(40.0);
                    let g = widgets::layout_truncated(ui, s().pick_extract_hint, FontId::proportional(13.0), p.text_dim, w, 2);
                    let (gr, _) = ui.allocate_exact_size(vec2(w, r.height()), Sense::hover());
                    ui.painter().galley(pos2(gr.left(), gr.center().y - g.size().y / 2.0), g, p.text_dim);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::primary_button(ui, s().extract_into_this, &p).clicked() {
                            if let Some(req) = core.pick_extract.take() {
                                core.extract(req.archive, dest.clone(), req.password);
                            }
                        }
                        if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                            core.pick_extract = None;
                        }
                    });
                });
            });
    }

    fn handle_item(&mut self, resp: &egui::Response, icon_rect: Rect, idx: usize, core: &mut Core) {
        let key = self.items[idx].key();
        let icon_tap = resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| icon_rect.expand(6.0).contains(p));
        if resp.long_touched() || resp.secondary_clicked() || (icon_tap && !core.settings.grid) {
            self.toggle(key);
        } else if resp.clicked() {
            if !self.selected.is_empty() {
                self.toggle(key);
            } else {
                let it = self.items[idx].clone();
                let kind = filetype::kind_of(&it.e.name, it.e.is_dir());
                let siblings: Vec<VPath> = self
                    .items
                    .iter()
                    .filter(|o| !o.e.is_dir() && filetype::kind_of(&o.e.name, false) == kind)
                    .map(Item::path)
                    .collect();
                core.open_entry(&it.dir, &it.e, siblings);
            }
        }
    }

    fn scroll_area(&mut self) -> egui::ScrollArea {
        let salt = match &self.source {
            Source::Dir { dir, .. } => dir.path.clone(),
            Source::List { title, .. } => title.clone(),
        };
        let mut sa = egui::ScrollArea::vertical().id_salt(("browser-scroll", salt)).auto_shrink(false);
        if let Some(off) = self.restore_scroll {
            if matches!(self.state, Load::Ready) {
                sa = sa.vertical_scroll_offset(off);
                self.restore_scroll = None;
            }
        }
        sa
    }

    fn paint_icon(&self, ui: &Ui, core: &mut Core, rect: Rect, it: &Item, rounding: u8) {
        let kind = filetype::kind_of(&it.e.name, it.e.is_dir());
        // Android/data/<package> and Android/obb/<package>: folder with the app's icon on it.
        if it.e.is_dir() && cfg!(target_os = "android") && is_app_dir_parent(&it.dir.path) {
            icons::paint_entry_icon(ui.painter(), rect, kind, &it.e.name, &core.p);
            let key = format!("{}{}", crate::thumbs::APP_ICON_PREFIX, it.e.name);
            if let Some(tex) = core.thumbs.get(&key) {
                let a = core.thumbs.alpha(ui.ctx(), &key);
                let side = rect.width() * 0.62;
                let badge = Rect::from_min_size(pos2(rect.left(), rect.bottom() - side) + vec2(-side * 0.08, side * 0.04), vec2(side, side));
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(tex.id(), badge, uv, egui::Color32::WHITE.gamma_multiply(a));
            }
            return;
        }
        let local = &*it.dir.fs == raxel_vfs::LocalFs::ID;
        let media = matches!(kind, FileKind::Video | FileKind::Audio | FileKind::Apk) && local && cfg!(target_os = "android");
        let pdf = kind == FileKind::Pdf
            && filetype::extension(&it.e.name).as_deref() == Some("pdf")
            && local
            && cfg!(target_os = "android");
        if kind == FileKind::Apk && media {
            let key = it.key();
            if let Some(tex) = core.thumbs.get(&key) {
                // App icons keep their own shape: draw them whole, not cropped.
                let a = core.thumbs.alpha(ui.ctx(), &key);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(tex.id(), rect, uv, egui::Color32::WHITE.gamma_multiply(a));
                return;
            }
            icons::paint_entry_icon(ui.painter(), rect, kind, &it.e.name, &core.p);
            return;
        }
        if pdf {
            let key = it.key();
            if let Some(tex) = core.thumbs.get(&key) {
                let a = core.thumbs.alpha(ui.ctx(), &key);
                paint_page(ui.painter(), rect, &tex, a, &core.p);
                return;
            }
        }
        if kind == FileKind::Image || media {
            let key = it.key();
            if let Some(tex) = core.thumbs.get(&key) {
                let a = core.thumbs.alpha(ui.ctx(), &key);
                if a < 1.0 {
                    icons::paint_entry_icon(ui.painter(), rect, kind, &it.e.name, &core.p);
                }
                crate::thumbs::paint_cover_alpha(ui.painter(), rect, &tex, rounding, a);
                if kind == FileKind::Video {
                    let c = rect.center();
                    ui.painter().circle_filled(c, rect.width() * 0.2, egui::Color32::from_black_alpha(120));
                    icons::glyph(ui.painter(), c, icons::PLAY, rect.width() * 0.3, egui::Color32::WHITE);
                }
                return;
            }
        }
        icons::paint_entry_icon(ui.painter(), rect, kind, &it.e.name, &core.p);
    }

    fn list(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        let n = self.items.len();
        let is_list = matches!(self.source, Source::List { .. });
        let out = self.scroll_area().show_rows(ui, ROW_H, n + 1, |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for idx in range {
                if idx >= n {
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                    continue;
                }
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let it = self.items[idx].clone();
                let selected = self.selected.contains(&it.key());
                if selected {
                    ui.painter().rect_filled(rect, 0, p.selection);
                } else if resp.is_pointer_button_down_on() || resp.hovered() {
                    ui.painter().rect_filled(rect, 0, p.accent_soft.gamma_multiply(0.6));
                }
                let icon_rect = Rect::from_center_size(pos2(rect.left() + 36.0, rect.center().y), vec2(40.0, 40.0));
                self.paint_icon(ui, core, icon_rect, &it, 8);
                let painter = ui.painter();
                if it.e.hidden {
                    painter.rect_filled(icon_rect.expand(2.0), 6, p.bg.gamma_multiply(0.45));
                }
                if selected {
                    icons::paint_check(painter, icon_rect.right_bottom() - vec2(2.0, 2.0), 9.0, &p);
                }
                let text_x = rect.left() + 72.0;
                let date = it.e.mtime.map(|t| core.settings.format_date(t)).unwrap_or_default();
                let date_g = painter.layout_no_wrap(date, FontId::proportional(12.5), p.text_dim);
                let name_w = rect.right() - text_x - 16.0;
                let name_g = widgets::layout_truncated(ui, &it.e.name, FontId::proportional(15.5), p.text, name_w, 1);
                let mut sub = if it.e.is_dir() {
                    it.e.child_count.map(|c| s().items(c as u64)).unwrap_or_default()
                } else {
                    s().size(it.e.size)
                };
                if is_list {
                    sub = format!("{sub} · {}", it.dir.name());
                }
                let sub_w = rect.right() - text_x - date_g.size().x - 28.0;
                let sub_g = widgets::layout_truncated(ui, &sub, FontId::proportional(12.5), p.text_dim, sub_w, 1);
                let painter = ui.painter();
                painter.galley(pos2(text_x, rect.center().y - 20.0), name_g, p.text);
                painter.galley(pos2(text_x, rect.center().y + 3.0), sub_g, p.text_dim);
                painter.galley(pos2(rect.right() - 16.0 - date_g.size().x, rect.center().y + 3.0), date_g, p.text_dim);
                painter.line_segment(
                    [pos2(text_x, rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)],
                    egui::Stroke::new(1.0, p.divider),
                );
                self.handle_item(&resp, icon_rect, idx, core);
            }
        });
        self.scroll_offset = out.state.offset.y;
    }

    fn grid(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        let width = ui.available_width();
        let cols = ((width / 84.0).floor() as usize).max(3);
        let cell_w = width / cols as f32;
        let cell_h = 112.0;
        let n = self.items.len();
        let rows = n.div_ceil(cols) + 1;
        let out = self.scroll_area().show_rows(ui, cell_h, rows, |ui, range| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for row in range {
                let (row_rect, _) = ui.allocate_exact_size(vec2(width, cell_h), Sense::hover());
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= n {
                        break;
                    }
                    let cell = Rect::from_min_size(
                        pos2(row_rect.left() + col as f32 * cell_w, row_rect.top()),
                        vec2(cell_w, cell_h),
                    );
                    let it = self.items[idx].clone();
                    let resp = ui.interact(cell, Id::new(("cell", it.key())), Sense::click());
                    let selected = self.selected.contains(&it.key());
                    if selected {
                        ui.painter().rect_filled(cell.shrink(3.0), 12, p.selection);
                    } else if resp.is_pointer_button_down_on() || resp.hovered() {
                        ui.painter().rect_filled(cell.shrink(3.0), 12, p.accent_soft.gamma_multiply(0.6));
                    }
                    let icon_rect = Rect::from_center_size(pos2(cell.center().x, cell.top() + 38.0), vec2(60.0, 60.0));
                    self.paint_icon(ui, core, icon_rect, &it, 10);
                    if selected {
                        icons::paint_check(ui.painter(), icon_rect.right_top() + vec2(-4.0, 6.0), 10.0, &p);
                    }
                    let mut job =
                        egui::text::LayoutJob::simple(it.e.name.clone(), FontId::proportional(12.5), p.text, cell_w - 8.0);
                    job.wrap.max_rows = 2;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    job.halign = egui::Align::Center;
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(pos2(cell.center().x, cell.top() + 74.0), g, p.text);
                    self.handle_item(&resp, icon_rect, idx, core);
                }
            }
        });
        self.scroll_offset = out.state.offset.y;
    }
}

/// Recursive name search streaming batches of results.
fn search(
    reg: std::sync::Arc<raxel_vfs::Registry>,
    root: VPath,
    query: String,
    req: u64,
    tx: crossbeam_channel::Sender<Msg>,
    ctx: egui::Context,
) {
    let Ok(fs) = reg.get(&root.fs) else {
        Core::send(&tx, &ctx, Msg::Batch { req, items: Vec::new(), done: true });
        return;
    };
    let q = query.to_lowercase();
    let mut stack = vec![root.path.clone()];
    let mut batch = Vec::new();
    let mut last = std::time::Instant::now();
    while let Some(dir) = stack.pop() {
        let Ok(list) = fs.list(&dir) else { continue };
        let dir_vp = VPath::new(root.fs.clone(), dir.clone());
        for e in list {
            if e.is_dir() && !e.symlink {
                stack.push(raxel_vfs::join(&dir, &e.name));
            }
            if e.name.to_lowercase().contains(&q) {
                batch.push(Item { dir: dir_vp.clone(), e });
            }
        }
        if !batch.is_empty() && last.elapsed().as_millis() > 150 {
            if tx.send(Msg::Batch { req, items: std::mem::take(&mut batch), done: false }).is_err() {
                return;
            }
            ctx.request_repaint();
            last = std::time::Instant::now();
        }
    }
    Core::send(&tx, &ctx, Msg::Batch { req, items: batch, done: true });
}

pub fn category_icon(c: Category) -> char {
    match c {
        Category::Images => icons::IMAGE,
        Category::Audio => icons::MUSIC,
        Category::Video => icons::MOVIE,
        Category::Documents => icons::DESCRIPTION,
        Category::Archives => icons::FOLDER_ZIP,
        Category::Apps => icons::ANDROID,
        Category::Other => icons::FILE,
    }
}

pub fn volume_icon(v: &crate::platform::Volume) -> char {
    if v.primary {
        icons::PHONE
    } else if v.usb {
        icons::USB
    } else {
        icons::SD_CARD
    }
}

fn crumb_icon(ui: &mut Ui, icon: char, p: &Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 8, p.accent_soft);
    }
    icons::glyph(ui.painter(), rect.center(), icon, 24.0, if icon == icons::HOME { p.accent } else { p.text_dim });
    resp
}

fn chevron(ui: &mut Ui, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 40.0), Sense::hover());
    icons::glyph(ui.painter(), rect.center(), icons::CHEVRON_RIGHT, 18.0, p.text_dim.gamma_multiply(0.7));
}

fn crumb_text(ui: &mut Ui, text: &str, last: bool, p: &Palette) -> egui::Response {
    let font = if last { theme::medium(14.0) } else { FontId::proportional(14.0) };
    let color = if last { p.text } else { p.text_dim };
    let g = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x.min(220.0) + 16.0, 40.0), Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 8, p.accent_soft);
    }
    ui.painter().with_clip_rect(rect).galley(pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, color);
    resp
}

pub fn empty_state(ui: &mut Ui, icon: char, text: &str, p: &Palette) {
    let r = ui.available_rect_before_wrap();
    let c = pos2(r.center().x, r.top() + r.height() * 0.38);
    icons::glyph(ui.painter(), c, icon, 72.0, p.text_dim.gamma_multiply(0.45));
    let g = widgets::layout_truncated(ui, text, FontId::proportional(15.0), p.text_dim, r.width() - 48.0, 4);
    ui.painter().galley(pos2(c.x - g.size().x / 2.0, c.y + 52.0), g, p.text_dim);
}

/// Draws a document page thumbnail fitted into `rect` (top-aligned, whole width visible) on a light card.
fn paint_page(painter: &egui::Painter, rect: Rect, tex: &egui::TextureHandle, alpha: f32, p: &crate::ui::theme::Palette) {
    let [w, h] = tex.size();
    let aspect = w as f32 / h.max(1) as f32;
    let (pw, ph) = if aspect >= rect.width() / rect.height() {
        (rect.width(), rect.width() / aspect)
    } else {
        (rect.height() * aspect, rect.height())
    };
    let page = Rect::from_center_size(rect.center(), vec2(pw, ph));
    painter.rect_filled(page.expand(1.0), 3, p.divider.gamma_multiply(alpha));
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(tex.id(), page, uv, egui::Color32::WHITE.gamma_multiply(alpha));
}

/// True for `.../Android/data`, `.../Android/obb` and `.../Android/media`, whose subfolders
/// are named after packages.
fn is_app_dir_parent(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    ["data", "obb", "media"].iter().any(|d| {
        p.strip_suffix(d)
            .and_then(|r| r.strip_suffix("/Android/"))
            .is_some_and(|root| crate::app::is_protected_android_dir(&format!("{root}/Android/data")))
    })
}
