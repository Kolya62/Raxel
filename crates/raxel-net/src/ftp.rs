// SPDX-License-Identifier: GPL-3.0-or-later

//! FTP and explicit FTPS (AUTH TLS) client file system.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use raxel_vfs::{Entry, EntryKind, FsId, Reader, Vfs, Writer};
use suppaftp::list::File as FtpFile;
use suppaftp::types::FileType;
use suppaftp::{FtpError, RustlsConnector, RustlsFtpStream};

use crate::{Remote, io_err, tls_config};

const TIMEOUT: Duration = Duration::from_secs(20);

pub struct FtpFs {
    id: FsId,
    remote: Remote,
    /// Control connection used for listings and metadata.
    ctl: Mutex<Option<RustlsFtpStream>>,
    /// Whether the server supports MLSD.
    mlsd: Mutex<Option<bool>>,
    home: Option<String>,
}

fn ftp_err(e: FtpError) -> io::Error {
    match e {
        FtpError::ConnectionError(e) => e,
        FtpError::UnexpectedResponse(r) if r.status.code() == 550 => {
            io::Error::new(io::ErrorKind::NotFound, String::from_utf8_lossy(&r.body).trim().to_owned())
        }
        e => io_err(e),
    }
}

impl FtpFs {
    pub fn connect(remote: Remote) -> io::Result<Self> {
        let mut fs = Self { id: remote.fs_id().into(), remote, ctl: Mutex::new(None), mlsd: Mutex::new(None), home: None };
        let mut conn = fs.open_conn()?;
        fs.home = conn.pwd().ok().filter(|p| p.starts_with('/'));
        *fs.ctl.lock().unwrap() = Some(conn);
        Ok(fs)
    }

    fn open_conn(&self) -> io::Result<RustlsFtpStream> {
        let r = &self.remote;
        let addr = std::net::ToSocketAddrs::to_socket_addrs(&(r.host.as_str(), r.port))?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "host not found"))?;
        let mut s = RustlsFtpStream::connect_timeout(addr, TIMEOUT).map_err(ftp_err)?;
        if r.kind == crate::Kind::Ftps {
            let connector = RustlsConnector::from(Arc::new(tls_config(r.insecure)));
            s = s.into_secure(connector, &r.host).map_err(ftp_err)?;
        }
        let (user, pass) = if r.user.is_empty() { ("anonymous", "anonymous@") } else { (r.user.as_str(), r.password.as_str()) };
        s.login(user, pass).map_err(ftp_err)?;
        s.transfer_type(FileType::Binary).map_err(ftp_err)?;
        Ok(s)
    }

    /// Runs `f` on the control connection, reconnecting once if it dropped.
    fn with_ctl<T>(&self, f: impl Fn(&mut RustlsFtpStream) -> Result<T, FtpError>) -> io::Result<T> {
        let mut guard = self.ctl.lock().unwrap();
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(self.open_conn()?);
            }
            match f(guard.as_mut().unwrap()) {
                Ok(v) => return Ok(v),
                Err(FtpError::ConnectionError(e)) if attempt == 0 => {
                    log::info!("ftp reconnect: {e}");
                    *guard = None;
                }
                Err(e) => return Err(ftp_err(e)),
            }
        }
        unreachable!()
    }

    fn to_entry(f: &FtpFile) -> Entry {
        let kind = if f.is_directory() { EntryKind::Dir } else { EntryKind::File };
        Entry {
            name: f.name().to_owned(),
            kind,
            size: if kind == EntryKind::File { f.size() as u64 } else { 0 },
            mtime: Some(f.modified()),
            hidden: f.name().starts_with('.'),
            symlink: f.is_symlink(),
            child_count: None,
        }
    }

    fn list_raw(&self, path: &str) -> io::Result<Vec<FtpFile>> {
        let use_mlsd = *self.mlsd.lock().unwrap();
        if use_mlsd != Some(false) {
            match self.with_ctl(|c| c.mlsd(Some(path))) {
                Ok(lines) => {
                    *self.mlsd.lock().unwrap() = Some(true);
                    return Ok(lines.iter().filter_map(|l| suppaftp::list::ListParser::parse_mlsd(l).ok()).collect());
                }
                Err(e) if use_mlsd.is_none() => {
                    log::info!("MLSD unsupported ({e}), using LIST");
                    *self.mlsd.lock().unwrap() = Some(false);
                }
                Err(e) => return Err(e),
            }
        }
        let lines = self.with_ctl(|c| c.list(Some(path)))?;
        Ok(lines.iter().filter_map(|l| FtpFile::try_from(l.as_str()).ok()).collect())
    }
}

/// A data stream that can report the transfer result.
trait DataConn: Read + Write + Send {
    fn finish(self: Box<Self>) -> Result<(), FtpError>;
}

impl<T: suppaftp::TlsStream + Send> DataConn for suppaftp::TransferStream<T>
where
    suppaftp::TransferStream<T>: Read + Write,
{
    fn finish(self: Box<Self>) -> Result<(), FtpError> {
        suppaftp::TransferStream::finish(*self)
    }
}

/// Reader/writer that owns its own FTP connection for the transfer.
struct Transfer {
    stream: Option<Box<dyn DataConn>>,
    _conn: RustlsFtpStream,
}

impl Read for Transfer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.stream.as_mut() {
            Some(s) => s.read(buf),
            None => Ok(0),
        }
    }
}

impl Write for Transfer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?.write(buf)
    }

    /// Finishes the upload and returns the server's verdict (copy jobs flush once at the end).
    fn flush(&mut self) -> io::Result<()> {
        match self.stream.take() {
            Some(mut s) => {
                s.flush()?;
                s.finish().map_err(ftp_err)
            }
            None => Ok(()),
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if let Some(s) = self.stream.take() {
            if let Err(e) = s.finish() {
                log::warn!("ftp transfer finish: {e}");
            }
        }
    }
}

impl Vfs for FtpFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        Ok(self.list_raw(path)?.iter().filter(|f| f.name() != "." && f.name() != "..").map(Self::to_entry).collect())
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        if path == "/" {
            return Ok(crate::dir_entry("/"));
        }
        let parent = raxel_vfs::parent(path).unwrap_or("/");
        let name = raxel_vfs::file_name(path);
        self.list_raw(parent)?
            .iter()
            .find(|f| f.name() == name)
            .map(Self::to_entry)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let mut conn = self.open_conn()?;
        let stream = conn.retr_as_stream(path).map_err(ftp_err)?;
        Ok(Box::new(Transfer { stream: Some(Box::new(stream)), _conn: conn }))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let mut conn = self.open_conn()?;
        let stream = conn.put_with_stream(path).map_err(ftp_err)?;
        Ok(Box::new(Transfer { stream: Some(Box::new(stream)), _conn: conn }))
    }

    fn home(&self) -> Option<String> {
        self.home.clone()
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        self.with_ctl(|c| c.mkdir(path))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.with_ctl(|c| c.rename(from, to))
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.with_ctl(|c| c.rm(path))
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.with_ctl(|c| c.rmdir(path))
    }
}
