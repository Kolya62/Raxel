// SPDX-License-Identifier: GPL-3.0-or-later

//! Saved network connections (FTP, FTPS, SFTP, WebDAV, SMB).

use std::path::PathBuf;

use egui::{FontId, Id, Rect, RichText, Sense, Ui, pos2, vec2};
use raxel_net::{Kind, Remote};

use super::icons;
use super::theme;
use super::widgets::{self, bar_height};
use crate::app::{Core, Msg, Nav};
use crate::i18n::s;

fn file() -> PathBuf {
    crate::platform::data_dir().join("remotes.json")
}

pub fn load() -> Vec<Remote> {
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(list: &[Remote]) {
    let path = file();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(b) = serde_json::to_vec_pretty(list) {
        if let Err(e) = std::fs::write(&path, b) {
            log::warn!("save remotes: {e}");
        }
    }
}

/// Connects in the background; the browser opens when [`Msg::Mounted`] arrives.
pub fn connect(core: &mut Core, remote: Remote) {
    if core.registry.get(&remote.fs_id()).is_ok() {
        open(core, &remote);
        return;
    }
    core.connecting = Some(remote.display());
    let (tx, ctx) = (core.tx.clone(), core.ctx.clone());
    std::thread::spawn(move || {
        let res = raxel_net::connect(&remote).map_err(|e| e.to_string());
        Core::send(&tx, &ctx, Msg::Mounted(remote, res));
    });
}

pub fn open(core: &mut Core, remote: &Remote) {
    let home = core.registry.get(&remote.fs_id()).ok().and_then(|fs| fs.home());
    let start = if remote.path.trim().is_empty() || matches!(remote.kind, Kind::WebDav | Kind::WebDavs | Kind::Smb) {
        home.unwrap_or_else(|| remote.start_path())
    } else {
        remote.start_path()
    };
    core.nav.push(Nav::Open(super::browser::Source::Dir {
        dir: raxel_vfs::VPath::new(remote.fs_id(), start),
        only: None,
    }));
}

#[derive(Default)]
pub struct RemotesPage {
    editing: Option<(Remote, bool)>,
    menu_for: Option<u64>,
}

impl RemotesPage {
    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("remotes-bar")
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
                        widgets::bar_title(ui, s().remote, &p);
                    });
                    if widgets::icon_button(ui, icons::ADD, p.bar_text).clicked() {
                        let id = core.remotes.iter().map(|r| r.id).max().unwrap_or(0) + 1;
                        self.editing = Some((
                            Remote {
                                id,
                                name: String::new(),
                                kind: Kind::Ftp,
                                host: String::new(),
                                port: 21,
                                user: String::new(),
                                password: String::new(),
                                path: String::new(),
                                insecure: false,
                            },
                            true,
                        ));
                    }
                });
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(name) = &core.connecting {
                widgets::progress_bar(ui, None, &p);
                ui.label(RichText::new(format!("{} {name}…", s().connecting)).color(p.text_dim));
            }
            if core.remotes.is_empty() {
                super::browser::empty_state(ui, icons::DNS, s().no_remotes, &p);
                return;
            }
            let list = core.remotes.clone();
            for r in &list {
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                if resp.is_pointer_button_down_on() || resp.hovered() {
                    ui.painter().rect_filled(row, 0, p.accent_soft.gamma_multiply(0.6));
                }
                let c = pos2(row.left() + 36.0, row.center().y);
                ui.painter().circle_filled(c, 20.0, theme::tint(p.accent, p.surface, 0.15));
                let g = match r.kind {
                    Kind::Sftp => icons::LOCK,
                    Kind::WebDav | Kind::WebDavs => icons::CLOUD,
                    Kind::Smb => icons::LAN,
                    _ => icons::DNS,
                };
                icons::glyph(ui.painter(), c, g, 22.0, p.accent);
                let mounted = core.registry.get(&r.fs_id()).is_ok();
                let g = widgets::layout_truncated(ui, &r.display(), FontId::proportional(15.5), p.text, row.width() - 140.0, 1);
                ui.painter().galley(pos2(row.left() + 72.0, row.center().y - 20.0), g, p.text);
                let sub = format!("{} · {}@{}:{}", r.kind.label(), r.user, r.host, r.port);
                let g = widgets::layout_truncated(ui, &sub, FontId::proportional(12.0), p.text_dim, row.width() - 140.0, 1);
                ui.painter().galley(pos2(row.left() + 72.0, row.center().y + 3.0), g, p.text_dim);
                if mounted {
                    ui.painter().circle_filled(pos2(row.right() - 64.0, row.center().y), 5.0, egui::Color32::from_rgb(0x3D, 0xAA, 0x5C));
                }
                let more = Rect::from_center_size(pos2(row.right() - 28.0, row.center().y), vec2(48.0, 48.0));
                let more_resp = ui.interact(more, Id::new(("remote-more", r.id)), Sense::click());
                icons::glyph(ui.painter(), more.center(), icons::MORE_VERT, 22.0, p.text_dim);
                if more_resp.clicked() || resp.long_touched() || resp.secondary_clicked() {
                    self.menu_for = Some(r.id);
                } else if resp.clicked() {
                    connect(core, r.clone());
                }
            }
        });
        self.menu(ui.ctx(), core);
        self.editor(ui.ctx(), core);
    }

    fn menu(&mut self, ctx: &egui::Context, core: &mut Core) {
        let Some(id) = self.menu_for else { return };
        let Some(r) = core.remotes.iter().find(|r| r.id == id).cloned() else {
            self.menu_for = None;
            return;
        };
        let p = core.p;
        let mut close = false;
        let resp = egui::Modal::new(Id::new("remote-menu"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(12)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width(280.0);
                ui.label(RichText::new(r.display()).font(theme::medium(16.0)).color(p.text));
                ui.add_space(6.0);
                if widgets::menu_row(ui, Some(icons::EDIT), s().edit, &p).clicked() {
                    self.editing = Some((r.clone(), false));
                    close = true;
                }
                if core.registry.get(&r.fs_id()).is_ok() && widgets::menu_row(ui, Some(icons::CLOSE), s().disconnect, &p).clicked() {
                    core.registry.unmount(&r.fs_id());
                    close = true;
                }
                if widgets::menu_row(ui, Some(icons::DELETE), s().delete, &p).clicked() {
                    core.registry.unmount(&r.fs_id());
                    core.remotes.retain(|x| x.id != r.id);
                    save(&core.remotes);
                    close = true;
                }
            });
        if close || resp.should_close() {
            self.menu_for = None;
        }
    }

    fn editor(&mut self, ctx: &egui::Context, core: &mut Core) {
        let Some((mut r, is_new)) = self.editing.take() else { return };
        let p = core.p;
        let mut keep = true;
        let mut save_it = false;
        let resp = egui::Modal::new(Id::new("remote-edit"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(18)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 40.0).clamp(260.0, 440.0));
                ui.label(RichText::new(if is_new { s().add_remote } else { s().edit }).font(theme::medium(18.0)).color(p.text));
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.62).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for k in Kind::ALL {
                            let on = r.kind == k;
                            let text = RichText::new(k.label()).color(if on { egui::Color32::WHITE } else { p.text });
                            if ui.add(egui::Button::new(text).fill(if on { p.accent } else { p.divider }).corner_radius(16)).clicked() && !on {
                                if r.port == r.kind.default_port() {
                                    r.port = k.default_port();
                                }
                                r.kind = k;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let field = |ui: &mut Ui, id: &str, label: &str, v: &mut String| {
                        ui.label(RichText::new(label).small().color(p.text_dim));
                        widgets::text_field(ui, Id::new(("remote-field", id)), v, label, &p);
                        ui.add_space(4.0);
                    };
                    field(ui, "name", s().remote_name, &mut r.name);
                    field(ui, "host", s().host, &mut r.host);
                    let mut port = r.port.to_string();
                    field(ui, "port", s().port, &mut port);
                    if let Ok(v) = port.trim().parse() {
                        r.port = v;
                    }
                    field(ui, "user", s().user, &mut r.user);
                    ui.label(RichText::new(s().password).small().color(p.text_dim));
                    let pid = Id::new("remote-pass");
                    let resp = egui::TextEdit::singleline(&mut r.password)
                        .id(pid)
                        .password(true)
                        .margin(vec2(12.0, 12.0))
                        .desired_width(f32::INFINITY)
                        .show(ui)
                        .response
                        .response;
                    if resp.has_focus() {
                        crate::platform::ime_sync_kind(ui.ctx(), pid, &mut r.password, true);
                        ui.ctx().data_mut(|d| d.insert_temp(Id::new("ime-active"), true));
                    }
                    ui.add_space(4.0);
                    let hint = match r.kind {
                        Kind::Smb => s().path_hint_smb,
                        Kind::WebDav | Kind::WebDavs => s().path_hint_dav,
                        _ => s().path,
                    };
                    field(ui, "path", hint, &mut r.path);
                    if matches!(r.kind, Kind::Ftps | Kind::WebDavs) && widgets::choice_row(ui, s().insecure_tls, r.insecure, false, &p).clicked() {
                        r.insecure = !r.insecure;
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::text_button(ui, s().ok, p.accent).clicked() && !r.host.trim().is_empty() {
                        save_it = true;
                        keep = false;
                    }
                    if widgets::text_button(ui, s().cancel, p.text_dim).clicked() {
                        keep = false;
                    }
                });
            });
        if resp.should_close() {
            keep = false;
        }
        if save_it {
            r.host = r.host.trim().to_owned();
            core.registry.unmount(&r.fs_id());
            match core.remotes.iter_mut().find(|x| x.id == r.id) {
                Some(x) => *x = r.clone(),
                None => core.remotes.push(r.clone()),
            }
            save(&core.remotes);
        }
        if keep {
            self.editing = Some((r, is_new));
        }
    }
}
