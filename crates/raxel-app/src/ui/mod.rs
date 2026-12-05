// SPDX-License-Identifier: GPL-3.0-or-later

pub mod albums;
pub mod analyzer;
pub mod apps;
pub mod audio;
pub mod browser;
pub mod cloud;
pub mod dialogs;
pub mod drawer;
pub mod home;
#[allow(dead_code)]
pub mod icons;
pub mod menus;
pub mod pc_access;
pub mod pdf;
pub mod permission;
pub mod remote;
pub mod settings_page;
pub mod text;
pub mod theme;
pub mod video;
pub mod viewer;
pub mod widgets;

use egui::{FontId, Id, RichText, pos2};

use crate::app::Core;

/// Transient message at the bottom with optional actions.
pub fn snackbar(ctx: &egui::Context, core: &mut Core, bottom_inset: f32) {
    let Some(snack) = &core.snack else { return };
    let now = ctx.input(|i| i.time);
    if now > snack.until {
        core.snack = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    let p = core.p;
    let screen = ctx.content_rect();
    let width = (screen.width() - 24.0).min(560.0);
    let lift = if core.clipboard.is_some() { 72.0 } else { 16.0 };
    // Anchored by its bottom edge so a two-row snackbar grows upwards.
    let pos = pos2(screen.center().x, screen.bottom() - bottom_inset - lift);
    let mut action = None;
    egui::Area::new(Id::new("snackbar")).pivot(egui::Align2::CENTER_BOTTOM).fixed_pos(pos).order(egui::Order::Tooltip).show(ctx, |ui| {
        let bg = if p.dark { egui::Color32::from_rgb(0xE6, 0xE9, 0xED) } else { egui::Color32::from_rgb(0x2A, 0x31, 0x3B) };
        let fg = if p.dark { p.bg } else { egui::Color32::WHITE };
        egui::Frame::new().fill(bg).corner_radius(12).inner_margin(egui::Margin::symmetric(16, 6)).show(ui, |ui| {
            ui.set_width(width - 32.0);
            ui.set_min_height(44.0);
            let inner = width - 32.0;
            let text_font = FontId::proportional(14.5);
            let accent = p.accent.lerp_to_gamma(egui::Color32::WHITE, if p.dark { 0.0 } else { 0.25 });
            // Same metrics as widgets::text_button.
            let actions_w: f32 = snack
                .actions
                .iter()
                .map(|(l, _)| ui.painter().layout_no_wrap(l.to_uppercase(), theme::medium(14.5), accent).size().x + 28.0)
                .sum();
            let text_w = ui.painter().layout_no_wrap(snack.text.clone(), text_font.clone(), fg).size().x;
            let mut buttons = |ui: &mut egui::Ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (label, a) in snack.actions.iter().rev() {
                        if widgets::text_button(ui, label, accent).clicked() {
                            action = Some(a.clone());
                        }
                    }
                });
            };
            if snack.actions.is_empty() || text_w + 12.0 + actions_w <= inner {
                // Not horizontal_centered: it would fill the whole height of the bottom-anchored area.
                ui.allocate_ui_with_layout(egui::vec2(inner, 44.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_height(44.0);
                    ui.add(egui::Label::new(RichText::new(snack.text.as_str()).color(fg).font(text_font)).wrap());
                    buttons(ui);
                });
            } else {
                // Long actions go on their own row, right-aligned (Material guidance).
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(snack.text.as_str()).color(fg).font(text_font)).wrap());
                    // Wrap: two long actions can be wider than the snackbar itself.
                    ui.allocate_ui_with_layout(
                        egui::vec2(inner, 44.0),
                        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (label, a) in snack.actions.iter().rev() {
                                if widgets::text_button(ui, label, accent).clicked() {
                                    action = Some(a.clone());
                                }
                            }
                        },
                    );
                });
            }
        });
    });
    if let Some(a) = action {
        core.run_snack_action(a);
    }
}
