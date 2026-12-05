// SPDX-License-Identifier: GPL-3.0-or-later

//! "Access from PC": an FTP server exposing a local folder on the LAN.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use libunftp::ServerBuilder;
use libunftp::options::Shutdown;
use tokio::sync::oneshot;
use unftp_core::auth::{AuthenticationError, Authenticator, Credentials, Principal};
use unftp_sbe_fs::Filesystem;

#[derive(Debug)]
struct Auth {
    user: String,
    password: String,
}

#[async_trait::async_trait]
impl Authenticator for Auth {
    async fn authenticate(&self, username: &str, creds: &Credentials) -> Result<Principal, AuthenticationError> {
        if self.password.is_empty() {
            // Anonymous mode: any login is accepted.
            return Ok(Principal { username: username.to_owned() });
        }
        if username != self.user {
            return Err(AuthenticationError::BadUser);
        }
        if creds.password.as_deref() != Some(self.password.as_str()) {
            // Slow down guessing.
            tokio::time::sleep(Duration::from_millis(500)).await;
            return Err(AuthenticationError::BadPassword);
        }
        Ok(Principal { username: username.to_owned() })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub root: PathBuf,
    pub port: u16,
    pub user: String,
    /// Empty = anonymous access.
    pub password: String,
}

/// A running server; dropping it stops the server.
pub struct FtpServer {
    pub config: Config,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FtpServer {
    pub fn start(config: Config) -> io::Result<Self> {
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<io::Result<()>>();
        let cfg = config.clone();
        let thread = std::thread::Builder::new().name("ftpd".into()).spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            rt.block_on(async move {
                // Check the port first so the UI gets a clear error.
                match tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await {
                    Ok(l) => drop(l),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                }
                let root = cfg.root.clone();
                let auth = Arc::new(Auth { user: cfg.user.clone(), password: cfg.password.clone() });
                let server = ServerBuilder::with_authenticator(
                    Box::new(move || Filesystem::new(root.clone()).expect("ftp root")),
                    auth,
                )
                .greeting("Raxel FTP")
                .passive_ports(50000..=50100)
                .idle_session_timeout(600)
                .shutdown_indicator(async move {
                    let _ = stop_rx.await;
                    Shutdown::new().grace_period(Duration::from_secs(2))
                })
                .build();
                let server = match server {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(io::Error::other(e.to_string())));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                if let Err(e) = server.listen(format!("0.0.0.0:{}", cfg.port)).await {
                    log::error!("ftp server: {e}");
                }
            });
        })?;
        ready_rx.recv().map_err(|e| io::Error::other(e.to_string()))??;
        Ok(Self { config, stop: Some(stop_tx), thread: Some(thread) })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FtpServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// IPv4 addresses of this device's network interfaces (for showing `ftp://ip:port`).
pub fn local_ipv4() -> Vec<std::net::Ipv4Addr> {
    // Connecting a UDP socket picks the outgoing interface without sending anything.
    let mut out = Vec::new();
    if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if s.connect("192.168.0.1:9").is_ok() {
            if let Ok(std::net::SocketAddr::V4(a)) = s.local_addr() {
                if !a.ip().is_unspecified() {
                    out.push(*a.ip());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_stop() {
        let dir = std::env::temp_dir();
        let mut s = FtpServer::start(Config { root: dir, port: 2199, user: "u".into(), password: "p".into() }).unwrap();
        // Port is in use while running.
        assert!(std::net::TcpStream::connect(("127.0.0.1", 2199)).is_ok());
        s.stop();
    }
}
