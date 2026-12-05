// SPDX-License-Identifier: GPL-3.0-or-later

//! Root file system: every operation runs through `su -c` with toybox tools,
//! so protected locations (`/data`, `/system`, other apps) become browsable.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{Entry, EntryKind, FsId, Reader, Space, Vfs, Writer};

/// Quotes a string for `sh`: `it's` → `'it'\''s'`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Runs shell scripts with elevated rights: `su`, or the ADB shell user.
pub trait ShellBackend: Send + Sync {
    /// Runs `script`, returning stdout; failure becomes an error with the script's message.
    fn run(&self, script: &str) -> io::Result<String>;
    /// Streams the stdout of `script` (e.g. `cat file`).
    fn reader(&self, script: &str) -> io::Result<Reader>;
    /// Feeds stdin of `script` (e.g. `cat > file`); flushing completes the write.
    fn writer(&self, script: &str) -> io::Result<Writer>;
}

/// Maps a shell error message to an `io::Error` of the matching kind.
pub fn shell_error(err: &str, fallback: impl FnOnce() -> String) -> io::Error {
    let kind = if err.contains("No such file") {
        io::ErrorKind::NotFound
    } else if err.contains("ermission denied") {
        io::ErrorKind::PermissionDenied
    } else if err.contains("File exists") {
        io::ErrorKind::AlreadyExists
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, if err.is_empty() { fallback() } else { err.to_owned() })
}

/// Runs scripts as a child process: `<prefix...> <script>`.
pub struct ProcessShell {
    /// Command prefix that runs a shell string, e.g. `["su", "-c"]`.
    prefix: Vec<String>,
}

impl ProcessShell {
    fn command(&self, script: &str) -> Command {
        let mut c = Command::new(&self.prefix[0]);
        c.args(&self.prefix[1..]).arg(script);
        c
    }
}

impl ShellBackend for ProcessShell {
    fn run(&self, script: &str) -> io::Result<String> {
        let out = self.command(script).stdin(Stdio::null()).output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(shell_error(&err, || format!("exit {}", out.status)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn reader(&self, script: &str) -> io::Result<Reader> {
        let mut child = self.command(script).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let out = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
        Ok(Box::new(io::BufReader::with_capacity(256 * 1024, ChildReader { child, out })))
    }

    fn writer(&self, script: &str) -> io::Result<Writer> {
        let mut child = self.command(script).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let stdin = child.stdin.take();
        Ok(Box::new(ChildWriter { child: Some(child), stdin }))
    }
}

/// File system driven by shell tools (toybox `stat`, `find`, `cat`, …) through a [`ShellBackend`].
pub struct RootFs {
    id: &'static str,
    shell: Box<dyn ShellBackend>,
}

impl RootFs {
    pub const ID: &'static str = "root";

    pub fn new(prefix: Vec<String>) -> Self {
        Self { id: Self::ID, shell: Box::new(ProcessShell { prefix }) }
    }

    /// A shell file system mounted under another id (e.g. the ADB shell).
    pub fn with_backend(id: &'static str, shell: Box<dyn ShellBackend>) -> Self {
        Self { id, shell }
    }

    pub fn su() -> Self {
        Self::new(vec!["su".into(), "-c".into()])
    }

    fn run(&self, script: &str) -> io::Result<String> {
        self.shell.run(script)
    }

    /// True if the prefix really grants uid 0.
    pub fn available(&self) -> bool {
        self.run("id -u").map(|s| s.trim() == "0").unwrap_or(false)
    }

    /// Parses `stat -c '%s|%Y|%f|%n'` lines (name last: it may contain `|`).
    fn parse(out: &str) -> Vec<Entry> {
        out.lines()
            .filter_map(|l| {
                let mut it = l.splitn(4, '|');
                let size: u64 = it.next()?.parse().ok()?;
                let mtime: u64 = it.next()?.parse().ok()?;
                // Raw mode in hex: locale-independent file type bits.
                let mode = u32::from_str_radix(it.next()?, 16).ok()?;
                let full = it.next()?;
                let name = full.rsplit('/').next().unwrap_or(full).to_owned();
                if name.is_empty() || name == "." || name == ".." {
                    return None;
                }
                let symlink = mode & 0o170000 == 0o120000;
                let kind = match mode & 0o170000 {
                    0o040000 => EntryKind::Dir,
                    0o100000 => EntryKind::File,
                    _ => EntryKind::Other,
                };
                Some(Entry {
                    hidden: name.starts_with('.'),
                    name,
                    kind,
                    size: if kind == EntryKind::File { size } else { 0 },
                    mtime: Some(UNIX_EPOCH + Duration::from_secs(mtime)),
                    symlink,
                    child_count: None,
                })
            })
            .collect()
    }
}

/// Reads the stdout of a root `cat`.
struct ChildReader {
    child: Child,
    out: ChildStdout,
}

impl Read for ChildReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.out.read(buf)
    }
}

impl Drop for ChildReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Feeds a root `cat > file`; flushing closes stdin and checks the exit status.
struct ChildWriter {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl ChildWriter {
    fn finish(&mut self) -> io::Result<()> {
        drop(self.stdin.take());
        match self.child.take() {
            Some(mut c) => {
                let st = c.wait()?;
                if st.success() { Ok(()) } else { Err(io::Error::other(format!("root write failed: {st}"))) }
            }
            None => Ok(()),
        }
    }
}

impl Write for ChildWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stdin.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?.write(buf)
    }

    /// Completes the write (copy jobs flush once at the end).
    fn flush(&mut self) -> io::Result<()> {
        self.finish()
    }
}

impl Drop for ChildWriter {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

impl Vfs for RootFs {
    fn id(&self) -> FsId {
        self.id.into()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        // One round trip: entries, then symlinks, then per-folder object counts
        // (counted on the device, only numbers come back).
        let out = self.run(&format!(
            "cd {} 2>/dev/null || {{ echo 'No such file or directory' >&2; exit 1; }}; \
             stat -L -c '%s|%Y|%f|%n' -- * .[!.]* ..?* 2>/dev/null; printf '\\003\\n'; \
             find . -mindepth 1 -maxdepth 1 -type l 2>/dev/null; printf '\\003\\n'; \
             find . -mindepth 2 -maxdepth 2 2>/dev/null | cut -d/ -f2 | sort | uniq -c; true",
            sh_quote(path)
        ))?;
        let mut parts = out.split("\x03\n");
        let mut v = Self::parse(parts.next().unwrap_or_default());
        for l in parts.next().unwrap_or_default().lines() {
            let n = l.rsplit('/').next().unwrap_or(l);
            if let Some(e) = v.iter_mut().find(|e| e.name == n) {
                e.symlink = true;
            }
        }
        let mut counts = std::collections::HashMap::new();
        for l in parts.next().unwrap_or_default().lines() {
            // `uniq -c`: "   <count> <name>".
            if let Some((c, n)) = l.trim_start().split_once(' ') {
                if let Ok(c) = c.trim().parse::<u32>() {
                    counts.insert(n, c);
                }
            }
        }
        for e in v.iter_mut().filter(|e| e.kind == EntryKind::Dir) {
            e.child_count = Some(counts.get(e.name.as_str()).copied().unwrap_or(0));
        }
        Ok(v)
    }

    fn child_count(&self, path: &str) -> Option<u32> {
        let out = self.run(&format!("ls -A -- {} | wc -l", sh_quote(path)));
        match out.as_deref().map(|o| o.trim().parse::<u32>()) {
            Ok(Ok(n)) => Some(n),
            _ => {
                log::warn!("child_count {path}: {out:?}");
                None
            }
        }
    }

    fn fast_copy(&self, from: &str, to: &str) -> io::Result<bool> {
        self.run(&format!("cp -p -- {} {}", sh_quote(from), sh_quote(to)))?;
        Ok(true)
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        let out = self.run(&format!("stat -L -c '%s|%Y|%f|%n' {}", sh_quote(path)))?;
        let mut e = Self::parse(&out).pop().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if path == "/" {
            e.name = "/".into();
        }
        Ok(e)
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        self.shell.reader(&format!("cat {}", sh_quote(path)))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        self.shell.writer(&format!("cat > {}", sh_quote(path)))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        self.run(&format!("mkdir {}", sh_quote(path))).map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.run(&format!("mv -n {} {}", sh_quote(from), sh_quote(to))).map(drop)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.run(&format!("rm -f {}", sh_quote(path))).map(drop)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.run(&format!("rmdir {}", sh_quote(path))).map(drop)
    }

    fn set_mtime(&self, path: &str, mtime: SystemTime) -> io::Result<()> {
        let secs = mtime.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.run(&format!("touch -m -d @{secs} {}", sh_quote(path))).map(drop)
    }

    fn space(&self, path: &str) -> Option<Space> {
        // `df -k` columns: fs, 1K-blocks, used, available, …
        let out = self.run(&format!("df -k {} | tail -n 1", sh_quote(path))).ok()?;
        let cols: Vec<&str> = out.split_whitespace().collect();
        let total: u64 = cols.get(1)?.parse().ok()?;
        let free: u64 = cols.get(3)?.parse().ok()?;
        Some(Space { total: total * 1024, free: free * 1024 })
    }

    fn local_path(&self, path: &str) -> Option<PathBuf> {
        // Readable as the app user? Then external apps can open it directly.
        std::fs::File::open(path).ok().map(|_| PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sh -c` stands in for `su -c`.
    fn fs() -> RootFs {
        RootFs::new(vec!["sh".into(), "-c".into()])
    }

    #[test]
    fn roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_str().unwrap();
        let fs = fs();
        let dir = format!("{root}/it's a dir");
        fs.mkdir(&dir).unwrap();
        {
            let mut w = fs.create(&format!("{dir}/a|b.txt")).unwrap();
            w.write_all(b"hello root").unwrap();
            w.flush().unwrap();
        }
        let list = fs.list(&dir).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "a|b.txt");
        assert_eq!(list[0].size, 10);
        assert_eq!(fs.list(root).unwrap()[0].child_count, Some(1));
        let mut s = String::new();
        fs.open_read(&format!("{dir}/a|b.txt")).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello root");
        fs.rename(&format!("{dir}/a|b.txt"), &format!("{dir}/c.txt")).unwrap();
        let t = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs.set_mtime(&format!("{dir}/c.txt"), t).unwrap();
        assert_eq!(fs.stat(&format!("{dir}/c.txt")).unwrap().mtime, Some(t));
        assert_eq!(fs.list(root).unwrap()[0].kind, EntryKind::Dir);
        assert_eq!(fs.list(&format!("{root}/missing")).unwrap_err().kind(), io::ErrorKind::NotFound);
        fs.remove_file(&format!("{dir}/c.txt")).unwrap();
        fs.remove_dir(&dir).unwrap();
        assert!(fs.space(root).is_some());
    }
}
