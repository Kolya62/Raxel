// SPDX-License-Identifier: GPL-3.0-or-later

//! Dropbox API v2.

use std::io::{self, Read};
use std::sync::Arc;

use raxel_vfs::{Entry, FsId, Reader, Space, Vfs, Writer};
use serde_json::{Value, json};
use ureq::http::Request;

use super::{Api, Spool, body_reader, file_entry, rfc3339};
use crate::io_err;

const API: &str = "https://api.dropboxapi.com/2";
const CONTENT: &str = "https://content.dropboxapi.com/2";
/// Single-request upload limit; larger files use an upload session.
const SINGLE: u64 = 140 * 1024 * 1024;
const CHUNK: u64 = 64 * 1024 * 1024;

pub struct DropboxFs {
    id: FsId,
    api: Arc<Api>,
}

/// Dropbox uses "" for the root and "/a/b" elsewhere.
fn dp(path: &str) -> String {
    if path == "/" { String::new() } else { path.to_owned() }
}

/// Header-safe JSON (non-ASCII escaped as \uXXXX, as Dropbox requires).
fn arg(v: &Value) -> String {
    let s = v.to_string();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

fn entry(v: &Value) -> Option<Entry> {
    let name = v["name"].as_str()?;
    let dir = v[".tag"] == "folder";
    Some(file_entry(name, dir, v["size"].as_u64().unwrap_or(0), v["server_modified"].as_str().and_then(rfc3339)))
}

pub(super) fn account_name(api: &Api) -> io::Result<String> {
    let v = api.json(|| Request::post(format!("{API}/users/get_current_account")).body("null".into()).map_err(io_err).map(json_ct))?;
    Ok(v["email"].as_str().or(v["name"]["display_name"].as_str()).unwrap_or("Dropbox").to_owned())
}

fn json_ct(mut r: Request<String>) -> Request<String> {
    r.headers_mut().insert("Content-Type", "application/json".parse().unwrap());
    r
}

impl DropboxFs {
    pub fn new(id: String, api: Arc<Api>) -> Self {
        Self { id: id.into(), api }
    }

    fn rpc(&self, endpoint: &str, body: Value) -> io::Result<Value> {
        let b = body.to_string();
        self.api.json(|| Request::post(format!("{API}/{endpoint}")).body(b.clone()).map_err(io_err).map(json_ct))
    }
}

impl Vfs for DropboxFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        let mut v = self.rpc("files/list_folder", json!({ "path": dp(path), "limit": 2000 }))?;
        loop {
            out.extend(v["entries"].as_array().into_iter().flatten().filter_map(entry));
            if v["has_more"].as_bool() != Some(true) {
                break;
            }
            let cursor = v["cursor"].as_str().unwrap_or_default().to_owned();
            v = self.rpc("files/list_folder/continue", json!({ "cursor": cursor }))?;
        }
        Ok(out)
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(file_entry("/", true, 0, None));
        }
        let v = self.rpc("files/get_metadata", json!({ "path": path })).map_err(not_found)?;
        entry(&v).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let a = arg(&json!({ "path": path }));
        let resp = self.api.send(|| Request::post(format!("{CONTENT}/files/download")).header("Dropbox-API-Arg", &a).body(()).map_err(io_err))?;
        Ok(body_reader(resp))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let api = self.api.clone();
        let path = path.to_owned();
        Ok(Box::new(Spool::new(move |mut file, size| {
            if size <= SINGLE {
                let a = arg(&json!({ "path": path, "mode": "overwrite", "mute": true }));
                api.send(|| {
                    let mut f = file.try_clone()?;
                    io::Seek::seek(&mut f, io::SeekFrom::Start(0))?;
                    Request::post(format!("{CONTENT}/files/upload"))
                        .header("Dropbox-API-Arg", &a)
                        .header("Content-Type", "application/octet-stream")
                        .header("Content-Length", size.to_string())
                        .body(ureq::SendBody::from_owned_reader(f))
                        .map_err(io_err)
                })?;
                return Ok(());
            }
            // Large files: start a session with the first chunk, append the rest, then commit.
            let mut buf = vec![0u8; CHUNK as usize];
            let post = |url: String, a: String, body: Vec<u8>| {
                api.send(|| {
                    Request::post(url.clone())
                        .header("Dropbox-API-Arg", &a)
                        .header("Content-Type", "application/octet-stream")
                        .body(body.clone())
                        .map_err(io_err)
                })
            };
            let n = read_full(&mut file, &mut buf)?;
            let mut resp = post(format!("{CONTENT}/files/upload_session/start"), "{\"close\":false}".into(), buf[..n].to_vec())?;
            let v: Value = serde_json::from_str(&resp.body_mut().read_to_string().map_err(io_err)?).map_err(io_err)?;
            let session = v["session_id"].as_str().ok_or_else(|| io_err("no upload session"))?.to_owned();
            let mut offset = n as u64;
            while offset < size {
                let n = read_full(&mut file, &mut buf)?;
                if n == 0 {
                    break;
                }
                let a = arg(&json!({ "cursor": { "session_id": session, "offset": offset } }));
                post(format!("{CONTENT}/files/upload_session/append_v2"), a, buf[..n].to_vec())?;
                offset += n as u64;
            }
            let a = arg(&json!({ "cursor": { "session_id": session, "offset": offset }, "commit": { "path": path, "mode": "overwrite", "mute": true } }));
            post(format!("{CONTENT}/files/upload_session/finish"), a, Vec::new()).map(drop)
        })?))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        self.rpc("files/create_folder_v2", json!({ "path": path })).map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.rpc("files/move_v2", json!({ "from_path": from, "to_path": to })).map(drop)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.rpc("files/delete_v2", json!({ "path": path })).map(drop)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.remove_file(path)
    }

    fn space(&self, _path: &str) -> Option<Space> {
        let v = self.rpc("users/get_space_usage", Value::Null).ok()?;
        let total = v["allocation"]["allocated"].as_u64()?;
        let used = v["used"].as_u64()?;
        Some(Space { total, free: total.saturating_sub(used) })
    }
}

fn not_found(e: io::Error) -> io::Error {
    if e.to_string().contains("not_found") { io::Error::new(io::ErrorKind::NotFound, e.to_string()) } else { e }
}

pub(super) fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = r.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_arg_escapes_non_ascii() {
        assert_eq!(arg(&json!({"path": "/Фото"})), "{\"path\":\"/\\u0424\\u043e\\u0442\\u043e\"}");
        assert_eq!(dp("/"), "");
    }
}
