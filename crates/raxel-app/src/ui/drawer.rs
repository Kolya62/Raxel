// SPDX-License-Identifier: GPL-3.0-or-later

//! Navigation drawer sliding in from the left.

use egui::{Align2, FontId, Id, Rect, Sense, pos2, vec2};
use raxel_vfs::VPath;

use super::browser::volume_icon;
use super::icons;
use super::theme;
use super::widgets;
use crate::app::{Core, Nav, Page};
use crate::i18n::s;

pub fn show(ctx: &egui::Context, core: &mut Core) {
    let t = ctx.animate_bool_with_time(Id::new("drawer-anim"), core.drawer_open, 0.18);
    if t <= 0.0 {
        return;
    }
    let p = core.p;
    let screen = ctx.content_rect();
    let width = (screen.width() * 0.82).min(320.0);

    // Scrim.
    // The scrim sits one layer below the drawer so it never covers it.
    let scrim = egui::Area::new(Id::new("drawer-scrim")).fixed_pos(screen.min).order(egui::Order::Middle);
    scrim.show(ctx, |ui| {
        let resp = ui.allocate_rect(screen, Sense::click_and_drag());
        ui.painter().rect_filled(screen, 0, p.scrim.gamma_multiply(t));
        if resp.clicked() || resp.drag_stopped() {
            core.drawer_open = false;
        }
    });

    let x = screen.left() - width * (1.0 - t);
    let mut go: Option<Nav> = None;
    egui::Area::new(Id::new("drawer"))
        .fixed_pos(pos2(x, screen.top()))
        .order(egui::Order::Foreground)
        // Areas are clamped to the screen by default, which pinned the header
        // in place while the body (painted at `x`) slid in separately.
        .constrain(false)
        .sizing_pass(false)
        .show(ctx, |ui| {
            let rect = Rect::from_min_size(pos2(x, screen.top()), vec2(width, screen.height()));
            ui.painter().rect_filled(rect, 0, p.surface);
            ui.set_min_size(rect.size());
            ui.set_max_width(width);
            // Header.
            let head_h = if core.layout.compact_height { widgets::bar_height() } else { 96.0 };
            let (head, _) = ui.allocate_exact_size(vec2(width, head_h + core.inset_top), Sense::hover());
            ui.painter().rect_filled(head, 0, p.bar);
            ui.painter().text(
                head.left_bottom() + vec2(20.0, if core.layout.compact_height { -12.0 } else { -22.0 }),
                Align2::LEFT_BOTTOM,
                s().app_name,
                theme::medium(if core.layout.compact_height { 20.0 } else { 24.0 }),
                p.bar_text,
            );
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(screen.height() - head_h - core.inset_top - 14.0).show(ui, |ui| {
                ui.set_width(width);
                go = entries(ui, core, &p);
            });
        });
    if let Some(n) = go {
        core.drawer_open = false;
        if !matches!(n, Nav::Home) {
            core.nav.push(Nav::Home);
        }
        core.nav.push(n);
    }
}

/// Navigation entries shared by the slide-in drawer and the docked panel.
fn entries(ui: &mut egui::Ui, core: &mut Core, p: &theme::Palette) -> Option<Nav> {
    let p = *p;
    let mut go = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    if widgets::menu_row(ui, Some(icons::HOME), s().app_name, &p).clicked() {
        go = Some(Nav::Home);
    }
    let volumes = core.volumes.clone();
    for v in &volumes {
        let label = core.volume_label(v);
        if widgets::menu_row(ui, Some(volume_icon(v)), &label, &p).clicked() {
            go = Some(Nav::OpenDir(VPath::local(v.path.clone())));
        }
    }
    let primary = core.primary_volume();
    if widgets::menu_row(ui, Some(icons::DOWNLOAD), s().downloads, &p).clicked() {
        go = Some(Nav::OpenDir(VPath::local(format!("{primary}/Download"))));
    }
    if core.registry.get(raxel_vfs::RootFs::ID).is_ok() {
        if widgets::menu_row(ui, Some(icons::LOCK), s().root_su, &p).clicked() {
            go = Some(Nav::OpenDir(VPath::new(raxel_vfs::RootFs::ID, "/")));
        }
    } else if widgets::menu_row(ui, Some(icons::STORAGE), s().root, &p).clicked() {
        go = Some(Nav::OpenDir(VPath::local("/")));
    }
    if !core.settings.bookmarks.is_empty() {
        section(ui, s().bookmarks, &p);
        for b in core.settings.bookmarks.clone() {
            let name = raxel_vfs::file_name(&b).to_owned();
            if widgets::menu_row(ui, Some(icons::BOOKMARK), &name, &p).clicked() {
                go = Some(Nav::OpenDir(VPath::local(b)));
            }
        }
    }
    section(ui, "", &p);
    if widgets::menu_row(ui, Some(icons::PIE_CHART), s().analyze, &p).clicked() {
        go = Some(Nav::Push(Page::Analyzer));
    }
    if widgets::menu_row(ui, Some(icons::SETTINGS), s().settings, &p).clicked() {
        go = Some(Nav::Push(Page::Settings));
    }
    go
}

/// Navigation docked at the left on wide screens (tablets).
pub fn docked(ui: &mut egui::Ui, core: &mut Core) {
    let p = core.p;
    let w = 260.0;
    egui::Panel::left("nav-docked")
        .exact_size(w)
        .resizable(false)
        .frame(egui::Frame::new().fill(p.surface))
        .show_separator_line(true)
        .show(ui, |ui| {
            let (head, _) = ui.allocate_exact_size(vec2(w, widgets::bar_height()), Sense::hover());
            ui.painter().rect_filled(head, 0, p.bar);
            ui.painter().text(head.left_center() + vec2(20.0, 0.0), Align2::LEFT_CENTER, s().app_name, theme::medium(20.0), p.bar_text);
            ui.add_space(8.0);
            let go = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| entries(ui, core, &p)).inner;
            if let Some(n) = go {
                if !matches!(n, Nav::Home) {
                    core.nav.push(Nav::Home);
                }
                core.nav.push(n);
            }
        });
}

fn section(ui: &mut egui::Ui, title: &str, p: &theme::Palette) {
    ui.add_space(6.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), if title.is_empty() { 9.0 } else { 34.0 }), Sense::hover());
    ui.painter().line_segment([r.left_top(), r.right_top()], egui::Stroke::new(1.0, p.divider));
    if !title.is_empty() {
        ui.painter().text(r.left_center() + vec2(16.0, 4.0), Align2::LEFT_CENTER, title, FontId::proportional(13.0), p.text_dim);
    }
}
