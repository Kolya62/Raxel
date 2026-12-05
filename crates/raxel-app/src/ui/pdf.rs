// SPDX-License-Identifier: GPL-3.0-or-later

//! PDF preview: pages rendered by the platform (Android PdfRenderer) on a
//! worker thread, shown as a vertically scrolling, zoomable list.

use std::collections::{HashMap, HashSet};

use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{Align2, Color32, ColorImage, FontId, Rect, Sense, TextureHandle, TextureOptions, Ui, pos2, vec2};
use raxel_vfs::VPath;

use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;
use crate::platform;

enum Req {
    Render(usize, u32),
    Close,
}

enum Res {
    Opened(Result<Vec<(f32, f32)>, i32>),
    Page(usize, u32, ColorImage),
}

pub struct PdfPage {
    path: VPath,
    tx: Sender<Req>,
    rx: Receiver<Res>,
    sizes: Option<Result<Vec<(f32, f32)>, i32>>,
    /// Rendered textures: page → (width in px, texture).
    pages: HashMap<usize, (u32, TextureHandle)>,
    pending: HashSet<(usize, u32)>,
    zoom: f32,
    current: usize,
}

impl PdfPage {
    pub fn new(path: VPath, ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let (tx, req_rx) = unbounded::<Req>();
        let (res_tx, rx) = unbounded::<Res>();
        let file = path.path.clone();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || {
                let n = platform::pdf_open(&file);
                let opened = if n >= 0 { Ok(platform::pdf_page_sizes()) } else { Err(n) };
                let sent = res_tx.send(Res::Opened(opened));
                ctx.request_repaint();
                if sent.is_err() {
                    platform::pdf_close();
                    return;
                }
                while let Ok(req) = req_rx.recv() {
                    // Coalesce: render only the newest requests.
                    let mut batch = vec![req];
                    batch.extend(req_rx.try_iter());
                    if batch.iter().any(|r| matches!(r, Req::Close)) {
                        break;
                    }
                    for r in batch.into_iter().rev().take(4) {
                        if let Req::Render(i, w) = r {
                            let r = platform::pdf_render(i, w);
                            if r.is_none() {
                                log::warn!("pdf: page {i} at {w}px not rendered");
                            }
                            if let Some((pw, ph, rgba)) = r {
                                let img = ColorImage::from_rgba_unmultiplied([pw, ph], &rgba);
                                if res_tx.send(Res::Page(i, w, img)).is_err() {
                                    break;
                                }
                                ctx.request_repaint();
                            }
                        }
                    }
                }
                platform::pdf_close();
            })
            .expect("spawn pdf thread");
        Self { path, tx, rx, sizes: None, pages: HashMap::new(), pending: HashSet::new(), zoom: 1.0, current: 0 }
    }

    pub fn close(&mut self) {
        let _ = self.tx.send(Req::Close);
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let ctx = ui.ctx().clone();
        while let Ok(r) = self.rx.try_recv() {
            match r {
                Res::Opened(s) => self.sizes = Some(s),
                Res::Page(i, w, img) => {
                    self.pending.remove(&(i, w));
                    let tex = ctx.load_texture(format!("pdf:{i}:{w}"), img, TextureOptions::LINEAR);
                    self.pages.insert(i, (w, tex));
                }
            }
        }
        let p = core.p;
        egui::Panel::top("pdf-bar")
            .exact_size(bar_height())
            .frame(widgets::bar_frame(&p))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                        core.nav.push(Nav::Pop);
                    }
                    ui.allocate_ui(vec2(ui.available_width() - widgets::TOUCH * 2.0, bar_height()), |ui| {
                        widgets::bar_title(ui, self.path.name(), &p);
                    });
                    if widgets::icon_button(ui, icons::SHARE, p.bar_text).clicked() {
                        core.share(std::slice::from_ref(&self.path));
                    }
                    if widgets::icon_button(ui, icons::OPEN_IN_NEW, p.bar_text).clicked() {
                        core.open_with(&self.path);
                    }
                });
            });

        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(Color32::from_gray(if p.dark { 30 } else { 200 }))).show(ui, |ui| {
            let sizes = match &self.sizes {
                None => {
                    widgets::progress_bar(ui, None, &p);
                    return;
                }
                Some(Err(code)) => {
                    let text = if *code == -2 { s().pdf_protected } else { s().pdf_error };
                    super::browser::empty_state(ui, icons::PDF, text, &p);
                    return;
                }
                Some(Ok(s)) => s.clone(),
            };
            // Pinch zoom (ctrl+wheel on desktop).
            let z = ui.input(|i| i.zoom_delta());
            if z != 1.0 {
                self.zoom = (self.zoom * z).clamp(1.0, 4.0);
            }
            let ppp = ui.ctx().pixels_per_point();
            let view_w = ui.available_width();
            let page_w = view_w * self.zoom - 16.0;
            let render_w = ((page_w * ppp).round() as u32).clamp(200, 3000);
            let gap = 10.0;
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, gap);
                let clip = ui.clip_rect();
                let mut best = (f32::MAX, 0usize);
                ui.add_space(gap);
                for (i, (w, h)) in sizes.iter().enumerate() {
                    let ph = page_w * h / w.max(1.0);
                    let (outer, _) = ui.allocate_exact_size(vec2(page_w + 16.0, ph), Sense::hover());
                    let rect = Rect::from_min_size(pos2(outer.left() + 8.0, outer.top()), vec2(page_w, ph));
                    let visible = rect.intersects(clip.expand(ph));
                    let d = (rect.center().y - clip.center().y).abs();
                    if d < best.0 {
                        best = (d, i);
                    }
                    ui.painter().rect_filled(rect, 2, Color32::WHITE);
                    match self.pages.get(&i) {
                        Some((tw, tex)) => {
                            ui.painter().image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            if visible && *tw != render_w && !self.pending.contains(&(i, render_w)) {
                                self.request(i, render_w);
                            }
                        }
                        None => {
                            ui.painter().text(rect.center(), Align2::CENTER_CENTER, format!("{}", i + 1), FontId::proportional(20.0), Color32::GRAY);
                            if visible && !self.pending.contains(&(i, render_w)) {
                                self.request(i, render_w);
                            }
                        }
                    }
                    // Free far-away pages to bound memory.
                    if !rect.intersects(clip.expand(ph * 4.0)) {
                        self.pages.remove(&i);
                    }
                }
                self.current = best.1;
            });
            // Page indicator.
            let r = ui.max_rect();
            let label = format!("{} / {}", self.current + 1, sizes.len());
            let pos = pos2(r.center().x, r.bottom() - 28.0);
            let g = ui.painter().layout_no_wrap(label, FontId::proportional(13.0), Color32::WHITE);
            let bg = Rect::from_center_size(pos, g.size() + vec2(20.0, 10.0));
            ui.painter().rect_filled(bg, 12, Color32::from_black_alpha(150));
            ui.painter().galley(pos - g.size() / 2.0, g, Color32::WHITE);
        });
    }

    fn request(&mut self, page: usize, width: u32) {
        self.pending.insert((page, width));
        let _ = self.tx.send(Req::Render(page, width));
    }
}

impl Drop for PdfPage {
    fn drop(&mut self) {
        self.close();
    }
}
