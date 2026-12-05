// SPDX-License-Identifier: GPL-3.0-or-later

//! Google Drive API v3. Drive is id-based; paths are resolved segment by
//! segment and cached. Deleting moves items to the Drive trash.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use raxel_vfs::{Entry, FsId, Reader, Space, Vfs, Writer};
use serde_json::{Value, json};
use ureq::http::Request;

use super::{Api, Spool, body_reader, enc, file_entry, rfc3339};
use crate::io_err;

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
const FOLDER: &str = "application/vnd.google-apps.folder";
const FIELDS: &str = "nextPageToken,files(id,name,mimeType,size,modifiedTime)";

pub struct DriveFs {
    id: FsId,
    api: Arc<Api>,
    /// path → (file id, is folder)
    ids: Mutex<HashMap<String, (String, bool)>>,
}

pub(super) fn account_name(api: &Api) -> io::Result<String> {
    let v = api.json(|| Request::get(format!("{API}/about?fields=user(emailAddress,displayName)")).body(String::new()).map_err(io_err))?;
    Ok(v["user"]["emailAddress"].as_str().unwrap_or("Google Drive").to_owned())
}

/// Escapes a value inside a Drive query string literal.
fn q_lit(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn json_post(url: String, body: String, method: &str) -> io::Result<Request<String>> {
    Request::builder()
        .method(method)
        .uri(url)
        .header("Content-Type", "application/json; charset=UTF-8")
        .body(body)
        .map_err(io_err)
}

impl DriveFs {
    pub fn new(id: String, api: Arc<Api>) -> Self {
        let mut ids = HashMap::new();
        ids.insert("/".to_owned(), ("root".to_owned(), true));
        Self { id: id.into(), api, ids: Mutex::new(ids) }
    }

    fn children(&self, parent_id: &str, name: Option<&str>) -> io::Result<Vec<Value>> {
        let mut q = format!("'{}' in parents and trashed = false", q_lit(parent_id));
        if let Some(n) = name {
            q.push_str(&format!(" and name = '{}'", q_lit(n)));
        }
        let mut out = Vec::new();
        let mut page = String::new();
        loop {
            let url = format!(
                "{API}/files?q={}&fields={}&pageSize=1000&supportsAllDrives=true&includeItemsFromAllDrives=true{}",
                enc(&q),
                enc(FIELDS),
                if page.is_empty() { String::new() } else { format!("&pageToken={}", enc(&page)) }
            );
            let v = self.api.json(|| Request::get(url.clone()).body(String::new()).map_err(io_err))?;
            out.extend(v["files"].as_array().cloned().unwrap_or_default());
            match v["nextPageToken"].as_str() {
                Some(t) => page = t.to_owned(),
                None => break,
            }
        }
        Ok(out)
    }

    /// Resolves a path to (id, is folder).
    fn resolve(&self, path: &str) -> io::Result<(String, bool)> {
        let path = if path.is_empty() { "/" } else { path };
        if let Some(r) = self.ids.lock().unwrap().get(path) {
            return Ok(r.clone());
        }
        let parent = raxel_vfs::parent(path).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let (pid, _) = self.resolve(parent)?;
        let name = raxel_vfs::file_name(path);
        let found = self.children(&pid, Some(name))?;
        let f = found.first().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))?;
        let r = (f["id"].as_str().unwrap_or_default().to_owned(), f["mimeType"] == FOLDER);
        self.ids.lock().unwrap().insert(path.to_owned(), r.clone());
        Ok(r)
    }

    fn forget(&self, path: &str) {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.ids.lock().unwrap().retain(|k, _| k != path && !k.starts_with(&prefix));
    }

    fn to_entry(v: &Value) -> Option<Entry> {
        let name = v["name"].as_str()?;
        let size = v["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
        Some(file_entry(name, v["mimeType"] == FOLDER, size, v["modifiedTime"].as_str().and_then(rfc3339)))
    }
}

impl Vfs for DriveFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let (id, _) = self.resolve(path)?;
        let files = self.children(&id, None)?;
        let mut ids = self.ids.lock().unwrap();
        Ok(files
            .iter()
            .filter_map(|f| {
                let e = Self::to_entry(f)?;
                ids.insert(raxel_vfs::join(path, &e.name), (f["id"].as_str()?.to_owned(), e.is_dir()));
                Some(e)
            })
            .collect())
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(file_entry("/", true, 0, None));
        }
        let (id, _) = self.resolve(path)?;
        let url = format!("{API}/files/{id}?fields=id,name,mimeType,size,modifiedTime&supportsAllDrives=true");
        let v = self.api.json(|| Request::get(url.clone()).body(String::new()).map_err(io_err))?;
        Self::to_entry(&v).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let (id, dir) = self.resolve(path)?;
        if dir {
            return Err(io::Error::new(io::ErrorKind::IsADirectory, "is a folder"));
        }
        let url = format!("{API}/files/{id}?alt=media&supportsAllDrives=true");
        let resp = self.api.send(|| Request::get(url.clone()).body(()).map_err(io_err))?;
        Ok(body_reader(resp))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let parent = raxel_vfs::parent(path).unwrap_or("/").to_owned();
        let (pid, _) = self.resolve(&parent)?;
        let name = raxel_vfs::file_name(path).to_owned();
        let existing = self.resolve(path).ok().map(|r| r.0);
        self.forget(path);
        let api = self.api.clone();
        Ok(Box::new(Spool::new(move |file, size| {
            // Resumable upload: create (or update) the session, then send the bytes.
            let (url, method, meta) = match &existing {
                Some(id) => (format!("{UPLOAD}/files/{id}?uploadType=resumable&supportsAllDrives=true"), "PATCH", json!({})),
                None => (format!("{UPLOAD}/files?uploadType=resumable&supportsAllDrives=true"), "POST", json!({ "name": name, "parents": [pid] })),
            };
            let resp = api.send(|| {
                let mut r = json_post(url.clone(), meta.to_string(), method)?;
                r.headers_mut().insert("X-Upload-Content-Length", size.to_string().parse().map_err(io_err)?);
                Ok(r)
            })?;
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| io_err("no upload location"))?
                .to_owned();
            api.send(|| {
                let mut f = file.try_clone()?;
                io::Seek::seek(&mut f, io::SeekFrom::Start(0))?;
                Request::put(location.clone())
                    .header("Content-Length", size.to_string())
                    .body(ureq::SendBody::from_owned_reader(f))
                    .map_err(io_err)
            })?;
            Ok(())
        })?))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        let (pid, _) = self.resolve(raxel_vfs::parent(path).unwrap_or("/"))?;
        let body = json!({ "name": raxel_vfs::file_name(path), "mimeType": FOLDER, "parents": [pid] }).to_string();
        let v = self.api.json(|| json_post(format!("{API}/files?supportsAllDrives=true&fields=id"), body.clone(), "POST"))?;
        if let Some(id) = v["id"].as_str() {
            self.ids.lock().unwrap().insert(path.to_owned(), (id.to_owned(), true));
        }
        Ok(())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (id, _) = self.resolve(from)?;
        let old_parent = raxel_vfs::parent(from).unwrap_or("/");
        let new_parent = raxel_vfs::parent(to).unwrap_or("/");
        let mut url = format!("{API}/files/{id}?supportsAllDrives=true");
        if old_parent != new_parent {
            let (op, _) = self.resolve(old_parent)?;
            let (np, _) = self.resolve(new_parent)?;
            url.push_str(&format!("&addParents={np}&removeParents={op}"));
        }
        let body = json!({ "name": raxel_vfs::file_name(to) }).to_string();
        self.api.json(|| json_post(url.clone(), body.clone(), "PATCH"))?;
        self.forget(from);
        Ok(())
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let (id, _) = self.resolve(path)?;
        let body = json!({ "trashed": true }).to_string();
        self.api.json(|| json_post(format!("{API}/files/{id}?supportsAllDrives=true"), body.clone(), "PATCH"))?;
        self.forget(path);
        Ok(())
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.remove_file(path)
    }

    fn space(&self, _path: &str) -> Option<Space> {
        let v = self.api.json(|| Request::get(format!("{API}/about?fields=storageQuota")).body(String::new()).map_err(io_err)).ok()?;
        let q = &v["storageQuota"];
        let total: u64 = q["limit"].as_str()?.parse().ok()?;
        let used: u64 = q["usage"].as_str()?.parse().ok()?;
        Some(Space { total, free: total.saturating_sub(used) })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_literal() {
        assert_eq!(super::q_lit("it's"), "it\\'s");
    }
}
