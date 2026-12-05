// SPDX-License-Identifier: GPL-3.0-or-later

//! Audio playback: symphonia decoding, resampling to the device rate,
//! a 5-band equalizer and cpal output (AAudio on Android).

mod eq;

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, Sender, unbounded};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTag};
use symphonia::core::units::Time;

pub use eq::{BANDS, BAND_FREQS};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Debug, Default)]
pub struct TrackInfo {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Encoded cover image (jpeg/png).
    pub cover: Option<Arc<Vec<u8>>>,
    pub duration: f64,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub playing: bool,
    pub track: Option<TrackInfo>,
    pub queue: Vec<String>,
    pub index: usize,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub eq_enabled: bool,
    pub eq: [f32; BANDS],
    pub error: Option<String>,
    /// Incremented when the track changes.
    pub generation: u64,
}

enum Cmd {
    Load(Vec<String>, usize),
    Play,
    Pause,
    Seek(f64),
    Next,
    Prev,
    Stop,
}

/// Samples shared between the decoder and the output callback.
struct Shared {
    buf: Mutex<VecDeque<f32>>,
    space: Condvar,
    playing: AtomicBool,
    /// Frames consumed by the device since `base_secs`.
    played: AtomicU64,
    base_secs: Mutex<f64>,
    rate: u32,
    channels: usize,
}

const BUF_SECONDS: f64 = 0.5;

pub struct Player {
    cmd: Sender<Cmd>,
    state: Arc<Mutex<State>>,
    shared: Arc<Shared>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Player {
    /// Opens the default output device. `notify` is called when state changes.
    pub fn new(notify: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        // The cpal stream is not Send on every platform: own it on a dedicated thread.
        let shared_slot: Arc<Mutex<Option<Arc<Shared>>>> = Arc::default();
        let slot = shared_slot.clone();
        std::thread::Builder::new()
            .name("audio-out".into())
            .spawn(move || {
                let res = (|| -> Result<(cpal::Stream, Arc<Shared>), String> {
                    let host = cpal::default_host();
                    let dev = host.default_output_device().ok_or("no output device")?;
                    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
                    let rate = cfg.sample_rate();
                    let channels = cfg.channels() as usize;
                    let shared = Arc::new(Shared {
                        buf: Mutex::new(VecDeque::with_capacity((rate as f64 * BUF_SECONDS) as usize * channels)),
                        space: Condvar::new(),
                        playing: AtomicBool::new(false),
                        played: AtomicU64::new(0),
                        base_secs: Mutex::new(0.0),
                        rate,
                        channels,
                    });
                    let sh = shared.clone();
                    let stream_cfg: cpal::StreamConfig = cfg.config();
                    let stream = dev
                        .build_output_stream(
                            stream_cfg,
                            move |out: &mut [f32], _| fill(&sh, out),
                            |e| log::warn!("audio stream error: {e}"),
                            None,
                        )
                        .map_err(|e| e.to_string())?;
                    stream.play().map_err(|e| e.to_string())?;
                    Ok((stream, shared))
                })();
                match res {
                    Ok((stream, shared)) => {
                        *slot.lock().unwrap() = Some(shared);
                        let _ = ready_tx.send(Ok(()));
                        // Keep the stream alive for the process lifetime.
                        loop {
                            std::thread::park();
                            let _ = &stream;
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|e| e.to_string())??;
        let shared = shared_slot.lock().unwrap().take().ok_or("audio init failed")?;

        let state = Arc::new(Mutex::new(State { eq_enabled: false, ..Default::default() }));
        let (tx, rx) = unbounded();
        let (s2, sh2, n2) = (state.clone(), shared.clone(), notify.clone());
        std::thread::Builder::new()
            .name("audio-decode".into())
            .spawn(move || Decoder::new(rx, s2, sh2, n2).run())
            .map_err(|e| e.to_string())?;
        Ok(Self { cmd: tx, state, shared, notify })
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// Current position in seconds.
    pub fn position(&self) -> f64 {
        let base = *self.shared.base_secs.lock().unwrap();
        base + self.shared.played.load(Ordering::Relaxed) as f64 / self.shared.rate as f64
    }

    pub fn load(&self, queue: Vec<String>, index: usize) {
        let _ = self.cmd.send(Cmd::Load(queue, index));
    }

    pub fn play(&self) {
        let _ = self.cmd.send(Cmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.cmd.send(Cmd::Pause);
    }

    pub fn toggle(&self) {
        if self.shared.playing.load(Ordering::Relaxed) { self.pause() } else { self.play() }
    }

    pub fn seek(&self, secs: f64) {
        let _ = self.cmd.send(Cmd::Seek(secs));
    }

    pub fn next(&self) {
        let _ = self.cmd.send(Cmd::Next);
    }

    pub fn prev(&self) {
        let _ = self.cmd.send(Cmd::Prev);
    }

    pub fn stop(&self) {
        let _ = self.cmd.send(Cmd::Stop);
    }

    pub fn set_shuffle(&self, on: bool) {
        self.state.lock().unwrap().shuffle = on;
        (self.notify)();
    }

    pub fn set_repeat(&self, r: Repeat) {
        self.state.lock().unwrap().repeat = r;
        (self.notify)();
    }

    pub fn set_eq(&self, enabled: bool, gains: [f32; BANDS]) {
        let mut st = self.state.lock().unwrap();
        st.eq_enabled = enabled;
        st.eq = gains;
    }
}

/// cpal output callback.
fn fill(sh: &Shared, out: &mut [f32]) {
    if !sh.playing.load(Ordering::Relaxed) {
        out.fill(0.0);
        return;
    }
    let mut buf = sh.buf.lock().unwrap();
    let n = out.len().min(buf.len());
    for (o, s) in out.iter_mut().zip(buf.drain(..n)) {
        *o = s;
    }
    out[n..].fill(0.0);
    drop(buf);
    sh.played.fetch_add((n / sh.channels) as u64, Ordering::Relaxed);
    sh.space.notify_one();
}

struct Open {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    resampler: Resampler,
}

struct Decoder {
    rx: Receiver<Cmd>,
    state: Arc<Mutex<State>>,
    sh: Arc<Shared>,
    notify: Arc<dyn Fn() + Send + Sync>,
    open: Option<Open>,
    eq: eq::Equalizer,
    rng: u64,
}

impl Decoder {
    fn new(rx: Receiver<Cmd>, state: Arc<Mutex<State>>, sh: Arc<Shared>, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let eq = eq::Equalizer::new(sh.rate as f32, sh.channels);
        Self { rx, state, sh, notify, open: None, eq, rng: 0x9E37_79B9_7F4A_7C15 }
    }

    fn set_playing(&self, on: bool) {
        self.sh.playing.store(on, Ordering::Relaxed);
        self.state.lock().unwrap().playing = on;
        (self.notify)();
    }

    fn flush(&self, base: f64) {
        self.sh.buf.lock().unwrap().clear();
        *self.sh.base_secs.lock().unwrap() = base;
        self.sh.played.store(0, Ordering::Relaxed);
    }

    fn run(mut self) {
        loop {
            // Block for commands when idle; poll while decoding.
            let cmd = if self.open.is_some() && self.sh.playing.load(Ordering::Relaxed) {
                self.rx.try_recv().ok()
            } else {
                match self.rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => return,
                }
            };
            if let Some(cmd) = cmd {
                self.handle(cmd);
                continue;
            }
            self.decode_some();
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load(queue, index) => {
                {
                    let mut st = self.state.lock().unwrap();
                    st.queue = queue;
                    st.index = index;
                }
                self.open_current(true);
            }
            Cmd::Play => {
                if self.open.is_none() {
                    self.open_current(true);
                } else {
                    self.set_playing(true);
                }
            }
            Cmd::Pause => self.set_playing(false),
            Cmd::Seek(secs) => self.seek(secs),
            Cmd::Next => self.advance(true, false),
            Cmd::Prev => {
                let pos = *self.sh.base_secs.lock().unwrap()
                    + self.sh.played.load(Ordering::Relaxed) as f64 / self.sh.rate as f64;
                if pos > 3.0 {
                    self.seek(0.0);
                } else {
                    self.advance(false, false);
                }
            }
            Cmd::Stop => {
                self.open = None;
                self.flush(0.0);
                self.set_playing(false);
                let mut st = self.state.lock().unwrap();
                st.track = None;
                st.generation += 1;
            }
        }
    }

    fn seek(&mut self, secs: f64) {
        let Some(o) = &mut self.open else { return };
        let time = Time::try_from_secs_f64(secs.max(0.0)).unwrap_or(Time::ZERO);
        match o.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(o.track_id) }) {
            Ok(_) => {
                o.decoder.reset();
                o.resampler.reset();
                self.flush(secs.max(0.0));
            }
            Err(e) => log::warn!("seek: {e}"),
        }
        (self.notify)();
    }

    fn next_random(&mut self, n: usize) -> usize {
        // xorshift; good enough for shuffling a queue.
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % n.max(1) as u64) as usize
    }

    /// Moves to the next/previous track. `auto` is true at the natural end of a track.
    fn advance(&mut self, forward: bool, auto: bool) {
        let (len, idx, shuffle, repeat) = {
            let st = self.state.lock().unwrap();
            (st.queue.len(), st.index, st.shuffle, st.repeat)
        };
        if len == 0 {
            return;
        }
        let next = if auto && repeat == Repeat::One {
            Some(idx)
        } else if shuffle && len > 1 {
            let mut r = self.next_random(len);
            if r == idx {
                r = (r + 1) % len;
            }
            Some(r)
        } else if forward {
            if idx + 1 < len { Some(idx + 1) } else if repeat == Repeat::All || !auto { Some(0) } else { None }
        } else {
            Some(if idx == 0 { len - 1 } else { idx - 1 })
        };
        match next {
            Some(i) => {
                self.state.lock().unwrap().index = i;
                self.open_current(true);
            }
            None => {
                // End of queue: rewind to the start, paused.
                self.state.lock().unwrap().index = 0;
                self.open_current(false);
            }
        }
    }

    fn open_current(&mut self, autoplay: bool) {
        let path = {
            let st = self.state.lock().unwrap();
            st.queue.get(st.index).cloned()
        };
        let Some(path) = path else { return };
        self.flush(0.0);
        match open_file(&path, self.sh.rate, self.sh.channels) {
            Ok((open, info)) => {
                self.open = Some(open);
                let mut st = self.state.lock().unwrap();
                st.track = Some(info);
                st.error = None;
                st.generation += 1;
                drop(st);
                self.set_playing(autoplay);
            }
            Err(e) => {
                log::warn!("open {path}: {e}");
                self.open = None;
                {
                    let mut st = self.state.lock().unwrap();
                    st.error = Some(e);
                    st.track = Some(TrackInfo { title: file_stem(&path), path, ..Default::default() });
                    st.generation += 1;
                }
                self.set_playing(false);
            }
        }
    }

    /// Decodes one packet into the shared buffer, waiting while it is full.
    fn decode_some(&mut self) {
        let cap = (self.sh.rate as f64 * BUF_SECONDS) as usize * self.sh.channels;
        {
            let buf = self.sh.buf.lock().unwrap();
            if buf.len() >= cap {
                let _ = self.sh.space.wait_timeout(buf, Duration::from_millis(20)).unwrap();
                return;
            }
        }
        let (eq_on, gains) = {
            let st = self.state.lock().unwrap();
            (st.eq_enabled, st.eq)
        };
        let Some(o) = &mut self.open else { return };
        let packet = match o.format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => {
                // Let the buffer drain, then continue with the next track.
                while !self.sh.buf.lock().unwrap().is_empty() && self.sh.playing.load(Ordering::Relaxed) {
                    if let Ok(cmd) = self.rx.recv_timeout(Duration::from_millis(20)) {
                        self.handle(cmd);
                        return;
                    }
                }
                self.advance(true, true);
                return;
            }
            Err(e) => {
                log::warn!("read packet: {e}");
                self.advance(true, true);
                return;
            }
        };
        if packet.track_id != o.track_id {
            return;
        }
        let decoded = match o.decoder.decode(&packet) {
            Ok(b) => b,
            Err(SymError::DecodeError(e)) => {
                log::debug!("decode: {e}");
                return;
            }
            Err(e) => {
                log::warn!("decode: {e}");
                self.advance(true, true);
                return;
            }
        };
        let in_ch = decoded.spec().channels().count().max(1);
        let mut interleaved = vec![0f32; decoded.samples_interleaved()];
        decoded.copy_to_slice_interleaved(&mut interleaved);
        let mut out = o.resampler.process(&interleaved, in_ch);
        self.eq.set(eq_on, gains);
        self.eq.process(&mut out);
        self.sh.buf.lock().unwrap().extend(out);
    }
}

fn file_stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn read_tags(rev: &MetadataRevision, info: &mut TrackInfo) {
    for tag in &rev.media.tags {
        match &tag.std {
            Some(StandardTag::TrackTitle(v)) if info.title.is_empty() => info.title = v.to_string(),
            Some(StandardTag::Artist(v)) if info.artist.is_empty() => info.artist = v.to_string(),
            Some(StandardTag::Album(v)) if info.album.is_empty() => info.album = v.to_string(),
            _ => {}
        }
    }
    if info.cover.is_none() {
        if let Some(v) = rev.media.visuals.first() {
            info.cover = Some(Arc::new(v.data.to_vec()));
        }
    }
}

fn open_file(path: &str, out_rate: u32, out_ch: usize) -> Result<(Open, TrackInfo), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(path).extension() {
        hint.with_extension(&ext.to_string_lossy());
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| e.to_string())?;
    let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no audio parameters")?.clone();
    let in_rate = params.sample_rate.ok_or("unknown sample rate")?;
    let duration = match (track.num_frames, track.time_base) {
        (Some(n), Some(tb)) => tb.calc_time_saturating(symphonia::core::units::Timestamp::new(n as i64)).as_secs_f64(),
        (Some(n), None) => n as f64 / in_rate as f64,
        _ => 0.0,
    };
    let track_id = track.id;
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| e.to_string())?;

    let mut info = TrackInfo { path: path.to_owned(), duration, ..Default::default() };
    if let Some(rev) = format.metadata().skip_to_latest() {
        read_tags(rev, &mut info);
    }
    if info.title.is_empty() {
        info.title = file_stem(path);
    }
    if info.cover.is_none() {
        info.cover = folder_cover(path);
    }
    let open = Open { format, decoder, track_id, resampler: Resampler::new(in_rate, out_rate, out_ch) };
    Ok((open, info))
}

/// `cover.jpg` / `folder.jpg` next to the file.
fn folder_cover(path: &str) -> Option<Arc<Vec<u8>>> {
    let dir = Path::new(path).parent()?;
    for name in ["cover.jpg", "cover.png", "folder.jpg", "folder.png", "Cover.jpg", "Folder.jpg", "AlbumArt.jpg"] {
        if let Ok(b) = std::fs::read(dir.join(name)) {
            return Some(Arc::new(b));
        }
    }
    None
}

/// Linear-interpolation resampler with channel mapping.
struct Resampler {
    ratio: f64,
    out_ch: usize,
    pos: f64,
    last: Vec<f32>,
}

impl Resampler {
    fn new(in_rate: u32, out_rate: u32, out_ch: usize) -> Self {
        Self { ratio: in_rate as f64 / out_rate as f64, out_ch, pos: 0.0, last: Vec::new() }
    }

    fn reset(&mut self) {
        self.pos = 0.0;
        self.last.clear();
    }

    /// Maps one input frame to the output channel layout.
    fn map(frame: &[f32], out_ch: usize, dst: &mut Vec<f32>) {
        let n = frame.len();
        for c in 0..out_ch {
            let v = if n == 1 {
                frame[0]
            } else if c < n {
                frame[c]
            } else {
                frame[c % n]
            };
            dst.push(v);
        }
    }

    fn process(&mut self, input: &[f32], in_ch: usize) -> Vec<f32> {
        let frames = input.len() / in_ch;
        let mut out = Vec::with_capacity(((frames as f64 / self.ratio) as usize + 2) * self.out_ch);
        if (self.ratio - 1.0).abs() < 1e-9 {
            for f in input.chunks_exact(in_ch) {
                Self::map(f, self.out_ch, &mut out);
            }
            return out;
        }
        // Frame i of the virtual stream: -1 is `last`, 0.. are `input`.
        let frame = |i: isize, last: &[f32]| -> Vec<f32> {
            if i < 0 {
                if last.is_empty() { input[..in_ch].to_vec() } else { last.to_vec() }
            } else {
                input[i as usize * in_ch..(i as usize + 1) * in_ch].to_vec()
            }
        };
        let mut tmp = Vec::with_capacity(in_ch);
        while self.pos < frames as f64 - 1.0 + 1.0 {
            let i = self.pos.floor() as isize - 1;
            let t = (self.pos - self.pos.floor()) as f32;
            if i + 1 >= frames as isize {
                break;
            }
            let a = frame(i, &self.last);
            let b = frame(i + 1, &self.last);
            tmp.clear();
            tmp.extend(a.iter().zip(&b).map(|(x, y)| x + (y - x) * t));
            Self::map(&tmp, self.out_ch, &mut out);
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        if frames > 0 {
            self.last = input[(frames - 1) * in_ch..frames * in_ch].to_vec();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_lengths() {
        let mut r = Resampler::new(44_100, 48_000, 2);
        let input = vec![0.5f32; 44_100];
        let mut total = 0;
        for chunk in input.chunks(1000) {
            total += r.process(chunk, 1).len();
        }
        let frames = total / 2;
        assert!((47_900..48_100).contains(&frames), "{frames}");
        let mut same = Resampler::new(48_000, 48_000, 2);
        assert_eq!(same.process(&[1.0, 2.0], 1), vec![1.0, 1.0, 2.0, 2.0]);
    }
}
