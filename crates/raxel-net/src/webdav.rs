// SPDX-License-Identifier: GPL-3.0-or-later

//! WebDAV client (Nextcloud, ownCloud, NAS boxes, Yandex.Disk WebDAV, …).

use std::io::{self, Read};
use std::time::{Duration, SystemTime};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use quick_xml::events::Event;
use raxel_vfs::{Entry, EntryKind, FsId, Reader, Vfs, Writer};
use ureq::Agent;
use ureq::http::{Request, StatusCode};

use crate::{Kind, PipeWriter, Remote, io_err};

/// Characters escaped in path segments.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

const PROPFIND: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;

pub struct WebDavFs {
    id: FsId,
    agent: Agent,
    /// `https://host:port/base` without a trailing slash.
    base: String,
    /// Path part of `base`, used to strip hrefs.
    base_path: String,
    auth: Option<String>,
}

fn status_err(code: StatusCode) -> io::Error {
    let kind = match code.as_u16() {
        401 | 403 => io::ErrorKind::PermissionDenied,
        404 => io::ErrorKind::NotFound,
        405 | 409 | 412 => io::ErrorKind::AlreadyExists,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("HTTP {code}"))
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl WebDavFs {
    pub fn connect(remote: Remote) -> io::Result<Self> {
        let scheme = if remote.kind == Kind::WebDavs { "https" } else { "http" };
        let default = remote.kind.default_port();
        let port = if remote.port == default { String::new() } else { format!(":{}", remote.port) };
        let base_path = {
            let p = remote.path.trim().trim_matches('/');
            if p.is_empty() { String::new() } else { format!("/{p}") }
        };
        let base = format!("{scheme}://{}{port}{}", remote.host, encode_path(&base_path));
        let tls = ureq::tls::TlsConfig::builder().disable_verification(remote.insecure).build();
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .timeout_global(Some(Duration::from_secs(60)))
            .tls_config(tls)
            .build();
        let auth = (!remote.user.is_empty())
            .then(|| format!("Basic {}", base64(format!("{}:{}", remote.user, remote.password).as_bytes())));
        let fs = Self { id: remote.fs_id().into(), agent: Agent::new_with_config(config), base, base_path, auth };
        // Validate the connection and credentials.
        fs.propfind("/", 0)?;
        Ok(fs)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, encode_path(path))
    }

    fn request(&self, method: &str, path: &str) -> ureq::http::request::Builder {
        let mut b = Request::builder().method(method).uri(self.url(path));
        if let Some(a) = &self.auth {
            b = b.header("Authorization", a);
        }
        b
    }

    fn send(&self, req: Request<impl ureq::AsSendBody>) -> io::Result<ureq::http::Response<ureq::Body>> {
        let resp = self.agent.run(req).map_err(io_err)?;
        if resp.status().is_success() || resp.status().as_u16() == 207 {
            Ok(resp)
        } else {
            Err(status_err(resp.status()))
        }
    }

    fn propfind(&self, path: &str, depth: u8) -> io::Result<Vec<(String, Entry)>> {
        let req = self
            .request("PROPFIND", path)
            .header("Depth", depth.to_string())
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND)
            .map_err(io_err)?;
        let mut resp = self.send(req)?;
        let mut xml = String::new();
        resp.body_mut().as_reader().read_to_string(&mut xml)?;
        parse_multistatus(&xml, &self.base_path)
    }
}

fn encode_path(path: &str) -> String {
    path.split('/').map(|s| utf8_percent_encode(s, SEGMENT).to_string()).collect::<Vec<_>>().join("/")
}

/// Parses a PROPFIND multistatus body into (path relative to base, entry).
fn parse_multistatus(xml: &str, base_path: &str) -> io::Result<Vec<(String, Entry)>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut out = Vec::new();
    let mut val = String::new();
    let (mut href, mut size, mut mtime, mut is_dir) = (String::new(), 0u64, None, false);
    loop {
        match reader.read_event().map_err(io_err)? {
            Event::Start(e) => {
                val.clear();
                match e.local_name().as_ref() {
                    "response" => (href, size, mtime, is_dir) = (String::new(), 0, None, false),
                    "collection" => is_dir = true,
                    _ => {}
                }
            }
            Event::Empty(e) => {
                if e.local_name().as_ref() == "collection" {
                    is_dir = true;
                }
            }
            Event::Text(t) => val.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => val.push_str(match r.xml10_content().as_ref() {
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "quot" => "\"",
                "apos" => "'",
                _ => "",
            }),
            Event::End(e) => {
                match e.local_name().as_ref() {
                    "href" => href = std::mem::take(&mut val),
                    "getcontentlength" => size = val.trim().parse().unwrap_or(0),
                    "getlastmodified" => mtime = chrono::DateTime::parse_from_rfc2822(val.trim()).ok().map(SystemTime::from),
                    "response" => {
                        // href may be absolute (http://host/x) or a path; decode and strip the base.
                        let mut path = href.clone();
                        if let Some(i) = path.find("://") {
                            path = path[i + 3..].find('/').map(|j| path[i + 3 + j..].to_owned()).unwrap_or_else(|| "/".into());
                        }
                        let path = percent_decode_str(&path).decode_utf8_lossy().into_owned();
                        let rel = path.strip_prefix(base_path).unwrap_or(&path);
                        let rel = format!("/{}", rel.trim_matches('/'));
                        let name = raxel_vfs::file_name(&rel).to_owned();
                        out.push((
                            rel.clone(),
                            Entry {
                                hidden: name.starts_with('.'),
                                name,
                                kind: if is_dir { EntryKind::Dir } else { EntryKind::File },
                                size,
                                mtime,
                                symlink: false,
                                child_count: None,
                            },
                        ));
                    }
                    _ => {}
                }
                val.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

impl Vfs for WebDavFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let me = format!("/{}", path.trim_matches('/'));
        Ok(self.propfind(path, 1)?.into_iter().filter(|(p, _)| *p != me).map(|(_, e)| e).collect())
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        let mut v = self.propfind(path, 0)?;
        let mut e = v.pop().map(|(_, e)| e).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if path == "/" {
            e.name = "/".into();
        }
        Ok(e)
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let req = self.request("GET", path).body(()).map_err(io_err)?;
        let resp = self.send(req)?;
        Ok(Box::new(resp.into_body().into_reader()))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let agent = self.agent.clone();
        let builder = self.request("PUT", path);
        Ok(Box::new(PipeWriter::spawn(move |mut pipe| {
            let req = builder.body(ureq::SendBody::from_reader(&mut pipe)).map_err(io_err)?;
            let resp = agent.run(req).map_err(io_err)?;
            if resp.status().is_success() { Ok(()) } else { Err(status_err(resp.status())) }
        })))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        self.send(self.request("MKCOL", path).body(()).map_err(io_err)?).map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let req = self
            .request("MOVE", from)
            .header("Destination", self.url(to))
            .header("Overwrite", "F")
            .body(())
            .map_err(io_err)?;
        self.send(req).map(drop)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.send(self.request("DELETE", path).body(()).map_err(io_err)?).map(drop)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_propfind() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
 <d:response><d:href>/dav/files/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
 <d:response><d:href>/dav/files/%D0%A4%D0%BE%D1%82%D0%BE%20new/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getlastmodified>Mon, 05 Oct 2026 10:00:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>
 <d:response><d:href>http://h/dav/files/a.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength></d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let v = parse_multistatus(xml, "/dav/files").unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].0, "/");
        assert_eq!(v[1].1.name, "Фото new");
        assert!(v[1].1.is_dir());
        assert!(v[1].1.mtime.is_some());
        assert_eq!(v[2].1.size, 42);
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
    }
}
