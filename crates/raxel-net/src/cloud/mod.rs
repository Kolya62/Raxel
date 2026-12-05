// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud storage: OAuth 2.0 (authorization code + PKCE) and the providers'
//! REST APIs exposed as file systems.
//!
//! Uploads are spooled to a temporary file first so every API gets an exact
//! `Content-Length`; downloads stream.

mod boxcom;
mod dropbox;
mod gdrive;
mod yandex;

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use raxel_vfs::{Entry, EntryKind, Vfs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::http::{Request, Response};

use crate::io_err;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    Dropbox,
    GoogleDrive,
    YandexDisk,
    Box,
}

impl Provider {
    pub const ALL: [Provider; 4] = [Provider::Dropbox, Provider::GoogleDrive, Provider::YandexDisk, Provider::Box];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Dropbox => "Dropbox",
            Provider::GoogleDrive => "Google Drive",
            Provider::YandexDisk => "Яндекс.Диск",
            Provider::Box => "Box",
        }
    }

    fn auth_url(self) -> &'static str {
        match self {
            Provider::Dropbox => "https://www.dropbox.com/oauth2/authorize",
            Provider::GoogleDrive => "https://accounts.google.com/o/oauth2/v2/auth",
            Provider::YandexDisk => "https://oauth.yandex.ru/authorize",
            Provider::Box => "https://account.box.com/api/oauth2/authorize",
        }
    }

    fn token_url(self) -> &'static str {
        match self {
            Provider::Dropbox => "https://api.dropboxapi.com/oauth2/token",
            Provider::GoogleDrive => "https://oauth2.googleapis.com/token",
            Provider::YandexDisk => "https://oauth.yandex.ru/token",
            Provider::Box => "https://api.box.com/oauth2/token",
        }
    }

    fn extra_auth_params(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Provider::Dropbox => &[("token_access_type", "offline")],
            Provider::GoogleDrive => &[
                ("scope", "https://www.googleapis.com/auth/drive"),
                ("access_type", "offline"),
                ("prompt", "consent"),
            ],
            Provider::YandexDisk => &[("force_confirm", "yes")],
            Provider::Box => &[],
        }
    }

    /// Box only works with a client secret; the others use PKCE alone.
    pub fn needs_secret(self) -> bool {
        self == Provider::Box
    }

    /// Client id / secret baked in at build time (`RAXEL_<NAME>_ID`, `RAXEL_<NAME>_SECRET`).
    pub fn builtin_keys(self) -> Option<ApiKeys> {
        let (id, secret) = match self {
            Provider::Dropbox => (option_env!("RAXEL_DROPBOX_ID"), option_env!("RAXEL_DROPBOX_SECRET")),
            Provider::GoogleDrive => (option_env!("RAXEL_GOOGLE_ID"), option_env!("RAXEL_GOOGLE_SECRET")),
            Provider::YandexDisk => (option_env!("RAXEL_YANDEX_ID"), option_env!("RAXEL_YANDEX_SECRET")),
            Provider::Box => (option_env!("RAXEL_BOX_ID"), option_env!("RAXEL_BOX_SECRET")),
        };
        id.filter(|s| !s.is_empty())
            .map(|id| ApiKeys { client_id: id.to_owned(), client_secret: secret.unwrap_or_default().to_owned() })
    }

    /// Redirect URI registered for mobile apps. Google requires its reverse-client-id scheme.
    pub fn mobile_redirect(self, client_id: &str) -> String {
        match self {
            Provider::GoogleDrive => format!("{}:/oauth2redirect", google_scheme(client_id)),
            _ => "app.raxel://oauth".into(),
        }
    }
}

/// `123-abc.apps.googleusercontent.com` → `com.googleusercontent.apps.123-abc`.
pub fn google_scheme(client_id: &str) -> String {
    let id = client_id.trim_end_matches(".apps.googleusercontent.com");
    format!("com.googleusercontent.apps.{id}")
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiKeys {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
}

/// A connected cloud account (persisted).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CloudAccount {
    pub id: u64,
    pub provider: Provider,
    /// e-mail or display name, shown in the UI.
    pub name: String,
    pub keys: ApiKeys,
    pub refresh_token: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub expires_at: u64,
}

impl CloudAccount {
    pub fn fs_id(&self) -> String {
        format!("cloud:{}", self.id)
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn b64url(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..=c.len() {
            out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn form(pairs: &[(&str, &str)]) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", k, utf8_percent_encode(v, NON_ALPHANUMERIC)))
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) fn enc(s: &str) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

pub(crate) fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
}

/// An authorization in progress.
pub struct PendingAuth {
    pub provider: Provider,
    pub keys: ApiKeys,
    pub redirect_uri: String,
    pub state: String,
    verifier: String,
    /// URL to open in the browser.
    pub url: String,
}

impl PendingAuth {
    pub fn start(provider: Provider, keys: ApiKeys, redirect_uri: String) -> Self {
        let mut raw = [0u8; 48];
        let _ = getrandom::fill(&mut raw);
        let verifier = b64url(&raw);
        let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
        let mut st = [0u8; 12];
        let _ = getrandom::fill(&mut st);
        let state = b64url(&st);
        let mut params: Vec<(&str, &str)> = vec![
            ("response_type", "code"),
            ("client_id", &keys.client_id),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        params.extend_from_slice(provider.extra_auth_params());
        let url = format!("{}?{}", provider.auth_url(), form(&params));
        Self { provider, keys, redirect_uri, state, verifier, url }
    }

    /// Completes the flow from the redirect URL; returns a connected account.
    pub fn finish(&self, redirect: &str, id: u64) -> io::Result<CloudAccount> {
        let query = redirect.split_once('?').map(|(_, q)| q).unwrap_or("");
        let query = query.split('#').next().unwrap_or(query);
        let param = |k: &str| {
            query.split('&').find_map(|kv| {
                let (a, b) = kv.split_once('=')?;
                (a == k).then(|| percent_encoding::percent_decode_str(b).decode_utf8_lossy().into_owned())
            })
        };
        if let Some(e) = param("error") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, param("error_description").unwrap_or(e)));
        }
        if param("state").as_deref() != Some(self.state.as_str()) {
            return Err(io_err("OAuth state mismatch"));
        }
        let code = param("code").ok_or_else(|| io_err("no authorization code"))?;
        let mut p = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("client_id", self.keys.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        if !self.keys.client_secret.is_empty() {
            p.push(("client_secret", self.keys.client_secret.as_str()));
        }
        let tok = token_request(self.provider, &form(&p))?;
        let mut acc = CloudAccount {
            id,
            provider: self.provider,
            name: String::new(),
            keys: self.keys.clone(),
            refresh_token: tok.refresh_token.clone().unwrap_or_default(),
            access_token: tok.access_token.clone(),
            expires_at: now() + tok.expires_in.unwrap_or(3600),
        };
        if acc.refresh_token.is_empty() && self.provider != Provider::YandexDisk {
            return Err(io_err("the provider did not return a refresh token"));
        }
        let api = Api::new(acc.clone());
        acc.name = account_name(&api).unwrap_or_else(|_| self.provider.label().to_owned());
        Ok(acc)
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

fn token_request(provider: Provider, body: &str) -> io::Result<TokenResponse> {
    let req = Request::post(provider.token_url())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body.to_owned())
        .map_err(io_err)?;
    let mut resp = agent().run(req).map_err(io_err)?;
    let text = resp.body_mut().read_to_string().map_err(io_err)?;
    if !resp.status().is_success() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("token request failed: {text}")));
    }
    serde_json::from_str(&text).map_err(io_err)
}

/// Authenticated HTTP access for one account, refreshing the token as needed.
pub struct Api {
    account: Mutex<CloudAccount>,
    agent: Agent,
    /// Called with the account after a token refresh (to persist it).
    on_refresh: Mutex<Option<Box<dyn Fn(&CloudAccount) + Send + Sync>>>,
}

impl Api {
    pub fn new(account: CloudAccount) -> Self {
        Self { account: Mutex::new(account), agent: agent(), on_refresh: Mutex::new(None) }
    }

    pub fn account(&self) -> CloudAccount {
        self.account.lock().unwrap().clone()
    }

    fn token(&self, force: bool) -> io::Result<String> {
        let mut a = self.account.lock().unwrap();
        if !force && !a.access_token.is_empty() && a.expires_at > now() + 60 {
            return Ok(a.access_token.clone());
        }
        if a.refresh_token.is_empty() {
            return Ok(a.access_token.clone());
        }
        let mut p = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", a.refresh_token.as_str()),
            ("client_id", a.keys.client_id.as_str()),
        ];
        let secret = a.keys.client_secret.clone();
        if !secret.is_empty() {
            p.push(("client_secret", secret.as_str()));
        }
        let tok = token_request(a.provider, &form(&p))?;
        a.access_token = tok.access_token;
        if let Some(r) = tok.refresh_token {
            a.refresh_token = r;
        }
        a.expires_at = now() + tok.expires_in.unwrap_or(3600);
        let snapshot = a.clone();
        drop(a);
        if let Some(cb) = self.on_refresh.lock().unwrap().as_ref() {
            cb(&snapshot);
        }
        Ok(snapshot.access_token)
    }

    /// Sends a request built by `make`, retrying once with a fresh token on 401.
    pub(crate) fn send<B: ureq::AsSendBody>(
        &self,
        make: impl Fn() -> io::Result<Request<B>>,
    ) -> io::Result<Response<ureq::Body>> {
        for attempt in 0..2 {
            let mut req = make()?;
            let auth = if self.account.lock().unwrap().provider == Provider::YandexDisk { "OAuth" } else { "Bearer" };
            let tok = self.token(attempt > 0)?;
            req.headers_mut().insert("Authorization", format!("{auth} {tok}").parse().map_err(io_err)?);
            let resp = self.agent.run(req).map_err(io_err)?;
            if resp.status().as_u16() == 401 && attempt == 0 {
                continue;
            }
            return check(resp);
        }
        unreachable!()
    }

    pub(crate) fn json(&self, make: impl Fn() -> io::Result<Request<String>>) -> io::Result<serde_json::Value> {
        let mut resp = self.send(make)?;
        let text = resp.body_mut().read_to_string().map_err(io_err)?;
        if text.trim().is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(io_err)
    }
}

fn check(mut resp: Response<ureq::Body>) -> io::Result<Response<ureq::Body>> {
    let code = resp.status().as_u16();
    if (200..300).contains(&code) {
        return Ok(resp);
    }
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    let kind = match code {
        401 | 403 => io::ErrorKind::PermissionDenied,
        404 | 409 if text.contains("not_found") || code == 404 => io::ErrorKind::NotFound,
        409 => io::ErrorKind::AlreadyExists,
        _ => io::ErrorKind::Other,
    };
    let short: String = text.chars().take(300).collect();
    Err(io::Error::new(kind, format!("HTTP {code}: {short}")))
}

fn account_name(api: &Api) -> io::Result<String> {
    match api.account().provider {
        Provider::Dropbox => dropbox::account_name(api),
        Provider::GoogleDrive => gdrive::account_name(api),
        Provider::YandexDisk => yandex::account_name(api),
        Provider::Box => boxcom::account_name(api),
    }
}

/// Mounts an account. `on_refresh` persists rotated tokens.
pub fn connect(account: CloudAccount, on_refresh: impl Fn(&CloudAccount) + Send + Sync + 'static) -> Arc<dyn Vfs> {
    let id = account.fs_id();
    let provider = account.provider;
    let api = Arc::new(Api::new(account));
    *api.on_refresh.lock().unwrap() = Some(Box::new(on_refresh));
    match provider {
        Provider::Dropbox => Arc::new(dropbox::DropboxFs::new(id, api)),
        Provider::GoogleDrive => Arc::new(gdrive::DriveFs::new(id, api)),
        Provider::YandexDisk => Arc::new(yandex::YandexFs::new(id, api)),
        Provider::Box => Arc::new(boxcom::BoxFs::new(id, api)),
    }
}

// ---- Shared helpers for providers --------------------------------------------------

pub(crate) fn rfc3339(s: &str) -> Option<SystemTime> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(SystemTime::from)
}

pub(crate) fn file_entry(name: &str, dir: bool, size: u64, mtime: Option<SystemTime>) -> Entry {
    Entry {
        hidden: name.starts_with('.'),
        name: name.to_owned(),
        kind: if dir { EntryKind::Dir } else { EntryKind::File },
        size: if dir { 0 } else { size },
        mtime,
        symlink: false,
        child_count: None,
    }
}

/// Upload spooled to a temp file; `flush` calls `upload(file, size)` once.
pub(crate) struct Spool {
    file: Option<std::fs::File>,
    path: PathBuf,
    upload: Option<Box<dyn FnOnce(std::fs::File, u64) -> io::Result<()> + Send>>,
}

impl Spool {
    pub fn new(upload: impl FnOnce(std::fs::File, u64) -> io::Result<()> + Send + 'static) -> io::Result<Self> {
        let mut r = [0u8; 8];
        let _ = getrandom::fill(&mut r);
        let path = std::env::temp_dir().join(format!("raxel-up-{}", b64url(&r)));
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path)?;
        Ok(Self { file: Some(file), path, upload: Some(Box::new(upload)) })
    }

    fn finish(&mut self) -> io::Result<()> {
        let (Some(mut f), Some(up)) = (self.file.take(), self.upload.take()) else { return Ok(()) };
        f.flush()?;
        let size = f.seek(SeekFrom::End(0))?;
        f.seek(SeekFrom::Start(0))?;
        let res = up(f, size);
        let _ = std::fs::remove_file(&self.path);
        res
    }
}

impl Write for Spool {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?.write(buf)
    }

    /// Uploads (copy jobs flush once at the end, so errors reach the job).
    fn flush(&mut self) -> io::Result<()> {
        self.finish()
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            log::warn!("cloud upload: {e}");
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Reader over a response body.
pub(crate) fn body_reader(resp: Response<ureq::Body>) -> Box<dyn Read + Send> {
    Box::new(resp.into_body().into_reader())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_urls() {
        // RFC 7636 appendix B.
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(b64url(&Sha256::digest(v.as_bytes())), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let a = PendingAuth::start(Provider::Dropbox, ApiKeys { client_id: "abc".into(), ..Default::default() }, "app.raxel://oauth".into());
        assert!(a.url.starts_with("https://www.dropbox.com/oauth2/authorize?response_type=code&client_id=abc"));
        assert!(a.url.contains("token_access_type=offline"));
        let err = a.finish("app.raxel://oauth?state=wrong&code=x", 1).unwrap_err();
        assert!(err.to_string().contains("state"));
        assert_eq!(google_scheme("1-x.apps.googleusercontent.com"), "com.googleusercontent.apps.1-x");
    }
}
