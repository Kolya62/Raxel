// SPDX-License-Identifier: GPL-3.0-or-later

//! Logger that writes to logcat and to `<data>/raxel.log` (some vendor ROMs hide app logcat).

use std::io::Write;
use std::sync::Mutex;

struct FileLog {
    file: Mutex<Option<std::fs::File>>,
}

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!("{} {}: {}\n", r.level(), r.target(), r.args());
        if let Some(f) = self.file.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
        android_log(&line);
    }

    fn flush(&self) {}
}

fn android_log(line: &str) {
    use std::ffi::{CString, c_char};
    unsafe extern "C" {
        fn __android_log_write(prio: i32, tag: *const c_char, text: *const c_char) -> i32;
    }
    if let (Ok(tag), Ok(text)) = (CString::new("raxel"), CString::new(line.replace('\0', ""))) {
        // SAFETY: both pointers are valid NUL-terminated strings.
        unsafe { __android_log_write(4, tag.as_ptr(), text.as_ptr()) };
    }
}

pub fn init(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("raxel.log")).ok();
    let logger: &'static FileLog = Box::leak(Box::new(FileLog { file: Mutex::new(file) }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(|info| log::error!("PANIC: {info}")));
}
