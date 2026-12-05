# Testing

## Unit tests

```bash
cargo test --workspace --exclude raxel-app
```

## Network back-ends against real servers

The integration tests in `crates/raxel-net/tests/servers.rs` are ignored by
default. Start the servers (host networking; bridge networking is not
required), then run them:

```bash
docker run -d --rm --network host --name raxel-ftp -e USERS="raxel|raxel" -e ADDRESS=127.0.0.1 delfer/alpine-ftp-server
docker run -d --rm --network host --name raxel-sftp atmoz/sftp raxel:raxel:::upload
docker run -d --rm --network host --name raxel-dav rclone/rclone serve webdav /data --addr 127.0.0.1:8088 --user raxel --pass raxel
docker run -d --rm --network host --name raxel-smb dperson/samba -u "raxel;raxel" -s "share;/share;yes;no;no;raxel" -p
cargo test -p raxel-net --test servers -- --ignored --test-threads=1
docker stop raxel-ftp raxel-sftp raxel-dav raxel-smb
```

The FTP, SFTP and SMB containers listen on all interfaces (ports 21, 22, 445);
stop them when done.

## UI on the desktop

```bash
cargo run -p raxel-app --features desktop
```

Developer switches (desktop only):

| Variable | Effect |
|---|---|
| `RAXEL_LANG=ru` / `en` | UI language |
| `RAXEL_START=<dir>` | open a folder at start |
| `RAXEL_PAGE=albums\|recent\|settings\|analyzer\|remotes\|remote:<id>\|audio:<file>\|viewer:<file>\|archive:<file>` | open a screen |
| `RAXEL_SHOT=out.png` (+ `RAXEL_SHOT_FRAMES=n`) | save a screenshot after *n* frames and exit |

## On a device

```bash
cd android && ./gradlew assembleDebug
adb install -r -t app/build/outputs/apk/debug/app-debug.apk
adb shell run-as app.raxel cat /data/user/0/app.raxel/files/raxel.log
```

Some vendor ROMs (HyperOS/MIUI) hide third-party logcat output, so the app
also writes its log to `files/raxel.log`.
