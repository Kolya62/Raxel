// SPDX-License-Identifier: GPL-3.0-or-later

//! Installed apps: launch, uninstall, app settings, APK backup.

use std::collections::HashMap;

use crossbeam_channel::{Receiver, unbounded};
use egui::{ColorImage, FontId, Id, Rect, RichText, Sense, TextureHandle, TextureOptions, Ui, pos2, vec2};
use raxel_core::jobs::JobKind;
use raxel_vfs::VPath;

use super::icons;
use super::theme;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;
use crate::platform::{self, AppInfo};

const ICON: i32 = 96;

enum Msg {
    List(Vec<AppInfo>),
    Icon(String, Option<ColorImage>),
}

pub struct Apps {
    apps: Option<Vec<AppInfo>>,
    show_system: bool,
    filter: String,
    icons: HashMap<String, Option<TextureHandle>>,
    rx: Receiver<Msg>,
    tx: crossbeam_channel::Sender<Msg>,
    icon_queue: Option<crossbeam_channel::Sender<String>>,
    selected: Option<AppInfo>,
}

impl Apps {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = unbounded();
        let mut a = Self {
            apps: None,
            show_system: false,
            filter: String::new(),
            icons: HashMap::new(),
            rx,
            tx,
            icon_queue: None,
            selected: None,
        };
        a.reload(ctx);
        a
    }

    fn reload(&mut self, ctx: &egui::Context) {
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let mut apps = platform::list_apps();
            apps.sort_by_key(|a| a.label.to_lowercase());
            let _ = tx.send(Msg::List(apps));
            ctx2.request_repaint();
        });
        // One worker fetching icons in request order.
        let (qtx, qrx) = unbounded::<String>();
        let tx = self.tx.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(pkg) = qrx.recv() {
                let img = platform::app_icon(&pkg, ICON)
                    .map(|rgba| ColorImage::from_rgba_unmultiplied([ICON as usize, ICON as usize], &rgba));
                if tx.send(Msg::Icon(pkg, img)).is_err() {
                    return;
                }
                ctx2.request_repaint();
            }
        });
        self.icon_queue = Some(qtx);
    }

    fn icon(&mut self, pkg: &str) -> Option<TextureHandle> {
        if let Some(t) = self.icons.get(pkg) {
            return t.clone();
        }
        self.icons.insert(pkg.to_owned(), None);
        if let Some(q) = &self.icon_queue {
            let _ = q.send(pkg.to_owned());
        }
        None
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let ctx = ui.ctx().clone();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::List(l) => self.apps = Some(l),
                Msg::Icon(pkg, img) => {
                    let t = img.map(|i| ctx.load_texture(format!("app:{pkg}"), i, TextureOptions::LINEAR));
                    self.icons.insert(pkg, t);
                }
            }
        }
        let p = core.p;
        egui::Panel::top("apps-bar")
            .exact_size(bar_height())
            .frame(widgets::bar_frame(&p))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                        core.nav.push(Nav::Pop);
                    }
                    ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH, bar_height()), |ui| {
                        widgets::bar_title(ui, s().apps, &p);
                    });
                    if widgets::icon_button(ui, icons::REFRESH, p.bar_text).clicked() {
                        self.apps = None;
                        self.icons.clear();
                        self.reload(&ctx);
                    }
                });
            });
        egui::Panel::top("apps-filter")
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(12, 8)))
            .show_separator_line(false)
            .show(ui, |ui| {
                widgets::text_field(ui, Id::new("apps-filter"), &mut self.filter, s().search, &p);
                if widgets::choice_row(ui, s().system_apps, self.show_system, false, &p).clicked() {
                    self.show_system = !self.show_system;
                }
            });

        let mut clicked: Option<AppInfo> = None;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(apps) = &self.apps else {
                widgets::progress_bar(ui, None, &p);
                return;
            };
            let f = self.filter.to_lowercase();
            let list: Vec<AppInfo> = apps
                .iter()
                .filter(|a| self.show_system || !a.system)
                .filter(|a| f.is_empty() || a.label.to_lowercase().contains(&f) || a.package.contains(&f))
                .cloned()
                .collect();
            if list.is_empty() {
                super::browser::empty_state(ui, icons::ANDROID, s().empty_folder, &p);
                return;
            }
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 64.0, list.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let a = &list[i];
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                    if resp.is_pointer_button_down_on() || resp.hovered() {
                        ui.painter().rect_filled(row, 0, p.accent_soft.gamma_multiply(0.6));
                    }
                    let ir = Rect::from_center_size(pos2(row.left() + 36.0, row.center().y), vec2(42.0, 42.0));
                    match self.icon(&a.package) {
                        Some(t) => {
                            ui.painter().image(t.id(), ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
                        }
                        None => icons::paint_file(ui.painter(), ir, raxel_core::filetype::FileKind::Apk, &p),
                    }
                    let tx = row.left() + 72.0;
                    let w = row.right() - tx - 16.0;
                    let g = widgets::layout_truncated(ui, &a.label, FontId::proportional(15.5), p.text, w - 70.0, 1);
                    ui.painter().galley(pos2(tx, row.center().y - 20.0), g, p.text);
                    let sub = format!("{} · {}", a.version, a.package);
                    let g = widgets::layout_truncated(ui, &sub, FontId::proportional(12.0), p.text_dim, w - 70.0, 1);
                    ui.painter().galley(pos2(tx, row.center().y + 3.0), g, p.text_dim);
                    let g = ui.painter().layout_no_wrap(s().size(a.apk_bytes), FontId::proportional(12.5), p.text_dim);
                    ui.painter().galley(pos2(row.right() - 16.0 - g.size().x, row.center().y - 8.0), g, p.text_dim);
                    ui.painter().line_segment(
                        [pos2(tx, row.bottom() - 0.5), pos2(row.right(), row.bottom() - 0.5)],
                        egui::Stroke::new(1.0, p.divider),
                    );
                    if resp.clicked() {
                        clicked = Some(a.clone());
                    }
                }
            });
        });
        if clicked.is_some() {
            self.selected = clicked;
        }
        self.actions(&ctx, core);
    }

    fn actions(&mut self, ctx: &egui::Context, core: &mut Core) {
        let Some(app) = self.selected.clone() else { return };
        let p = core.p;
        let mut close = false;
        let resp = egui::Modal::new(Id::new("app-actions"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(16)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(240.0, 400.0));
                ui.horizontal(|ui| {
                    if let Some(Some(t)) = self.icons.get(&app.package) {
                        let (r, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                        ui.painter().image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&app.label).font(theme::medium(17.0)).color(p.text));
                        ui.label(RichText::new(format!("{} · {}", app.version, s().size(app.apk_bytes))).small().color(p.text_dim));
                    });
                });
                ui.add_space(8.0);
                if widgets::menu_row(ui, Some(icons::OPEN_IN_NEW), s().open, &p).clicked() {
                    if !platform::launch_app(&app.package) {
                        core.toast(s().no_app_to_open);
                    }
                    close = true;
                }
                if widgets::menu_row(ui, Some(icons::ARCHIVE), s().backup_apk, &p).clicked() {
                    backup(core, &app);
                    close = true;
                }
                if widgets::menu_row(ui, Some(icons::INFO), s().app_info, &p).clicked() {
                    platform::open_app_settings(&app.package);
                    close = true;
                }
                if core.registry.get(raxel_vfs::RootFs::ID).is_ok() {
                    let pkg = raxel_vfs::sh_quote(&app.package);
                    if widgets::menu_row(ui, Some(icons::CANCEL), s().force_stop, &p).clicked() {
                        core.root_shell(format!("am force-stop {pkg}"));
                        close = true;
                    }
                    if widgets::menu_row(ui, Some(icons::DELETE), s().clear_data, &p).clicked() {
                        core.root_shell(format!("pm clear {pkg}"));
                        close = true;
                    }
                }
                if !app.system && widgets::menu_row(ui, Some(icons::DELETE), s().uninstall, &p).clicked() {
                    platform::uninstall_app(&app.package);
                    close = true;
                }
            });
        if close || resp.should_close() {
            self.selected = None;
        }
    }
}

/// Copies the app's APK (or a zip of all split APKs) to `<primary>/Raxel/Backups`.
fn backup(core: &mut Core, app: &AppInfo) {
    let dir = VPath::local(format!("{}/Raxel/Backups", core.primary_volume()));
    let safe: String = app.label.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
    let base = format!("{}_{}", safe.trim(), app.version);
    let apks: Vec<VPath> = app.apks.iter().map(|p| VPath::local(p.clone())).collect();
    let dest_dir = dir.clone();
    let job = core.jobs.spawn(JobKind::Copy, Some(dir.clone()), move |ctx| {
        std::fs::create_dir_all(&dest_dir.path)?;
        if apks.len() == 1 {
            let target = raxel_vfs::join(&dest_dir.path, &format!("{base}.apk"));
            let fs = ctx.registry.get(raxel_vfs::LocalFs::ID)?;
            let size = fs.stat(&apks[0].path)?.size;
            ctx.update(|s| {
                s.total_bytes = size;
                s.total_items = 1;
                s.current = format!("{base}.apk");
                s.phase = raxel_core::jobs::Phase::Running;
            });
            let mut r = fs.open_read(&apks[0].path)?;
            let mut w = fs.create(&target)?;
            ctx.pump(&mut r, &mut w)?;
            ctx.created(VPath::local(target));
            Ok(())
        } else {
            let target = std::path::PathBuf::from(raxel_vfs::join(&dest_dir.path, &format!("{base}.apks")));
            raxel_core::archive::compress(ctx, &apks, &target, &Default::default())
        }
    });
    core.watch_job(job, vec![dir]);
}
