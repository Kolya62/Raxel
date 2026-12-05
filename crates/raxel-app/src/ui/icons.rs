// SPDX-License-Identifier: GPL-3.0-or-later

//! Glyphs (Material Icons Round, Apache-2.0) and Raxel's own vector file/folder art.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use raxel_core::filetype::FileKind;

use super::theme::{self, Palette};

pub const FOLDER: char = '\u{e2c7}';
pub const FOLDER_OPEN: char = '\u{e2c8}';
pub const SEARCH: char = '\u{e8b6}';
pub const MORE_VERT: char = '\u{e5d4}';
pub const MENU: char = '\u{e5d2}';
pub const HOME: char = '\u{e88a}';
pub const SD_CARD: char = '\u{e623}';
pub const USB: char = '\u{e1e0}';
pub const DOWNLOAD: char = '\u{f090}';
pub const IMAGE: char = '\u{e3f4}';
pub const MUSIC: char = '\u{e405}';
pub const MOVIE: char = '\u{e02c}';
pub const DESCRIPTION: char = '\u{e873}';
pub const ANDROID: char = '\u{e859}';
pub const SCHEDULE: char = '\u{e8b5}';
pub const CLOUD: char = '\u{e2bd}';
pub const DNS: char = '\u{e875}';
pub const COMPUTER: char = '\u{e30a}';
pub const COPY: char = '\u{f08a}';
pub const CUT: char = '\u{f08b}';
pub const DELETE: char = '\u{e872}';
pub const RENAME: char = '\u{e9a2}';
pub const SHARE: char = '\u{e80d}';
pub const SELECT_ALL: char = '\u{e162}';
pub const CLOSE: char = '\u{e5cd}';
pub const CHECK: char = '\u{e5ca}';
pub const BACK: char = '\u{e5c4}';
pub const SORT: char = '\u{e164}';
pub const GRID: char = '\u{e9b0}';
pub const LIST: char = '\u{e8ef}';
pub const INFO: char = '\u{e88e}';
pub const NEW_FOLDER: char = '\u{e2cc}';
pub const NOTE_ADD: char = '\u{e89c}';
pub const ARCHIVE: char = '\u{e149}';
pub const UNARCHIVE: char = '\u{e169}';
pub const BOOKMARK: char = '\u{e866}';
pub const BOOKMARK_BORDER: char = '\u{e867}';
pub const SETTINGS: char = '\u{e8b8}';
pub const STORAGE: char = '\u{e1db}';
pub const CAMERA: char = '\u{e412}';
pub const BLUETOOTH: char = '\u{e1a7}';
pub const PDF: char = '\u{e415}';
pub const TABLE: char = '\u{e265}';
pub const SLIDESHOW: char = '\u{e41b}';
pub const ARTICLE: char = '\u{ef42}';
pub const CODE: char = '\u{e86f}';
pub const FONT: char = '\u{e167}';
pub const BOOK: char = '\u{ea19}';
pub const FILE: char = '\u{e24d}';
pub const AUDIOTRACK: char = '\u{e3a1}';
pub const VIDEOCAM: char = '\u{e04b}';
pub const FOLDER_ZIP: char = '\u{eb2c}';
pub const PHONE: char = '\u{e324}';
pub const CHEVRON_RIGHT: char = '\u{e5cc}';
pub const PLAY: char = '\u{e037}';
pub const PAUSE: char = '\u{e034}';
pub const SKIP_NEXT: char = '\u{e044}';
pub const SKIP_PREV: char = '\u{e045}';
pub const SHUFFLE: char = '\u{e043}';
pub const REPEAT: char = '\u{e040}';
pub const EQUALIZER: char = '\u{e01d}';
pub const LOCK: char = '\u{e897}';
pub const VISIBILITY: char = '\u{e8f4}';
pub const VISIBILITY_OFF: char = '\u{e8f5}';
pub const REFRESH: char = '\u{e5d5}';
pub const ADD: char = '\u{e145}';
pub const EDIT: char = '\u{e3c9}';
pub const OPEN_IN_NEW: char = '\u{e89e}';
pub const PASTE: char = '\u{f098}';
pub const CANCEL: char = '\u{e5c9}';
pub const WARNING: char = '\u{e002}';
pub const ERROR: char = '\u{e000}';
pub const HISTORY: char = '\u{e889}';
pub const PIE_CHART: char = '\u{e6c4}';
pub const NOTIFICATIONS: char = '\u{e7f4}';
pub const PODCASTS: char = '\u{f048}';
pub const ALARM: char = '\u{e855}';
pub const APPS: char = '\u{e5c3}';
pub const ARROW_UP: char = '\u{e5d8}';
pub const ARROW_DOWN: char = '\u{e5db}';
pub const CHECK_BOX: char = '\u{e834}';
pub const CHECK_BOX_BLANK: char = '\u{e835}';
pub const RADIO_ON: char = '\u{e837}';
pub const RADIO_OFF: char = '\u{e836}';
pub const WIFI: char = '\u{e63e}';
pub const LAN: char = '\u{eb2f}';
pub const INSTALL: char = '\u{eb72}';
pub const DEVICES: char = '\u{e1b1}';
pub const HEADPHONES: char = '\u{f01f}';
pub const PHOTO_LIBRARY: char = '\u{e413}';
pub const VIDEO_LIBRARY: char = '\u{e04a}';
pub const LIBRARY_MUSIC: char = '\u{e030}';
pub const RINGTONE: char = '\u{e7f4}';
pub const WRAP: char = '\u{e25b}';
pub const REPLAY10: char = '\u{e059}';
pub const FORWARD10: char = '\u{e056}';
pub const FULLSCREEN: char = '\u{e5d0}';
pub const FULLSCREEN_EXIT: char = '\u{e5d1}';

pub fn glyph(painter: &Painter, center: Pos2, icon: char, size: f32, color: Color32) {
    painter.text(center, Align2::CENTER_CENTER, icon, theme::icons(size), color);
}

/// Glyph for a file type.
pub fn kind_glyph(kind: FileKind) -> char {
    match kind {
        FileKind::Folder => FOLDER,
        FileKind::Image => IMAGE,
        FileKind::Audio => MUSIC,
        FileKind::Video => MOVIE,
        FileKind::Text => ARTICLE,
        FileKind::Document => DESCRIPTION,
        FileKind::Spreadsheet => TABLE,
        FileKind::Presentation => SLIDESHOW,
        FileKind::Pdf => PDF,
        FileKind::Archive => FOLDER_ZIP,
        FileKind::Apk => ANDROID,
        FileKind::Code => CODE,
        FileKind::Ebook => BOOK,
        FileKind::Font => FONT,
        FileKind::Other => FILE,
    }
}

/// Badge for well-known folder names (DCIM, Music, Download…).
pub fn folder_badge(name: &str) -> Option<char> {
    Some(match name.to_ascii_lowercase().as_str() {
        "dcim" | "camera" => CAMERA,
        "download" | "downloads" => DOWNLOAD,
        "music" | "audiobooks" => MUSIC,
        "movies" | "video" | "videos" => MOVIE,
        "pictures" | "screenshots" | "images" => IMAGE,
        "documents" | "docs" => DESCRIPTION,
        "bluetooth" => BLUETOOTH,
        "podcasts" => PODCASTS,
        "alarms" => ALARM,
        "ringtones" | "notifications" => NOTIFICATIONS,
        "android" => ANDROID,
        _ => return None,
    })
}

/// Raxel folder art: a flat rounded folder with a raised tab and an optional badge glyph.
pub fn paint_folder(painter: &Painter, rect: Rect, badge: Option<char>, p: &Palette) {
    let s = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), vec2(s, s * 0.82));
    let rad = (s * 0.09) as u8;
    // Tab on the left.
    let tab = Rect::from_min_size(r.min, vec2(s * 0.46, s * 0.24));
    painter.rect_filled(tab, CornerRadius::same(rad), p.folder_tab);
    // Body.
    let body = Rect::from_min_max(pos2(r.min.x, r.min.y + s * 0.12), r.max);
    painter.rect_filled(body, CornerRadius::same(rad), p.folder);
    // Subtle highlight strip.
    let strip = Rect::from_min_max(pos2(body.min.x, body.min.y), pos2(body.max.x, body.min.y + s * 0.06));
    painter.rect_filled(
        strip,
        CornerRadius { nw: rad, ne: rad, sw: 0, se: 0 },
        Color32::from_white_alpha(38),
    );
    if let Some(g) = badge {
        glyph(painter, body.center() + vec2(0.0, s * 0.03), g, s * 0.36, Color32::from_white_alpha(235));
    }
}

/// Maps unit coordinates (-1..1) inside `r` to screen space.
struct U(Rect);

impl U {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        let c = self.0.center();
        pos2(c.x + x * self.0.width() / 2.0, c.y + y * self.0.height() / 2.0)
    }
    fn s(&self) -> f32 {
        self.0.width() / 2.0
    }
    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_two_pos(self.p(x0, y0), self.p(x1, y1))
    }
    fn poly(&self, painter: &Painter, pts: &[(f32, f32)], c: Color32) {
        painter.add(Shape::convex_polygon(pts.iter().map(|&(x, y)| self.p(x, y)).collect(), c, Stroke::NONE));
    }
    fn line(&self, painter: &Painter, pts: &[(f32, f32)], w: f32, c: Color32) {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| self.p(x, y)).collect();
        painter.add(Shape::line(pts, Stroke::new(w * self.s(), c)));
    }
}

/// The pictogram for each file type, drawn in colour `c` inside `u`.
fn pictogram(painter: &Painter, u: &U, kind: FileKind, c: Color32, bg: Color32) {
    let w = 0.16;
    match kind {
        FileKind::Image => {
            painter.rect_stroke(u.rect(-0.9, -0.75, 0.9, 0.75), CornerRadius::same((u.s() * 0.2) as u8), Stroke::new(u.s() * 0.13, c), egui::StrokeKind::Inside);
            u.poly(painter, &[(-0.7, 0.55), (-0.2, -0.15), (0.25, 0.55)], c);
            u.poly(painter, &[(0.0, 0.55), (0.35, 0.05), (0.7, 0.55)], c);
            painter.circle_filled(u.p(0.4, -0.35), u.s() * 0.16, c);
        }
        FileKind::Audio => {
            painter.circle_filled(u.p(-0.4, 0.55), u.s() * 0.28, c);
            painter.circle_filled(u.p(0.5, 0.4), u.s() * 0.28, c);
            u.line(painter, &[(-0.15, 0.55), (-0.15, -0.6)], w, c);
            u.line(painter, &[(0.75, 0.4), (0.75, -0.8)], w, c);
            u.poly(painter, &[(-0.23, -0.6), (0.83, -0.85), (0.83, -0.5), (-0.23, -0.25)], c);
        }
        FileKind::Video => {
            painter.rect_filled(u.rect(-0.95, -0.7, 0.95, 0.7), CornerRadius::same((u.s() * 0.22) as u8), c);
            for i in 0..4 {
                let x = -0.75 + i as f32 * 0.5;
                painter.rect_filled(u.rect(x - 0.1, -0.62, x + 0.1, -0.48), 1, bg);
                painter.rect_filled(u.rect(x - 0.1, 0.48, x + 0.1, 0.62), 1, bg);
            }
            u.poly(painter, &[(-0.25, -0.3), (0.35, 0.0), (-0.25, 0.3)], bg);
        }
        FileKind::Text | FileKind::Other => {
            let lens: &[f32] = if kind == FileKind::Text { &[1.0, 0.7, 0.9, 0.5] } else { &[0.0] };
            for (i, l) in lens.iter().enumerate() {
                if *l > 0.0 {
                    let y = -0.6 + i as f32 * 0.4;
                    u.line(painter, &[(-0.8, y), (-0.8 + 1.6 * l, y)], w, c);
                }
            }
            if kind == FileKind::Other {
                for x in [-0.5, 0.0, 0.5] {
                    painter.circle_filled(u.p(x, 0.0), u.s() * 0.13, c);
                }
            }
        }
        FileKind::Document => {
            painter.rect_filled(u.rect(-0.8, -0.8, 0.8, -0.4), 2, c);
            for (i, l) in [1.0, 1.0, 0.6].iter().enumerate() {
                let y = -0.05 + i as f32 * 0.35;
                u.line(painter, &[(-0.8, y), (-0.8 + 1.6 * l, y)], w * 0.8, c);
            }
        }
        FileKind::Spreadsheet => {
            let st = Stroke::new(u.s() * 0.11, c);
            painter.rect_stroke(u.rect(-0.85, -0.75, 0.85, 0.75), 2, st, egui::StrokeKind::Inside);
            painter.rect_filled(u.rect(-0.85, -0.75, 0.85, -0.3), 2, c);
            for x in [-0.28, 0.28] {
                u.line(painter, &[(x, -0.75), (x, 0.75)], 0.1, c);
            }
            for y in [0.15, 0.45] {
                u.line(painter, &[(-0.85, y), (0.85, y)], 0.1, c);
            }
        }
        FileKind::Presentation => {
            painter.rect_stroke(u.rect(-0.9, -0.8, 0.9, 0.35), 2, Stroke::new(u.s() * 0.12, c), egui::StrokeKind::Inside);
            u.line(painter, &[(0.0, 0.35), (0.0, 0.6)], w, c);
            u.line(painter, &[(-0.4, 0.85), (0.0, 0.6), (0.4, 0.85)], w, c);
            for (i, h) in [0.3, 0.55, 0.8].iter().enumerate() {
                let x = -0.45 + i as f32 * 0.35;
                painter.rect_filled(u.rect(x - 0.1, 0.15 - h * 0.7, x + 0.1, 0.15), 1, c);
            }
        }
        FileKind::Pdf => {
            // Printed page with a seal ribbon.
            for (i, l) in [1.0, 0.8, 0.5].iter().enumerate() {
                let y = -0.7 + i as f32 * 0.35;
                u.line(painter, &[(-0.85, y), (-0.85 + 1.7 * l, y)], w * 0.8, c);
            }
            u.poly(painter, &[(0.2, 0.35), (0.45, 0.35), (0.45, 0.95), (0.325, 0.8), (0.2, 0.95)], c);
            painter.circle_filled(u.p(0.33, 0.3), u.s() * 0.32, c);
            painter.circle_filled(u.p(0.33, 0.3), u.s() * 0.13, bg);
        }
        FileKind::Archive => {
            painter.rect_filled(u.rect(-0.22, -0.95, 0.22, 0.95), 0, theme::tint(c, bg, 0.35));
            for i in 0..5 {
                let y = -0.9 + i as f32 * 0.28;
                let x = if i % 2 == 0 { -0.24 } else { 0.0 };
                painter.rect_filled(u.rect(x, y, x + 0.24, y + 0.16), 0, c);
            }
            painter.rect_filled(u.rect(-0.38, 0.45, 0.38, 0.95), CornerRadius::same((u.s() * 0.12) as u8), c);
            painter.rect_filled(u.rect(-0.18, 0.62, 0.18, 0.8), 1, bg);
        }
        FileKind::Apk => {
            // Package cube.
            u.poly(painter, &[(0.0, -0.85), (0.8, -0.45), (0.0, -0.05), (-0.8, -0.45)], c);
            u.poly(painter, &[(-0.8, -0.3), (-0.08, 0.08), (-0.08, 0.9), (-0.8, 0.5)], theme::tint(c, bg, 0.75));
            u.poly(painter, &[(0.08, 0.08), (0.8, -0.3), (0.8, 0.5), (0.08, 0.9)], theme::tint(c, bg, 0.5));
        }
        FileKind::Code => {
            u.line(painter, &[(-0.35, -0.5), (-0.85, 0.0), (-0.35, 0.5)], w, c);
            u.line(painter, &[(0.35, -0.5), (0.85, 0.0), (0.35, 0.5)], w, c);
            u.line(painter, &[(0.15, -0.7), (-0.15, 0.7)], w, c);
        }
        FileKind::Ebook => {
            u.poly(painter, &[(-0.9, -0.6), (-0.06, -0.45), (-0.06, 0.75), (-0.9, 0.6)], c);
            u.poly(painter, &[(0.06, -0.45), (0.9, -0.6), (0.9, 0.6), (0.06, 0.75)], theme::tint(c, bg, 0.7));
        }
        FileKind::Font => {
            painter.text(u.0.center(), Align2::CENTER_CENTER, "Aa", theme::medium(u.s() * 1.3), c);
        }
        FileKind::Folder => {}
    }
}

/// Raxel file art: a page with a folded corner, a per-type pictogram and,
/// when there is room, the file extension on a coloured band.
pub fn paint_file_ext(painter: &Painter, rect: Rect, kind: FileKind, ext: Option<&str>, p: &Palette) {
    let s = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), vec2(s * 0.78, s * 0.96));
    let c = theme::kind_color(kind);
    let fill = theme::tint(c, p.surface, if p.dark { 0.2 } else { 0.12 });
    let fold = s * 0.24;
    let page = vec![
        r.min,
        pos2(r.max.x - fold, r.min.y),
        pos2(r.max.x, r.min.y + fold),
        r.max,
        pos2(r.min.x, r.max.y),
    ];
    painter.add(Shape::convex_polygon(page, fill, Stroke::new((s * 0.03).max(1.0), theme::tint(c, p.surface, 0.55))));
    painter.add(Shape::convex_polygon(
        vec![pos2(r.max.x - fold, r.min.y), pos2(r.max.x - fold, r.min.y + fold), pos2(r.max.x, r.min.y + fold)],
        theme::tint(c, p.surface, 0.6),
        Stroke::NONE,
    ));
    let label = ext.filter(|e| s >= 30.0 && !e.is_empty() && e.len() <= 5).map(|e| e.to_ascii_uppercase());
    let pic_c = r.center() - vec2(0.0, if label.is_some() { s * 0.1 } else { 0.0 });
    let u = U(Rect::from_center_size(pic_c, vec2(s * 0.46, s * 0.46)));
    pictogram(painter, &u, kind, c, fill);
    if let Some(l) = label {
        let band = Rect::from_min_max(pos2(r.min.x - s * 0.04, r.max.y - s * 0.3), pos2(r.max.x - s * 0.08, r.max.y - s * 0.1));
        painter.rect_filled(band, CornerRadius::same((s * 0.04) as u8), c);
        let size = (band.height() * 0.78).min(band.width() / (l.len() as f32 * 0.62));
        painter.text(band.center(), Align2::CENTER_CENTER, l, theme::medium(size), Color32::WHITE);
    }
}

pub fn paint_file(painter: &Painter, rect: Rect, kind: FileKind, p: &Palette) {
    paint_file_ext(painter, rect, kind, None, p);
}

pub fn paint_entry_icon(painter: &Painter, rect: Rect, kind: FileKind, name: &str, p: &Palette) {
    if kind == FileKind::Folder {
        paint_folder(painter, rect, folder_badge(name), p);
    } else {
        let ext = raxel_core::filetype::extension(name);
        paint_file_ext(painter, rect, kind, ext.as_deref(), p);
    }
}

/// Raxel's own marks for cloud services (not the providers' logos): a disc in
/// the service colour with a distinct white pictogram.
pub fn paint_cloud(painter: &Painter, center: Pos2, radius: f32, prov: raxel_net::cloud::Provider) {
    use raxel_net::cloud::Provider;
    let color = cloud_color(prov);
    painter.circle_filled(center, radius, color);
    let u = U(Rect::from_center_size(center, vec2(radius * 1.1, radius * 1.1)));
    let w = Color32::WHITE;
    match prov {
        Provider::Dropbox => {
            // Open box seen from above.
            u.poly(painter, &[(-0.8, -0.15), (0.0, 0.25), (0.0, 0.95), (-0.8, 0.55)], w);
            u.poly(painter, &[(0.0, 0.25), (0.8, -0.15), (0.8, 0.55), (0.0, 0.95)], theme::tint(w, color, 0.8));
            u.poly(painter, &[(-0.8, -0.15), (-0.35, -0.75), (0.45, -0.35), (0.0, 0.25)], theme::tint(w, color, 0.55));
            u.poly(painter, &[(0.0, 0.25), (0.45, -0.35), (0.95, -0.55), (0.8, -0.15)], theme::tint(w, color, 0.55));
        }
        Provider::GoogleDrive => {
            // Hard drive with a status light.
            painter.rect_filled(u.rect(-0.9, -0.15, 0.9, 0.65), CornerRadius::same((radius * 0.15) as u8), w);
            u.poly(painter, &[(-0.9, -0.15), (-0.5, -0.75), (0.5, -0.75), (0.9, -0.15)], theme::tint(w, color, 0.7));
            painter.circle_filled(u.p(0.55, 0.25), radius * 0.1, color);
            u.line(painter, &[(-0.6, 0.25), (0.15, 0.25)], 0.12, color);
        }
        Provider::YandexDisk => {
            // Flying saucer: a disc with a dome.
            painter.circle_filled(u.p(0.0, -0.05), u.s() * 0.42, theme::tint(w, color, 0.75));
            painter.add(Shape::convex_polygon(
                (0..=24).map(|i| {
                    let a = i as f32 / 24.0 * std::f32::consts::TAU;
                    u.p(0.95 * a.cos(), 0.2 + 0.32 * a.sin())
                }).collect(),
                w,
                Stroke::NONE,
            ));
            painter.circle_filled(u.p(0.0, 0.2), u.s() * 0.12, color);
        }
        Provider::Box => {
            // Closed parcel with tape.
            painter.rect_filled(u.rect(-0.8, -0.6, 0.8, 0.75), CornerRadius::same((radius * 0.1) as u8), w);
            painter.rect_filled(u.rect(-0.8, -0.6, 0.8, -0.25), 0, theme::tint(w, color, 0.7));
            painter.rect_filled(u.rect(-0.14, -0.6, 0.14, 0.75), 0, theme::tint(color, w, 0.6));
        }
    }
}

pub fn cloud_color(prov: raxel_net::cloud::Provider) -> Color32 {
    use raxel_net::cloud::Provider;
    match prov {
        Provider::Dropbox => Color32::from_rgb(0x00, 0x61, 0xFE),
        Provider::GoogleDrive => Color32::from_rgb(0x1E, 0xA3, 0x62),
        Provider::YandexDisk => Color32::from_rgb(0xFC, 0x3F, 0x1D),
        Provider::Box => Color32::from_rgb(0x00, 0x75, 0xC9),
    }
}

/// Selection check mark drawn over an icon.
pub fn paint_check(painter: &Painter, center: Pos2, radius: f32, p: &Palette) {
    painter.circle_filled(center, radius, p.accent);
    painter.circle_stroke(center, radius, Stroke::new(2.0, p.surface));
    glyph(painter, center, CHECK, radius * 1.5, Color32::WHITE);
}

/// Ring gauge: background track plus a filled arc for `fraction`.
pub fn paint_ring(painter: &Painter, center: Pos2, radius: f32, width: f32, fraction: f32, track: Color32, fill: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(width, track));
    let n = 64;
    let end = (fraction.clamp(0.0, 1.0) * n as f32).round() as usize;
    if end == 0 {
        return;
    }
    let start = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<Pos2> = (0..=end)
        .map(|i| {
            let a = start + i as f32 / n as f32 * std::f32::consts::TAU;
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    painter.add(Shape::line(pts, Stroke::new(width, fill)));
}
