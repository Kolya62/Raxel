// SPDX-License-Identifier: GPL-3.0-or-later

//! "Access from PC": runs an FTP server for the main storage.

use egui::{Align2, Color32, FontId, RichText, Sense, Ui, vec2};

use super::icons;
use super::theme;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;

const PORT: u16 = 2121;

fn random_password() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(7);
    format!("{:06}", (t ^ (t >> 17)) % 1_000_000)
}

pub struct PcAccessPage {
    anonymous: bool,
    password: String,
}

impl Default for PcAccessPage {
    fn default() -> Self {
        Self { anonymous: false, password: random_password() }
    }
}

impl PcAccessPage {
    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("pc-bar")
            .exact_size(bar_height())
            .frame(widgets::bar_frame(&p))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if widgets::icon_button(ui, icons::BACK, p.bar_text).clicked() {
                        core.nav.push(Nav::Pop);
                    }
                    widgets::bar_title(ui, s().pc_access, &p);
                });
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(28.0);
                let running = core.ftp_server.is_some();
                let (r, _) = ui.allocate_exact_size(vec2(120.0, 120.0), Sense::hover());
                let color = if running { Color32::from_rgb(0x3D, 0xAA, 0x5C) } else { p.text_dim };
                ui.painter().circle_filled(r.center(), 60.0, theme::tint(color, p.bg, 0.15));
                icons::glyph(ui.painter(), r.center(), icons::DEVICES, 56.0, color);
                ui.add_space(16.0);
                ui.label(RichText::new(if running { s().server_running } else { s().server_stopped }).font(theme::medium(18.0)).color(p.text));
                ui.add_space(14.0);

                if let Some(cfg) = core.ftp_server.as_ref().map(|s| s.config.clone()) {
                    let ips = raxel_ftpd::local_ipv4();
                    let mut copied = false;
                    let addr = match ips.first() {
                        Some(ip) => format!("ftp://{ip}:{}", cfg.port),
                        None => s().no_network.to_owned(),
                    };
                    egui::Frame::new().fill(p.surface).corner_radius(14).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.set_width((ui.available_width() - 32.0).min(420.0));
                        ui.label(RichText::new(s().enter_on_pc).small().color(p.text_dim));
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, &addr, theme::medium(20.0), p.accent);
                        if resp.clicked() {
                            ui.ctx().copy_text(addr.clone());
                            copied = true;
                        }
                        if !cfg.password.is_empty() {
                            ui.add_space(6.0);
                            ui.label(RichText::new(format!("{}: {}", s().user, cfg.user)).color(p.text));
                            ui.label(RichText::new(format!("{}: {}", s().password, cfg.password)).font(FontId::monospace(16.0)).color(p.text));
                        } else {
                            ui.label(RichText::new(s().anonymous).color(p.text_dim));
                        }
                    });
                    if copied {
                        core.toast(s().copied);
                    }
                    ui.add_space(20.0);
                    if widgets::primary_button(ui, s().stop, &p).clicked() {
                        core.ftp_server = None;
                    }
                } else {
                    ui.add_sized(
                        [ui.available_width().min(380.0), 0.0],
                        egui::Label::new(RichText::new(s().pc_access_hint).color(p.text_dim)).wrap(),
                    );
                    ui.add_space(12.0);
                    ui.allocate_ui(vec2(ui.available_width().min(380.0), 44.0), |ui| {
                        if widgets::choice_row(ui, s().anonymous, self.anonymous, false, &p).clicked() {
                            self.anonymous = !self.anonymous;
                        }
                    });
                    ui.add_space(16.0);
                    if widgets::primary_button(ui, s().start, &p).clicked() {
                        let cfg = raxel_ftpd::Config {
                            root: core.primary_volume().into(),
                            port: PORT,
                            user: "raxel".into(),
                            password: if self.anonymous { String::new() } else { self.password.clone() },
                        };
                        match raxel_ftpd::FtpServer::start(cfg) {
                            Ok(srv) => core.ftp_server = Some(srv),
                            Err(e) => core.toast(format!("{}: {e}", s().failed)),
                        }
                    }
                }
            });
        });
    }
}
