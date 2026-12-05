// SPDX-License-Identifier: GPL-3.0-or-later

//! RAR (1.5–5.0, multi-volume, encrypted) through `rarust`, the pure-Rust
//! extractor in `rar-parser/`.
//!
//! `rarust` is driven like its command line (`x`, `-p`, `-inul`, …) but never
//! touches the console: output is disabled, every question is pre-answered and
//! errors that unwind with `RarExit` are caught here. Its error state is
//! per-thread, but its process-wide pieces (panic payloads, signal handling)
//! are serialized by a mutex.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use raxel_vfs::{Entry, EntryKind};
use rarust::archive::Archive;
use rarust::cmddata::{CmdRef, CommandData};
use rarust::errhnd::{self, RARX_BADPWD, RARX_CRC, RARX_OPEN, RARX_SUCCESS, RARX_WARNING, RarExit};
use rarust::headers::{HEAD_ENDARC, HEAD_FILE};

use super::{Member, Sink, bad_password, clean, need_password, other};
use crate::jobs::Phase;

static LOCK: Mutex<()> = Mutex::new(());

/// Builds a command exactly as the CLI would parse `args`.
fn command(args: &[String]) -> CmdRef {
    let cmd = CommandData::new().into_ref();
    cmd.borrow_mut().parse_command_line(true, args);
    cmd.borrow_mut().parse_command_line(false, args);
    cmd
}

/// Common switches: no output, assume "yes", never prompt for a password.
fn base_args(op: &str, password: Option<&str>) -> Vec<String> {
    let mut a = vec![op.to_owned(), "-inul".into(), "-y".into(), "-idq".into(), "-c-".into()];
    a.push(match password {
        Some(p) if !p.is_empty() => format!("-p{p}"),
        _ => "-p-".into(),
    });
    a
}

/// Runs `f` with rarust's error state reset; returns its exit code.
fn run(f: impl FnOnce()) -> i32 {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    errhnd::clean();
    errhnd::set_silent(true);
    let code = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(()) => errhnd::get_error_code(),
        Err(p) => match p.downcast_ref::<RarExit>() {
            Some(RarExit(c)) => *c,
            None => errhnd::RARX_FATAL,
        },
    };
    errhnd::clean();
    code
}

fn code_error(code: i32, encrypted: bool) -> io::Error {
    match code {
        // Encrypted headers: missing or wrong password.
        RARX_BADPWD => bad_password(),
        // With encrypted data a wrong password surfaces as a checksum error.
        RARX_CRC if encrypted => bad_password(),
        RARX_CRC => other("archive data is damaged (CRC error)"),
        RARX_OPEN => io::Error::new(io::ErrorKind::NotFound, "cannot open archive (missing volume?)"),
        c => other(format!("RAR error {c}")),
    }
}

fn unix_time(secs: i64) -> Option<SystemTime> {
    (secs > 0).then(|| UNIX_EPOCH + Duration::from_secs(secs as u64))
}

pub(super) fn list(first: &Path, password: Option<&str>) -> io::Result<Vec<Member>> {
    let path = first.to_string_lossy().into_owned();
    let mut args = base_args("l", password);
    args.push(path.clone());
    let mut out: Vec<Member> = Vec::new();
    let mut not_rar = false;
    let code = run(|| {
        let cmd = command(&args);
        let mut arc = Archive::new(cmd.clone());
        if !arc.w_open(&path) {
            errhnd::set_error_code(RARX_OPEN);
            return;
        }
        loop {
            if !arc.is_archive(true) {
                not_rar = out.is_empty();
                break;
            }
            while arc.read_header() > 0 {
                let ht = arc.get_header_type();
                if ht == HEAD_ENDARC {
                    break;
                }
                if ht == HEAD_FILE {
                    let h = &arc.file_head;
                    // Files split across volumes appear once per volume; keep the first.
                    if !h.split_before {
                        if let Some(p) = clean(&h.file_name) {
                            let name = raxel_vfs::file_name(&p).to_owned();
                            out.push(Member {
                                entry: Entry {
                                    hidden: name.starts_with('.'),
                                    name,
                                    kind: if h.dir { EntryKind::Dir } else { EntryKind::File },
                                    size: h.unp_size.max(0) as u64,
                                    mtime: unix_time(h.mtime.get_unix()),
                                    symlink: false,
                                    child_count: None,
                                },
                                path: p,
                                index: None,
                                encrypted: h.encrypted,
                            });
                        }
                    }
                }
                arc.seek_to_next();
            }
            let more = arc.file_head.split_after || (arc.get_header_type() == HEAD_ENDARC && arc.end_arc_head.next_volume);
            if more && rarust::volume::merge_archive(&mut arc, None, false, 'L') {
                arc.seek(0, rarust::file::SEEK_SET);
            } else {
                break;
            }
        }
    });
    if not_rar {
        return Err(other("not a RAR archive"));
    }
    match code {
        RARX_SUCCESS | RARX_WARNING => Ok(out),
        // A later volume is missing: show what the available volumes contain.
        RARX_OPEN if !out.is_empty() => {
            log::warn!("rar: missing volume after {} entries", out.len());
            Ok(out)
        }
        RARX_BADPWD if password.is_none() => Err(need_password()),
        c => Err(code_error(c, false)),
    }
}

/// Runs an `x` (extract with paths) command into `dest_dir`.
fn extract_to_dir(first: &Path, dest_dir: &Path, member: Option<&str>, password: Option<&str>, encrypted: bool) -> io::Result<()> {
    std::fs::create_dir_all(dest_dir)?;
    let mut args = base_args("x", password);
    args.push("-o+".into());
    args.push(first.to_string_lossy().into_owned());
    if let Some(m) = member {
        args.push(m.trim_start_matches('/').to_owned());
    }
    let mut dest = dest_dir.to_string_lossy().into_owned();
    if !dest.ends_with('/') {
        dest.push('/');
    }
    args.push(dest);
    let code = run(|| {
        let cmd = command(&args);
        rarust::process_command(&cmd);
    });
    match code {
        RARX_SUCCESS | RARX_WARNING => Ok(()),
        RARX_BADPWD | RARX_CRC if encrypted && password.is_none() => Err(need_password()),
        c => Err(code_error(c, encrypted)),
    }
}

/// Extracts the member at archive path `member` to the file `target`.
pub(super) fn extract_member(first: &Path, member: &str, target: &Path, password: Option<&str>) -> io::Result<()> {
    let members = list(first, password)?;
    let m = members.iter().find(|m| m.path == member).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    if m.encrypted && password.is_none() {
        return Err(need_password());
    }
    let tmp = target.with_extension("rar-x");
    let _ = std::fs::remove_dir_all(&tmp);
    let res = extract_to_dir(first, &tmp, Some(member), password, m.encrypted).and_then(|_| {
        let produced = tmp.join(member.trim_start_matches('/'));
        std::fs::rename(&produced, target)
    });
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// Extracts everything into the sink's destination, then moves files into
/// place so conflicts, progress and non-local destinations go through the sink.
pub(super) fn extract_all(sink: &Sink<'_>, first: &Path, password: Option<&str>) -> io::Result<()> {
    let ctx = sink.ctx;
    let members = list(first, password)?;
    let encrypted = members.iter().any(|m| m.encrypted);
    if encrypted && password.is_none() {
        return Err(need_password());
    }
    let total: u64 = members.iter().map(|m| m.entry.size).sum();
    ctx.update(|s| {
        s.total_bytes = total;
        s.total_items = members.len() as u64;
        s.phase = Phase::Preparing;
    });

    // Stage next to the destination when it is local (cheap renames), else in temp.
    let staging: PathBuf = match sink.fs.local_path(&sink.dest.path) {
        Some(d) => d.join(format!(".raxel-rar-{}", std::process::id())),
        None => std::env::temp_dir().join(format!("raxel-rar-{}", std::process::id())),
    };
    let _ = std::fs::remove_dir_all(&staging);
    let res = (|| {
        extract_to_dir(first, &staging, None, password, encrypted)?;
        ctx.update(|s| s.phase = Phase::Running);
        for m in &members {
            ctx.check()?;
            if m.entry.is_dir() {
                sink.prepare(&m.path, true)?;
                ctx.item_done();
                continue;
            }
            let staged = staging.join(m.path.trim_start_matches('/'));
            let Some(target) = sink.prepare(&m.path, false)? else {
                ctx.add_progress(m.entry.size);
                continue;
            };
            let moved = sink.fs.local_path(&target).is_some_and(|t| std::fs::rename(&staged, t).is_ok());
            if !moved {
                let mut r = std::fs::File::open(&staged)?;
                let mut w = sink.fs.create(&target)?;
                io::copy(&mut r, &mut w)?;
                io::Write::flush(&mut w)?;
            }
            ctx.add_progress(m.entry.size);
            sink.done(target, m.entry.mtime);
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    res
}
