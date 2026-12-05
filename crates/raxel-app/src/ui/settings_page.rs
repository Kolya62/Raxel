// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{RichText, Ui};

use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;
use crate::settings::ThemeMode;

pub fn show(ui: &mut Ui, core: &mut Core) {
    let p = core.p;
    egui::Panel::top("settings-bar")
        .exact_size(bar_height())
        .frame(widgets::bar_frame(&p))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                    core.nav.push(Nav::Pop);
                }
                widgets::bar_title(ui, s().settings, &p);
            });
        });
    egui::CentralPanel::no_frame().show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                let st = &mut core.settings;
                let mut changed = false;
                section(ui, s().theme, &p);
                for (m, label) in [(ThemeMode::System, s().theme_system), (ThemeMode::Light, s().theme_light), (ThemeMode::Dark, s().theme_dark)] {
                    if widgets::choice_row(ui, label, st.theme == m, true, &p).clicked() {
                        st.theme = m;
                        changed = true;
                    }
                }
                section(ui, s().date_format, &p);
                for (f, label) in [(0u8, "31.12.2026"), (1, "2026-12-31"), (2, "12/31/2026")] {
                    if widgets::choice_row(ui, label, st.date_format == f, true, &p).clicked() {
                        st.date_format = f;
                        changed = true;
                    }
                }
                section(ui, s().files, &p);
                for (flag, label) in [
                    (&mut st.show_hidden, s().show_hidden),
                    (&mut st.folders_first, s().folders_first),
                    (&mut st.player_gestures, s().player_gestures),
                ] {
                    if widgets::choice_row(ui, label, *flag, false, &p).clicked() {
                        *flag = !*flag;
                        changed = true;
                    }
                }
                section(ui, s().root_access, &p);
                let root_on = st.root;
                if widgets::choice_row(ui, s().root_access_hint, root_on, false, &p).clicked() {
                    if root_on {
                        st.root = false;
                        core.registry.unmount(raxel_vfs::RootFs::ID);
                        core.save_settings();
                    } else {
                        core.check_root(true);
                    }
                    return;
                }
                section(ui, s().adb_access, &p);
                let adb_on = core.registry.get(crate::app::ADB_FS).is_ok();
                if widgets::choice_row(ui, s().adb_access_hint, adb_on, false, &p).clicked() {
                    if adb_on {
                        core.forget_adb();
                    } else {
                        core.check_adb(true);
                    }
                    return;
                }
                section(ui, s().about, &p);
                ui.label(RichText::new(format!("Raxel {}", env!("CARGO_PKG_VERSION"))).color(p.text));
                ui.label(RichText::new(s().license_note).small().color(p.text_dim));
                if changed {
                    core.save_settings();
                }
            });
        });
    });
}

fn section(ui: &mut Ui, title: &str, p: &super::theme::Palette) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(super::theme::medium(13.5)).color(p.accent));
    ui.add_space(4.0);
}
