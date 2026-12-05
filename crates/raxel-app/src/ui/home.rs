// SPDX-License-Identifier: GPL-3.0-or-later

//! Home screen: storage volumes, media categories and services as tiles.

use egui::{Color32, FontId, Id, Rect, Sense, Ui, pos2, vec2};
use raxel_vfs::VPath;

use raxel_core::filetype::Category;

use super::albums::Albums;
use super::browser::{ListKind, Source, volume_icon};
use super::icons;
use super::theme::{self, Palette};
use super::widgets::{self, bar_height};
use crate::app::{Core, Menu, Nav, Page};
use crate::i18n::s;

enum Target {
    Dir(VPath),
    Albums(Category),
    Apps,
    Remotes,
    PcAccess,
    Cloud,
    List(ListKind, char),
}

struct Tile {
    icon: char,
    color: Color32,
    title: String,
    subtitle: String,
    gauge: Option<f32>,
    target: Target,
}

pub fn show(ui: &mut Ui, core: &mut Core) {
    let p = core.p;
    egui::Panel::top("home-bar")
        .exact_size(bar_height())
        .frame(widgets::bar_frame(&p))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if core.layout.wide {
                    ui.add_space(12.0);
                } else if widgets::icon_button(ui, icons::MENU, p.bar_text).clicked() {
                    core.drawer_open = true;
                }
                ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH, bar_height()), |ui| {
                    widgets::bar_title(ui, s().app_name, &p);
                });
                if widgets::icon_button(ui, icons::MORE_VERT, p.bar_text).clicked() {
                    core.menu = Some(Menu::HomeOverflow);
                }
            });
        });

    let tiles = tiles(core);
    egui::CentralPanel::no_frame().show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let compact = core.layout.compact_height;
            ui.add_space(if compact { 4.0 } else { 12.0 });
            let width = ui.available_width();
            let min_cell = if compact { 104.0 } else { 116.0 };
            let max_cols = if core.layout.wide { 8 } else { 6 };
            let cols = ((width / min_cell).floor() as usize).clamp(3, max_cols);
            let cell_w = width / cols as f32;
            let cell_h = if compact { 104.0 } else { 124.0 };
            for (row, chunk) in tiles.chunks(cols).enumerate() {
                let (row_rect, _) = ui.allocate_exact_size(vec2(width, cell_h), Sense::hover());
                for (col, tile) in chunk.iter().enumerate() {
                    let cell = Rect::from_min_size(
                        pos2(row_rect.left() + col as f32 * cell_w, row_rect.top()),
                        vec2(cell_w, cell_h),
                    );
                    let resp = ui.interact(cell, Id::new(("home-tile", row, col)), Sense::click());
                    paint_tile(ui, cell, tile, resp.is_pointer_button_down_on() || resp.hovered(), compact, &p);
                    if resp.clicked() {
                        match &tile.target {
                            Target::Dir(dir) => core.nav.push(Nav::OpenDir(dir.clone())),
                            Target::Cloud => core.nav.push(Nav::Push(Page::Cloud(Default::default()))),
                            Target::PcAccess => core.nav.push(Nav::Push(Page::PcAccess(Default::default()))),
                            Target::Remotes => core.nav.push(Nav::Push(Page::Remotes(Default::default()))),
                            Target::Apps => {
                                let a = crate::ui::apps::Apps::new(ui.ctx());
                                core.nav.push(Nav::Push(Page::Apps(Box::new(a))));
                            }
                            Target::Albums(cat) => {
                                let a = Albums::new(*cat, tile.title.clone(), core);
                                core.nav.push(Nav::Push(Page::Albums(a)));
                            }
                            Target::List(kind, icon) => core.nav.push(Nav::Open(Source::List {
                                title: tile.title.clone(),
                                icon: *icon,
                                kind: kind.clone(),
                            })),
                        }
                    }
                }
            }
            ui.add_space(24.0);
        });
    });
}

fn tiles(core: &Core) -> Vec<Tile> {
    let mut out = Vec::new();
    let mut volumes = core.volumes.clone();
    volumes.sort_by_key(|v| (!v.primary, v.usb));
    for v in &volumes {
        let space = core.volume_space.get(&v.path).copied();
        let subtitle = space
            .map(|sp| format!("{} / {}", s().size(sp.used()), s().size(sp.total)))
            .unwrap_or_default();
        out.push(Tile {
            icon: volume_icon(v),
            color: if v.primary { Color32::from_rgb(0x4B, 0x5D, 0x75) } else { Color32::from_rgb(0x3E, 0x7C, 0x8C) },
            title: core.volume_label(v),
            subtitle,
            gauge: space.map(|sp| sp.used_fraction()),
            target: Target::Dir(VPath::local(v.path.clone())),
        });
    }
    let primary = core.primary_volume();
    let kc = theme::kind_color;
    use raxel_core::filetype::FileKind as K;
    let idx = core.index.as_deref();
    let stat_text = |st: raxel_core::index::Stat| format!("{} ({})", s().size(st.bytes), st.count);
    let download = format!("{primary}/Download");
    out.push(Tile {
        icon: icons::DOWNLOAD,
        color: Color32::from_rgb(0x2F, 0x7D, 0xF6),
        title: s().downloads.into(),
        subtitle: idx.map(|i| stat_text(i.under(&download))).unwrap_or_default(),
        gauge: None,
        target: Target::Dir(VPath::local(download.clone())),
    });
    let sub = |c: Category| idx.map(|i| stat_text(i.stat(c))).unwrap_or_default();
    let tile = |icon, color, title: &'static str, subtitle: String, target| Tile {
        icon,
        color,
        title: title.into(),
        subtitle,
        gauge: None,
        target,
    };
    out.push(tile(icons::IMAGE, kc(K::Image), s().images, sub(Category::Images), Target::Albums(Category::Images)));
    out.push(tile(icons::MUSIC, kc(K::Audio), s().audio, sub(Category::Audio), Target::Albums(Category::Audio)));
    out.push(tile(icons::MOVIE, kc(K::Video), s().video, sub(Category::Video), Target::Albums(Category::Video)));
    out.push(tile(
        icons::DESCRIPTION,
        kc(K::Document),
        s().documents,
        sub(Category::Documents),
        Target::List(ListKind::Category(Category::Documents), icons::DESCRIPTION),
    ));
    out.push(tile(icons::ANDROID, kc(K::Apk), s().apps, String::new(), Target::Apps));
    let recent = idx.map(|i| i.recent(30, usize::MAX)).map(|v| {
        let bytes: u64 = v.iter().map(|f| f.size).sum();
        format!("{} ({})", s().size(bytes), v.len())
    });
    out.push(tile(
        icons::SCHEDULE,
        Color32::from_rgb(0x5E, 0x6A, 0x7D),
        s().recent,
        recent.unwrap_or_default(),
        Target::List(ListKind::Recent, icons::SCHEDULE),
    ));
    out.push(tile(
        icons::FOLDER_ZIP,
        kc(K::Archive),
        s().archives,
        sub(Category::Archives),
        Target::List(ListKind::Category(Category::Archives), icons::FOLDER_ZIP),
    ));
    out.push(tile(
        icons::CLOUD,
        Color32::from_rgb(0x3A, 0x9B, 0xF0),
        s().cloud,
        if core.clouds.accounts.is_empty() { String::new() } else { format!("({})", core.clouds.accounts.len()) },
        Target::Cloud,
    ));
    out.push(tile(
        icons::DNS,
        Color32::from_rgb(0x8A, 0x6A, 0x4E),
        s().remote,
        if core.remotes.is_empty() { String::new() } else { format!("({})", core.remotes.len()) },
        Target::Remotes,
    ));
    out.push(tile(
        icons::DEVICES,
        Color32::from_rgb(0x3F, 0x8F, 0x7A),
        s().pc_access,
        if core.ftp_server.is_some() { s().server_running.to_owned() } else { String::new() },
        Target::PcAccess,
    ));
    out
}

fn paint_tile(ui: &Ui, cell: Rect, t: &Tile, pressed: bool, compact: bool, p: &Palette) {
    let painter = ui.painter();
    // Compact tiles (short screens) shrink the icon and pull the labels up.
    let k = if compact { 0.8 } else { 1.0 };
    if pressed {
        painter.rect_filled(cell.shrink(4.0), 16, p.accent_soft.gamma_multiply(0.7));
    }
    let c = pos2(cell.center().x, cell.top() + 40.0 * k);
    let fill = theme::tint(t.color, p.surface, if p.dark { 0.24 } else { 0.13 });
    painter.circle_filled(c, 28.0 * k, fill);
    if let Some(f) = t.gauge {
        let ring = if f > 0.9 { p.danger } else { t.color };
        icons::paint_ring(painter, c, 31.0 * k, 3.5, f, p.divider, ring);
    }
    icons::glyph(painter, c, t.icon, 28.0 * k, t.color);
    let title = widgets::layout_truncated(ui, &t.title, FontId::proportional(13.5), p.text, cell.width() - 8.0, 1);
    painter.galley(pos2(cell.center().x - title.size().x / 2.0, cell.top() + 78.0 * k), title, p.text);
    if !t.subtitle.is_empty() {
        let sub = widgets::layout_truncated(ui, &t.subtitle, FontId::proportional(11.5), p.text_dim, cell.width() - 6.0, 1);
        painter.galley(pos2(cell.center().x - sub.size().x / 2.0, cell.top() + 78.0 * k + 19.0), sub, p.text_dim);
    }
}
