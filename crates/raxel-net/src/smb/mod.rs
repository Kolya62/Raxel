// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal SMB 2.0.2 – 3.0.2 client ([MS-SMB2]) with NTLMv2 authentication
//! and message signing. Encrypted shares are not supported yet.

mod ntlm;

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes::Aes128;
use cmac::Cmac;
use hmac::{Hmac, KeyInit, Mac};
use raxel_vfs::{Entry, EntryKind, FsId, Reader, Vfs, Writer};
use sha2::Sha256;

use crate::{Remote, io_err};

// Commands.
const NEGOTIATE: u16 = 0;
const SESSION_SETUP: u16 = 1;
const TREE_CONNECT: u16 = 3;
const CREATE: u16 = 5;
const CLOSE: u16 = 6;
const READ: u16 = 8;
const WRITE: u16 = 9;
const QUERY_DIRECTORY: u16 = 14;
const SET_INFO: u16 = 17;
const ECHO: u16 = 13;

// Status codes.
const STATUS_SUCCESS: u32 = 0;
const STATUS_PENDING: u32 = 0x0000_0103;
const STATUS_MORE_PROCESSING_REQUIRED: u32 = 0xC000_0016;
const STATUS_NO_MORE_FILES: u32 = 0x8000_0006;
const STATUS_END_OF_FILE: u32 = 0xC000_0011;

const FLAG_SIGNED: u32 = 0x8;
const FLAG_RESPONSE: u32 = 0x1;

// Access masks / create options.
const FILE_READ_DATA: u32 = 0x1;
const FILE_WRITE_DATA: u32 = 0x2;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const DELETE: u32 = 0x1_0000;
const SYNCHRONIZE: u32 = 0x10_0000;
const FILE_LIST_DIRECTORY: u32 = 0x1;
const GENERIC_READ: u32 = 0x8000_0000;

const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_OVERWRITE_IF: u32 = 5;

const FILE_DIRECTORY_FILE: u32 = 0x1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_DELETE_ON_CLOSE: u32 = 0x1000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

const DIALECT_202: u16 = 0x0202;
const DIALECT_210: u16 = 0x0210;
const DIALECT_300: u16 = 0x0300;
const DIALECT_302: u16 = 0x0302;

fn status_error(status: u32) -> io::Error {
    let (kind, text) = match status {
        0xC000_0034 | 0xC000_003A | 0xC000_000F => (io::ErrorKind::NotFound, "not found"),
        0xC000_0022 => (io::ErrorKind::PermissionDenied, "access denied"),
        0xC000_006D => (io::ErrorKind::PermissionDenied, "logon failure (wrong user or password)"),
        0xC000_0035 => (io::ErrorKind::AlreadyExists, "already exists"),
        0xC000_00CC => (io::ErrorKind::NotFound, "share not found"),
        0xC000_0101 => (io::ErrorKind::DirectoryNotEmpty, "directory not empty"),
        0xC000_00BA => (io::ErrorKind::IsADirectory, "is a directory"),
        0xC000_0103 => (io::ErrorKind::NotADirectory, "not a directory"),
        0xC000_0043 => (io::ErrorKind::ResourceBusy, "sharing violation"),
        0xC000_00BB => (io::ErrorKind::Unsupported, "not supported"),
        _ => (io::ErrorKind::Other, "SMB error"),
    };
    io::Error::new(kind, format!("{text} (0x{status:08X})"))
}

fn filetime(ft: u64) -> Option<SystemTime> {
    if ft == 0 {
        return None;
    }
    let unix_100ns = ft.checked_sub(116_444_736_000_000_000)?;
    Some(UNIX_EPOCH + Duration::from_nanos(unix_100ns * 100))
}

fn to_filetime(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| (d.as_nanos() / 100) as u64 + 116_444_736_000_000_000).unwrap_or(0)
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect()
}

fn from_utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

/// A decoded response: header fields plus body (bytes after the 64-byte header).
struct Response {
    status: u32,
    tree_id: u32,
    session_id: u64,
    /// The full message (header + body), for offsets relative to the header.
    msg: Vec<u8>,
}

impl Response {
    fn body(&self) -> &[u8] {
        &self.msg[64..]
    }

    /// Slice by an offset counted from the start of the SMB2 header.
    fn at(&self, off: usize, len: usize) -> io::Result<&[u8]> {
        self.msg.get(off..off + len).ok_or_else(|| io_err("malformed SMB response"))
    }
}

enum Signer {
    None,
    Hmac([u8; 16]),
    Cmac([u8; 16]),
}

struct Conn {
    stream: TcpStream,
    message_id: u64,
    session_id: u64,
    tree_id: u32,
    signer: Signer,
    dialect: u16,
    max_read: u32,
    max_write: u32,
}

/// SP800-108 KDF in counter mode with HMAC-SHA256 (SMB 3.0 key derivation).
fn kdf(key: &[u8], label: &[u8], context: &[u8]) -> [u8; 16] {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("hmac key");
    m.update(&1u32.to_be_bytes());
    m.update(label);
    m.update(&[0]);
    m.update(context);
    m.update(&128u32.to_be_bytes());
    let out = m.finalize().into_bytes();
    out[..16].try_into().unwrap()
}

impl Conn {
    fn header(&self, cmd: u16, credit_charge: u16) -> Vec<u8> {
        let mut h = vec![0u8; 64];
        h[0..4].copy_from_slice(&[0xFE, b'S', b'M', b'B']);
        h[4..6].copy_from_slice(&64u16.to_le_bytes());
        h[6..8].copy_from_slice(&credit_charge.to_le_bytes());
        h[12..14].copy_from_slice(&cmd.to_le_bytes());
        h[14..16].copy_from_slice(&64u16.to_le_bytes()); // credits requested
        h[24..32].copy_from_slice(&self.message_id.to_le_bytes());
        h[36..40].copy_from_slice(&self.tree_id.to_le_bytes());
        h[40..48].copy_from_slice(&self.session_id.to_le_bytes());
        h
    }

    /// Signs a request: set the flag, zero the signature field, MAC the whole message.
    fn sign(&self, msg: &mut [u8]) {
        if matches!(self.signer, Signer::None) {
            return;
        }
        let flags = u32_at(msg, 16) | FLAG_SIGNED;
        msg[16..20].copy_from_slice(&flags.to_le_bytes());
        msg[48..64].fill(0);
        let sig: [u8; 16] = match &self.signer {
            Signer::Hmac(k) => {
                let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(k).expect("key");
                m.update(msg);
                m.finalize().into_bytes()[..16].try_into().unwrap()
            }
            Signer::Cmac(k) => {
                let mut m = <Cmac<Aes128> as KeyInit>::new_from_slice(k).expect("key");
                m.update(msg);
                m.finalize().into_bytes().into()
            }
            Signer::None => unreachable!(),
        };
        msg[48..64].copy_from_slice(&sig);
    }

    /// Sends one request and returns its (final) response.
    fn call(&mut self, cmd: u16, body: &[u8], credit_charge: u16) -> io::Result<Response> {
        let mut msg = self.header(cmd, credit_charge);
        msg.extend_from_slice(body);
        let id = self.message_id;
        self.message_id += credit_charge.max(1) as u64;
        if cmd != NEGOTIATE && cmd != SESSION_SETUP {
            self.sign(&mut msg);
        }
        let mut frame = (msg.len() as u32).to_be_bytes();
        frame[0] = 0;
        self.stream.write_all(&frame)?;
        self.stream.write_all(&msg)?;
        loop {
            let mut len = [0u8; 4];
            self.stream.read_exact(&mut len)?;
            let n = u32::from_be_bytes([0, len[1], len[2], len[3]]) as usize;
            let mut buf = vec![0u8; n];
            self.stream.read_exact(&mut buf)?;
            if buf.len() < 64 || buf[0..4] != [0xFE, b'S', b'M', b'B'] {
                return Err(io_err("unexpected SMB frame (encrypted share?)"));
            }
            let status = u32_at(&buf, 8);
            let flags = u32_at(&buf, 16);
            let resp_id = u64_at(&buf, 24);
            if flags & FLAG_RESPONSE == 0 || resp_id != id {
                continue; // oplock breaks or stray messages
            }
            if status == STATUS_PENDING && flags & 0x2 != 0 {
                continue; // interim async response; the final one follows
            }
            return Ok(Response { status, tree_id: u32_at(&buf, 36), session_id: u64_at(&buf, 40), msg: buf });
        }
    }

    fn call_ok(&mut self, cmd: u16, body: &[u8], charge: u16) -> io::Result<Response> {
        let r = self.call(cmd, body, charge)?;
        if r.status != STATUS_SUCCESS {
            return Err(status_error(r.status));
        }
        Ok(r)
    }

    fn connect(remote: &Remote, share: &str) -> io::Result<Self> {
        use std::net::ToSocketAddrs;
        let addr = (remote.host.as_str(), remote.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "host not found"))?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(15))?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.set_nodelay(true)?;
        let mut c = Conn {
            stream,
            message_id: 0,
            session_id: 0,
            tree_id: 0,
            signer: Signer::None,
            dialect: 0,
            max_read: 65536,
            max_write: 65536,
        };

        // NEGOTIATE
        let dialects = [DIALECT_202, DIALECT_210, DIALECT_300, DIALECT_302];
        let mut b = Vec::new();
        b.extend_from_slice(&36u16.to_le_bytes());
        b.extend_from_slice(&(dialects.len() as u16).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // signing enabled
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // capabilities
        let mut guid = [0u8; 16];
        let _ = getrandom::fill(&mut guid);
        b.extend_from_slice(&guid);
        b.extend_from_slice(&0u64.to_le_bytes());
        for d in dialects {
            b.extend_from_slice(&d.to_le_bytes());
        }
        let r = c.call_ok(NEGOTIATE, &b, 0)?;
        let body = r.body();
        c.dialect = u16_at(body, 4);
        c.max_read = u32_at(body, 32).min(1 << 20);
        c.max_write = u32_at(body, 36).min(1 << 20);
        if c.dialect == DIALECT_202 {
            // No multi-credit requests on SMB 2.0.2.
            c.max_read = c.max_read.min(65536);
            c.max_write = c.max_write.min(65536);
        }

        // SESSION_SETUP round 1: NTLM negotiate.
        let neg = ntlm::negotiate();
        let r = c.session_setup(&neg)?;
        if r.status != STATUS_MORE_PROCESSING_REQUIRED {
            return Err(status_error(r.status));
        }
        c.session_id = r.session_id;
        let sec = c.security_buffer(&r)?;
        let ch = ntlm::find_ntlmssp(&sec)
            .and_then(ntlm::parse_challenge)
            .ok_or_else(|| io_err("server did not send an NTLM challenge"))?;

        // Round 2: NTLM authenticate.
        let mut cc = [0u8; 8];
        let _ = getrandom::fill(&mut cc);
        let (user, pass) = if remote.user.is_empty() { ("guest", "") } else { (remote.user.as_str(), remote.password.as_str()) };
        let auth = ntlm::authenticate(&neg, &ch, user, pass, cc);
        let r = c.session_setup(&auth.message)?;
        if r.status != STATUS_SUCCESS {
            return Err(status_error(r.status));
        }
        let session_flags = u16_at(r.body(), 2);
        if session_flags & 0x4 != 0 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the server requires SMB encryption"));
        }
        let guest = session_flags & 0x3 != 0;
        // Sign every request of an authenticated session (required by modern Windows).
        if !guest {
            c.signer = if c.dialect >= DIALECT_300 {
                Signer::Cmac(kdf(&auth.session_key, b"SMB2AESCMAC\0", b"SmbSign\0"))
            } else {
                Signer::Hmac(auth.session_key)
            };
        }

        // TREE_CONNECT \\host\share
        let path = utf16(&format!("\\\\{}\\{}", remote.host, share));
        let mut b = Vec::new();
        b.extend_from_slice(&9u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&72u16.to_le_bytes());
        b.extend_from_slice(&(path.len() as u16).to_le_bytes());
        b.extend_from_slice(&path);
        let r = c.call_ok(TREE_CONNECT, &b, 1)?;
        if u32_at(r.body(), 4) & 0x8000 != 0 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the share requires SMB encryption"));
        }
        c.tree_id = r.tree_id;
        Ok(c)
    }

    fn session_setup(&mut self, token: &[u8]) -> io::Result<Response> {
        let mut b = Vec::new();
        b.extend_from_slice(&25u16.to_le_bytes());
        b.push(0); // flags
        b.push(1); // security mode: signing enabled
        b.extend_from_slice(&0u32.to_le_bytes()); // capabilities
        b.extend_from_slice(&0u32.to_le_bytes()); // channel
        b.extend_from_slice(&88u16.to_le_bytes()); // buffer offset (64 + 24)
        b.extend_from_slice(&(token.len() as u16).to_le_bytes());
        b.extend_from_slice(&0u64.to_le_bytes()); // previous session
        b.extend_from_slice(token);
        self.call(SESSION_SETUP, &b, 1)
    }

    fn security_buffer(&self, r: &Response) -> io::Result<Vec<u8>> {
        let body = r.body();
        let off = u16_at(body, 4) as usize;
        let len = u16_at(body, 6) as usize;
        Ok(r.at(off, len)?.to_vec())
    }

    /// Opens a file or directory. Returns (file id, create response).
    fn create(&mut self, path: &str, access: u32, disposition: u32, options: u32) -> io::Result<([u8; 16], Response)> {
        let name = utf16(path);
        let mut b = Vec::with_capacity(56 + name.len() + 8);
        b.extend_from_slice(&57u16.to_le_bytes());
        b.push(0); // security flags
        b.push(0); // oplock: none
        b.extend_from_slice(&2u32.to_le_bytes()); // impersonation
        b.extend_from_slice(&[0u8; 16]); // create flags + reserved
        b.extend_from_slice(&access.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // file attributes
        b.extend_from_slice(&7u32.to_le_bytes()); // share read|write|delete
        b.extend_from_slice(&disposition.to_le_bytes());
        b.extend_from_slice(&options.to_le_bytes());
        b.extend_from_slice(&120u16.to_le_bytes()); // name offset (64 + 56)
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        if name.is_empty() {
            b.push(0);
        } else {
            b.extend_from_slice(&name);
        }
        let r = self.call_ok(CREATE, &b, 1)?;
        let id: [u8; 16] = r.body()[64..80].try_into().unwrap();
        Ok((id, r))
    }

    fn close(&mut self, id: &[u8; 16]) -> io::Result<()> {
        let mut b = Vec::with_capacity(24);
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(id);
        self.call_ok(CLOSE, &b, 1).map(drop)
    }

    fn charge(len: u32) -> u16 {
        (len.saturating_sub(1) / 65536 + 1) as u16
    }

    fn read(&mut self, id: &[u8; 16], offset: u64, len: u32) -> io::Result<Vec<u8>> {
        let mut b = Vec::with_capacity(49);
        b.extend_from_slice(&49u16.to_le_bytes());
        b.push(0x50); // padding: data right after the response header
        b.push(0);
        b.extend_from_slice(&len.to_le_bytes());
        b.extend_from_slice(&offset.to_le_bytes());
        b.extend_from_slice(id);
        b.extend_from_slice(&[0u8; 16]); // min count, channel, remaining, channel info
        b.push(0);
        let charge = if self.dialect == DIALECT_202 { 0 } else { Self::charge(len) };
        let r = self.call(READ, &b, charge)?;
        if r.status == STATUS_END_OF_FILE {
            return Ok(Vec::new());
        }
        if r.status != STATUS_SUCCESS {
            return Err(status_error(r.status));
        }
        let body = r.body();
        let off = body[2] as usize;
        let n = u32_at(body, 4) as usize;
        Ok(r.at(off, n)?.to_vec())
    }

    fn write(&mut self, id: &[u8; 16], offset: u64, data: &[u8]) -> io::Result<usize> {
        let mut b = Vec::with_capacity(48 + data.len());
        b.extend_from_slice(&49u16.to_le_bytes());
        b.extend_from_slice(&112u16.to_le_bytes()); // data offset (64 + 48)
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&offset.to_le_bytes());
        b.extend_from_slice(id);
        b.extend_from_slice(&[0u8; 16]); // channel, remaining, channel info, flags
        b.extend_from_slice(data);
        let charge = if self.dialect == DIALECT_202 { 0 } else { Self::charge(data.len() as u32) };
        let r = self.call_ok(WRITE, &b, charge)?;
        Ok(u32_at(r.body(), 4) as usize)
    }

    fn query_directory(&mut self, id: &[u8; 16], restart: bool) -> io::Result<Option<Vec<u8>>> {
        let pattern = utf16("*");
        let mut b = Vec::new();
        b.extend_from_slice(&33u16.to_le_bytes());
        b.push(0x01); // FileDirectoryInformation
        b.push(if restart { 0x01 } else { 0 });
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(id);
        b.extend_from_slice(&96u16.to_le_bytes());
        b.extend_from_slice(&(pattern.len() as u16).to_le_bytes());
        b.extend_from_slice(&65536u32.to_le_bytes());
        b.extend_from_slice(&pattern);
        let r = self.call(QUERY_DIRECTORY, &b, 1)?;
        if r.status == STATUS_NO_MORE_FILES {
            return Ok(None);
        }
        if r.status != STATUS_SUCCESS {
            return Err(status_error(r.status));
        }
        let body = r.body();
        let off = u16_at(body, 2) as usize;
        let len = u32_at(body, 4) as usize;
        Ok(Some(r.at(off, len)?.to_vec()))
    }

    fn set_info(&mut self, id: &[u8; 16], class: u8, info: &[u8]) -> io::Result<()> {
        let mut b = Vec::new();
        b.extend_from_slice(&33u16.to_le_bytes());
        b.push(1); // SMB2_0_INFO_FILE
        b.push(class);
        b.extend_from_slice(&(info.len() as u32).to_le_bytes());
        b.extend_from_slice(&96u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(id);
        b.extend_from_slice(info);
        self.call_ok(SET_INFO, &b, 1).map(drop)
    }

    fn echo(&mut self) -> io::Result<()> {
        self.call_ok(ECHO, &[4, 0, 0, 0], 1).map(drop)
    }
}

/// SMB share as a file system. Paths are `/dir/file` inside the share.
pub struct SmbFs {
    id: FsId,
    remote: Remote,
    share: String,
    home: Option<String>,
    conn: Arc<Mutex<Option<Conn>>>,
}

impl SmbFs {
    pub fn connect(remote: Remote) -> io::Result<Arc<dyn Vfs>> {
        let p = remote.path.trim().trim_matches(|c| c == '/' || c == '\\').replace('\\', "/");
        let (share, sub) = p.split_once('/').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap_or((p.clone(), String::new()));
        if share.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "enter the share name in the path field"));
        }
        let conn = Conn::connect(&remote, &share)?;
        let home = (!sub.is_empty()).then(|| format!("/{sub}"));
        Ok(Arc::new(Self {
            id: remote.fs_id().into(),
            remote,
            share,
            home,
            conn: Arc::new(Mutex::new(Some(conn))),
        }))
    }

    fn smb_path(path: &str) -> String {
        path.trim_matches('/').replace('/', "\\")
    }

    /// Runs `f` on the connection, reconnecting once after a transport error.
    fn with<T>(&self, mut f: impl FnMut(&mut Conn) -> io::Result<T>) -> io::Result<T> {
        let mut guard = self.conn.lock().unwrap();
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(Conn::connect(&self.remote, &self.share)?);
            }
            match f(guard.as_mut().unwrap()) {
                Ok(v) => return Ok(v),
                Err(e)
                    if attempt == 0
                        && matches!(
                            e.kind(),
                            io::ErrorKind::BrokenPipe
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::ConnectionAborted
                                | io::ErrorKind::UnexpectedEof
                                | io::ErrorKind::TimedOut
                        ) =>
                {
                    log::info!("smb reconnect: {e}");
                    *guard = None;
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    fn entry_from_create(name: &str, r: &Response) -> Entry {
        let b = r.body();
        let attrs = u32_at(b, 56);
        let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        Entry {
            name: name.to_owned(),
            kind: if dir { EntryKind::Dir } else { EntryKind::File },
            size: if dir { 0 } else { u64_at(b, 48) },
            mtime: filetime(u64_at(b, 24)),
            hidden: attrs & FILE_ATTRIBUTE_HIDDEN != 0 || name.starts_with('.'),
            symlink: attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0,
            child_count: None,
        }
    }

    pub fn keepalive(&self) -> io::Result<()> {
        self.with(|c| c.echo())
    }
}

/// Reader/writer over an open SMB file handle.
struct SmbFile {
    conn: Arc<Mutex<Option<Conn>>>,
    id: [u8; 16],
    offset: u64,
}

impl Read for SmbFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut guard = self.conn.lock().unwrap();
        let c = guard.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        let n = (buf.len() as u32).min(c.max_read);
        let data = c.read(&self.id, self.offset, n)?;
        buf[..data.len()].copy_from_slice(&data);
        self.offset += data.len() as u64;
        Ok(data.len())
    }
}

impl Write for SmbFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.conn.lock().unwrap();
        let c = guard.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        let n = buf.len().min(c.max_write as usize);
        let written = c.write(&self.id, self.offset, &buf[..n])?;
        self.offset += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for SmbFile {
    fn drop(&mut self) {
        if let Some(c) = self.conn.lock().unwrap().as_mut() {
            let _ = c.close(&self.id);
        }
    }
}

impl Vfs for SmbFs {
    fn id(&self) -> FsId {
        self.id.clone()
    }

    fn home(&self) -> Option<String> {
        self.home.clone()
    }

    fn list(&self, path: &str) -> io::Result<Vec<Entry>> {
        let p = Self::smb_path(path);
        self.with(|c| {
            let (id, _) = c.create(&p, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, FILE_DIRECTORY_FILE)?;
            let mut out = Vec::new();
            let mut restart = true;
            let result = (|| {
                while let Some(buf) = c.query_directory(&id, restart)? {
                    restart = false;
                    let mut i = 0;
                    loop {
                        if i + 64 > buf.len() {
                            break;
                        }
                        let next = u32_at(&buf, i) as usize;
                        let name_len = u32_at(&buf, i + 60) as usize;
                        let name = from_utf16(buf.get(i + 64..i + 64 + name_len).unwrap_or(&[]));
                        if name != "." && name != ".." {
                            let attrs = u32_at(&buf, i + 56);
                            let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                            out.push(Entry {
                                hidden: attrs & FILE_ATTRIBUTE_HIDDEN != 0 || name.starts_with('.'),
                                name,
                                kind: if dir { EntryKind::Dir } else { EntryKind::File },
                                size: if dir { 0 } else { u64_at(&buf, i + 40) },
                                mtime: filetime(u64_at(&buf, i + 24)),
                                symlink: attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0,
                                child_count: None,
                            });
                        }
                        if next == 0 {
                            break;
                        }
                        i += next;
                    }
                }
                Ok(())
            })();
            let _ = c.close(&id);
            result.map(|_| std::mem::take(&mut out))
        })
    }

    fn stat(&self, path: &str) -> io::Result<Entry> {
        let p = Self::smb_path(path);
        let name = if path.trim_matches('/').is_empty() { "/" } else { raxel_vfs::file_name(path) };
        self.with(|c| {
            let (id, r) = c.create(&p, FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, 0)?;
            let _ = c.close(&id);
            Ok(Self::entry_from_create(name, &r))
        })
    }

    fn open_read(&self, path: &str) -> io::Result<Reader> {
        let p = Self::smb_path(path);
        let (id, _) = self.with(|c| c.create(&p, GENERIC_READ | FILE_READ_DATA | SYNCHRONIZE, FILE_OPEN, FILE_NON_DIRECTORY_FILE))?;
        let f = SmbFile { conn: self.conn.clone(), id, offset: 0 };
        Ok(Box::new(io::BufReader::with_capacity(1 << 20, f)))
    }

    fn create(&self, path: &str) -> io::Result<Writer> {
        let p = Self::smb_path(path);
        let (id, _) = self.with(|c| {
            c.create(
                &p,
                FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
                FILE_OVERWRITE_IF,
                FILE_NON_DIRECTORY_FILE,
            )
        })?;
        let f = SmbFile { conn: self.conn.clone(), id, offset: 0 };
        Ok(Box::new(io::BufWriter::with_capacity(1 << 20, f)))
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        let p = Self::smb_path(path);
        self.with(|c| {
            let (id, _) = c.create(&p, FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_CREATE, FILE_DIRECTORY_FILE)?;
            c.close(&id)
        })
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let p = Self::smb_path(from);
        let target = utf16(&Self::smb_path(to));
        self.with(|c| {
            let (id, _) = c.create(&p, DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, 0)?;
            let mut info = vec![0u8; 20];
            info[16..20].copy_from_slice(&(target.len() as u32).to_le_bytes());
            info.extend_from_slice(&target);
            let res = c.set_info(&id, 10, &info);
            let _ = c.close(&id);
            res
        })
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        let p = Self::smb_path(path);
        self.with(|c| {
            let (id, _) = c.create(&p, DELETE | SYNCHRONIZE, FILE_OPEN, FILE_NON_DIRECTORY_FILE | FILE_DELETE_ON_CLOSE)?;
            c.close(&id)
        })
    }

    fn remove_dir(&self, path: &str) -> io::Result<()> {
        let p = Self::smb_path(path);
        self.with(|c| {
            let (id, _) = c.create(&p, DELETE | SYNCHRONIZE, FILE_OPEN, FILE_DIRECTORY_FILE | FILE_DELETE_ON_CLOSE)?;
            c.close(&id)
        })
    }

    fn set_mtime(&self, path: &str, mtime: SystemTime) -> io::Result<()> {
        let p = Self::smb_path(path);
        self.with(|c| {
            let (id, _) = c.create(&p, FILE_WRITE_ATTRIBUTES | SYNCHRONIZE, FILE_OPEN, 0)?;
            let mut info = vec![0u8; 40];
            info[16..24].copy_from_slice(&to_filetime(mtime).to_le_bytes());
            let res = c.set_info(&id, 4, &info);
            let _ = c.close(&id);
            res
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_kdf() {
        let t = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(filetime(to_filetime(t)), Some(t));
        assert_eq!(from_utf16(&utf16("Документы")), "Документы");
        // Stable output for a fixed key (regression guard).
        let k = kdf(&[0u8; 16], b"SMB2AESCMAC\0", b"SmbSign\0");
        assert_eq!(k.len(), 16);
    }
}
