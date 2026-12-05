// SPDX-License-Identifier: GPL-3.0-or-later

//! Desktop-only helpers for UI development:
//! `RAXEL_SHOT=out.png` saves a screenshot after a few frames and exits.

use std::sync::atomic::{AtomicU32, Ordering};

static FRAME: AtomicU32 = AtomicU32::new(0);

pub fn tick(ctx: &egui::Context) {
    let Ok(path) = std::env::var("RAXEL_SHOT") else { return };
    let n = FRAME.fetch_add(1, Ordering::Relaxed);
    let wait: u32 = std::env::var("RAXEL_SHOT_FRAMES").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    if n == wait {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    ctx.request_repaint();
    let shot = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(img) = shot {
        let [w, h] = img.size;
        let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
        if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
            if let Err(e) = buf.save(&path) {
                log::error!("save screenshot: {e}");
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// `RAXEL_START=<dir>` opens a folder; `RAXEL_PAGE=albums|recent|viewer:<file>` opens other screens.
pub fn start_page(core: &mut crate::app::Core) {
    use crate::app::{Nav, Page};
    use raxel_vfs::VPath;
    if let Ok(start) = std::env::var("RAXEL_START") {
        core.nav.push(Nav::OpenDir(VPath::local(start)));
    }
    match std::env::var("RAXEL_PAGE").as_deref() {
        Ok("albums") => {
            let a = crate::ui::albums::Albums::new(raxel_core::filetype::Category::Images, "Фото".into(), core);
            core.nav.push(Nav::Push(Page::Albums(a)));
        }
        Ok("recent") => core.nav.push(Nav::Open(crate::ui::browser::Source::List {
            title: "Новые файлы".into(),
            icon: crate::ui::icons::SCHEDULE,
            kind: crate::ui::browser::ListKind::Recent,
        })),
        Ok("settings") => core.nav.push(Nav::Push(Page::Settings)),
        Ok("analyzer") => core.nav.push(Nav::Push(Page::Analyzer)),
        Ok(v) if v.starts_with("audio:") => {
            let path = VPath::local(&v[6..]);
            crate::ui::audio::play(core, vec![path], 0);
        }
        Ok("drawer") => core.drawer_open = true,
        Ok(v) if v.starts_with("compress:") => {
            let src = VPath::local(&v[9..]);
            let dir = src.parent().unwrap();
            core.dialog = Some(crate::ui::dialogs::Dialog::Compress(Box::new(crate::ui::dialogs::CompressForm::new(vec![src], dir, "архив.zip".into()))));
        }
        Ok(v) if v.starts_with("extract:") => {
            core.dialog = Some(crate::ui::dialogs::Dialog::extract(VPath::local(&v[8..])));
        }
        Ok("remotes") => core.nav.push(Nav::Push(Page::Remotes(Default::default()))),
        Ok(v) if v.starts_with("remote:") => {
            let id: u64 = v[7..].parse().unwrap_or(0);
            if let Some(r) = core.remotes.iter().find(|r| r.id == id).cloned() {
                crate::ui::remote::connect(core, r);
            }
        }
        Ok(v) if v.starts_with("text:") => {
            let page = crate::ui::text::TextPage::new(VPath::local(&v[5..]), core);
            core.nav.push(Nav::Push(Page::Text(Box::new(page))));
        }
        Ok(v) if v.starts_with("archive:") => core.open_archive(&v[8..], None),
        Ok(v) if v.starts_with("viewer:") => {
            let path = VPath::local(&v[7..]);
            core.nav.push(Nav::Push(Page::Image(Box::new(crate::ui::viewer::ImageViewer::new(vec![path], 0)))));
        }
        _ => {}
    }
}
