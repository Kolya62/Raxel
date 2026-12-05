// SPDX-License-Identifier: GPL-3.0-or-later

//! Video player: the platform decodes into an external (OES) texture that we
//! draw with a small shader; all controls and gestures are egui.

use std::sync::{Arc, Mutex};

use eframe::glow::{self, HasContext};
use egui::{Align2, Color32, FontId, Id, Rect, Sense, Ui, pos2, vec2};
use raxel_vfs::VPath;

use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Nav};
use crate::i18n::s;
use crate::platform::{self, VideoFrame};

const TEXTURE_EXTERNAL_OES: u32 = 0x8D65;

struct Gl {
    tex: glow::Texture,
    program: Option<glow::Program>,
    vbo: Option<glow::Buffer>,
    vao: Option<glow::VertexArray>,
}

pub struct VideoPage {
    path: VPath,
    /// Shown in the top bar.
    title: String,
    /// Opened by another app (URL / content URI): no share, Back returns to it.
    pub external: bool,
    gl: Option<Arc<Mutex<Gl>>>,
    started: bool,
    frame: VideoFrame,
    chrome: bool,
    chrome_until: f64,
    /// Seek preview while dragging horizontally.
    seek_preview: Option<f64>,
    gesture: Gesture,
    hint: Option<(String, f64)>,
    brightness: f32,
    fullscreen: bool,
    ctx: Option<egui::Context>,
}

#[derive(Clone, Copy, PartialEq)]
enum Gesture {
    None,
    Seek { start: f64 },
    Volume { acc: f32 },
    Brightness,
}

impl VideoPage {
    pub fn new(path: VPath) -> Self {
        let title = path.name().to_owned();
        Self::with_title(path, title, false)
    }

    /// Video handed over by another app (`ACTION_VIEW`): `uri` is a URL or content URI.
    pub fn external(uri: String, title: String) -> Self {
        let title = if title.is_empty() {
            uri.rsplit('/').next().unwrap_or(&uri).split('?').next().unwrap_or_default().to_owned()
        } else {
            title
        };
        Self::with_title(VPath::local(uri), title, true)
    }

    fn with_title(path: VPath, title: String, external: bool) -> Self {
        Self {
            path,
            title,
            external,
            gl: None,
            started: false,
            frame: VideoFrame::default(),
            chrome: true,
            chrome_until: 0.0,
            seek_preview: None,
            gesture: Gesture::None,
            hint: None,
            brightness: 0.5,
            fullscreen: false,
            ctx: None,
        }
    }

    /// Releases the player and GL objects.
    pub fn close(&mut self, gl: Option<&Arc<glow::Context>>) {
        platform::video_close();
        platform::set_brightness(-1.0);
        platform::set_sensor_rotation(false);
        if self.fullscreen {
            self.fullscreen = false;
            if let Some(ctx) = &self.ctx {
                platform::set_fullscreen(ctx, false);
            }
        }
        if let (Some(g), Some(gl)) = (self.gl.take(), gl) {
            let g = g.lock().unwrap();
            unsafe {
                gl.delete_texture(g.tex);
                if let Some(p) = g.program {
                    gl.delete_program(p);
                }
                if let Some(b) = g.vbo {
                    gl.delete_buffer(b);
                }
                if let Some(v) = g.vao {
                    gl.delete_vertex_array(v);
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, core: &mut Core) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, Color32::BLACK);
        let now = ui.input(|i| i.time);

        if !self.started {
            self.started = true;
            self.ctx = Some(ui.ctx().clone());
            self.chrome_until = now + 3.0;
            if let Some(gl) = core.gl.clone() {
                // SAFETY: called on the UI thread with egui's GL context current.
                let tex = unsafe {
                    let t = gl.create_texture().ok();
                    if let Some(t) = t {
                        gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(t));
                        gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                        gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                        gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                        gl.tex_parameter_i32(TEXTURE_EXTERNAL_OES, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
                        gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
                    }
                    t
                };
                if let Some(tex) = tex {
                    platform::video_open(&self.path.path, tex.0.get());
                    self.gl = Some(Arc::new(Mutex::new(Gl { tex, program: None, vbo: None, vao: None })));
                }
            }
            platform::set_keep_screen_on(true);
            platform::set_sensor_rotation(true);
        }
        if let Some(f) = platform::video_update() {
            self.frame = f;
        }
        let f = self.frame;
        if f.playing || f.buffering {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }

        // Video quad, letterboxed.
        if let (Some(g), true) = (&self.gl, f.width > 0.0 && f.height > 0.0) {
            let scale = (full.width() / f.width).min(full.height() / f.height);
            let rect = Rect::from_center_size(full.center(), vec2(f.width, f.height) * scale);
            let g = g.clone();
            let m = f.matrix;
            let cb = eframe::egui_glow::CallbackFn::new(move |_info, painter| {
                draw(painter.gl(), &mut g.lock().unwrap(), &m);
            });
            ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(cb) });
        } else if self.gl.is_none() {
            ui.painter().text(full.center(), Align2::CENTER_CENTER, s().video_unsupported, FontId::proportional(15.0), Color32::GRAY);
        }

        if ui.input(|i| i.key_pressed(egui::Key::F) || i.key_pressed(egui::Key::F11)) {
            self.toggle_fullscreen(ui.ctx());
        }

        self.gestures(ui, core, full, now);

        if f.buffering {
            widgets::progress_bar(ui, None, &core.p);
        }
        if let Some((text, until)) = &self.hint {
            if now < *until {
                let r = Rect::from_center_size(full.center(), vec2(160.0, 56.0));
                ui.painter().rect_filled(r, 14, Color32::from_black_alpha(170));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(18.0), Color32::WHITE);
            } else {
                self.hint = None;
            }
        }
        if f.playing && now > self.chrome_until && self.seek_preview.is_none() {
            self.chrome = false;
        }
        if self.chrome || !f.playing {
            self.chrome_ui(ui, core, full, now);
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        platform::set_fullscreen(ctx, self.fullscreen);
    }

    fn gestures(&mut self, ui: &mut Ui, core: &mut Core, full: Rect, now: f64) {
        let resp = ui.interact(full, Id::new("video-surface"), Sense::click_and_drag());
        let f = self.frame;
        if resp.double_clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let delta = if p.x < full.center().x { -10.0 } else { 10.0 };
                platform::video_seek((f.position + delta).clamp(0.0, f.duration.max(0.0)));
                self.hint = Some((format!("{:+.0} c", delta), now + 0.8));
            }
        } else if resp.clicked() {
            self.chrome = !self.chrome;
            self.chrome_until = now + 3.0;
        }
        if !core.settings.player_gestures {
            return;
        }
        if resp.drag_started() {
            let d = resp.drag_delta();
            let start = resp.interact_pointer_pos().unwrap_or(full.center());
            self.gesture = if d.x.abs() > d.y.abs() {
                Gesture::Seek { start: f.position }
            } else if start.x > full.center().x {
                Gesture::Volume { acc: 0.0 }
            } else {
                Gesture::Brightness
            };
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            match &mut self.gesture {
                Gesture::Seek { start } => {
                    let cur = self.seek_preview.unwrap_or(*start) + (d.x / full.width()) as f64 * 90.0;
                    let cur = cur.clamp(0.0, f.duration.max(0.0));
                    self.seek_preview = Some(cur);
                    self.hint = Some((fmt_time(cur), now + 0.6));
                }
                Gesture::Volume { acc } => {
                    *acc -= d.y;
                    let step = 24.0;
                    if acc.abs() >= step {
                        let steps = (*acc / step) as i32;
                        *acc -= steps as f32 * step;
                        let v = platform::adjust_volume(steps);
                        self.hint = Some((format!("{} {}%", s().volume, (v * 100.0).round()), now + 0.8));
                    }
                }
                Gesture::Brightness => {
                    self.brightness = (self.brightness - d.y / full.height()).clamp(0.02, 1.0);
                    platform::set_brightness(self.brightness);
                    self.hint = Some((format!("{} {}%", s().brightness, (self.brightness * 100.0).round()), now + 0.8));
                }
                Gesture::None => {}
            }
        }
        if resp.drag_stopped() {
            if let Some(t) = self.seek_preview.take() {
                platform::video_seek(t);
            }
            self.gesture = Gesture::None;
        }
    }

    fn chrome_ui(&mut self, ui: &mut Ui, core: &mut Core, full: Rect, now: f64) {
        let f = self.frame;
        let shade = Color32::from_black_alpha(150);
        let top = Rect::from_min_size(full.min, vec2(full.width(), bar_height()));
        ui.painter().rect_filled(top, 0, shade);
        let mut tui = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::left_to_right(egui::Align::Center)));
        tui.spacing_mut().item_spacing.x = 0.0;
        if widgets::icon_button(&mut tui, icons::BACK, Color32::WHITE).clicked() {
            core.nav.push(Nav::Pop);
        }
        let g = widgets::layout_truncated(&tui, &self.title, super::theme::medium(16.0), Color32::WHITE, top.width() - 120.0, 1);
        let (r, _) = tui.allocate_exact_size(vec2(top.width() - 2.0 * widgets::TOUCH, bar_height()), Sense::hover());
        tui.painter().galley(pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
        if !self.external && widgets::icon_button(&mut tui, icons::SHARE, Color32::WHITE).clicked() {
            core.share(std::slice::from_ref(&self.path));
        }

        // Bottom: timeline + play/pause.
        let bottom = Rect::from_min_max(pos2(full.left(), full.bottom() - 96.0), full.max);
        ui.painter().rect_filled(bottom, 0, shade);
        let dur = f.duration.max(0.001);
        let shown = self.seek_preview.unwrap_or(f.position);
        let bar = Rect::from_min_size(pos2(bottom.left() + 64.0, bottom.top() + 18.0), vec2(bottom.width() - 128.0, 28.0));
        let resp = ui.interact(bar, Id::new("video-seek"), Sense::click_and_drag());
        if let Some(ptr) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() || resp.drag_started() {
                self.seek_preview = Some((((ptr.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64) * dur);
                self.chrome_until = now + 3.0;
            }
        }
        if resp.drag_stopped() || resp.clicked() {
            if let Some(t) = self.seek_preview.take() {
                platform::video_seek(t);
            }
        }
        let frac = (shown / dur).clamp(0.0, 1.0) as f32;
        let line = Rect::from_center_size(bar.center(), vec2(bar.width(), 4.0));
        ui.painter().rect_filled(line, 2, Color32::from_gray(90));
        ui.painter().rect_filled(Rect::from_min_size(line.min, vec2(line.width() * frac, 4.0)), 2, core.p.accent);
        ui.painter().circle_filled(pos2(line.left() + line.width() * frac, line.center().y), 7.0, Color32::WHITE);
        let small = FontId::proportional(12.0);
        ui.painter().text(pos2(bottom.left() + 32.0, bar.center().y), Align2::CENTER_CENTER, fmt_time(shown), small.clone(), Color32::WHITE);
        ui.painter().text(pos2(bottom.right() - 32.0, bar.center().y), Align2::CENTER_CENTER, fmt_time(f.duration), small, Color32::WHITE);

        let c = pos2(full.center().x, bottom.top() + 68.0);
        let pr = Rect::from_center_size(c, vec2(56.0, 44.0));
        let resp = ui.interact(pr, Id::new("video-play"), Sense::click());
        icons::glyph(ui.painter(), c, if f.playing { icons::PAUSE } else { icons::PLAY }, 38.0, Color32::WHITE);
        if resp.clicked() {
            if f.playing { platform::video_pause() } else { platform::video_play() }
            self.chrome_until = now + 3.0;
        }
        let fc = pos2(bottom.right() - 32.0, c.y);
        let fr = ui.interact(Rect::from_center_size(fc, vec2(48.0, 44.0)), Id::new("video-fullscreen"), Sense::click());
        icons::glyph(ui.painter(), fc, if self.fullscreen { icons::FULLSCREEN_EXIT } else { icons::FULLSCREEN }, 30.0, Color32::WHITE);
        if fr.clicked() {
            self.toggle_fullscreen(ui.ctx());
            self.chrome_until = now + 3.0;
        }
        for (dx, delta, g) in [(-90.0, -10.0, icons::REPLAY10), (90.0, 10.0, icons::FORWARD10)] {
            let cc = c + vec2(dx, 0.0);
            let r = ui.interact(Rect::from_center_size(cc, vec2(56.0, 44.0)), Id::new(("video-skip", dx as i32)), Sense::click());
            icons::glyph(ui.painter(), cc, g, 30.0, Color32::WHITE);
            if r.clicked() {
                platform::video_seek((f.position + delta).clamp(0.0, dur));
                self.chrome_until = now + 3.0;
            }
        }
    }
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

const VS: &str = r#"#version 100
attribute vec2 a_pos;
uniform mat4 u_st;
varying vec2 v_uv;
void main() {
    vec2 uv = a_pos * 0.5 + 0.5;
    v_uv = (u_st * vec4(uv, 0.0, 1.0)).xy;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}"#;

const FS: &str = r#"#version 100
#extension GL_OES_EGL_image_external : require
precision mediump float;
uniform samplerExternalOES u_tex;
varying vec2 v_uv;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv);
}"#;

/// Draws the OES texture over the callback viewport.
fn draw(gl: &glow::Context, g: &mut Gl, matrix: &[f32; 16]) {
    // SAFETY: called by egui_glow during painting with the GL context current.
    unsafe {
        if g.program.is_none() {
            let p = gl.create_program().ok();
            if let Some(p) = p {
                for (kind, src) in [(glow::VERTEX_SHADER, VS), (glow::FRAGMENT_SHADER, FS)] {
                    let Ok(sh) = gl.create_shader(kind) else { return };
                    gl.shader_source(sh, src);
                    gl.compile_shader(sh);
                    if !gl.get_shader_compile_status(sh) {
                        log::error!("video shader: {}", gl.get_shader_info_log(sh));
                    }
                    gl.attach_shader(p, sh);
                }
                gl.bind_attrib_location(p, 0, "a_pos");
                gl.link_program(p);
                if !gl.get_program_link_status(p) {
                    log::error!("video program: {}", gl.get_program_info_log(p));
                }
                g.program = Some(p);
                let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
                let vbo = gl.create_buffer().ok();
                gl.bind_buffer(glow::ARRAY_BUFFER, vbo);
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    std::slice::from_raw_parts(verts.as_ptr() as *const u8, std::mem::size_of_val(&verts)),
                    glow::STATIC_DRAW,
                );
                g.vbo = vbo;
                g.vao = gl.create_vertex_array().ok();
            }
        }
        let Some(p) = g.program else { return };
        gl.use_program(Some(p));
        gl.bind_vertex_array(g.vao);
        gl.bind_buffer(glow::ARRAY_BUFFER, g.vbo);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
        gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(p, "u_st").as_ref(), false, matrix);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(TEXTURE_EXTERNAL_OES, Some(g.tex));
        gl.uniform_1_i32(gl.get_uniform_location(p, "u_tex").as_ref(), 0);
        gl.disable(glow::BLEND);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.enable(glow::BLEND);
        gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
        gl.disable_vertex_attrib_array(0);
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.use_program(None);
    }
}
