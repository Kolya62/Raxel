// SPDX-License-Identifier: GPL-3.0-or-later

//! Box Content API (id-based; root folder id is "0"). Deleting moves to trash.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use raxel_vfs::{Entry, FsId, Reader, Space, Vfs, Writer};
use serde_json::{Value, json};
use ureq::http::Request;

use super::{Api, Spool, body_reader, file_entry, rfc3339};
use crate::io_err;

const API: &str = "https://api.box.com/2.0";
const UPLOAD: &str = "https://upload.box.com/api/2.0";

pub struct BoxFs {
    id: FsId,
    api: Arc<Api>,
    /// path → (id, is folder)
    ids: Mutex<HashMap<String, (String, bool)>>,
}

pub(super) fn account_name(api: &Api) -> io::Result<String> {
    let v = api.json(|| Request::get(format!("{API}/users/me")).body(String::new()).map_err(io_err))?;
    Ok(v["login"].as_str().unwrap_or("Box").to_owned())
}

fn json_req(method: &str, url: String, body: String) -> io::Result<Request<String>> {
    Request::builder().method(method).uri(url).header("Content-Type", "application/json").body(body).map_err(io_err)
}

impl BoxFs {
    pub fn new(id: String, api: Arc<Api>) -> Self {
        let mut ids = HashMap::new();
        ids.insert("/".to_owned(), ("0".to_owned(), true));
        Self { id: id.into(), api, ids: Mutex::new(ids) }
    }

    fn items(&self, folder: &str) -> io::Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let url = format!("{API}/folders/{folder}/items?fields=id,type,name,size,modified_at&limit=1000&offset={offset}");
            let v = self.api.json(|| Request::get(url.clone()).body(String::new()).map_err(io_err))?;
            let entries = v["entries"].as_array().cloned().unwrap_or_default();
            let n = entries.len();
            out.extend(entries);
            offset += n;
            if n == 0 || offset as u64 >= v["total_count"].as_u64().unwrap_or(0) {
                break;
            }
        }
        Ok(out)
    }

    fn resolve(&self, path: &str) -> io::Result<(String, bool)> {
        if let Some(r) = self.ids.lock().unwrap().get(path) {
            return Ok(r.clone());
        }
        let parent = raxel_vfs::parent(path).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.list(parent)?;
        self.ids.lock().unwrap().get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))
    }

    fn forget(&self, path: &str) {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.ids.lock().unwrap().retain(|k, _| k != path && !k.starts_with(&prefix));
    }

    fn kind(dir: bool) -> &'static str {
        if dir { "folders" } else { "files" }
    }
}

impl Vfs for BoxFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let (id, _) = if path == "/" { ("0".to_owned(), true) } else { self.resolve(path)? };
        let items = self.items(&id)?;
        let mut ids = self.ids.lock().unwrap();
        Ok(items
            .iter()
            .filter_map(|v| {
                let name = v["name"].as_str()?;
                let dir = v["type"] == "folder";
                ids.insert(raxel_vfs::join(path, name), (v["id"].as_str()?.to_owned(), dir));
                Some(file_entry(name, dir, v["size"].as_u64().unwrap_or(0), v["modified_at"].as_str().and_then(rfc3339)))
            })
            .collect())
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(file_entry("/", true, 0, None));
        }
        let parent = raxel_vfs::parent(path).unwrap_or("/");
        self.list(parent)?
            .into_iter()
            .find(|e| e.name == raxel_vfs::file_name(path))
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let (id, _) = self.resolve(path)?;
        let url = format!("{API}/files/{id}/content");
        let resp = self.api.send(|| Request::get(url.clone()).body(()).map_err(io_err))?;
        Ok(body_reader(resp))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let (pid, _) = self.resolve(raxel_vfs::parent(path).unwrap_or("/"))?;
        let name = raxel_vfs::file_name(path).to_owned();
        let existing = self.resolve(path).ok().map(|r| r.0);
        self.forget(path);
        let api = self.api.clone();
        Ok(Box::new(Spool::new(move |file, size| {
            // multipart/form-data: attributes JSON, then the file.
            let boundary = format!("raxel{}", super::b64url(&size.to_le_bytes()));
            let attrs = match &existing {
                Some(_) => json!({ "name": name }),
                None => json!({ "name": name, "parent": { "id": pid } }),
            };
            let head = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"attributes\"\r\n\r\n{attrs}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"file\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            );
            let tail = format!("\r\n--{boundary}--\r\n");
            let total = head.len() as u64 + size + tail.len() as u64;
            let url = match &existing {
                Some(id) => format!("{UPLOAD}/files/{id}/content"),
                None => format!("{UPLOAD}/files/content"),
            };
            api.send(|| {
                let mut f = file.try_clone()?;
                io::Seek::seek(&mut f, io::SeekFrom::Start(0))?;
                let body = io::Cursor::new(head.clone().into_bytes()).chain(f).chain(io::Cursor::new(tail.clone().into_bytes()));
                Request::post(url.clone())
                    .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
                    .header("Content-Length", total.to_string())
                    .body(ureq::SendBody::from_owned_reader(body))
                    .map_err(io_err)
            })?;
            Ok(())
        })?))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        let (pid, _) = self.resolve(raxel_vfs::parent(path).unwrap_or("/"))?;
        let body = json!({ "name": raxel_vfs::file_name(path), "parent": { "id": pid } }).to_string();
        let v = self.api.json(|| json_req("POST", format!("{API}/folders"), body.clone()))?;
        if let Some(id) = v["id"].as_str() {
            self.ids.lock().unwrap().insert(path.to_owned(), (id.to_owned(), true));
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (id, dir) = self.resolve(from)?;
        let (np, _) = self.resolve(raxel_vfs::parent(to).unwrap_or("/"))?;
        let body = json!({ "name": raxel_vfs::file_name(to), "parent": { "id": np } }).to_string();
        self.api.json(|| json_req("PUT", format!("{API}/{}/{id}", Self::kind(dir)), body.clone()))?;
        self.forget(from);
        Ok(())
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let (id, dir) = self.resolve(path)?;
        let url = format!("{API}/{}/{id}{}", Self::kind(dir), if dir { "?recursive=true" } else { "" });
        self.api.send(|| Request::delete(url.clone()).body(()).map_err(io_err))?;
        self.forget(path);
        Ok(())
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.remove_file(path)
    }

    fn space(&self, _path: &str) -> Option<Space> {
        let v = self.api.json(|| Request::get(format!("{API}/users/me?fields=space_amount,space_used")).body(String::new()).map_err(io_err)).ok()?;
        let total = v["space_amount"].as_u64()?;
        let used = v["space_used"].as_u64()?;
        Some(Space { total, free: total.saturating_sub(used) })
    }
}
