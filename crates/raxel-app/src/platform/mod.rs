// SPDX-License-Identifier: GPL-3.0-or-later

//! Platform services. On Android they are implemented by `MainActivity`
//! (Kotlin) and reached through JNI; on desktop they are simple stand-ins
//! used for UI development.

#[cfg(target_os = "android")]
#[allow(dead_code)]
mod android;
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(not(target_os = "android"))]
#[allow(dead_code)]
mod desktop;
#[cfg(not(target_os = "android"))]
pub use desktop::*;

/// A mounted storage volume (internal storage, SD card, USB drive).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub path: String,
    pub label: String,
    pub removable: bool,
    pub primary: bool,
    pub usb: bool,
}

/// Insets of system bars, display cutouts and the on-screen keyboard, in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Insets {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

/// An installed application.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct AppInfo {
    pub package: String,
    pub label: String,
    pub version: String,
    pub system: bool,
    pub installed_ms: i64,
    pub apk_bytes: u64,
    pub apks: Vec<String>,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn parse_apps(raw: &str) -> Vec<AppInfo> {
    raw.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 7).then(|| AppInfo {
                package: f[0].to_owned(),
                label: f[1].to_owned(),
                version: f[2].to_owned(),
                system: f[3] == "1",
                installed_ms: f[4].parse().unwrap_or(0),
                apk_bytes: f[5].parse().unwrap_or(0),
                apks: f[6].split(';').filter(|s| !s.is_empty()).map(str::to_owned).collect(),
            })
        })
        .collect()
}

/// State of the platform video player for one frame.
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct VideoFrame {
    /// SurfaceTexture transform (column-major 4x4).
    pub matrix: [f32; 16],
    pub width: f32,
    pub height: f32,
    pub position: f64,
    pub duration: f64,
    pub playing: bool,
    pub ended: bool,
    pub buffering: bool,
    pub error: bool,
}

impl VideoFrame {
    #[allow(dead_code)]
    pub fn from_raw(v: &[f32; 21]) -> Self {
        let flags = v[20] as u32;
        let mut matrix = [0f32; 16];
        matrix.copy_from_slice(&v[..16]);
        Self {
            matrix,
            width: v[16],
            height: v[17],
            position: v[18] as f64,
            duration: v[19] as f64,
            playing: flags & 1 != 0,
            ended: flags & 2 != 0,
            buffering: flags & 4 != 0,
            error: flags & 8 != 0,
        }
    }
}

/// Playback command from the notification, lock screen or headset.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum MediaCmd {
    Play,
    Pause,
    Next,
    Prev,
    Stop,
    Seek(f64),
}

/// What `media_thumb` should decode (values match `MainActivity.mediaThumb`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ThumbMode {
    Audio = 0,
    Video = 1,
    Image = 2,
    /// Icon of an .apk / .xapk / .apks / .apkm package.
    Apk = 3,
    /// First page of a PDF.
    Pdf = 4,
}
