// SPDX-License-Identifier: GPL-3.0-or-later

//! Network file systems: FTP/FTPS, WebDAV, SFTP, SMB and cloud storage.

pub mod cloud;
mod ftp;
mod sftp;
mod smb;
mod webdav;

use std::io;
use std::sync::Arc;

use raxel_vfs::{Entry, EntryKind, Vfs};
use serde::{Deserialize, Serialize};

pub use ftp::FtpFs;
pub use sftp::SftpFs;
pub use smb::SmbFs;
pub use webdav::WebDavFs;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Ftp,
    Ftps,
    Sftp,
    WebDav,
    WebDavs,
    Smb,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Ftp, Kind::Ftps, Kind::Sftp, Kind::WebDav, Kind::WebDavs, Kind::Smb];

    pub fn default_port(self) -> u16 {
        match self {
            Kind::Ftp | Kind::Ftps => 21,
            Kind::Sftp => 22,
            Kind::WebDav => 80,
            Kind::WebDavs => 443,
            Kind::Smb => 445,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ftp => "FTP",
            Kind::Ftps => "FTPS",
            Kind::Sftp => "SFTP",
            Kind::WebDav => "WebDAV",
            Kind::WebDavs => "WebDAV (HTTPS)",
            Kind::Smb => "SMB",
        }
    }
}

/// A saved remote connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Remote {
    pub id: u64,
    pub name: String,
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Start folder (WebDAV base path, SMB `share/folder`, …).
    pub path: String,
    /// Accept invalid TLS certificates (self-signed NAS boxes).
    #[serde(default)]
    pub insecure: bool,
}

impl Remote {
    pub fn fs_id(&self) -> String {
        format!("net:{}", self.id)
    }

    pub fn start_path(&self) -> String {
        let p = self.path.trim().trim_matches('/');
        match self.kind {
            // WebDAV and SMB roots are part of the connection; browse from "/".
            Kind::WebDav | Kind::WebDavs | Kind::Smb => "/".into(),
            _ if p.is_empty() => "/".into(),
            _ => format!("/{p}"),
        }
    }

    pub fn display(&self) -> String {
        if self.name.trim().is_empty() {
            format!("{}://{}", self.kind.label().to_lowercase(), self.host)
        } else {
            self.name.clone()
        }
    }
}

/// Connects and returns a mountable file system.
pub fn connect(remote: &Remote) -> io::Result<Arc<dyn Vfs>> {
    Ok(match remote.kind {
        Kind::Ftp | Kind::Ftps => Arc::new(FtpFs::connect(remote.clone())?),
        Kind::WebDav | Kind::WebDavs => Arc::new(WebDavFs::connect(remote.clone())?),
        Kind::Sftp => Arc::new(SftpFs::connect(remote.clone())?),
        Kind::Smb => SmbFs::connect(remote.clone())?,
    })
}

pub(crate) fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(crate) fn dir_entry(name: &str) -> Entry {
    Entry { name: name.into(), kind: EntryKind::Dir, size: 0, mtime: None, hidden: false, symlink: false, child_count: None }
}

/// rustls client config with Mozilla roots, optionally accepting any certificate.
pub(crate) fn tls_config(insecure: bool) -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("TLS versions");
    if insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
            .with_no_client_auth()
    } else {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        builder.with_root_certificates(roots).with_no_client_auth()
    }
}

#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// `Read` side of an in-memory pipe used to stream uploads from a writer.
pub(crate) struct PipeReader {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl io::Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(b) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Writer that streams into a background upload; finishing waits for its result.
pub(crate) struct PipeWriter {
    tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    done: Option<std::thread::JoinHandle<io::Result<()>>>,
}

impl PipeWriter {
    /// Spawns `upload` with the reading end of a pipe.
    pub(crate) fn spawn(upload: impl FnOnce(PipeReader) -> io::Result<()> + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let done = std::thread::spawn(move || upload(PipeReader { rx, buf: Vec::new(), pos: 0 }));
        Self { tx: Some(tx), done: Some(done) }
    }

    fn finish(&mut self) -> io::Result<()> {
        self.tx.take();
        match self.done.take() {
            Some(h) => h.join().map_err(|_| io_err("upload thread panicked"))?,
            None => Ok(()),
        }
    }
}

impl io::Write for PipeWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let tx = self.tx.as_ref().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        if tx.send(b.to_vec()).is_err() {
            // The upload ended early: surface its error.
            return Err(self.finish().err().unwrap_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe)));
        }
        Ok(b.len())
    }

    /// Completes the upload and reports its result. Copy jobs flush once at the end,
    /// so errors from the server reach the job instead of being lost on drop.
    fn flush(&mut self) -> io::Result<()> {
        self.finish()
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        if let Err(e) = self.finish() {
            log::warn!("upload failed: {e}");
        }
    }
}
