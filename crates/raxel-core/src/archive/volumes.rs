// SPDX-License-Identifier: GPL-3.0-or-later

//! Multi-part archives: locating the volumes and reading them as one stream.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Splits `name.ext` into lowercase stem and the numeric volume suffix, if any.
fn numbered(name: &str) -> Option<(&str, u32, usize)> {
    let (stem, ext) = name.rsplit_once('.')?;
    if ext.len() >= 3 && ext.bytes().all(|b| b.is_ascii_digit()) {
        return Some((stem, ext.parse().ok()?, ext.len()));
    }
    None
}

fn sibling(path: &Path, name: &str) -> PathBuf {
    path.with_file_name(name)
}

/// All volumes of the archive at `path`, in order. Single files return themselves.
///
/// Supported layouts:
/// - byte splits: `x.zip.001`, `x.zip.002`, … (also `x.7z.001`, `x.tar.001`)
/// - spanned zip: `x.z01`, `x.z02`, …, `x.zip`
pub fn parts(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some((stem, _, width)) = numbered(&name) {
        let mut v = Vec::new();
        for i in 1.. {
            let p = sibling(path, &format!("{stem}.{i:0width$}"));
            if !p.exists() {
                break;
            }
            v.push(p);
        }
        if !v.is_empty() {
            return v;
        }
    }
    let lower = name.to_ascii_lowercase();
    let zip_stem = if lower.ends_with(".zip") {
        Some(&name[..name.len() - 4])
    } else if lower.len() > 4 && lower[lower.len() - 4..].starts_with(".z") && lower[lower.len() - 2..].bytes().all(|b| b.is_ascii_digit()) {
        Some(&name[..name.len() - 4])
    } else {
        None
    };
    if let Some(stem) = zip_stem {
        let mut v = Vec::new();
        for i in 1..100 {
            let p = sibling(path, &format!("{stem}.z{i:02}"));
            if !p.exists() {
                break;
            }
            v.push(p);
        }
        if !v.is_empty() {
            v.push(sibling(path, &format!("{stem}.zip")));
            return v;
        }
    }
    vec![path.to_path_buf()]
}

/// Name of the archive without a volume suffix: `x.zip.001` → `x.zip`, `x.z03` → `x.zip`.
pub fn logical_name(name: &str) -> String {
    if let Some((stem, _, _)) = numbered(name) {
        return stem.to_owned();
    }
    let lower = name.to_ascii_lowercase();
    if lower.len() > 4 && lower[lower.len() - 4..].starts_with(".z") && lower[lower.len() - 2..].bytes().all(|b| b.is_ascii_digit()) {
        return format!("{}.zip", &name[..name.len() - 4]);
    }
    name.to_owned()
}

/// First volume of a RAR set (`x.part3.rar` → `x.part1.rar`, `x.r05` → `x.rar`).
pub fn rar_first_volume(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    if let Some(i) = lower.rfind(".part") {
        if lower.ends_with(".rar") {
            let digits = &name[i + 5..name.len() - 4];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let first = format!("{}.part{:0w$}.rar", &name[..i], 1, w = digits.len());
                let p = sibling(path, &first);
                if p.exists() {
                    return p;
                }
            }
        }
    }
    if lower.len() > 4 && lower[lower.len() - 4..].starts_with(".r") && lower[lower.len() - 2..].bytes().all(|b| b.is_ascii_digit()) {
        let p = sibling(path, &format!("{}.rar", &name[..name.len() - 4]));
        if p.exists() {
            return p;
        }
    }
    path.to_path_buf()
}

/// Concatenation of several files exposed as one `Read + Seek` stream.
pub struct MultiFile {
    parts: Vec<(File, u64)>,
    /// Absolute start offset of each part.
    starts: Vec<u64>,
    len: u64,
    pos: u64,
}

impl MultiFile {
    pub fn open(paths: &[PathBuf]) -> io::Result<Self> {
        let mut parts = Vec::new();
        let mut starts = Vec::new();
        let mut len = 0;
        for p in paths {
            let f = File::open(p)?;
            let n = f.metadata()?.len();
            starts.push(len);
            len += n;
            parts.push((f, n));
        }
        Ok(Self { parts, starts, len, pos: 0 })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Read for MultiFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let i = match self.starts.binary_search(&self.pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        // Skip empty parts.
        let mut i = i;
        while i < self.parts.len() && self.parts[i].1 == 0 {
            i += 1;
        }
        let (f, n) = &mut self.parts[i];
        let off = self.pos - self.starts[i];
        f.seek(SeekFrom::Start(off))?;
        let want = buf.len().min((*n - off) as usize);
        let got = f.read(&mut buf[..want])?;
        self.pos += got as u64;
        Ok(got)
    }
}

impl Seek for MultiFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn layouts() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        for n in ["a.zip.001", "a.zip.002", "a.zip.003", "b.z01", "b.z02", "b.zip", "c.part1.rar", "c.part2.rar"] {
            fs::write(d.join(n), n.as_bytes()).unwrap();
        }
        assert_eq!(parts(&d.join("a.zip.002")).len(), 3);
        assert_eq!(logical_name("a.zip.002"), "a.zip");
        let b = parts(&d.join("b.z02"));
        assert_eq!(b.len(), 3);
        assert!(b[2].ends_with("b.zip"));
        assert_eq!(logical_name("b.z02"), "b.zip");
        assert!(rar_first_volume(&d.join("c.part2.rar")).ends_with("c.part1.rar"));

        let mut m = MultiFile::open(&parts(&d.join("a.zip.001"))).unwrap();
        let mut s = String::new();
        m.read_to_string(&mut s).unwrap();
        assert_eq!(s, "a.zip.001a.zip.002a.zip.003");
        m.seek(SeekFrom::Start(10)).unwrap();
        let mut buf = [0u8; 8];
        m.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b".zip.002");
    }
}
