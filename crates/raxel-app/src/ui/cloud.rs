// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud accounts: list, sign-in (OAuth in the browser), API keys.

use std::collections::HashMap;
use std::path::PathBuf;

use egui::{FontId, Id, Rect, RichText, Sense, Ui, pos2, vec2};
use raxel_net::cloud::{ApiKeys, CloudAccount, PendingAuth, Provider};
use serde::{Deserialize, Serialize};

use super::icons;
use super::theme;
use super::widgets::{self, bar_height};
use crate::app::{Core, Msg, Nav};
use crate::i18n::s;
use crate::platform;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct CloudStore {
    pub accounts: Vec<CloudAccount>,
    /// Keys entered in the app (override the built-in ones).
    #[serde(default)]
    pub keys: HashMap<Provider, ApiKeys>,
}

fn file() -> PathBuf {
    platform::data_dir().join("clouds.json")
}

impl CloudStore {
    pub fn load() -> Self {
        // Parse entries one by one so an account of a removed provider (e.g. OneDrive)
        // is skipped instead of discarding the whole store.
        let Some(v) = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else {
            return Self::default();
        };
        let accounts = v["accounts"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect())
            .unwrap_or_default();
        let keys = v["keys"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, x)| {
                        let p = serde_json::from_value(serde_json::Value::String(k.clone())).ok()?;
                        Some((p, serde_json::from_value(x.clone()).ok()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { accounts, keys }
    }

    pub fn save(&self) {
        let p = file();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(p, b);
        }
    }

    /// Keys for a provider: user-entered first, then built-in.
    pub fn keys_for(&self, p: Provider) -> Option<ApiKeys> {
        self.keys.get(&p).filter(|k| !k.client_id.trim().is_empty()).cloned().or_else(|| p.builtin_keys())
    }
}

/// Mounts an account (persisting refreshed tokens) and opens its root.
pub fn open(core: &mut Core, acc: &CloudAccount) {
    let id = acc.fs_id();
    if core.registry.get(&id).is_err() {
        let tx = core.tx.clone();
        let ctx = core.ctx.clone();
        let fs = raxel_net::cloud::connect(acc.clone(), move |a| Core::send(&tx, &ctx, Msg::CloudTokens(a.clone())));
        core.registry.mount(fs);
    }
    core.nav.push(Nav::Open(super::browser::Source::Dir { dir: raxel_vfs::VPath::new(id, "/"), only: None }));
}

/// Begins sign-in for `p`: opens the provider's login page.
fn start(core: &mut Core, p: Provider) {
    let Some(keys) = core.clouds.keys_for(p) else { return };
    let redirect = platform::oauth_redirect_uri(p, &keys.client_id);
    let auth = PendingAuth::start(p, keys, redirect);
    platform::open_url(&auth.url);
    core.pending_auth = Some(auth);
}

/// Called every frame: completes sign-in when the redirect arrives.
pub fn poll_redirect(core: &mut Core) {
    let Some(url) = platform::take_oauth_redirect() else { return };
    let Some(auth) = core.pending_auth.take() else { return };
    let id = core.clouds.accounts.iter().map(|a| a.id).max().unwrap_or(0) + 1;
    core.connecting = Some(auth.provider.label().to_owned());
    let (tx, ctx) = (core.tx.clone(), core.ctx.clone());
    std::thread::spawn(move || {
        let res = auth.finish(&url, id).map_err(|e| e.to_string());
        Core::send(&tx, &ctx, Msg::CloudAdded(res));
    });
}

#[derive(Default)]
pub struct CloudPage {
    choosing: bool,
    keys_for: Option<(Provider, ApiKeys)>,
    menu_for: Option<u64>,
}

impl CloudPage {
    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let p = core.p;
        egui::Panel::top("cloud-bar")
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
                        widgets::bar_title(ui, s().cloud, &p);
                    });
                    if widgets::icon_button(ui, icons::ADD, p.bar_text).clicked() {
                        self.choosing = true;
                    }
                });
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            if let Some(name) = &core.connecting {
                widgets::progress_bar(ui, None, &p);
                ui.label(RichText::new(format!("{} {name}…", s().connecting)).color(p.text_dim));
            } else if let Some(a) = &core.pending_auth {
                ui.label(RichText::new(format!("{} {}…", s().waiting_login, a.provider.label())).color(p.text_dim));
            }
            if core.clouds.accounts.is_empty() {
                super::browser::empty_state(ui, icons::CLOUD, s().no_clouds, &p);
                return;
            }
            for acc in core.clouds.accounts.clone() {
                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                if resp.is_pointer_button_down_on() || resp.hovered() {
                    ui.painter().rect_filled(row, 0, p.accent_soft.gamma_multiply(0.6));
                }
                icons::paint_cloud(ui.painter(), pos2(row.left() + 36.0, row.center().y), 20.0, acc.provider);
                let t = widgets::layout_truncated(ui, acc.provider.label(), FontId::proportional(15.5), p.text, row.width() - 140.0, 1);
                ui.painter().galley(pos2(row.left() + 72.0, row.center().y - 20.0), t, p.text);
                let t = widgets::layout_truncated(ui, &acc.name, FontId::proportional(12.0), p.text_dim, row.width() - 140.0, 1);
                ui.painter().galley(pos2(row.left() + 72.0, row.center().y + 3.0), t, p.text_dim);
                let more = Rect::from_center_size(pos2(row.right() - 28.0, row.center().y), vec2(48.0, 48.0));
                let mr = ui.interact(more, Id::new(("cloud-more", acc.id)), Sense::click());
                icons::glyph(ui.painter(), more.center(), icons::MORE_VERT, 22.0, p.text_dim);
                if mr.clicked() || resp.long_touched() || resp.secondary_clicked() {
                    self.menu_for = Some(acc.id);
                } else if resp.clicked() {
                    open(core, &acc);
                }
            }
        });
        self.chooser(ui.ctx(), core);
        self.keys_editor(ui.ctx(), core);
        self.account_menu(ui.ctx(), core);
    }

    fn chooser(&mut self, ctx: &egui::Context, core: &mut Core) {
        if !self.choosing {
            return;
        }
        let p = core.p;
        let mut close = false;
        let resp = egui::Modal::new(Id::new("cloud-choose"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(16)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(240.0, 400.0));
                ui.label(RichText::new(s().add_cloud).font(theme::medium(18.0)).color(p.text));
                ui.add_space(8.0);
                for prov in Provider::ALL {
                    let has = core.clouds.keys_for(prov).is_some();
                    let label = if has { prov.label().to_owned() } else { format!("{} — {}", prov.label(), s().no_api_key) };
                    let r = widgets::menu_row_painted(ui, true, &label, &p, |pt, c| icons::paint_cloud(pt, c, 14.0, prov));
                    if r.clicked() {
                        if has {
                            start(core, prov);
                        } else {
                            let keys = core.clouds.keys.get(&prov).cloned().unwrap_or_default();
                            self.keys_for = Some((prov, keys));
                        }
                        close = true;
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new(s().api_keys_hint).small().color(p.text_dim));
                if widgets::menu_row(ui, Some(icons::SETTINGS), s().api_keys, &p).clicked() {
                    let prov = Provider::Dropbox;
                    self.keys_for = Some((prov, core.clouds.keys.get(&prov).cloned().unwrap_or_default()));
                    close = true;
                }
            });
        if close || resp.should_close() {
            self.choosing = false;
        }
    }

    fn keys_editor(&mut self, ctx: &egui::Context, core: &mut Core) {
        let Some((mut prov, mut keys)) = self.keys_for.take() else { return };
        let p = core.p;
        let mut keep = true;
        let resp = egui::Modal::new(Id::new("cloud-keys"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(18)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 40.0).clamp(260.0, 440.0));
                ui.label(RichText::new(s().api_keys).font(theme::medium(18.0)).color(p.text));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for pr in Provider::ALL {
                        let on = pr == prov;
                        let text = RichText::new(pr.label()).color(if on { egui::Color32::WHITE } else { p.text });
                        if ui.add(egui::Button::new(text).fill(if on { p.accent } else { p.divider }).corner_radius(16)).clicked() && !on {
                            core.clouds.keys.insert(prov, keys.clone());
                            prov = pr;
                            keys = core.clouds.keys.get(&pr).cloned().unwrap_or_default();
                        }
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("Client ID").small().color(p.text_dim));
                widgets::text_field(ui, Id::new("cloud-client-id"), &mut keys.client_id, "client_id", &p);
                if prov.needs_secret() || prov == Provider::YandexDisk || prov == Provider::GoogleDrive {
                    ui.label(RichText::new(s().client_secret).small().color(p.text_dim));
                    widgets::password_field(ui, Id::new("cloud-secret"), &mut keys.client_secret, "client_secret", &p);
                }
                let redirect = if keys.client_id.is_empty() { prov.mobile_redirect("…") } else { prov.mobile_redirect(&keys.client_id) };
                ui.add_space(6.0);
                ui.label(RichText::new(format!("{}: {redirect}", s().redirect_uri)).small().color(p.text_dim));
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::text_button(ui, s().ok, p.accent).clicked() {
                        keys.client_id = keys.client_id.trim().to_owned();
                        keys.client_secret = keys.client_secret.trim().to_owned();
                        core.clouds.keys.insert(prov, keys.clone());
                        core.clouds.save();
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
        if keep {
            self.keys_for = Some((prov, keys));
        }
    }

    fn account_menu(&mut self, ctx: &egui::Context, core: &mut Core) {
        let Some(id) = self.menu_for else { return };
        let Some(acc) = core.clouds.accounts.iter().find(|a| a.id == id).cloned() else {
            self.menu_for = None;
            return;
        };
        let p = core.p;
        let mut close = false;
        let resp = egui::Modal::new(Id::new("cloud-menu"))
            .frame(egui::Frame::new().fill(p.surface).corner_radius(18).inner_margin(egui::Margin::same(12)))
            .backdrop_color(p.scrim)
            .show(ctx, |ui| {
                ui.set_width(280.0);
                ui.label(RichText::new(format!("{} · {}", acc.provider.label(), acc.name)).font(theme::medium(15.0)).color(p.text));
                ui.add_space(6.0);
                if widgets::menu_row(ui, Some(icons::DELETE), s().disconnect, &p).clicked() {
                    core.registry.unmount(&acc.fs_id());
                    core.clouds.accounts.retain(|a| a.id != acc.id);
                    core.clouds.save();
                    close = true;
                }
            });
        if close || resp.should_close() {
            self.menu_for = None;
        }
    }
}
