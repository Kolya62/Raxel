// SPDX-License-Identifier: GPL-3.0-or-later

//! Round-trip tests against real servers. Run with
//! `RAXEL_NET_TEST=1 cargo test -p raxel-net -- --ignored` after starting the
//! containers described in `docs/testing.md`.

use std::io::{Read, Write};

use raxel_net::{Kind, Remote, connect};

fn remote(kind: Kind, port: u16, path: &str) -> Remote {
    Remote {
        id: port as u64,
        name: String::new(),
        kind,
        host: "127.0.0.1".into(),
        port,
        user: "raxel".into(),
        password: "raxel".into(),
        path: path.into(),
        insecure: true,
    }
}

fn roundtrip(r: Remote, dir: &str) {
    let fs = connect(&r).unwrap_or_else(|e| panic!("{:?}: connect: {e}", r.kind));
    let dir = if dir.is_empty() { fs.home().unwrap_or_else(|| "/".into()) } else { dir.to_owned() };
    let base = format!("{}/raxel-test", dir.trim_end_matches('/'));
    let _ = fs.remove_file(&format!("{base}/b.txt"));
    let _ = fs.remove_dir(&base);
    fs.mkdir(&base).unwrap();
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    {
        let mut w = fs.create(&format!("{base}/a.txt")).unwrap();
        w.write_all(&data).unwrap();
        w.flush().unwrap();
    }
    let list = fs.list(&base).unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].size, data.len() as u64);
    let mut back = Vec::new();
    fs.open_read(&format!("{base}/a.txt")).unwrap().read_to_end(&mut back).unwrap();
    assert_eq!(back, data);
    fs.rename(&format!("{base}/a.txt"), &format!("{base}/b.txt")).unwrap();
    assert!(fs.stat(&format!("{base}/b.txt")).is_ok());
    fs.remove_file(&format!("{base}/b.txt")).unwrap();
    fs.remove_dir(&base).unwrap();
}

#[test]
#[ignore]
fn ftp() {
    roundtrip(remote(Kind::Ftp, 21, ""), "");
}

#[test]
#[ignore]
fn sftp() {
    roundtrip(remote(Kind::Sftp, 22, ""), "/upload");
}

#[test]
#[ignore]
fn webdav() {
    roundtrip(remote(Kind::WebDav, 8088, ""), "/");
}

#[test]
#[ignore]
fn smb() {
    roundtrip(remote(Kind::Smb, 445, "share"), "/");
}
