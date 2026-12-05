// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::process::Command;

use super::{Insets, Volume};

pub fn has_all_files_access() -> bool {
    true
}

pub fn request_all_files_access() {}

pub fn storage_volumes() -> Vec<Volume> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    vec![Volume { path: home, label: "Home".into(), removable: false, primary: true, usb: false }]
}

pub fn insets() -> Insets {
    Insets::default()
}

pub fn mime_type(ext: &str) -> String {
    raxel_core::filetype::mime_guess(ext).to_owned()
}

pub fn open_file(path: &str, _mime: &str, _chooser: bool) -> bool {
    Command::new("xdg-open").arg(path).spawn().is_ok()
}

pub fn share_files(paths: &[String], _mime: &str) {
    log::info!("share: {paths:?}");
}

pub fn language() -> String {
    std::env::var("RAXEL_LANG").or_else(|_| std::env::var("LANG")).unwrap_or_else(|_| "en".into())
}

pub fn install_apk(path: &str) {
    log::info!("install apk: {path}");
}

pub fn scan_files(_paths: &[String]) {}

pub fn toast(text: &str) {
    log::info!("toast: {text}");
}

pub fn system_back() {}

pub fn set_light_status_bar(_light: bool) {}

pub fn set_fullscreen(ctx: &egui::Context, on: bool) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
}

pub fn set_sensor_rotation(_on: bool) {}

pub fn set_keep_screen_on(_on: bool) {}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("raxel")
}

/// Keeps a focused text field in sync with the system IME. Desktop gets text
/// through regular key events, so there is nothing to do.
pub fn ime_sync(_ctx: &egui::Context, _id: egui::Id, _text: &mut String) {}

pub fn ime_end(_ctx: &egui::Context) {}

pub fn ime_sync_multiline(_ctx: &egui::Context, _id: egui::Id, _text: &mut String) -> bool {
    false
}

pub fn ime_sync_kind(_ctx: &egui::Context, _id: egui::Id, _text: &mut String, _password: bool) {}

pub fn set_egui_context(_ctx: &egui::Context) {}

pub fn take_back_presses() -> u32 {
    0
}

pub fn list_apps() -> Vec<super::AppInfo> {
    Vec::new()
}

pub fn app_icon(_pkg: &str, _size: i32) -> Option<Vec<u8>> {
    None
}

pub fn launch_app(_pkg: &str) -> bool {
    false
}

pub fn uninstall_app(_pkg: &str) {}

pub fn open_app_settings(_pkg: &str) {}

pub fn video_open(_path: &str, _tex: u32) {}

pub fn video_update() -> Option<super::VideoFrame> {
    None
}

pub fn video_play() {}

pub fn video_pause() {}

pub fn video_seek(_secs: f64) {}

pub fn video_close() {}

pub fn adjust_volume(_steps: i32) -> f32 {
    0.0
}

pub fn set_brightness(_level: f32) {}

pub fn start_keep_alive(_title: &str, _text: &str, _wifi: bool) {}

pub fn stop_keep_alive() {}

pub fn pdf_open(_path: &str) -> i32 {
    -1
}

pub fn pdf_page_sizes() -> Vec<(f32, f32)> {
    Vec::new()
}

pub fn pdf_render(_index: usize, _width: u32) -> Option<(usize, usize, Vec<u8>)> {
    None
}

pub fn pdf_close() {}

pub fn set_media_player(_p: &std::sync::Arc<raxel_media::Player>) {}

pub fn start_media_session(_title: &str, _artist: &str, _playing: bool, _position: f64, _duration: f64) {}

pub fn media_thumb(_path: &str, _size: u32, _mode: super::ThumbMode) -> Option<(usize, usize, Vec<u8>)> {
    None
}

static OAUTH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn take_oauth_redirect() -> Option<String> {
    OAUTH.lock().unwrap().take()
}

/// Fixed loopback port: Dropbox and Box only accept redirect URIs registered verbatim.
const OAUTH_PORT: u16 = 53682;

/// Desktop: a one-shot local HTTP server on a fixed port receives the redirect.
/// If the port is busy, a listener from an earlier unfinished sign-in is still
/// waiting and will deliver this redirect just the same.
pub fn oauth_redirect_uri(_provider: raxel_net::cloud::Provider, _client_id: &str) -> String {
    use std::io::{BufRead, BufReader, Write};
    let uri = format!("http://127.0.0.1:{OAUTH_PORT}/");
    let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", OAUTH_PORT)) else { return uri };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
            // Ignore stray requests (favicon etc.); wait for the actual callback.
            if !path.contains("code=") && !path.contains("error=") {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                continue;
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<h3>Raxel: you can close this tab.</h3>");
            *OAUTH.lock().unwrap() = Some(format!("http://127.0.0.1:{OAUTH_PORT}{path}"));
            break;
        }
    });
    uri
}

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

pub fn take_external_video() -> Option<(String, String)> {
    None
}

pub fn adb_connected() -> bool {
    false
}

pub fn adb_connect() -> bool {
    false
}

pub fn adb_disconnect() {}

pub fn adb_start_pairing() {}

pub fn adb_pairing_state() -> i32 {
    0
}

pub fn adb_last_error() -> String {
    String::new()
}
