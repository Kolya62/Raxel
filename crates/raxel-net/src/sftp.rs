// SPDX-License-Identifier: GPL-3.0-or-later

//! SFTP client file system on russh, driven by a shared tokio runtime.

use std::io::{self, Read, Write};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use raxel_vfs::{Entry, EntryKind, FsId, Reader, Vfs, Writer};
use russh::client;
use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::File;
use russh_sftp::protocol::FileAttributes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Runtime;

use crate::{Remote, io_err};

fn runtime() -> &'static Arc<Runtime> {
    static RT: OnceLock<Arc<Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("net-rt")
                .enable_all()
                .build()
                .expect("tokio runtime"),
        )
    })
}

struct Client;

impl client::Handler for Client {
    type Error = russh::Error;

    // Host keys are accepted (trust on first use is planned with a known-hosts store).
    async fn check_server_key(&mut self, _key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

pub struct SftpFs {
    id: FsId,
    home: Option<String>,
    sftp: Arc<SftpSession>,
    _handle: client::Handle<Client>,
}

fn sftp_err(e: russh_sftp::client::error::Error) -> io::Error {
    use russh_sftp::client::error::Error as E;
    use russh_sftp::protocol::StatusCode;
    match &e {
        E::Status(s) if s.status_code == StatusCode::NoSuchFile => io::Error::new(io::ErrorKind::NotFound, e.to_string()),
        E::Status(s) if s.status_code == StatusCode::PermissionDenied => {
            io::Error::new(io::ErrorKind::PermissionDenied, e.to_string())
        }
        _ => io_err(e),
    }
}

fn attrs_entry(name: String, a: &FileAttributes) -> Entry {
    let kind = if a.is_dir() { EntryKind::Dir } else { EntryKind::File };
    Entry {
        hidden: name.starts_with('.'),
        name,
        kind,
        size: if kind == EntryKind::File { a.len() } else { 0 },
        mtime: a.modified().ok(),
        symlink: a.is_symlink(),
        child_count: None,
    }
}

impl SftpFs {
    pub fn connect(remote: Remote) -> io::Result<Self> {
        let rt = runtime();
        rt.block_on(async {
            let config = Arc::new(client::Config {
                inactivity_timeout: Some(Duration::from_secs(600)),
                keepalive_interval: Some(Duration::from_secs(30)),
                ..Default::default()
            });
            let addr = (remote.host.as_str(), remote.port);
            let mut handle = tokio::time::timeout(Duration::from_secs(20), client::connect(config, addr, Client))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connection timed out"))?
                .map_err(io_err)?;
            let auth = handle.authenticate_password(remote.user.clone(), remote.password.clone()).await.map_err(io_err)?;
            if !auth.success() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "authentication failed"));
            }
            let channel = handle.channel_open_session().await.map_err(io_err)?;
            channel.request_subsystem(true, "sftp").await.map_err(io_err)?;
            let sftp = SftpSession::new(channel.into_stream()).await.map_err(io_err)?;
            let home = sftp.canonicalize(".").await.ok();
            Ok(Self { id: remote.fs_id().into(), home, sftp: Arc::new(sftp), _handle: handle })
        })
    }
}

/// Blocking adapter over an async SFTP file.
struct SyncFile {
    file: Option<File>,
}

impl Read for SyncFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let f = self.file.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        runtime().block_on(f.read(buf))
    }
}

impl Write for SyncFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let f = self.file.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        runtime().block_on(f.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(f) => runtime().block_on(async { f.flush().await?; f.shutdown().await }),
            None => Ok(()),
        }
    }
}

impl Drop for SyncFile {
    fn drop(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = runtime().block_on(f.shutdown());
        }
    }
}

impl Vfs for SftpFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let rd = runtime().block_on(self.sftp.read_dir(path)).map_err(sftp_err)?;
        Ok(rd
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| attrs_entry(e.file_name(), &e.metadata()))
            .collect())
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        let a = runtime().block_on(self.sftp.metadata(path)).map_err(sftp_err)?;
        Ok(attrs_entry(raxel_vfs::file_name(path).to_owned(), &a))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let f = runtime().block_on(self.sftp.open(path)).map_err(sftp_err)?;
        Ok(Box::new(io::BufReader::with_capacity(256 * 1024, SyncFile { file: Some(f) })))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let f = runtime().block_on(self.sftp.create(path)).map_err(sftp_err)?;
        Ok(Box::new(io::BufWriter::with_capacity(256 * 1024, SyncFile { file: Some(f) })))
    }

    fn home(&self) -> Option<String> {
        self.home.clone()
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        runtime().block_on(self.sftp.create_dir(path)).map_err(sftp_err)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        runtime().block_on(self.sftp.rename(from, to)).map_err(sftp_err)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        runtime().block_on(self.sftp.remove_file(path)).map_err(sftp_err)
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        runtime().block_on(self.sftp.remove_dir(path)).map_err(sftp_err)
    }

    fn set_mtime(&self, path: &str, mtime: SystemTime) -> io::Result<()> {
        let secs = mtime.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
        let attrs = FileAttributes { mtime: Some(secs), atime: Some(secs), ..FileAttributes::empty() };
        runtime().block_on(self.sftp.set_metadata(path, attrs)).map_err(sftp_err)
    }
}
