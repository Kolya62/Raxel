// SPDX-License-Identifier: GPL-3.0-or-later

//! Small touch-friendly widgets shared by all screens.

use egui::{Color32, CornerRadius, Id, Rect, Response, Sense, Stroke, Ui, vec2};

use super::icons;
use super::theme::{self, Palette};
use crate::platform;

/// Toolbar height: 56 normally, 48 when the screen is short (phone in landscape).
static BAR_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(56);

pub fn bar_height() -> f32 {
    BAR_H.load(std::sync::atomic::Ordering::Relaxed) as f32
}

/// Screen size class, updated once per frame from the content size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Layout {
    /// Short screen (phone in landscape): compact bars and tiles.
    pub compact_height: bool,
    /// Wide screen (tablet, large landscape): navigation stays docked.
    pub wide: bool,
}

impl Layout {
    pub fn from_size(size: egui::Vec2) -> Self {
        let l = Self { compact_height: size.y < 480.0, wide: size.x >= 840.0 && size.y >= 480.0 };
        BAR_H.store(if l.compact_height { 48 } else { 56 }, std::sync::atomic::Ordering::Relaxed);
        l
    }
}
pub const TOUCH: f32 = 48.0;

/// Round icon button (48×48 touch target).
pub fn icon_button(ui: &mut Ui, icon: char, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(TOUCH, TOUCH), Sense::click());
    if resp.is_pointer_button_down_on() || resp.hovered() {
        ui.painter().circle_filled(rect.center(), 20.0, color.gamma_multiply(0.14));
    }
    icons::glyph(ui.painter(), rect.center(), icon, 24.0, color);
    resp
}

/// Paints the app bar background into the current ui's max rect.
pub fn bar_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.bar).inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 0 })
}

pub fn bar_title(ui: &mut Ui, text: &str, p: &Palette) {
    let w = ui.available_width().max(0.0);
    let galley = ui.painter().layout(text.to_owned(), theme::medium(19.0), p.bar_text, f32::INFINITY);
    let (rect, _) = ui.allocate_exact_size(vec2(w, bar_height()), Sense::hover());
    let clip = ui.painter().with_clip_rect(rect);
    clip.galley(rect.left_center() - vec2(0.0, galley.size().y / 2.0) + vec2(8.0, 0.0), galley, p.bar_text);
}

/// Text button with accent color (dialog actions).
pub fn text_button(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), theme::medium(14.5), color);
    let size = vec2(galley.size().x + 28.0, 44.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 10, color.gamma_multiply(0.12));
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// Filled pill button.
pub fn primary_button(ui: &mut Ui, text: &str, p: &Palette) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::medium(15.5), Color32::WHITE);
    let size = vec2(galley.size().x + 40.0, 46.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.is_pointer_button_down_on() { p.accent.gamma_multiply(0.85) } else { p.accent };
    ui.painter().rect_filled(rect, 23, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
    resp
}

/// Single-line text field that also drives the Android IME.
pub fn text_field(ui: &mut Ui, id: Id, text: &mut String, hint: &str, p: &Palette) -> Response {
    let resp = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .font(egui::TextStyle::Body)
        .margin(vec2(12.0, 12.0))
        .desired_width(f32::INFINITY)
        .background_color(if p.dark { p.bg } else { Color32::from_rgb(0xF0, 0xF2, 0xF5) })
        .show(ui)
        .response
        .response;
    if resp.has_focus() {
        platform::ime_sync(ui.ctx(), id, text);
        ui.ctx().data_mut(|d| d.insert_temp(Id::new("ime-active"), true));
        let r = resp.rect;
        ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(2.0, p.accent));
    }
    resp
}

/// Password field with a show/hide toggle; also drives the Android IME.
pub fn password_field(ui: &mut Ui, id: Id, text: &mut String, hint: &str, p: &Palette) -> Response {
    let show_id = id.with("show");
    let mut show = ui.data(|d| d.get_temp::<bool>(show_id)).unwrap_or(false);
    let mut out = None;
    ui.horizontal(|ui| {
        let w = ui.available_width() - TOUCH;
        let resp = egui::TextEdit::singleline(text)
            .id(id)
            .password(!show)
            .hint_text(hint)
            .font(egui::TextStyle::Body)
            .margin(vec2(12.0, 12.0))
            .desired_width(w)
            .background_color(if p.dark { p.bg } else { Color32::from_rgb(0xF0, 0xF2, 0xF5) })
            .show(ui)
            .response
            .response;
        if resp.has_focus() {
            platform::ime_sync_kind(ui.ctx(), id, text, true);
            ui.ctx().data_mut(|d| d.insert_temp(Id::new("ime-active"), true));
        }
        if icon_button(ui, if show { icons::VISIBILITY_OFF } else { icons::VISIBILITY }, p.text_dim).clicked() {
            show = !show;
            ui.data_mut(|d| d.insert_temp(show_id, show));
        }
        out = Some(resp);
    });
    out.unwrap()
}

/// Called once per frame after all UI: closes the keyboard if no field is focused.
pub fn end_frame_ime(ctx: &egui::Context) {
    let active = ctx.data_mut(|d| d.remove_temp::<bool>(Id::new("ime-active"))).unwrap_or(false);
    if !active {
        platform::ime_end(ctx);
    }
}

/// Menu / sheet row with an optional leading glyph.
pub fn menu_row(ui: &mut Ui, icon: Option<char>, text: &str, p: &Palette) -> Response {
    let dim = p.text_dim;
    menu_row_painted(ui, icon.is_some(), text, p, |painter, c| {
        if let Some(g) = icon {
            icons::glyph(painter, c, g, 22.0, dim);
        }
    })
}

/// Menu row whose leading icon is drawn by `paint` at the given centre.
pub fn menu_row_painted(ui: &mut Ui, has_icon: bool, text: &str, p: &Palette, paint: impl FnOnce(&egui::Painter, egui::Pos2)) -> Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 8, p.accent_soft);
    }
    let mut x = rect.left() + 16.0;
    if has_icon {
        paint(ui.painter(), egui::pos2(x + 12.0, rect.center().y));
        x += 40.0;
    }
    let g = layout_truncated(ui, text, egui::FontId::proportional(15.5), p.text, rect.right() - x - 8.0, 1);
    ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, p.text);
    resp
}

/// Row with a check box or radio indicator. Long labels wrap and grow the row.
pub fn choice_row(ui: &mut Ui, text: &str, on: bool, radio: bool, p: &Palette) -> Response {
    let w = ui.available_width();
    let text_w = (w - 60.0).max(40.0);
    let galley = layout_truncated(ui, text, egui::FontId::proportional(15.5), p.text, text_w, 4);
    let h = (galley.size().y + 20.0).max(44.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 8, p.accent_soft);
    }
    let g = match (radio, on) {
        (true, true) => icons::RADIO_ON,
        (true, false) => icons::RADIO_OFF,
        (false, true) => icons::CHECK_BOX,
        (false, false) => icons::CHECK_BOX_BLANK,
    };
    icons::glyph(ui.painter(), egui::pos2(rect.left() + 24.0, rect.center().y), g, 22.0, if on { p.accent } else { p.text_dim });
    ui.painter().galley(egui::pos2(rect.left() + 52.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    resp
}

/// Thin horizontal progress bar.
pub fn progress_bar(ui: &mut Ui, fraction: Option<f32>, p: &Palette) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, p.divider);
    match fraction {
        Some(f) => {
            let fill = Rect::from_min_size(rect.min, vec2(rect.width() * f.clamp(0.0, 1.0), rect.height()));
            ui.painter().rect_filled(fill, 3, p.accent);
        }
        None => {
            // Indeterminate: a sliding segment.
            let t = ui.input(|i| i.time) as f32;
            let seg = rect.width() * 0.3;
            let x = rect.left() + ((t * 0.8).fract() * (rect.width() + seg)) - seg;
            let fill = Rect::from_min_max(
                egui::pos2(x.max(rect.left()), rect.top()),
                egui::pos2((x + seg).min(rect.right()), rect.bottom()),
            );
            ui.painter().rect_filled(fill, 3, p.accent);
            ui.ctx().request_repaint();
        }
    }
}

/// Small rounded chip with a pie indicator: "44% used".
pub fn usage_chip(ui: &mut Ui, fraction: f32, label: &str, p: &Palette) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::medium(12.5), p.text);
    let size = vec2(galley.size().x + 38.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    ui.painter().rect(rect, CornerRadius::same(15), p.surface, Stroke::new(1.0, p.divider), egui::StrokeKind::Inside);
    let c = egui::pos2(rect.left() + 16.0, rect.center().y);
    icons::paint_ring(ui.painter(), c, 6.0, 3.0, fraction, p.divider, p.accent);
    ui.painter().galley(egui::pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    resp
}

/// Ellipsizes text to fit `width`.
/// Paints a short action label centred at `center`, shrinking the font (down
/// to 9 pt) and then truncating so it never spills into neighbouring cells.
pub fn action_label(ui: &Ui, center: egui::Pos2, text: &str, size: f32, color: egui::Color32, max_w: f32) {
    let mut sz = size;
    let mut g = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(sz), color);
    while g.size().x > max_w && sz > 9.0 {
        sz -= 0.5;
        g = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(sz), color);
    }
    if g.size().x > max_w {
        g = layout_truncated(ui, text, egui::FontId::proportional(sz), color, max_w, 1);
    }
    ui.painter().galley(center - g.size() / 2.0, g, color);
}

pub fn layout_truncated(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = max_rows;
    // Single-line labels may cut anywhere; multi-line text wraps at word boundaries.
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    ui.painter().layout_job(job)
}
