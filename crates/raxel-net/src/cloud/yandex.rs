// SPDX-License-Identifier: GPL-3.0-or-later

//! Yandex.Disk REST API. Downloads and uploads go through one-time links;
//! deleting moves items to the Yandex.Disk trash.

use std::io;
use std::sync::Arc;

use raxel_vfs::{Entry, FsId, Reader, Space, Vfs, Writer};
use serde_json::Value;
use ureq::http::Request;

use super::{Api, Spool, agent, body_reader, enc, file_entry, rfc3339};
use crate::io_err;

const API: &str = "https://cloud-api.yandex.net/v1/disk";

pub struct YandexFs {
    id: FsId,
    api: Arc<Api>,
}

fn yp(path: &str) -> String {
    enc(&format!("disk:{}", if path.is_empty() { "/" } else { path }))
}

fn entry(v: &Value) -> Option<Entry> {
    let name = v["name"].as_str()?;
    Some(file_entry(name, v["type"] == "dir", v["size"].as_u64().unwrap_or(0), v["modified"].as_str().and_then(rfc3339)))
}

pub(super) fn account_name(api: &Api) -> io::Result<String> {
    let v = api.json(|| Request::get(format!("{API}/")).body(String::new()).map_err(io_err))?;
    Ok(v["user"]["login"].as_str().or(v["user"]["display_name"].as_str()).unwrap_or("Яндекс.Диск").to_owned())
}

impl YandexFs {
    pub fn new(id: String, api: Arc<Api>) -> Self {
        Self { id: id.into(), api }
    }

    fn call(&self, method: &str, url: String) -> io::Result<Value> {
        self.api.json(|| Request::builder().method(method).uri(url.clone()).body(String::new()).map_err(io_err))
    }

    /// Waits for an asynchronous operation (moves/deletes of folders).
    fn wait(&self, v: &Value) -> io::Result<()> {
        let Some(href) = v["href"].as_str().filter(|h| h.contains("/operations/")) else { return Ok(()) };
        for _ in 0..600 {
            let st = self.call("GET", href.to_owned())?;
            match st["status"].as_str() {
                Some("success") => return Ok(()),
                Some("failed") => return Err(io_err("operation failed")),
                _ => std::thread::sleep(std::time::Duration::from_millis(500)),
            }
        }
        Err(io_err("operation timed out"))
    }
}

impl Vfs for YandexFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let v = self.call("GET", format!("{API}/resources?path={}&limit=1000&offset={offset}", yp(path)))?;
            let items = v["_embedded"]["items"].as_array().cloned().unwrap_or_default();
            let n = items.len();
            out.extend(items.iter().filter_map(entry));
            let total = v["_embedded"]["total"].as_u64().unwrap_or(0) as usize;
            offset += n;
            if n == 0 || offset >= total {
                break;
            }
        }
        Ok(out)
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(file_entry("/", true, 0, None));
        }
        entry(&self.call("GET", format!("{API}/resources?path={}&limit=0", yp(path)))?).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let v = self.call("GET", format!("{API}/resources/download?path={}", yp(path)))?;
        let href = v["href"].as_str().ok_or_else(|| io_err("no download link"))?;
        let resp = agent().run(Request::get(href).body(()).map_err(io_err)?).map_err(io_err)?;
        if !resp.status().is_success() {
            return Err(io_err(format!("download failed: HTTP {}", resp.status())));
        }
        Ok(body_reader(resp))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let api = self.api.clone();
        let path = path.to_owned();
        Ok(Box::new(Spool::new(move |file, size| {
            let url = format!("{API}/resources/upload?path={}&overwrite=true", yp(&path));
            let v = api.json(|| Request::get(url.clone()).body(String::new()).map_err(io_err))?;
            let href = v["href"].as_str().ok_or_else(|| io_err("no upload link"))?.to_owned();
            let req = Request::put(href)
                .header("Content-Length", size.to_string())
                .body(ureq::SendBody::from_owned_reader(file))
                .map_err(io_err)?;
            let resp = agent().run(req).map_err(io_err)?;
            if resp.status().is_success() { Ok(()) } else { Err(io_err(format!("upload failed: HTTP {}", resp.status()))) }
        })?))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        self.call("PUT", format!("{API}/resources?path={}", yp(path))).map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let v = self.call("POST", format!("{API}/resources/move?from={}&path={}&overwrite=false", yp(from), yp(to)))?;
        self.wait(&v)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let v = self.call("DELETE", format!("{API}/resources?path={}&permanently=false", yp(path)))?;
        self.wait(&v)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.remove_file(path)
    }

    fn space(&self, _path: &str) -> Option<Space> {
        let v = self.call("GET", format!("{API}/")).ok()?;
        let total = v["total_space"].as_u64()?;
        let used = v["used_space"].as_u64()?;
        Some(Space { total, free: total.saturating_sub(used) })
    }
}
