// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{RichText, Ui};

use super::icons;
use super::theme;
use super::widgets;
use crate::app::Core;
use crate::i18n::s;
use crate::platform;

pub fn show(ui: &mut Ui, core: &mut Core) {
    let p = core.p;
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.22);
        let (r, _) = ui.allocate_exact_size(egui::vec2(96.0, 96.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 48.0, p.accent_soft);
        icons::glyph(ui.painter(), r.center(), icons::FOLDER_OPEN, 48.0, p.accent);
        ui.add_space(24.0);
        ui.label(RichText::new(s().perm_title).font(theme::medium(21.0)).color(p.text));
        ui.add_space(10.0);
        ui.add_sized(
            [ui.available_width().min(340.0), 0.0],
            egui::Label::new(RichText::new(s().perm_text).color(p.text_dim)).wrap(),
        );
        ui.add_space(28.0);
        if widgets::primary_button(ui, s().perm_button, &p).clicked() {
            platform::request_all_files_access();
        }
    });
}
