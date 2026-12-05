// SPDX-License-Identifier: GPL-3.0-or-later

//! Text viewer / editor for plain text, logs, source code and configs.

use egui::{FontId, Id, RichText, Sense, Ui, pos2, vec2};
use raxel_vfs::VPath;

use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;

/// Files above this size open read-only and truncated.
const MAX_EDIT: u64 = 2 * 1024 * 1024;
const MAX_VIEW: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Enc {
    Utf8,
    Cp1251,
    Utf16Le,
}

pub struct TextPage {
    path: VPath,
    text: String,
    lines: Vec<(usize, usize)>,
    /// Width of each line in characters (tabs expanded). The font is
    /// monospace, so this gives exact wrapped heights without layout.
    cols: Vec<u32>,
    max_cols: usize,
    enc: Enc,
    error: Option<String>,
    truncated: bool,
    editing: bool,
    dirty: bool,
    wrap: bool,
    search: Option<String>,
    hits: Vec<usize>,
    hit: usize,
    scroll_to_line: Option<usize>,
    /// Editor scroll offset (touch drags scroll instead of selecting).
    edit_off: egui::Vec2,
    edit_drag: bool,
    /// Editor state when the current touch began, restored if it turns into a scroll.
    edit_press: Option<egui::text_edit::TextEditState>,
}

fn decode(bytes: &[u8]) -> (String, Enc) {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (s, _, _) = encoding_rs::UTF_16LE.decode(bytes);
        return (s.into_owned(), Enc::Utf16Le);
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(s) => (s.to_owned(), Enc::Utf8),
        // A cut multibyte char at the end of a truncated read is still UTF-8.
        Err(e) if e.error_len().is_none() && body.len() - e.valid_up_to() < 4 => {
            (String::from_utf8_lossy(&body[..e.valid_up_to()]).into_owned(), Enc::Utf8)
        }
        Err(_) => {
            let (s, _, _) = encoding_rs::WINDOWS_1251.decode(body);
            (s.into_owned(), Enc::Cp1251)
        }
    }
}

fn line_cols(text: &str, lines: &[(usize, usize)]) -> Vec<u32> {
    lines.iter().map(|&(a, b)| text[a..b].chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()).collect()
}

fn index_lines(text: &str) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push((start, i));
            start = i + 1;
        }
    }
    v.push((start, text.len()));
    v
}

impl TextPage {
    pub fn new(path: VPath, core: &Core) -> Self {
        let mut p = Self {
            path,
            text: String::new(),
            lines: Vec::new(),
            cols: Vec::new(),
            max_cols: 0,
            enc: Enc::Utf8,
            error: None,
            truncated: false,
            editing: false,
            dirty: false,
            wrap: false,
            search: None,
            hits: Vec::new(),
            hit: 0,
            scroll_to_line: None,
            edit_off: egui::Vec2::ZERO,
            edit_drag: false,
            edit_press: None,
        };
        p.load(core);
        p
    }

    fn load(&mut self, core: &Core) {
        let res = (|| -> std::io::Result<(Vec<u8>, bool)> {
            let fs = core.registry.get(&self.path.fs)?;
            let size = fs.stat(&self.path.path)?.size;
            let mut r = fs.open_read(&self.path.path)?;
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(&mut r, MAX_VIEW), &mut buf)?;
            Ok((buf, size > MAX_VIEW))
        })();
        match res {
            Ok((bytes, truncated)) => {
                let (t, enc) = decode(&bytes);
                self.text = t.replace("\r\n", "\n");
                self.enc = enc;
                self.truncated = truncated || bytes.len() as u64 > MAX_EDIT;
                self.lines = index_lines(&self.text);
                self.cols = line_cols(&self.text, &self.lines);
                self.max_cols = self.cols.iter().copied().max().unwrap_or(0) as usize;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn save(&mut self, core: &mut Core) {
        let bytes: Vec<u8> = match self.enc {
            Enc::Utf8 => self.text.as_bytes().to_vec(),
            Enc::Cp1251 => encoding_rs::WINDOWS_1251.encode(&self.text).0.into_owned(),
            Enc::Utf16Le => {
                let mut v = vec![0xFF, 0xFE];
                v.extend(self.text.encode_utf16().flat_map(|c| c.to_le_bytes()));
                v
            }
        };
        let res = core.registry.get(&self.path.fs).and_then(|fs| {
            let mut w = fs.create(&self.path.path)?;
            std::io::Write::write_all(&mut w, &bytes)?;
            std::io::Write::flush(&mut w)
        });
        match res {
            Ok(()) => {
                self.dirty = false;
                self.lines = index_lines(&self.text);
                self.cols = line_cols(&self.text, &self.lines);
                self.max_cols = self.cols.iter().copied().max().unwrap_or(0) as usize;
                core.toast(s().saved);
            }
            Err(e) => core.toast(format!("{}: {e}", s().failed)),
        }
    }

    fn find(&mut self) {
        self.hits.clear();
        let Some(q) = self.search.as_ref().map(|q| q.to_lowercase()).filter(|q| !q.is_empty()) else { return };
        for (i, (a, b)) in self.lines.iter().enumerate() {
            if self.text[*a..*b].to_lowercase().contains(&q) {
                self.hits.push(i);
            }
        }
        self.hit = 0;
        self.scroll_to_line = self.hits.first().copied();
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("text-bar")
            .exact_size(bar_height())
            .frame(widgets::bar_frame(&p))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                        core.nav.push(Nav::Pop);
                    }
                    if let Some(q) = &mut self.search {
                        let before = q.clone();
                        ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH * 2.0, bar_height()), |ui| {
                            ui.centered_and_justified(|ui| {
                                let r = widgets::text_field(ui, Id::new("text-search"), q, s().search, &p);
                                if ui.memory(|m| m.focused().is_none()) && q.is_empty() {
                                    r.request_focus();
                                }
                            });
                        });
                        if *q != before {
                            self.find();
                        }
                        if widgets::icon_button(ui, icons::ARROW_DOWN, p.bar_text).clicked() && !self.hits.is_empty() {
                            self.hit = (self.hit + 1) % self.hits.len();
                            self.scroll_to_line = Some(self.hits[self.hit]);
                        }
                        if widgets::icon_button(ui, icons::CLOSE, p.bar_text).clicked() {
                            self.search = None;
                            self.hits.clear();
                        }
                        return;
                    }
                    let title = if self.dirty { format!("• {}", self.path.name()) } else { self.path.name().to_owned() };
                    ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH * 3.0, bar_height()), |ui| {
                        widgets::bar_title(ui, &title, &p);
                    });
                    if widgets::icon_button(ui, icons::SEARCH, p.bar_text).clicked() {
                        self.search = Some(String::new());
                    }
                    let writable = !self.truncated && self.error.is_none() && !self.path.fs.starts_with("arc:");
                    if self.editing {
                        if widgets::icon_button(ui, icons::CHECK, p.bar_text).clicked() {
                            if self.dirty {
                                self.save(core);
                            }
                            self.editing = false;
                        }
                    } else if writable && widgets::icon_button(ui, icons::EDIT, p.bar_text).clicked() {
                        self.editing = true;
                    } else if !writable {
                        ui.add_space(widgets::TOUCH);
                    }
                    if widgets::icon_button(ui, icons::WRAP, if self.wrap { p.accent } else { p.bar_text }).clicked() {
                        self.wrap = !self.wrap;
                    }
                });
            });

        let enc_label = match self.enc {
            Enc::Utf8 => "UTF-8",
            Enc::Cp1251 => "Windows-1251",
            Enc::Utf16Le => "UTF-16",
        };
        egui::Panel::bottom("text-status")
            .exact_size(28.0)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(egui::Margin::symmetric(12, 0)))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let mut info = format!("{} · {} {}", enc_label, self.lines.len(), s().lines);
                    if self.truncated {
                        info.push_str(&format!(" · {}", s().read_only_large));
                    }
                    if self.search.is_some() {
                        let n = if self.hits.is_empty() { 0 } else { self.hit + 1 };
                        info.push_str(&format!(" · {}: {n}/{}", s().search, self.hits.len()));
                    }
                    ui.label(RichText::new(info).small().color(p.text_dim));
                });
            });

        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(p.surface)).show(ui, |ui| {
            if let Some(e) = &self.error {
                super::browser::empty_state(ui, icons::WARNING, e, &p);
                return;
            }
            let font = FontId::monospace(13.5);
            if self.editing {
                let id = Id::new("text-edit");
                // A touch that moves is a scroll, not a selection: scroll by the
                // finger and undo whatever the text edit did with the drag.
                let (pressed, down, moved, delta) = ui.input(|i| {
                    let moved = match (i.pointer.press_origin(), i.pointer.interact_pos()) {
                        (Some(a), Some(b)) => a.distance(b) > 12.0,
                        _ => false,
                    };
                    (i.pointer.any_pressed(), i.pointer.primary_down(), moved, i.pointer.delta())
                });
                if pressed {
                    self.edit_press = egui::TextEdit::load_state(ui.ctx(), id);
                }
                if !down {
                    self.edit_drag = false;
                } else if moved {
                    self.edit_drag = true;
                }
                if self.edit_drag {
                    self.edit_off -= delta;
                    self.edit_off = self.edit_off.max(egui::Vec2::ZERO);
                }
                let wrap = self.wrap;
                let color = p.text;
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_w: f32| {
                    let job = egui::text::LayoutJob::simple(buf.as_str().to_owned(), font.clone(), color, if wrap { wrap_w } else { f32::INFINITY });
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let out = egui::ScrollArea::both()
                    .auto_shrink(false)
                    .scroll_offset(self.edit_off)
                    .show(ui, |ui| {
                        let te = egui::TextEdit::multiline(&mut self.text)
                            .id(id)
                            .font(font.clone())
                            .code_editor()
                            .frame(egui::Frame::NONE)
                            .margin(vec2(12.0, 10.0))
                            .layouter(&mut layouter)
                            .desired_rows(20)
                            .desired_width(if wrap { ui.available_width() } else { f32::INFINITY });
                        let r = te.show(ui).response.response;
                        if r.has_focus() {
                            if crate::platform::ime_sync_multiline(ui.ctx(), id, &mut self.text) {
                                self.dirty = true;
                            }
                            ui.ctx().data_mut(|d| d.insert_temp(Id::new("ime-active"), true));
                        }
                        if r.changed() && !self.edit_drag {
                            self.dirty = true;
                        }
                    });
                if self.edit_drag {
                    let max = (out.content_size - out.inner_rect.size()).max(egui::Vec2::ZERO);
                    self.edit_off = self.edit_off.min(max);
                    if let Some(st) = self.edit_press.clone() {
                        st.store(ui.ctx(), id);
                    }
                } else {
                    self.edit_off = out.state.offset;
                }
                return;
            }
            // Read-only: virtualized lines with numbers. Row offsets are
            // prefix sums of per-line heights, so wrapped lines scroll exactly.
            let row_h = ui.fonts_mut(|f| f.row_height(&font));
            let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
            let gutter = 12.0 + char_w * (self.lines.len().max(1).ilog10() as f32 + 1.0) + 10.0;
            let wrap = self.wrap;
            let view_w = ui.available_width();
            let text_w = (view_w - gutter - 8.0).max(char_w * 8.0);
            let per_row = ((text_w / char_w).floor() as u32).max(1);
            let pad = 2.0;
            let tops: Vec<f32> = std::iter::once(0.0)
                .chain(self.cols.iter().scan(0.0, |y, &c| {
                    let rows = if wrap { c.div_ceil(per_row).max(1) } else { 1 };
                    *y += rows as f32 * row_h + pad;
                    Some(*y)
                }))
                .collect();
            let total_h = *tops.last().unwrap_or(&0.0) + 8.0;
            let content_w = if wrap { view_w } else { (gutter + 16.0 + self.max_cols as f32 * char_w).max(view_w) };
            let mut sa = egui::ScrollArea::both().auto_shrink(false);
            if let Some(l) = self.scroll_to_line.take() {
                sa = sa.vertical_scroll_offset((tops.get(l).copied().unwrap_or(0.0) - 80.0).max(0.0));
            }
            let hit_line = self.hits.get(self.hit).copied();
            sa.show_viewport(ui, |ui, vp| {
                let (_, full) = ui.allocate_exact_size(vec2(content_w, total_h), Sense::hover());
                let origin = full.rect.min;
                let first = tops.partition_point(|&y| y <= vp.top()).saturating_sub(1);
                let clip = ui.clip_rect();
                let text_clip = egui::Rect::from_min_max(pos2(clip.left() + gutter - 4.0, clip.top()), clip.max);
                let hl = ui.painter().with_clip_rect(text_clip);
                for i in first..self.lines.len() {
                    if tops[i] > vp.bottom() {
                        break;
                    }
                    let (a, b) = self.lines[i];
                    let rect = egui::Rect::from_min_max(
                        pos2(origin.x, origin.y + tops[i]),
                        pos2(origin.x + content_w, origin.y + tops[i + 1]),
                    );
                    if Some(i) == hit_line {
                        hl.rect_filled(rect, 0, p.accent_soft);
                    } else if self.hits.binary_search(&i).is_ok() {
                        hl.rect_filled(rect, 0, p.accent_soft.gamma_multiply(0.5));
                    }
                    let mut job = egui::text::LayoutJob::simple(
                        self.text[a..b].replace('\t', "    "),
                        font.clone(),
                        p.text,
                        if wrap { per_row as f32 * char_w + 1.0 } else { f32::INFINITY },
                    );
                    job.wrap.break_anywhere = true;
                    let g = ui.fonts_mut(|f| f.layout_job(job));
                    hl.galley(pos2(rect.left() + gutter, rect.top() + pad / 2.0), g, p.text);
                    ui.painter().text(
                        pos2(clip.left() + gutter - 10.0, rect.top() + pad / 2.0),
                        egui::Align2::RIGHT_TOP,
                        (i + 1).to_string(),
                        font.clone(),
                        p.text_dim.gamma_multiply(0.7),
                    );
                }
            });
            let r = ui.max_rect();
            ui.painter().line_segment(
                [pos2(r.left() + gutter - 4.0, r.top()), pos2(r.left() + gutter - 4.0, r.bottom())],
                egui::Stroke::new(1.0, p.divider),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert!(matches!(decode("привет".as_bytes()).1, Enc::Utf8));
        let cp = encoding_rs::WINDOWS_1251.encode("привет").0.into_owned();
        let (t, e) = decode(&cp);
        assert_eq!(t, "привет");
        assert!(matches!(e, Enc::Cp1251));
        assert_eq!(index_lines("a\nb\n").len(), 3);
    }
}
