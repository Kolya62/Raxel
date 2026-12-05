// SPDX-License-Identifier: GPL-3.0-or-later

//! Storage analysis: usage by category and the largest files.

use egui::{FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use raxel_core::filetype::{self, Category, FileKind};
use raxel_vfs::{Entry, EntryKind, VPath};

use super::browser::category_icon;
use super::icons;
use super::theme::{self, Palette};
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;

const LARGE: u64 = 10 * 1024 * 1024;

pub fn show(ui: &mut Ui, core: &mut Core) {
    let p = core.p;
    core.ensure_index();
    egui::Panel::top("analyzer-bar")
        .exact_size(bar_height())
        .frame(widgets::bar_frame(&p))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                    core.nav.push(Nav::Pop);
                }
                widgets::bar_title(ui, s().analyze, &p);
            });
        });
    egui::CentralPanel::no_frame().show(ui, |ui| {
        let Some(idx) = core.index.clone() else {
            widgets::progress_bar(ui, None, &p);
            return;
        };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                // Volume cards.
                for v in core.volumes.clone() {
                    let Some(space) = core.volume_space.get(&v.path).copied() else { continue };
                    card(ui, &p, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(core.volume_label(&v)).font(theme::medium(17.0)).color(p.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} {}", s().size(space.free), s().free)).color(p.accent));
                            });
                        });
                        ui.label(
                            RichText::new(format!("{}%", (space.used_fraction() * 100.0).round()))
                                .font(theme::medium(26.0))
                                .color(p.text),
                        );
                        // Stacked bar by category.
                        let w = ui.available_width();
                        let (bar, _) = ui.allocate_exact_size(vec2(w, 10.0), Sense::hover());
                        ui.painter().rect_filled(bar, 5, p.divider);
                        let mut x = bar.left();
                        let cats = [Category::Images, Category::Audio, Category::Video, Category::Documents, Category::Archives, Category::Apps];
                        let known: u64 = cats.iter().map(|c| idx.stat(*c).bytes).sum();
                        let other = space.used().saturating_sub(known);
                        let mut parts: Vec<(u64, egui::Color32)> =
                            cats.iter().map(|c| (idx.stat(*c).bytes, theme::kind_color(kind_of_cat(*c)))).collect();
                        parts.push((other, p.text_dim.gamma_multiply(0.6)));
                        for (bytes, color) in parts {
                            let pw = bar.width() * bytes as f32 / space.total.max(1) as f32;
                            if pw < 0.5 {
                                continue;
                            }
                            let r = Rect::from_min_size(pos2(x, bar.top()), vec2(pw, bar.height()));
                            ui.painter().rect_filled(r, 0, color);
                            x += pw;
                        }
                        ui.add_space(4.0);
                        egui::Grid::new(("legend", &v.path)).num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                            for (i, c) in cats.iter().enumerate() {
                                legend(ui, category_icon(*c), cat_name(*c), s().size(idx.stat(*c).bytes), theme::kind_color(kind_of_cat(*c)), &p);
                                if i % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                            legend(ui, icons::FILE, s().other, s().size(other), p.text_dim, &p);
                        });
                    });
                }

                // Largest files.
                let large = idx.largest(LARGE, 50);
                let total: u64 = large.iter().map(|f| f.size).sum();
                card(ui, &p, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(s().large_files).font(theme::medium(17.0)).color(p.text));
                        ui.label(RichText::new(s().size(total)).color(p.accent));
                    });
                    ui.label(RichText::new(s().large_files_hint).small().color(p.text_dim));
                    for f in large {
                        let w = ui.available_width();
                        let (row, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click());
                        if resp.is_pointer_button_down_on() {
                            ui.painter().rect_filled(row, 8, p.accent_soft);
                        }
                        let name = raxel_vfs::file_name(&f.path);
                        let kind = filetype::kind_of(name, false);
                        let ir = Rect::from_center_size(pos2(row.left() + 20.0, row.center().y), vec2(34.0, 34.0));
                        if kind == FileKind::Image {
                            if let Some(t) = core.thumbs.get(&f.path) {
                                crate::thumbs::paint_cover(ui.painter(), ir, &t, 6);
                            } else {
                                icons::paint_file(ui.painter(), ir, kind, &p);
                            }
                        } else {
                            icons::paint_file(ui.painter(), ir, kind, &p);
                        }
                        let tw = w - 150.0;
                        let g = widgets::layout_truncated(ui, name, FontId::proportional(14.5), p.text, tw, 1);
                        ui.painter().galley(pos2(row.left() + 48.0, row.top() + 7.0), g, p.text);
                        let g = widgets::layout_truncated(ui, f.parent(), FontId::proportional(11.5), p.text_dim, tw, 1);
                        ui.painter().galley(pos2(row.left() + 48.0, row.top() + 29.0), g, p.text_dim);
                        let sz = ui.painter().layout_no_wrap(s().size(f.size), theme::medium(13.5), p.accent);
                        ui.painter().galley(pos2(row.right() - sz.size().x - 4.0, row.center().y - sz.size().y / 2.0), sz, p.accent);
                        if resp.clicked() {
                            let dir = VPath::local(f.parent());
                            let e = Entry {
                                name: name.to_owned(),
                                kind: EntryKind::File,
                                size: f.size,
                                mtime: f.mtime,
                                hidden: false,
                                symlink: false,
                                child_count: None,
                            };
                            core.open_entry(&dir, &e, Vec::new());
                        } else if resp.long_touched() || resp.secondary_clicked() {
                            core.nav.push(Nav::OpenDir(VPath::local(f.parent())));
                        }
                    }
                });
            });
        });
    });
}

fn card(ui: &mut Ui, p: &Palette, f: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(p.surface).corner_radius(14).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        f(ui);
    });
}

fn legend(ui: &mut Ui, icon: char, name: &str, size: String, color: egui::Color32, p: &Palette) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        icons::glyph(ui.painter(), r.center(), icon, 18.0, color);
        ui.label(RichText::new(name).small().color(p.text));
        ui.label(RichText::new(size).small().color(p.text_dim));
    });
}

fn kind_of_cat(c: Category) -> FileKind {
    match c {
        Category::Images => FileKind::Image,
        Category::Audio => FileKind::Audio,
        Category::Video => FileKind::Video,
        Category::Documents => FileKind::Document,
        Category::Archives => FileKind::Archive,
        Category::Apps => FileKind::Apk,
        Category::Other => FileKind::Other,
    }
}

pub fn cat_name(c: Category) -> &'static str {
    match c {
        Category::Images => s().images,
        Category::Audio => s().audio,
        Category::Video => s().video,
        Category::Documents => s().documents,
        Category::Archives => s().archives,
        Category::Apps => "APK",
        Category::Other => s().other,
    }
}
