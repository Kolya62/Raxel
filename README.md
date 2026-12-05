<div align="center">

<img src="assets/icon.svg" width="96" alt="Raxel icon">

# Raxel

**A fast file manager for Android, written in Rust**

[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Android%208%2B-3DDC84?logo=android&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-1.100%2B-orange?logo=rust)
[![Release](https://img.shields.io/github/v/release/Kolya62/Raxel)](https://github.com/Kolya62/Raxel/releases/latest)

English · [Русский](README.ru.md)

<img src="docs/screenshots/home.png" width="200" alt="Home screen">&nbsp;
<img src="docs/screenshots/storage.png" width="200" alt="File browser">&nbsp;
<img src="docs/screenshots/analysis.png" width="200" alt="Storage analysis">

</div>

Raxel is a file manager whose UI and logic are written in Rust using [egui](https://github.com/emilk/egui).
Kotlin is used only for platform calls: permissions, intents, the video surface, the package manager and the foreground service.

## Download

Get the latest APK from **[Releases](https://github.com/Kolya62/Raxel/releases/latest)**. It supports arm64-v8a, armeabi-v7a and x86_64 devices running Android 8.0 or later.

## Features

| | |
|---|---|
| 📁 **Files** | Internal storage, SD cards and USB drives. List and grid views, sorting, hidden files, breadcrumbs and search |
| 📋 **Operations** | Copy, move, delete, rename and create, with progress, cancellation and conflict resolution. Dates are preserved |
| 🗜️ **Archives** | Browse and extract zip, rar (via the pure-Rust [rarust](https://github.com/Kolya62/rarust)), tar, gz, xz and bz2, including passwords and split volumes. Create zip archives with a choice of method, level, AES-256 password and volumes |
| 🖼️ **Media** | Built-in image viewer, music player with equalizer, and a hardware-accelerated video player |
| ☁️ **Cloud** | Dropbox, Google Drive, Yandex.Disk and Box over OAuth 2.0 |
| 🌐 **Network** | FTP/FTPS, SFTP, WebDAV and SMB 2/3 clients |
| 💻 **Access from PC** | Built-in FTP server for the phone's storage |
| 📊 **Analysis** | Storage usage by category and the largest files |
| 📦 **Apps** | Launch, uninstall, open settings, back up APK |
| 🔓 **Advanced** | Root mode, and `Android/data` / `obb` access through Wireless debugging without root |
| 🌍 **48 languages** | Follows the system language automatically, falls back to English |
| 🎨 **Themes** | Light, dark or system default |

## Screenshots

<p align="center">
<img src="docs/screenshots/drawer.png" width="200" alt="Navigation drawer">&nbsp;
<img src="docs/screenshots/cloud.png" width="200" alt="Cloud accounts">&nbsp;
<img src="docs/screenshots/settings.png" width="200" alt="Settings">
</p>

## Building

You need:
- Rust 1.100 or later with the `aarch64-linux-android`, `armv7-linux-androideabi` and `x86_64-linux-android` targets
- [`cargo-ndk`](https://github.com/bbqsrc/cargo-ndk)
- Android SDK with NDK 26.3
- A JDK

```bash
cd android
./gradlew assembleRelease
```

Gradle runs `cargo ndk` for every ABI before packaging.

Cloud API keys are baked in at build time from environment variables or `android/cloud-keys.properties`. That file is not committed. The variables are `RAXEL_DROPBOX_ID` / `_SECRET`, `RAXEL_GOOGLE_ID`, `RAXEL_YANDEX_ID` / `_SECRET` and `RAXEL_BOX_ID` / `_SECRET`. Without them, users can enter their own keys in the app.

Desktop preview and tests are described in [docs/testing.md](docs/testing.md).

## Project layout

| Crate | Purpose |
|---|---|
| `crates/raxel-vfs` | `Vfs` trait and the local file system |
| `crates/raxel-core` | File jobs, sorting, file types, media index, archives |
| `crates/raxel-media` | Audio decoding and output |
| `crates/raxel-net` | FTP, SFTP, WebDAV, SMB and cloud clients |
| `crates/raxel-ftpd` | FTP server for "Access from PC" |
| `crates/raxel-app` | egui UI, translations and the Android/desktop platform layer (`libraxel.so`) |
| `rar-parser` | [rarust](https://github.com/Kolya62/rarust), a pure-Rust RAR extractor |
| `android/` | Gradle project: `MainActivity` (GameActivity) and services |

## License

Raxel is free software released under the [GNU General Public License v3.0 or later](LICENSE).
