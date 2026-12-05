// SPDX-License-Identifier: GPL-3.0-or-later

//! Full-screen image viewer: swipe between images, pinch / double-tap zoom, pan.

use std::collections::HashMap;

use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{Color32, ColorImage, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use image::{DynamicImage, ImageDecoder, ImageReader};
use raxel_vfs::VPath;

use super::dialogs::{Dialog, Properties};
use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;

const MAX_DIM: u32 = 2048;

enum Slot {
    Loading,
    Ready(TextureHandle),
    Failed,
}

pub struct ImageViewer {
    list: Vec<VPath>,
    idx: usize,
    slots: HashMap<String, Slot>,
    tx: Sender<(String, Option<ColorImage>)>,
    rx: Receiver<(String, Option<ColorImage>)>,
    zoom: f32,
    pan: Vec2,
    /// Horizontal drag offset while swiping between images.
    swipe: f32,
    /// A swipe/pan drag is in progress.
    dragging: bool,
    chrome: bool,
    generation: u64,
}

impl ImageViewer {
    pub fn new(list: Vec<VPath>, idx: usize) -> Self {
        let (tx, rx) = unbounded();
        Self {
            list,
            idx,
            slots: HashMap::new(),
            tx,
            rx,
            zoom: 1.0,
            pan: Vec2::ZERO,
            swipe: 0.0,
            dragging: false,
            chrome: true,
            generation: u64::MAX,
        }
    }

    fn current(&self) -> Option<&VPath> {
        self.list.get(self.idx)
    }

    fn request(&mut self, i: usize, ctx: &egui::Context) {
        let Some(p) = self.list.get(i) else { return };
        if self.slots.contains_key(&p.path) {
            return;
        }
        self.slots.insert(p.path.clone(), Slot::Loading);
        let path = p.path.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let img = decode(&path).map_err(|e| log::warn!("decode {path}: {e}")).ok();
            let _ = tx.send((path, img));
            ctx.request_repaint();
        });
    }

    /// Moves by `delta` images; returns whether the index changed.
    fn go(&mut self, delta: isize) -> bool {
        let n = self.list.len() as isize;
        let next = self.idx as isize + delta;
        let moved = (0..n).contains(&next);
        if moved {
            self.idx = next as usize;
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        // Keep memory bounded: only neighbours stay decoded.
        let keep: Vec<String> = (self.idx.saturating_sub(2)..=(self.idx + 2))
            .filter_map(|i| self.list.get(i).map(|p| p.path.clone()))
            .collect();
        self.slots.retain(|k, _| keep.contains(k));
        moved
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let ctx = ui.ctx().clone();
        while let Ok((path, img)) = self.rx.try_recv() {
            let slot = match img {
                Some(img) => Slot::Ready(ctx.load_texture(format!("view:{path}"), img, TextureOptions::LINEAR)),
                None => Slot::Failed,
            };
            if self.slots.contains_key(&path) {
                self.slots.insert(path, slot);
            }
        }
        // Drop images deleted by a finished job.
        if self.generation != core.fs_generation {
            if self.generation != u64::MAX {
                let cur = self.current().cloned();
                self.list.retain(|p| std::path::Path::new(&p.path).exists());
                if self.list.is_empty() {
                    core.nav.push(Nav::Pop);
                    return;
                }
                self.idx = cur.and_then(|c| self.list.iter().position(|p| *p == c)).unwrap_or(self.idx.min(self.list.len() - 1));
                self.slots.clear();
            }
            self.generation = core.fs_generation;
        }
        for i in [self.idx, self.idx + 1, self.idx.wrapping_sub(1)] {
            self.request(i, &ctx);
        }

        let p = core.p;
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::BLACK);
        let resp = ui.allocate_rect(full, Sense::click_and_drag());

        // Zoom: pinch / ctrl+wheel around the pointer, double-tap toggles.
        let (zoom_delta, hover) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
        if zoom_delta != 1.0 {
            let old = self.zoom;
            self.zoom = (self.zoom * zoom_delta).clamp(1.0, 8.0);
            if let Some(h) = hover {
                let rel = h - full.center() - self.pan;
                self.pan -= rel * (self.zoom / old - 1.0);
            }
        }
        if resp.double_clicked() {
            if self.zoom > 1.05 {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            } else {
                self.zoom = 2.5;
                if let Some(h) = resp.interact_pointer_pos() {
                    self.pan = -(h - full.center()) * 1.5;
                }
            }
        } else if resp.clicked() {
            self.chrome = !self.chrome;
        }
        let multi_touch = ui.input(|i| i.multi_touch().is_some());
        let page = full.width() + 24.0;
        if resp.dragged() && !multi_touch {
            self.dragging = true;
            if self.zoom > 1.01 {
                self.pan += resp.drag_delta();
            } else {
                self.swipe += resp.drag_delta().x;
                // Rubber band at the ends of the list.
                let at_start = self.idx == 0 && self.swipe > 0.0;
                let at_end = self.idx + 1 >= self.list.len() && self.swipe < 0.0;
                if at_start || at_end {
                    self.swipe -= resp.drag_delta().x * 0.6;
                }
            }
        }
        if self.dragging && !resp.dragged() {
            // Released: a short fast flick or a long slow drag turns the page.
            self.dragging = false;
            let v = ui.input(|i| i.pointer.velocity().x);
            let dir = if self.swipe < -full.width() * 0.25 || (v < -300.0 && self.swipe < -8.0) {
                1
            } else if self.swipe > full.width() * 0.25 || (v > 300.0 && self.swipe > 8.0) {
                -1
            } else {
                0
            };
            if dir != 0 && self.go(dir) {
                // Keep the image where the finger left it, then glide in.
                self.swipe += dir as f32 * page;
            }
        }
        if !self.dragging && self.swipe != 0.0 {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            self.swipe *= (-dt * 14.0).exp();
            if self.swipe.abs() < 0.5 {
                self.swipe = 0.0;
            }
            ui.ctx().request_repaint();
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) && self.go(1) {
            self.swipe += page;
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) && self.go(-1) {
            self.swipe -= page;
        }

        // Current image plus neighbours while swiping.
        for (offset, i) in [(0isize, self.idx as isize), (-1, self.idx as isize - 1), (1, self.idx as isize + 1)] {
            if offset != 0 && self.swipe == 0.0 {
                continue;
            }
            let Some(path) = usize::try_from(i).ok().and_then(|i| self.list.get(i)) else { continue };
            let shift = vec2(self.swipe + offset as f32 * (full.width() + 24.0), 0.0);
            match self.slots.get(&path.path) {
                Some(Slot::Ready(tex)) => {
                    let size = tex.size_vec2();
                    let fit = (full.width() / size.x).min(full.height() / size.y);
                    let zoom = if offset == 0 { self.zoom } else { 1.0 };
                    let pan = if offset == 0 { self.pan } else { Vec2::ZERO };
                    let draw = size * fit * zoom;
                    // Clamp panning to the image bounds.
                    let max_pan = ((draw - full.size()) / 2.0).max(Vec2::ZERO);
                    let pan = pan.clamp(-max_pan, max_pan);
                    if offset == 0 {
                        self.pan = pan;
                    }
                    let rect = Rect::from_center_size(full.center() + pan + shift, draw);
                    ui.painter().with_clip_rect(full).image(
                        tex.id(),
                        rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                Some(Slot::Failed) => {
                    icons::glyph(ui.painter(), full.center() + shift, icons::WARNING, 56.0, Color32::from_gray(140));
                }
                _ => {
                    // Show the (already cached) thumbnail until the full image arrives.
                    if let Some(t) = core.thumbs.get(&path.path) {
                        let size = t.size_vec2();
                        let fit = (full.width() / size.x).min(full.height() / size.y);
                        let rect = Rect::from_center_size(full.center() + shift, size * fit);
                        ui.painter().with_clip_rect(full).image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    } else {
                        icons::glyph(ui.painter(), full.center() + shift, icons::IMAGE, 56.0, Color32::from_gray(70));
                    }
                }
            }
        }

        if self.chrome {
            self.chrome_ui(ui, core, full, &p);
        }
    }

    fn chrome_ui(&mut self, ui: &mut Ui, core: &mut Core, full: Rect, p: &super::theme::Palette) {
        let Some(cur) = self.current().cloned() else { return };
        let shade = Color32::from_black_alpha(150);
        let top = Rect::from_min_size(full.min, vec2(full.width(), bar_height()));
        ui.painter().rect_filled(top, 0, shade);
        let mut tui = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::left_to_right(egui::Align::Center)));
        tui.spacing_mut().item_spacing.x = 0.0;
        if widgets::icon_button(&mut tui, icons::BACK, Color32::WHITE).clicked() {
            core.nav.push(Nav::Pop);
        }
        let title = format!("{}  ({}/{})", cur.name(), self.idx + 1, self.list.len());
        tui.allocate_ui(vec2(tui.available_width() - widgets::TOUCH, bar_height()), |ui| {
            let g = widgets::layout_truncated(ui, &title, super::theme::medium(16.0), Color32::WHITE, ui.available_width() - 16.0, 1);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), bar_height()), Sense::hover());
            ui.painter().galley(pos2(r.left() + 8.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
        });
        if widgets::icon_button(&mut tui, icons::OPEN_IN_NEW, Color32::WHITE).clicked() {
            core.open_with(&cur);
        }

        let bottom = Rect::from_min_max(pos2(full.left(), full.bottom() - 64.0), full.max);
        ui.painter().rect_filled(bottom, 0, shade);
        let actions = [(icons::SHARE, s().share), (icons::DELETE, s().delete), (icons::INFO, s().properties)];
        let w = bottom.width() / actions.len() as f32;
        for (i, (g, label)) in actions.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(bottom.left() + w * i as f32, bottom.top()), vec2(w, 64.0));
            let r = ui.interact(cell, egui::Id::new(("viewer-act", i)), Sense::click());
            if r.is_pointer_button_down_on() {
                ui.painter().rect_filled(cell.shrink(6.0), 10, Color32::from_white_alpha(30));
            }
            icons::glyph(ui.painter(), cell.center() - vec2(0.0, 9.0), *g, 22.0, Color32::WHITE);
            widgets::action_label(ui, cell.center() + vec2(0.0, 14.0), label, 11.5, Color32::from_gray(220), cell.width() - 6.0);
            if r.clicked() {
                match i {
                    0 => core.share(std::slice::from_ref(&cur)),
                    1 => core.dialog = Some(Dialog::ConfirmDelete { targets: vec![cur.clone()] }),
                    _ => {
                        let pr = Properties::start(vec![cur.clone()], core);
                        core.dialog = Some(Dialog::Properties(pr));
                    }
                }
            }
        }
        let _ = p;
    }
}

fn decode(path: &str) -> Result<ColorImage, Box<dyn std::error::Error>> {
    // The platform decoder subsamples during decoding: a 50 MP photo decodes
    // in a fraction of the time a full decode + resize takes.
    if let Some((w, h, rgba)) = crate::platform::media_thumb(path, MAX_DIM, crate::platform::ThumbMode::Image) {
        return Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba));
    }
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    if img.width() > MAX_DIM || img.height() > MAX_DIM {
        img = img.resize(MAX_DIM, MAX_DIM, image::imageops::FilterType::Triangle);
    }
    img.apply_orientation(orientation);
    let rgba = img.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}
