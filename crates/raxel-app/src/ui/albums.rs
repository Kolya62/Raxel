// SPDX-License-Identifier: GPL-3.0-or-later

//! Media category screen: folders that contain images / audio / video, with covers.

use egui::{FontId, Id, Rect, Sense, Ui, pos2, vec2};
use raxel_core::filetype::Category;
use raxel_core::index::Album;
use raxel_vfs::VPath;

use super::browser::{Source, category_icon, empty_state};
use super::icons;
use super::theme;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;

pub struct Albums {
    pub cat: Category,
    pub title: String,
    albums: Option<Vec<Album>>,
}

impl Albums {
    pub fn new(cat: Category, title: String, core: &mut Core) -> Self {
        let mut a = Self { cat, title, albums: None };
        a.refresh(core);
        core.ensure_index();
        a
    }

    pub fn refresh(&mut self, core: &Core) {
        if let Some(idx) = &core.index {
            self.albums = Some(idx.albums(self.cat));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("albums-bar")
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
                        widgets::bar_title(ui, &self.title, &p);
                    });
                    // "All files" flat list of the category.
                    if widgets::icon_button(ui, icons::LIST, p.bar_text).clicked() {
                        core.nav.push(Nav::Open(Source::List {
                            title: self.title.clone(),
                            icon: category_icon(self.cat),
                            kind: super::browser::ListKind::Category(self.cat),
                        }));
                    }
                });
            });

        if self.albums.is_none() {
            self.refresh(core);
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let Some(albums) = &self.albums else {
                widgets::progress_bar(ui, None, &p);
                return;
            };
            if albums.is_empty() {
                empty_state(ui, category_icon(self.cat), s().empty_folder, &p);
                return;
            }
            let width = ui.available_width();
            let cols = ((width / 128.0).floor() as usize).clamp(2, 8);
            let gap = 4.0;
            let cell_w = (width - gap * (cols as f32 + 1.0)) / cols as f32;
            let cell_h = cell_w + 28.0;
            let rows = albums.len().div_ceil(cols);
            let cat = self.cat;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, cell_h, rows, |ui, range| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                for row in range {
                    let (row_rect, _) = ui.allocate_exact_size(vec2(width, cell_h), Sense::hover());
                    for col in 0..cols {
                        let i = row * cols + col;
                        let Some(a) = albums.get(i) else { break };
                        let x = row_rect.left() + gap + col as f32 * (cell_w + gap);
                        let cover = Rect::from_min_size(pos2(x, row_rect.top() + gap), vec2(cell_w, cell_w - gap));
                        let cell = Rect::from_min_max(cover.min, pos2(cover.right(), row_rect.bottom()));
                        let resp = ui.interact(cell, Id::new(("album", &a.dir)), Sense::click());
                        let tex = if cat == Category::Images || cfg!(target_os = "android") { core.thumbs.get(&a.cover) } else { None };
                        match tex {
                            Some(t) => {
                                let alpha = core.thumbs.alpha(ui.ctx(), &a.cover);
                                ui.painter().rect_filled(cover, 6, p.accent_soft);
                                crate::thumbs::paint_cover_alpha(ui.painter(), cover, &t, 6, alpha);
                            }
                            None => {
                                let c = theme::kind_color(match cat {
                                    Category::Audio => raxel_core::filetype::FileKind::Audio,
                                    Category::Video => raxel_core::filetype::FileKind::Video,
                                    _ => raxel_core::filetype::FileKind::Image,
                                });
                                ui.painter().rect_filled(cover, 6, theme::tint(c, p.surface, if p.dark { 0.25 } else { 0.14 }));
                                icons::glyph(ui.painter(), cover.center(), category_icon(cat), cell_w * 0.35, c);
                            }
                        }
                        if resp.is_pointer_button_down_on() {
                            ui.painter().rect_filled(cover, 6, egui::Color32::from_black_alpha(50));
                        }
                        let label = format!("{} ({})", raxel_vfs::file_name(&a.dir), a.count);
                        let g = widgets::layout_truncated(ui, &label, FontId::proportional(13.0), p.text, cell_w - 4.0, 1);
                        ui.painter().galley(pos2(cover.center().x - g.size().x / 2.0, cover.bottom() + 5.0), g, p.text);
                        if resp.clicked() {
                            core.nav.push(Nav::Open(Source::Dir { dir: VPath::local(a.dir.clone()), only: Some(cat) }));
                        }
                    }
                }
            });
        });
    }
}
