// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use jni::objects::{JIntArray, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::activity::input::{TextInputState, TextSpan};

use super::{Insets, Volume};

static APP: OnceLock<AndroidApp> = OnceLock::new();
static EGUI: OnceLock<egui::Context> = OnceLock::new();
static BACK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Called from `MainActivity.nativeOnBack()` on the Android UI thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_MainActivity_nativeOnBack(_env: JNIEnv, _this: JObject) {
    BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(ctx) = EGUI.get() {
        ctx.request_repaint();
    }
}

/// Called from `MainActivity.nativeRepaint()` (e.g. a new video frame is ready).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_MainActivity_nativeRepaint(_env: JNIEnv, _this: JObject) {
    if let Some(ctx) = EGUI.get() {
        ctx.request_repaint();
    }
}

static MEDIA_PLAYER: Mutex<Option<std::sync::Weak<raxel_media::Player>>> = Mutex::new(None);

/// Player that receives notification / headset commands directly.
pub fn set_media_player(p: &std::sync::Arc<raxel_media::Player>) {
    *MEDIA_PLAYER.lock().unwrap() = Some(std::sync::Arc::downgrade(p));
}

/// Applies a command immediately (the UI may be suspended in the background).
fn push_media(cmd: super::MediaCmd) {
    use super::MediaCmd::*;
    let player = MEDIA_PLAYER.lock().unwrap().as_ref().and_then(|w| w.upgrade());
    if let Some(p) = player {
        match cmd {
            Play => p.play(),
            Pause => p.pause(),
            Next => p.next(),
            Prev => p.prev(),
            Stop => p.stop(),
            Seek(t) => p.seek(t),
        }
    }
    if let Some(ctx) = EGUI.get() {
        ctx.request_repaint();
    }
}

/// `KeepAliveService.nativeMediaAction(int)` (static).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_KeepAliveService_nativeMediaAction(_env: JNIEnv, _class: jni::objects::JClass, action: i32) {
    use super::MediaCmd::*;
    let cmd = match action {
        0 => Play,
        1 => Pause,
        2 => Next,
        3 => Prev,
        _ => Stop,
    };
    push_media(cmd);
}

/// `KeepAliveService.nativeMediaSeek(long)` (static).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_KeepAliveService_nativeMediaSeek(_env: JNIEnv, _class: jni::objects::JClass, ms: i64) {
    push_media(super::MediaCmd::Seek(ms as f64 / 1000.0));
}

pub fn start_media_session(title: &str, artist: &str, playing: bool, position: f64, duration: f64) {
    with_activity(|env, act| {
        let t = env.new_string(title)?;
        let a = env.new_string(artist)?;
        env.call_method(
            act,
            "startMediaSession",
            "(Ljava/lang/String;Ljava/lang/String;ZJJ)V",
            &[
                JValue::Object(&t),
                JValue::Object(&a),
                JValue::Bool(playing.into()),
                JValue::Long((position * 1000.0) as i64),
                JValue::Long((duration * 1000.0) as i64),
            ],
        )
        .map(|_| ())
    });
}

static EXT_VIDEO: Mutex<Option<(String, String)>> = Mutex::new(None);

/// `MainActivity.nativeExternalVideo(String, String)`: another app asked us to play a video.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_MainActivity_nativeExternalVideo(mut env: JNIEnv, _this: JObject, uri: JString, title: JString) {
    let uri: Option<String> = env.get_string(&uri).ok().map(Into::into);
    let title: String = env.get_string(&title).map(Into::into).unwrap_or_default();
    if let Some(u) = uri {
        *EXT_VIDEO.lock().unwrap() = Some((u, title));
        if let Some(ctx) = EGUI.get() {
            ctx.request_repaint();
        }
    }
}

/// Video (URI, title) handed over by another app since the last call.
pub fn take_external_video() -> Option<(String, String)> {
    EXT_VIDEO.lock().unwrap().take()
}

static OAUTH: Mutex<Option<String>> = Mutex::new(None);

/// `MainActivity.nativeOAuthRedirect(String)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_raxel_MainActivity_nativeOAuthRedirect(mut env: JNIEnv, _this: JObject, url: JString) {
    if let Ok(s) = env.get_string(&url) {
        *OAUTH.lock().unwrap() = Some(s.into());
        if let Some(ctx) = EGUI.get() {
            ctx.request_repaint();
        }
    }
}

/// Redirect URL received since the last call.
pub fn take_oauth_redirect() -> Option<String> {
    OAUTH.lock().unwrap().take()
}

/// Redirect URI for a provider on this platform (no local server on Android).
pub fn oauth_redirect_uri(provider: raxel_net::cloud::Provider, client_id: &str) -> String {
    provider.mobile_redirect(client_id)
}

pub fn open_url(url: &str) {
    call_with_str("openUrl", url);
}

pub fn set_egui_context(ctx: &egui::Context) {
    let _ = EGUI.set(ctx.clone());
}

/// Number of Back presses since the last call.
pub fn take_back_presses() -> u32 {
    BACK.swap(0, std::sync::atomic::Ordering::Relaxed)
}

pub fn init(app: AndroidApp) {
    let _ = APP.set(app);
}

fn app() -> &'static AndroidApp {
    APP.get().expect("platform::init was not called")
}

/// Runs `f` with a JNI env attached to the current thread and the activity object.
fn with_activity<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let ctx = ndk_context::android_context();
    // SAFETY: ndk-context is initialised by android-activity with valid VM and activity pointers.
    let vm = match unsafe { JavaVM::from_raw(ctx.vm().cast()) } {
        Ok(vm) => vm,
        Err(e) => {
            log::error!("JavaVM: {e}");
            return None;
        }
    };
    // ndk-context holds the Application; the bridge methods live on the activity.
    let activity = unsafe { JObject::from_raw(app().activity_as_ptr().cast()) };
    let mut env = match vm.attach_current_thread_permanently() {
        Ok(e) => e,
        Err(e) => {
            log::error!("attach: {e}");
            return None;
        }
    };
    let res = env.with_local_frame(16, |env| f(env, &activity));
    if env.exception_check().unwrap_or(false) {
        if let Ok(t) = env.exception_occurred() {
            let _ = env.exception_clear();
            let msg = env
                .call_method(&t, "toString", "()Ljava/lang/String;", &[])
                .and_then(|v| v.l())
                .and_then(|o| string_result(&mut env, o));
            log::error!("Java exception: {msg:?}");
        }
        let _ = env.exception_clear();
    }
    match res {
        Ok(r) => Some(r),
        Err(e) => {
            log::error!("JNI call failed: {e}");
            None
        }
    }
}

fn call_void(name: &str, sig: &str, args: &[JValue]) {
    with_activity(|env, act| env.call_method(act, name, sig, args).map(|_| ()));
}

fn call_bool(name: &str) -> Option<bool> {
    with_activity(|env, act| env.call_method(act, name, "()Z", &[])?.z())
}

fn string_result(env: &mut JNIEnv, obj: JObject) -> jni::errors::Result<String> {
    Ok(env.get_string(&JString::from(obj))?.into())
}

pub fn has_all_files_access() -> bool {
    call_bool("hasAllFilesAccess").unwrap_or(false)
}

pub fn request_all_files_access() {
    call_void("requestAllFilesAccess", "()V", &[]);
}

pub fn storage_volumes() -> Vec<Volume> {
    let raw = with_activity(|env, act| {
        let obj = env.call_method(act, "storageVolumes", "()Ljava/lang/String;", &[])?.l()?;
        string_result(env, obj)
    })
    .unwrap_or_default();
    let mut out: Vec<Volume> = raw
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 5).then(|| Volume {
                path: f[0].to_owned(),
                label: f[1].to_owned(),
                removable: f[2] == "1",
                primary: f[3] == "1",
                usb: f[4] == "1",
            })
        })
        .collect();
    if out.is_empty() {
        out.push(Volume {
            path: "/storage/emulated/0".into(),
            label: String::new(),
            removable: false,
            primary: true,
            usb: false,
        });
    }
    out
}

pub fn insets() -> Insets {
    with_activity(|env, act| {
        let arr = env.call_method(act, "systemInsets", "()[I", &[])?.l()?;
        let arr = JIntArray::from(arr);
        let mut buf = [0i32; 4];
        env.get_int_array_region(&arr, 0, &mut buf)?;
        Ok(Insets { top: buf[0], bottom: buf[1], left: buf[2], right: buf[3] })
    })
    .unwrap_or_default()
}

pub fn mime_type(ext: &str) -> String {
    with_activity(|env, act| {
        let e = env.new_string(ext)?;
        let obj = env.call_method(act, "mimeType", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&e)])?.l()?;
        string_result(env, obj)
    })
    .unwrap_or_else(|| raxel_core::filetype::mime_guess(ext).to_owned())
}

pub fn open_file(path: &str, mime: &str, chooser: bool) -> bool {
    with_activity(|env, act| {
        let p = env.new_string(path)?;
        let m = env.new_string(mime)?;
        env.call_method(
            act,
            "openFile",
            "(Ljava/lang/String;Ljava/lang/String;Z)Z",
            &[JValue::Object(&p), JValue::Object(&m), JValue::Bool(chooser.into())],
        )?
        .z()
    })
    .unwrap_or(false)
}

pub fn share_files(paths: &[String], mime: &str) {
    let joined = paths.join("\n");
    with_activity(|env, act| {
        let p = env.new_string(&joined)?;
        let m = env.new_string(mime)?;
        env.call_method(
            act,
            "shareFiles",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&p), JValue::Object(&m)],
        )
        .map(|_| ())
    });
}

fn call_with_str(name: &str, arg: &str) {
    with_activity(|env, act| {
        let s = env.new_string(arg)?;
        env.call_method(act, name, "(Ljava/lang/String;)V", &[JValue::Object(&s)]).map(|_| ())
    });
}

pub fn language() -> String {
    with_activity(|env, act| {
        let obj = env.call_method(act, "language", "()Ljava/lang/String;", &[])?.l()?;
        string_result(env, obj)
    })
    .unwrap_or_else(|| "en".into())
}

pub fn list_apps() -> Vec<super::AppInfo> {
    let raw = with_activity(|env, act| {
        let obj = env.call_method(act, "listApps", "()Ljava/lang/String;", &[])?.l()?;
        string_result(env, obj)
    })
    .unwrap_or_default();
    super::parse_apps(&raw)
}

/// App icon as RGBA, `size`×`size`.
pub fn app_icon(pkg: &str, size: i32) -> Option<Vec<u8>> {
    with_activity(|env, act| {
        let p = env.new_string(pkg)?;
        let obj = env.call_method(act, "appIcon", "(Ljava/lang/String;I)[I", &[JValue::Object(&p), JValue::Int(size)])?.l()?;
        if obj.is_null() {
            return Ok(None);
        }
        let arr = JIntArray::from(obj);
        let mut px = vec![0i32; (size * size) as usize];
        env.get_int_array_region(&arr, 0, &mut px)?;
        // ARGB ints → RGBA bytes.
        Ok(Some(px.iter().flat_map(|&c| { let c = c as u32; [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8] }).collect()))
    })
    .flatten()
}

pub fn launch_app(pkg: &str) -> bool {
    with_activity(|env, act| {
        let p = env.new_string(pkg)?;
        env.call_method(act, "launchApp", "(Ljava/lang/String;)Z", &[JValue::Object(&p)])?.z()
    })
    .unwrap_or(false)
}

pub fn uninstall_app(pkg: &str) {
    call_with_str("uninstallApp", pkg);
}

pub fn open_app_settings(pkg: &str) {
    call_with_str("openAppSettings", pkg);
}

pub fn video_open(path: &str, tex: u32) {
    with_activity(|env, act| {
        let p = env.new_string(path)?;
        env.call_method(act, "videoOpen", "(Ljava/lang/String;I)V", &[JValue::Object(&p), JValue::Int(tex as i32)]).map(|_| ())
    });
}

pub fn video_update() -> Option<super::VideoFrame> {
    with_activity(|env, act| {
        let arr = env.call_method(act, "videoUpdate", "()[F", &[])?.l()?;
        let arr = jni::objects::JFloatArray::from(arr);
        let mut v = [0f32; 21];
        env.get_float_array_region(&arr, 0, &mut v)?;
        Ok(super::VideoFrame::from_raw(&v))
    })
}

pub fn video_play() {
    call_void("videoPlay", "()V", &[]);
}

pub fn video_pause() {
    call_void("videoPause", "()V", &[]);
}

pub fn video_seek(secs: f64) {
    call_void("videoSeek", "(J)V", &[JValue::Long((secs * 1000.0) as i64)]);
}

pub fn video_close() {
    call_void("videoClose", "()V", &[]);
}

pub fn adjust_volume(steps: i32) -> f32 {
    with_activity(|env, act| env.call_method(act, "adjustVolume", "(I)F", &[JValue::Int(steps)])?.f()).unwrap_or(0.0)
}

pub fn set_brightness(level: f32) {
    call_void("setBrightness", "(F)V", &[JValue::Float(level)]);
}

pub fn start_keep_alive(title: &str, text: &str, wifi: bool) {
    with_activity(|env, act| {
        let t = env.new_string(title)?;
        let x = env.new_string(text)?;
        env.call_method(
            act,
            "startKeepAlive",
            "(Ljava/lang/String;Ljava/lang/String;Z)V",
            &[JValue::Object(&t), JValue::Object(&x), JValue::Bool(wifi.into())],
        )
        .map(|_| ())
    });
}

pub fn stop_keep_alive() {
    call_void("stopKeepAlive", "()V", &[]);
}

pub fn pdf_open(path: &str) -> i32 {
    with_activity(|env, act| {
        let p = env.new_string(path)?;
        env.call_method(act, "pdfOpen", "(Ljava/lang/String;)I", &[JValue::Object(&p)])?.i()
    })
    .unwrap_or(-1)
}

fn int_array(env: &mut JNIEnv, obj: JObject) -> jni::errors::Result<Option<Vec<i32>>> {
    if obj.is_null() {
        return Ok(None);
    }
    let arr = JIntArray::from(obj);
    let n = env.get_array_length(&arr)? as usize;
    let mut v = vec![0i32; n];
    env.get_int_array_region(&arr, 0, &mut v)?;
    Ok(Some(v))
}

pub fn pdf_page_sizes() -> Vec<(f32, f32)> {
    with_activity(|env, act| {
        let o = env.call_method(act, "pdfPageSizes", "()[I", &[])?.l()?;
        int_array(env, o)
    })
    .flatten()
    .map(|v| v.chunks_exact(2).map(|c| (c[0] as f32, c[1] as f32)).collect())
    .unwrap_or_default()
}

/// Renders a page: (width, height, RGBA bytes).
pub fn pdf_render(index: usize, width: u32) -> Option<(usize, usize, Vec<u8>)> {
    let v = with_activity(|env, act| {
        let o = env.call_method(act, "pdfRender", "(II)[I", &[JValue::Int(index as i32), JValue::Int(width as i32)])?.l()?;
        int_array(env, o)
    })
    .flatten()?;
    let (w, h) = (v[0] as usize, v[1] as usize);
    let rgba = v[2..].iter().flat_map(|&c| {
        let c = c as u32;
        [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
    });
    Some((w, h, rgba.collect()))
}

/// Video frame / album art thumbnail: (width, height, RGBA).
pub fn media_thumb(path: &str, size: u32, mode: super::ThumbMode) -> Option<(usize, usize, Vec<u8>)> {
    let v = with_activity(|env, act| {
        let p = env.new_string(path)?;
        let o = env
            .call_method(act, "mediaThumb", "(Ljava/lang/String;II)[I", &[JValue::Object(&p), JValue::Int(size as i32), JValue::Int(mode as i32)])?
            .l()?;
        int_array(env, o)
    })
    .flatten()?;
    let (w, h) = (v[0] as usize, v[1] as usize);
    let rgba = v[2..].iter().flat_map(|&c| {
        let c = c as u32;
        [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
    });
    Some((w, h, rgba.collect()))
}

pub fn pdf_close() {
    call_void("pdfClose", "()V", &[]);
}

// ---- ADB shell (Wireless debugging) -------------------------------------------

pub fn adb_connected() -> bool {
    call_bool("adbConnected").unwrap_or(false)
}

/// Blocking: finds the paired daemon via mDNS and connects.
pub fn adb_connect() -> bool {
    call_bool("adbConnect").unwrap_or(false)
}

pub fn adb_disconnect() {
    call_void("adbDisconnect", "()V", &[]);
}

pub fn adb_start_pairing() {
    call_void("adbStartPairing", "()V", &[]);
}

/// 0 idle, 1 waiting for the code, 2 pairing / connecting.
pub fn adb_pairing_state() -> i32 {
    with_activity(|env, act| env.call_method(act, "adbPairingState", "()I", &[])?.i()).unwrap_or(0)
}

pub fn adb_last_error() -> String {
    with_activity(|env, act| {
        let o = env.call_method(act, "adbLastError", "()Ljava/lang/String;", &[])?.l()?;
        string_result(env, o)
    })
    .unwrap_or_default()
}

/// Shell as the ADB `shell` user, for [`raxel_vfs::RootFs`].
pub struct AdbShell;

impl raxel_vfs::ShellBackend for AdbShell {
    fn run(&self, script: &str) -> std::io::Result<String> {
        let out = with_activity(|env, act| {
            let s = env.new_string(script)?;
            let o = env.call_method(act, "adbRun", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&s)])?.l()?;
            string_result(env, o)
        })
        .ok_or_else(|| std::io::Error::other("adb: JNI call failed"))?;
        let (body, code) = match out.rfind('\u{1}') {
            Some(i) => (&out[..i], out[i + 1..].trim().parse::<i32>().unwrap_or(255)),
            None => (out.as_str(), 255),
        };
        if code != 0 {
            return Err(raxel_vfs::shell_error(body.trim(), || format!("exit {code}")));
        }
        Ok(body.to_owned())
    }

    fn reader(&self, script: &str) -> std::io::Result<raxel_vfs::Reader> {
        let h = adb_open(script)?;
        Ok(Box::new(std::io::BufReader::with_capacity(256 * 1024, AdbReader(h))))
    }

    fn writer(&self, script: &str) -> std::io::Result<raxel_vfs::Writer> {
        let h = adb_open(script)?;
        Ok(Box::new(std::io::BufWriter::with_capacity(256 * 1024, AdbWriter(Some(h)))))
    }
}

fn adb_open(script: &str) -> std::io::Result<i32> {
    let h = with_activity(|env, act| {
        let s = env.new_string(script)?;
        env.call_method(act, "adbOpen", "(Ljava/lang/String;)I", &[JValue::Object(&s)])?.i()
    })
    .unwrap_or(-1);
    if h < 0 {
        return Err(std::io::Error::other(format!("adb: {}", adb_last_error())));
    }
    Ok(h)
}

fn adb_close(h: i32) {
    call_void("adbClose", "(I)V", &[JValue::Int(h)]);
}

struct AdbReader(i32);

impl std::io::Read for AdbReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let max = buf.len().min(256 * 1024) as i32;
        let h = self.0;
        let n = with_activity(|env, act| {
            let o = env.call_method(act, "adbRead", "(II)[B", &[JValue::Int(h), JValue::Int(max)])?.l()?;
            if o.is_null() {
                return Ok(0);
            }
            let arr = jni::objects::JByteArray::from(o);
            let n = env.get_array_length(&arr)? as usize;
            // SAFETY: i8 and u8 have the same layout.
            let dst = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<i8>(), n) };
            env.get_byte_array_region(&arr, 0, dst)?;
            Ok(n)
        });
        n.ok_or_else(|| std::io::Error::other("adb read failed"))
    }
}

impl Drop for AdbReader {
    fn drop(&mut self) {
        adb_close(self.0);
    }
}

struct AdbWriter(Option<i32>);

impl std::io::Write for AdbWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let h = self.0.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        let ok = with_activity(|env, act| {
            let arr = env.byte_array_from_slice(buf)?;
            env.call_method(act, "adbWrite", "(I[B)Z", &[JValue::Int(h), JValue::Object(&arr)])?.z()
        })
        .unwrap_or(false);
        if ok { Ok(buf.len()) } else { Err(std::io::Error::other("adb write failed")) }
    }

    /// Copy jobs flush once at the end: closing the stream ends `cat`'s input.
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(h) = self.0.take() {
            adb_close(h);
        }
        Ok(())
    }
}

impl Drop for AdbWriter {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            adb_close(h);
        }
    }
}

pub fn install_apk(path: &str) {
    call_with_str("installApk", path);
}

pub fn scan_files(paths: &[String]) {
    call_with_str("scanFiles", &paths.join("\n"));
}

pub fn toast(text: &str) {
    call_with_str("toast", text);
}

pub fn system_back() {
    call_void("systemBack", "()V", &[]);
}

pub fn set_light_status_bar(light: bool) {
    call_void("setLightStatusBar", "(Z)V", &[JValue::Bool(light.into())]);
}

pub fn set_fullscreen(_ctx: &egui::Context, on: bool) {
    call_void("setFullscreen", "(Z)V", &[JValue::Bool(on.into())]);
}

/// Rotate with the sensor (all four orientations), ignoring the system rotation lock.
pub fn set_sensor_rotation(on: bool) {
    call_void("setSensorRotation", "(Z)V", &[JValue::Bool(on.into())]);
}

pub fn set_keep_screen_on(on: bool) {
    call_void("setKeepScreenOn", "(Z)V", &[JValue::Bool(on.into())]);
}

pub fn data_dir() -> PathBuf {
    app().internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"))
}

// ---- IME --------------------------------------------------------------------
//
// winit does not forward GameActivity's IME text events, so focused text
// fields mirror their content into the IME state and read edits back from it.

struct ImeSession {
    id: egui::Id,
    last_text: String,
    /// Multi-line mode: char index in the document where the mirrored line starts.
    line_start: usize,
    /// Multi-line mode: the document cursor we last told the IME about.
    last_cursor: usize,
    /// Multi-line mode: we pushed a state the IME has not echoed back yet;
    /// until it does, its (stale) text must not be taken as an edit.
    pending: bool,
}

static IME: Mutex<Option<ImeSession>> = Mutex::new(None);

fn char_len(s: &str) -> usize {
    s.chars().count()
}

pub fn ime_sync(ctx: &egui::Context, id: egui::Id, text: &mut String) {
    ime_sync_kind(ctx, id, text, false);
}

/// Like [`ime_sync`]; `password` asks the keyboard for a password field
/// (no suggestions, no learning).
pub fn ime_sync_kind(ctx: &egui::Context, id: egui::Id, text: &mut String, password: bool) {
    use winit::platform::android::activity::input::{ImeOptions, InputType, TextInputAction};
    let app = app();
    let mut guard = IME.lock().unwrap();
    let fresh = guard.as_ref().map(|s| s.id != id).unwrap_or(true);
    if fresh {
        let ty = if password {
            InputType::TYPE_CLASS_TEXT | InputType::TYPE_TEXT_VARIATION_PASSWORD | InputType::TYPE_TEXT_FLAG_NO_SUGGESTIONS
        } else {
            InputType::TYPE_CLASS_TEXT
        };
        let opts = if password { ImeOptions::IME_FLAG_NO_PERSONALIZED_LEARNING } else { ImeOptions::empty() };
        app.set_ime_editor_info(ty, TextInputAction::Done, opts);
        let n = char_len(text);
        app.set_text_input_state(TextInputState {
            text: text.clone(),
            selection: TextSpan { start: n, end: n },
            compose_region: None,
        });
        app.show_soft_input(true);
        *guard = Some(ImeSession { id, last_text: text.clone(), line_start: 0, last_cursor: 0, pending: false });
        return;
    }
    let session = guard.as_mut().unwrap();
    let state = app.text_input_state();
    if state.text != session.last_text {
        // Edit came from the IME.
        *text = state.text.clone();
        session.last_text = state.text;
        if let Some(mut te) = egui::TextEdit::load_state(ctx, id) {
            let c = egui::text::CCursor::new(state.selection.end);
            te.cursor.set_char_range(Some(egui::text::CCursorRange::one(c)));
            te.store(ctx, id);
        }
        ctx.request_repaint();
    } else if *text != session.last_text {
        // Edit came from egui (hardware keys, programmatic change).
        let n = char_len(text);
        app.set_text_input_state(TextInputState {
            text: text.clone(),
            selection: TextSpan { start: n, end: n },
            compose_region: None,
        });
        session.last_text = text.clone();
    }
}

fn byte_at(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map_or(s.len(), |(b, _)| b)
}

/// IME bridge for a multi-line editor. Only the line under the cursor is
/// mirrored to the keyboard (with the real cursor position), so large documents
/// stay cheap and the keyboard never sees — or drops — other lines. Enter
/// inserts a newline into the mirrored line, which splits it.
/// Returns true if the keyboard changed `text`.
pub fn ime_sync_multiline(ctx: &egui::Context, id: egui::Id, text: &mut String) -> bool {
    use winit::platform::android::activity::input::{ImeOptions, InputType, TextInputAction};
    let app = app();
    let cursor = egui::TextEdit::load_state(ctx, id)
        .and_then(|st| st.cursor.char_range())
        .map_or(char_len(text), |r| r.primary.index.into());
    let mut guard = IME.lock().unwrap();
    let fresh = guard.as_ref().map(|s| s.id != id).unwrap_or(true);
    if fresh {
        app.set_ime_editor_info(
            InputType::TYPE_CLASS_TEXT | InputType::TYPE_TEXT_FLAG_MULTI_LINE,
            TextInputAction::None,
            ImeOptions::IME_FLAG_NO_ENTER_ACTION,
        );
        app.show_soft_input(true);
        *guard = Some(ImeSession { id, last_text: String::new(), line_start: 0, last_cursor: usize::MAX, pending: false });
    }
    let session = guard.as_mut().unwrap();
    let state = app.text_input_state();
    if session.pending && state.text == session.last_text {
        session.pending = false;
    }
    if !fresh && !session.pending && state.text != session.last_text {
        // Edit from the IME: splice the mirrored line back into the document.
        let a = byte_at(text, session.line_start);
        let b = byte_at(text, session.line_start + char_len(&session.last_text));
        text.replace_range(a..b, &state.text);
        let c = session.line_start + state.selection.end.min(char_len(&state.text));
        if let Some(mut te) = egui::TextEdit::load_state(ctx, id) {
            te.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(c))));
            te.store(ctx, id);
        }
        session.last_text = state.text;
        session.last_cursor = c;
        ctx.request_repaint();
        return true;
    }
    if cursor != session.last_cursor || fresh {
        // Cursor moved (tap, hardware keys) or the document changed in egui:
        // mirror the line under the cursor.
        let cb = byte_at(text, cursor);
        let lb = text[..cb].rfind('\n').map_or(0, |i| i + 1);
        let le = text[cb..].find('\n').map_or(text.len(), |i| cb + i);
        let line = text[lb..le].to_owned();
        let line_start = char_len(&text[..lb]);
        let col = cursor - line_start;
        app.set_text_input_state(TextInputState {
            text: line.clone(),
            selection: TextSpan { start: col, end: col },
            compose_region: None,
        });
        session.pending = session.last_text != line;
        session.last_text = line;
        session.line_start = line_start;
        session.last_cursor = cursor;
    }
    false
}

pub fn ime_end(_ctx: &egui::Context) {
    let mut guard = IME.lock().unwrap();
    if guard.take().is_some() {
        app().hide_soft_input(true);
    }
}
