// SPDX-License-Identifier: GPL-3.0-or-later

//! Popup menus (overflow "⋮" and the selection "More" sheet).

use egui::{Id, pos2};
use raxel_core::filetype::{self, FileKind};
use raxel_vfs::VPath;

use super::dialogs::Dialog;
use super::icons;
use super::widgets::{self, bar_height};
use crate::app::{Core, Menu, Nav, Page};
use crate::i18n::s;

enum Item {
    NewFolder,
    NewFile,
    SelectAll,
    Refresh,
    FolderProperties,
    Bookmark(bool),
    SortView,
    Settings,
    Analyze,
    Compress,
    Extract,
    ExtractCurrent,
    OpenWith,
    SelProperties,
}

pub fn show(ctx: &egui::Context, core: &mut Core, page: Option<&mut Page>) {
    let Some(menu) = core.menu else { return };
    let p = core.p;
    let browser = match page {
        Some(Page::Browser(b)) => Some(b),
        _ => None,
    };

    let mut items: Vec<(char, &str, Item)> = Vec::new();
    match menu {
        Menu::HomeOverflow => {
            items.push((icons::PIE_CHART, s().analyze, Item::Analyze));
            items.push((icons::SETTINGS, s().settings, Item::Settings));
            items.push((icons::REFRESH, s().refresh, Item::Refresh));
        }
        Menu::BrowserOverflow => {
            let in_dir = browser.as_ref().is_some_and(|b| b.current_dir().is_some() && !b.read_only());
            if in_dir {
                items.push((icons::NEW_FOLDER, s().new_folder, Item::NewFolder));
                items.push((icons::NOTE_ADD, s().new_file, Item::NewFile));
            }
            if browser.as_ref().and_then(|b| b.current_dir()).is_some_and(|d| d.fs.starts_with("arc:")) {
                items.push((icons::UNARCHIVE, s().extract, Item::ExtractCurrent));
            }
            items.push((icons::SELECT_ALL, s().select_all, Item::SelectAll));
            items.push((icons::SORT, s().sort_by, Item::SortView));
            items.push((icons::REFRESH, s().refresh, Item::Refresh));
            if let Some(dir) = browser.as_ref().and_then(|b| b.current_dir()) {
                let marked = core.settings.bookmarks.contains(&dir.path);
                items.push((
                    if marked { icons::BOOKMARK } else { icons::BOOKMARK_BORDER },
                    if marked { s().remove_bookmark } else { s().add_bookmark },
                    Item::Bookmark(marked),
                ));
            }
            if in_dir {
                items.push((icons::INFO, s().properties, Item::FolderProperties));
            }
        }
        Menu::SelectionMore => {
            if let Some(b) = &browser {
                let sel = b.selected_items();
                let single_file = sel.len() == 1 && !sel[0].e.is_dir();
                let is_archive = single_file && filetype::kind_of(&sel[0].e.name, false) == FileKind::Archive;
                if single_file {
                    items.push((icons::OPEN_IN_NEW, s().open_with, Item::OpenWith));
                }
                let local = b.current_dir().is_some_and(|d| &*d.fs == raxel_vfs::LocalFs::ID);
                if is_archive && local {
                    items.push((icons::UNARCHIVE, s().extract, Item::Extract));
                }
                if !b.read_only() && b.current_dir().is_some() {
                    items.push((icons::ARCHIVE, s().compress, Item::Compress));
                }
                if sel.len() == 1 && sel[0].e.is_dir() {
                    let path = sel[0].key();
                    let marked = core.settings.bookmarks.contains(&path);
                    items.push((
                        if marked { icons::BOOKMARK } else { icons::BOOKMARK_BORDER },
                        if marked { s().remove_bookmark } else { s().add_bookmark },
                        Item::Bookmark(marked),
                    ));
                }
                items.push((icons::INFO, s().properties, Item::SelProperties));
            }
        }
    }

    let content = ctx.content_rect();
    let width = 248.0;
    let height = items.len() as f32 * 48.0 + 16.0;
    let pos = match menu {
        Menu::SelectionMore => pos2(content.right() - width - 8.0, content.bottom() - core.inset_bottom - 72.0 - height),
        _ => pos2(content.right() - width - 8.0, content.top() + core.inset_top + bar_height() * 0.25),
    };

    let mut chosen = None;
    let area = egui::Area::new(Id::new("popup-menu")).fixed_pos(pos).order(egui::Order::Foreground);
    let resp = egui::Modal::new(Id::new("popup-menu-modal"))
        .area(area)
        .backdrop_color(egui::Color32::from_black_alpha(20))
        .frame(egui::Frame::new().fill(p.surface).corner_radius(14).inner_margin(egui::Margin::same(8)).shadow(egui::epaint::Shadow {
            offset: [0, 4],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(50),
        }))
        .show(ctx, |ui| {
            ui.set_width(width - 16.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (icon, label, _)) in items.iter().enumerate() {
                if widgets::menu_row(ui, Some(*icon), label, &p).clicked() {
                    chosen = Some(i);
                }
            }
        });
    if resp.should_close() {
        core.menu = None;
    }
    let Some(i) = chosen else { return };
    core.menu = None;
    let item = items.swap_remove(i).2;
    let mut browser = browser;
    match item {
        Item::NewFolder | Item::NewFile => {
            if let Some(dir) = browser.as_ref().and_then(|b| b.current_dir()) {
                core.dialog = Some(Dialog::new_item(dir.clone(), matches!(item, Item::NewFolder)));
            }
        }
        Item::SelectAll => {
            if let Some(b) = browser.as_deref_mut() {
                b.select_all();
            }
        }
        Item::Refresh => {
            core.refresh_volumes();
            if let Some(b) = browser.as_deref_mut() {
                b.reload(core);
            }
        }
        Item::SortView => core.dialog = Some(Dialog::SortView),
        Item::FolderProperties => {
            if let Some(dir) = browser.as_ref().and_then(|b| b.current_dir()).cloned() {
                let pr = super::dialogs::Properties::start(vec![dir], core);
                core.dialog = Some(Dialog::Properties(pr));
            }
        }
        Item::SelProperties => {
            if let Some(b) = &browser {
                b.properties(core);
            }
        }
        Item::Bookmark(marked) => {
            if let Some(b) = &browser {
                let path = match menu {
                    Menu::SelectionMore => b.selected_paths().first().map(|p| p.path.clone()),
                    _ => b.current_dir().map(|d| d.path.clone()),
                };
                if let Some(path) = path {
                    if marked {
                        core.settings.bookmarks.retain(|x| *x != path);
                    } else {
                        core.settings.bookmarks.push(path);
                    }
                    core.save_settings();
                }
            }
        }
        Item::OpenWith => {
            if let Some(b) = &browser {
                if let Some(path) = b.selected_paths().first().cloned() {
                    core.open_with(&path);
                }
            }
        }
        Item::Settings => core.nav.push(Nav::Push(Page::Settings)),
        Item::Analyze => core.nav.push(Nav::Push(Page::Analyzer)),
        Item::ExtractCurrent => {
            if let Some(dir) = browser.as_ref().and_then(|b| b.current_dir()) {
                let archive = VPath::local(dir.fs[4..].to_owned());
                core.dialog = Some(Dialog::extract(archive));
            }
        }
        Item::Extract => {
            if let Some(b) = browser.as_deref_mut() {
                if let Some(archive) = b.selected_paths().into_iter().next() {
                    b.selected.clear();
                    core.dialog = Some(Dialog::extract(archive));
                }
            }
        }
        Item::Compress => {
            if let Some(b) = browser.as_deref_mut() {
                let sources = b.selected_paths();
                if let (Some(dir), Some(first)) = (b.current_dir().cloned(), sources.first()) {
                    let stem = if sources.len() == 1 {
                        raxel_vfs::split_ext(first.name()).0.to_owned()
                    } else {
                        dir.name().to_owned()
                    };
                    b.selected.clear();
                    core.dialog = Some(Dialog::Compress(Box::new(super::dialogs::CompressForm::new(sources, dir, format!("{stem}.zip")))));
                }
            }
        }
    }
}
