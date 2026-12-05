// SPDX-License-Identifier: GPL-3.0-or-later

//! Music player screen and the mini player bar.

use std::sync::Arc;

use egui::{Align2, Color32, FontId, Id, Rect, Sense, TextureHandle, TextureOptions, Ui, pos2, vec2};
use raxel_media::{BAND_FREQS, BANDS, Player, Repeat};
use raxel_vfs::VPath;

use super::icons;
use super::theme::{self, Palette};
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav, Page};
use crate::i18n::s;

/// Player shared by the whole app (created on first use).
pub fn player(core: &mut Core) -> Option<Arc<Player>> {
    if core.player.is_none() {
        let ctx = core.ctx.clone();
        // The media notification is updated straight from the player, because the
        // UI does not run frames while the app is in the background.
        let cell: Arc<std::sync::OnceLock<std::sync::Weak<Player>>> = Arc::default();
        let cell2 = cell.clone();
        let last = std::sync::Mutex::new(String::new());
        let notify = move || {
            ctx.request_repaint();
            let Some(p) = cell2.get().and_then(|w| w.upgrade()) else { return };
            let st = p.state();
            let key = match &st.track {
                Some(t) => format!("{}:{}:{}", st.generation, t.title, st.playing),
                None => String::new(),
            };
            let mut l = last.lock().unwrap();
            if *l == key {
                return;
            }
            *l = key;
            match &st.track {
                Some(t) => {
                    let artist = if t.artist.is_empty() { s().app_name.to_owned() } else { t.artist.clone() };
                    crate::platform::start_media_session(&t.title, &artist, st.playing, p.position(), t.duration);
                }
                None => crate::platform::stop_keep_alive(),
            }
        };
        match Player::new(Arc::new(notify)) {
            Ok(p) => {
                p.set_eq(core.settings.eq_enabled, core.settings.eq);
                let p = Arc::new(p);
                let _ = cell.set(Arc::downgrade(&p));
                crate::platform::set_media_player(&p);
                core.player = Some(p);
            }
            Err(e) => {
                log::error!("audio: {e}");
                core.toast(format!("{}: {e}", s().failed));
            }
        }
    }
    core.player.clone()
}

/// Starts playing `queue[index]` and opens the player screen.
pub fn play(core: &mut Core, queue: Vec<VPath>, index: usize) {
    let Some(p) = player(core) else { return };
    p.load(queue.into_iter().map(|v| v.path).collect(), index);
    core.nav.push(Nav::Push(Page::Audio(AudioPage::default())));
}

#[derive(Default)]
pub struct AudioPage {
    cover: Option<(u64, Option<TextureHandle>)>,
    show_eq: bool,
    /// Seek preview while dragging the timeline.
    drag_pos: Option<f64>,
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl AudioPage {
    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let Some(player) = core.player.clone() else {
            core.nav.push(Nav::Pop);
            return;
        };
        let st = player.state();
        let pos = player.position();
        let p = core.p;
        let dark = Palette { ..theme::DARK };
        if st.playing {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }

        // Cover texture, decoded once per track.
        if self.cover.as_ref().map(|c| c.0) != Some(st.generation) {
            let tex = st.track.as_ref().and_then(|t| t.cover.clone()).and_then(|bytes| {
                let img = image::load_from_memory(&bytes).ok()?.thumbnail(800, 800).to_rgba8();
                let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                Some(ui.ctx().load_texture("audio-cover", ci, TextureOptions::LINEAR))
            });
            self.cover = Some((st.generation, tex));
        }

        let full = ui.max_rect();
        let bg = Color32::from_rgb(0x12, 0x16, 0x1C);
        ui.painter().rect_filled(full, 0, bg);

        // Top bar.
        let top = Rect::from_min_size(full.min, vec2(full.width(), bar_height()));
        let mut tui = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::left_to_right(egui::Align::Center)));
        tui.spacing_mut().item_spacing.x = 0.0;
        if widgets::icon_button(&mut tui, icons::BACK, Color32::WHITE).clicked() {
            core.nav.push(Nav::Pop);
        }
        tui.add_space(tui.available_width() - widgets::TOUCH * 2.0);
        if widgets::icon_button(&mut tui, icons::EQUALIZER, if self.show_eq { p.accent } else { Color32::WHITE }).clicked() {
            self.show_eq = !self.show_eq;
        }
        if widgets::icon_button(&mut tui, icons::SHARE, Color32::WHITE).clicked() {
            if let Some(t) = &st.track {
                core.share(&[VPath::local(t.path.clone())]);
            }
        }

        // Cover art.
        let side = (full.width() - 48.0).min(full.height() * 0.42);
        let cover = Rect::from_center_size(pos2(full.center().x, top.bottom() + 16.0 + side / 2.0), vec2(side, side));
        match self.cover.as_ref().and_then(|c| c.1.as_ref()) {
            Some(t) => crate::thumbs::paint_cover(ui.painter(), cover, t, 18),
            None => {
                ui.painter().rect_filled(cover, 18, Color32::from_rgb(0x1E, 0x26, 0x31));
                icons::glyph(ui.painter(), cover.center(), icons::MUSIC, side * 0.4, theme::kind_color(raxel_core::filetype::FileKind::Audio));
            }
        }

        let mut y = cover.bottom() + 24.0;
        let width = full.width() - 48.0;
        let x0 = full.left() + 24.0;
        if let Some(t) = &st.track {
            let g = widgets::layout_truncated(ui, &t.title, theme::medium(20.0), Color32::WHITE, width, 1);
            ui.painter().galley(pos2(full.center().x - g.size().x / 2.0, y), g, Color32::WHITE);
            y += 30.0;
            let sub = [t.artist.as_str(), t.album.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" — ");
            let g = widgets::layout_truncated(ui, &sub, FontId::proportional(14.0), Color32::from_gray(170), width, 1);
            ui.painter().galley(pos2(full.center().x - g.size().x / 2.0, y), g, Color32::from_gray(170));
            y += 34.0;

            // Timeline.
            let dur = t.duration.max(0.001);
            let bar = Rect::from_min_size(pos2(x0, y), vec2(width, 28.0));
            let resp = ui.interact(bar, Id::new("audio-seek"), Sense::click_and_drag());
            if let Some(ptr) = resp.interact_pointer_pos() {
                if resp.dragged() || resp.clicked() || resp.drag_started() {
                    self.drag_pos = Some((((ptr.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64) * dur);
                }
            }
            if resp.drag_stopped() || resp.clicked() {
                if let Some(t) = self.drag_pos.take() {
                    player.seek(t);
                }
            }
            let shown = self.drag_pos.unwrap_or(pos).min(dur);
            let f = (shown / dur) as f32;
            let line = Rect::from_center_size(bar.center(), vec2(bar.width(), 4.0));
            ui.painter().rect_filled(line, 2, Color32::from_gray(70));
            ui.painter().rect_filled(Rect::from_min_size(line.min, vec2(line.width() * f, 4.0)), 2, p.accent);
            ui.painter().circle_filled(pos2(line.left() + line.width() * f, line.center().y), 8.0, Color32::WHITE);
            y += 30.0;
            let small = FontId::proportional(12.5);
            ui.painter().text(pos2(x0, y), Align2::LEFT_TOP, fmt_time(shown), small.clone(), Color32::from_gray(170));
            ui.painter().text(pos2(x0 + width, y), Align2::RIGHT_TOP, fmt_time(t.duration), small, Color32::from_gray(170));
            y += 34.0;
        }
        if let Some(e) = &st.error {
            ui.painter().text(pos2(full.center().x, y - 20.0), Align2::CENTER_CENTER, e, FontId::proportional(12.5), dark.danger);
        }

        // Transport controls.
        let ctrl_y = y + 36.0;
        let slots = [
            (icons::SHUFFLE, 26.0, if st.shuffle { p.accent } else { Color32::from_gray(150) }),
            (icons::SKIP_PREV, 36.0, Color32::WHITE),
            (if st.playing { icons::PAUSE } else { icons::PLAY }, 44.0, Color32::WHITE),
            (icons::SKIP_NEXT, 36.0, Color32::WHITE),
            (icons::REPEAT, 26.0, if st.repeat != Repeat::Off { p.accent } else { Color32::from_gray(150) }),
        ];
        let step = width / slots.len() as f32;
        for (i, (g, size, color)) in slots.iter().enumerate() {
            let c = pos2(x0 + step * (i as f32 + 0.5), ctrl_y);
            let r = Rect::from_center_size(c, vec2(64.0, 64.0));
            let resp = ui.interact(r, Id::new(("audio-ctrl", i)), Sense::click());
            if i == 2 {
                ui.painter().circle_filled(c, 34.0, p.accent);
            } else if resp.is_pointer_button_down_on() {
                ui.painter().circle_filled(c, 28.0, Color32::from_white_alpha(25));
            }
            icons::glyph(ui.painter(), c, *g, *size, *color);
            if i == 4 && st.repeat == Repeat::One {
                ui.painter().text(c + vec2(9.0, 8.0), Align2::CENTER_CENTER, "1", theme::medium(10.0), *color);
            }
            if resp.clicked() {
                match i {
                    0 => player.set_shuffle(!st.shuffle),
                    1 => player.prev(),
                    2 => player.toggle(),
                    3 => player.next(),
                    _ => player.set_repeat(match st.repeat {
                        Repeat::Off => Repeat::All,
                        Repeat::All => Repeat::One,
                        Repeat::One => Repeat::Off,
                    }),
                }
            }
        }
        if st.queue.len() > 1 {
            ui.painter().text(
                pos2(full.center().x, ctrl_y + 52.0),
                Align2::CENTER_CENTER,
                format!("{} / {}", st.index + 1, st.queue.len()),
                FontId::proportional(12.0),
                Color32::from_gray(140),
            );
        }

        if self.show_eq {
            self.eq_panel(ui, core, &player, full);
        }
    }

    fn eq_panel(&mut self, ui: &mut Ui, core: &mut Core, player: &Player, full: Rect) {
        let p = core.p;
        let h = 260.0;
        let panel = Rect::from_min_max(pos2(full.left(), full.bottom() - h), full.max);
        ui.painter().rect_filled(panel, egui::CornerRadius { nw: 18, ne: 18, sw: 0, se: 0 }, Color32::from_rgb(0x1E, 0x26, 0x31));
        let mut changed = false;
        let st = &mut core.settings;
        let toggle = Rect::from_min_size(panel.min + vec2(16.0, 10.0), vec2(panel.width() - 32.0, 36.0));
        if ui.interact(toggle, Id::new("eq-toggle"), Sense::click()).clicked() {
            st.eq_enabled = !st.eq_enabled;
            changed = true;
        }
        icons::glyph(ui.painter(), toggle.left_center() + vec2(12.0, 0.0), if st.eq_enabled { icons::CHECK_BOX } else { icons::CHECK_BOX_BLANK }, 22.0, if st.eq_enabled { p.accent } else { Color32::GRAY });
        ui.painter().text(toggle.left_center() + vec2(36.0, 0.0), Align2::LEFT_CENTER, s().equalizer, FontId::proportional(15.0), Color32::WHITE);
        let reset = Rect::from_min_size(pos2(toggle.right() - 90.0, toggle.top()), vec2(90.0, 36.0));
        if ui.interact(reset, Id::new("eq-reset"), Sense::click()).clicked() {
            st.eq = [0.0; BANDS];
            changed = true;
        }
        ui.painter().text(reset.right_center(), Align2::RIGHT_CENTER, s().reset, FontId::proportional(13.5), p.accent);

        let area = Rect::from_min_max(pos2(panel.left() + 16.0, toggle.bottom() + 10.0), panel.max - vec2(16.0, 30.0));
        let w = area.width() / BANDS as f32;
        for b in 0..BANDS {
            let col = Rect::from_min_size(pos2(area.left() + w * b as f32, area.top()), vec2(w, area.height()));
            let track = Rect::from_center_size(col.center(), vec2(4.0, col.height() - 30.0));
            let resp = ui.interact(col, Id::new(("eq-band", b)), Sense::click_and_drag());
            if let Some(ptr) = resp.interact_pointer_pos() {
                if resp.dragged() || resp.clicked() {
                    let f = ((track.bottom() - ptr.y) / track.height()).clamp(0.0, 1.0);
                    st.eq[b] = ((f * 24.0 - 12.0) * 2.0).round() / 2.0;
                    changed = true;
                }
            }
            ui.painter().rect_filled(track, 2, Color32::from_gray(70));
            let f = (st.eq[b] + 12.0) / 24.0;
            let knob = pos2(track.center().x, track.bottom() - track.height() * f);
            let mid = track.center().y;
            ui.painter().line_segment([pos2(knob.x, mid), knob], egui::Stroke::new(4.0, if st.eq_enabled { p.accent } else { Color32::GRAY }));
            ui.painter().circle_filled(knob, 9.0, Color32::WHITE);
            let hz = BAND_FREQS[b];
            let label = if hz >= 1000.0 { format!("{}k", (hz / 1000.0).round()) } else { format!("{hz}") };
            ui.painter().text(pos2(col.center().x, col.bottom() + 4.0), Align2::CENTER_TOP, label, FontId::proportional(11.5), Color32::from_gray(170));
            ui.painter().text(pos2(col.center().x, track.top() - 14.0), Align2::CENTER_CENTER, format!("{:+.0}", st.eq[b]), FontId::proportional(10.5), Color32::from_gray(140));
        }
        if changed {
            player.set_eq(st.eq_enabled, st.eq);
            core.save_settings();
        }
    }
}

/// Compact "now playing" bar shown on other screens while music plays.
pub fn mini_player(ui: &mut Ui, core: &mut Core) {
    let Some(player) = core.player.clone() else { return };
    let st = player.state();
    let Some(t) = st.track.clone() else { return };
    let p = core.p;
    egui::Panel::bottom("mini-player")
        .exact_size(60.0)
        .frame(egui::Frame::new().fill(p.surface))
        .show_separator_line(false)
        .show(ui, |ui| {
            let r = ui.max_rect();
            ui.painter().line_segment([r.left_top(), r.right_top()], egui::Stroke::new(1.0, p.divider));
            let dur = t.duration.max(0.001);
            let f = (player.position() / dur).clamp(0.0, 1.0) as f32;
            ui.painter().rect_filled(Rect::from_min_size(r.left_top(), vec2(r.width() * f, 2.0)), 0, p.accent);
            let open = ui.interact(Rect::from_min_max(r.min, pos2(r.right() - 110.0, r.bottom())), Id::new("mini-open"), Sense::click());
            icons::glyph(ui.painter(), pos2(r.left() + 30.0, r.center().y), icons::MUSIC, 24.0, theme::kind_color(raxel_core::filetype::FileKind::Audio));
            let g = widgets::layout_truncated(ui, &t.title, theme::medium(14.5), p.text, r.width() - 180.0, 1);
            ui.painter().galley(pos2(r.left() + 58.0, r.center().y - 18.0), g, p.text);
            let g = widgets::layout_truncated(ui, &t.artist, FontId::proportional(12.0), p.text_dim, r.width() - 180.0, 1);
            ui.painter().galley(pos2(r.left() + 58.0, r.center().y + 2.0), g, p.text_dim);
            let mut x = r.right() - 104.0;
            for (i, g) in [if st.playing { icons::PAUSE } else { icons::PLAY }, icons::CLOSE].into_iter().enumerate() {
                let br = Rect::from_min_size(pos2(x, r.top()), vec2(52.0, r.height()));
                let resp = ui.interact(br, Id::new(("mini-btn", i)), Sense::click());
                icons::glyph(ui.painter(), br.center(), g, 28.0, p.text);
                if resp.clicked() {
                    if i == 0 { player.toggle() } else { player.stop() }
                }
                x += 52.0;
            }
            if open.clicked() {
                core.nav.push(Nav::Push(Page::Audio(AudioPage::default())));
            }
            if st.playing {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        });
}
