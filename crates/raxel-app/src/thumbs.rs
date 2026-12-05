// SPDX-License-Identifier: GPL-3.0-or-later

//! Asynchronous image thumbnails with an LRU texture cache.
//!
//! Requests form a LIFO stack so the most recently scrolled-to items load first.
//! Generated thumbnails are kept on disk (QOI, keyed by path + size + mtime), so
//! revisiting a folder shows them at once. Fresh textures fade in.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex};

use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{ColorImage, TextureHandle, TextureOptions};
use image::{DynamicImage, ImageDecoder, ImageReader};
use lru::LruCache;

const SIZE: u32 = 256;
const MAX_PENDING: usize = 256;
/// Fade-in duration for freshly loaded thumbnails, seconds.
const FADE: f64 = 0.18;

#[derive(Default)]
struct Queue {
    stack: Vec<String>,
}

pub struct Thumbs {
    cache: LruCache<String, Option<TextureHandle>>,
    in_flight: HashSet<String>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    done_rx: Receiver<(String, Option<ColorImage>)>,
    /// When each texture arrived (for the fade-in).
    born: HashMap<String, f64>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        let (tx, rx) = unbounded();
        let workers = std::thread::available_parallelism().map_or(3, |n| n.get().clamp(2, 6));
        let _ = std::fs::create_dir_all(cache_dir());
        for i in 0..workers {
            let q = queue.clone();
            let tx: Sender<_> = tx.clone();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name(format!("thumb-{i}"))
                .spawn(move || worker(q, tx, ctx))
                .expect("spawn thumbnail worker");
        }
        Self {
            cache: LruCache::new(NonZeroUsize::new(400).unwrap()),
            in_flight: HashSet::new(),
            queue,
            done_rx: rx,
            born: HashMap::new(),
        }
    }

    /// Uploads finished thumbnails. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.done_rx.try_recv() {
            self.in_flight.remove(&path);
            let tex = img.map(|img| ctx.load_texture(format!("thumb:{path}"), img, TextureOptions::LINEAR));
            if tex.is_some() {
                self.born.insert(path.clone(), ctx.input(|i| i.time));
            }
            self.cache.put(path, tex);
        }
    }

    /// Returns the thumbnail if ready, otherwise schedules it.
    pub fn get(&mut self, path: &str) -> Option<TextureHandle> {
        if let Some(t) = self.cache.get(path) {
            return t.clone();
        }
        self.request(path);
        None
    }

    /// Opacity (0..=1) of a thumbnail that may still be fading in.
    pub fn alpha(&mut self, ctx: &egui::Context, path: &str) -> f32 {
        let Some(&t0) = self.born.get(path) else { return 1.0 };
        let k = ((ctx.input(|i| i.time) - t0) / FADE) as f32;
        if k >= 1.0 {
            self.born.remove(path);
            return 1.0;
        }
        ctx.request_repaint();
        k.max(0.0)
    }

    fn request(&mut self, path: &str) {
        if self.in_flight.insert(path.to_owned()) {
            let (lock, cv) = &*self.queue;
            let mut q = lock.lock().unwrap();
            q.stack.push(path.to_owned());
            if q.stack.len() > MAX_PENDING {
                // Forget the oldest requests; they are likely scrolled away.
                let drop_n = q.stack.len() - MAX_PENDING;
                for p in q.stack.drain(..drop_n) {
                    self.in_flight.remove(&p);
                }
            }
            cv.notify_one();
        }
    }
}

fn worker(queue: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<(String, Option<ColorImage>)>, ctx: egui::Context) {
    let (lock, cv) = &*queue;
    loop {
        let path = {
            let mut q = lock.lock().unwrap();
            loop {
                if let Some(p) = q.stack.pop() {
                    break p;
                }
                q = cv.wait(q).unwrap();
            }
        };
        let img = cached(&path).map_err(|e| log::debug!("thumb {path}: {e}")).ok();
        if tx.send((path, img)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn cache_dir() -> PathBuf {
    crate::platform::data_dir().join("cache").join("thumbs")
}

/// Disk-cache file for `path`, or None if the file cannot be stat'ed.
fn cache_file(path: &str) -> Option<PathBuf> {
    let md = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, md.len(), md.modified().ok()).hash(&mut h);
    Some(cache_dir().join(format!("{:016x}.qoi", h.finish())))
}

/// Loads from the disk cache, or generates and stores the thumbnail.
fn cached(path: &str) -> Result<ColorImage, Box<dyn std::error::Error>> {
    let file = cache_file(path);
    if let Some(f) = &file {
        if let Ok(img) = image::open(f) {
            let rgba = img.to_rgba8();
            return Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()));
        }
    }
    let img = load(path)?;
    if let Some(f) = file {
        let [w, h] = img.size;
        let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
        if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
            let _ = buf.save_with_format(&f, image::ImageFormat::Qoi);
        }
    }
    Ok(img)
}

/// Thumbnail key prefix for an installed app's icon: `app-icon:<package>`.
pub const APP_ICON_PREFIX: &str = "app-icon:";

pub fn load(path: &str) -> Result<ColorImage, Box<dyn std::error::Error>> {
    if let Some(pkg) = path.strip_prefix(APP_ICON_PREFIX) {
        let n = SIZE as i32 / 2;
        let rgba = crate::platform::app_icon(pkg, n).ok_or("app is not installed")?;
        return Ok(ColorImage::from_rgba_unmultiplied([n as usize, n as usize], &rgba));
    }
    use crate::platform::ThumbMode;
    use raxel_core::filetype::{FileKind, kind_of};
    let kind = kind_of(path, false);
    if matches!(kind, FileKind::Apk | FileKind::Pdf) {
        let mode = if kind == FileKind::Apk { ThumbMode::Apk } else { ThumbMode::Pdf };
        let (w, h, rgba) = crate::platform::media_thumb(path, SIZE, mode).ok_or("no document thumbnail")?;
        return Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba));
    }
    if matches!(kind, FileKind::Video | FileKind::Audio) {
        // Video frames and embedded album art come from the platform decoders.
        let mode = if kind == FileKind::Video { ThumbMode::Video } else { ThumbMode::Audio };
        let (w, h, rgba) = crate::platform::media_thumb(path, SIZE, mode).ok_or("no media thumbnail")?;
        return Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba));
    }
    // The platform decoder subsamples while decoding (much faster than a full
    // decode + resize) and handles HEIC/AVIF; fall back to the image crate.
    if let Some((w, h, rgba)) = crate::platform::media_thumb(path, SIZE, ThumbMode::Image) {
        return Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba));
    }
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img = img.thumbnail(SIZE, SIZE);
    img.apply_orientation(orientation);
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Draws `tex` covering `rect` (center-crop), with rounded corners.
pub fn paint_cover(painter: &egui::Painter, rect: egui::Rect, tex: &TextureHandle, rounding: u8) {
    paint_cover_alpha(painter, rect, tex, rounding, 1.0);
}

/// [`paint_cover`] with an opacity, for fading in.
pub fn paint_cover_alpha(painter: &egui::Painter, rect: egui::Rect, tex: &TextureHandle, rounding: u8, alpha: f32) {
    let [w, h] = tex.size();
    let (w, h) = (w as f32, h as f32);
    let target = rect.width() / rect.height();
    let src = w / h;
    let uv = if src > target {
        let u = target / src;
        egui::Rect::from_min_max(egui::pos2((1.0 - u) / 2.0, 0.0), egui::pos2((1.0 + u) / 2.0, 1.0))
    } else {
        let v = src / target;
        egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - v) / 2.0), egui::pos2(1.0, (1.0 + v) / 2.0))
    };
    let mut mesh = egui::epaint::RectShape::filled(rect, rounding, egui::Color32::WHITE.gamma_multiply(alpha))
        .with_texture(tex.id(), uv);
    mesh.round_to_pixels = Some(true);
    painter.add(mesh);
}
