// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use raxel_core::sort::{SortKey, SortOrder};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub grid: bool,
    pub sort_key: u8,
    pub sort_desc: bool,
    pub folders_first: bool,
    pub show_hidden: bool,
    pub theme: ThemeMode,
    /// 0 = dd.mm.yyyy, 1 = yyyy-mm-dd, 2 = mm/dd/yyyy
    pub date_format: u8,
    pub bookmarks: Vec<String>,
    pub player_gestures: bool,
    pub root: bool,
    /// Paired with Wireless debugging: reconnect at start.
    pub adb: bool,
    pub eq_enabled: bool,
    pub eq: [f32; raxel_media::BANDS],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            grid: false,
            sort_key: 0,
            sort_desc: false,
            folders_first: true,
            show_hidden: false,
            theme: ThemeMode::System,
            date_format: 0,
            bookmarks: Vec::new(),
            player_gestures: true,
            root: false,
            adb: false,
            eq_enabled: false,
            eq: [0.0; raxel_media::BANDS],
        }
    }
}

impl Settings {
    fn file() -> PathBuf {
        crate::platform::data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match serde_json::to_vec_pretty(self) {
            Ok(b) => {
                if let Err(e) = std::fs::write(&path, b) {
                    log::warn!("save settings: {e}");
                }
            }
            Err(e) => log::warn!("serialize settings: {e}"),
        }
    }

    pub fn sort_order(&self) -> SortOrder {
        SortOrder {
            key: match self.sort_key {
                1 => SortKey::Date,
                2 => SortKey::Size,
                3 => SortKey::Type,
                _ => SortKey::Name,
            },
            descending: self.sort_desc,
            folders_first: self.folders_first,
        }
    }

    pub fn format_date(&self, t: std::time::SystemTime) -> String {
        let dt: chrono::DateTime<chrono::Local> = t.into();
        match self.date_format {
            1 => dt.format("%Y-%m-%d").to_string(),
            2 => dt.format("%m/%d/%Y").to_string(),
            _ => dt.format("%d.%m.%Y").to_string(),
        }
    }

    pub fn format_datetime(&self, t: std::time::SystemTime) -> String {
        let dt: chrono::DateTime<chrono::Local> = t.into();
        format!("{} {}", self.format_date(t), dt.format("%H:%M"))
    }
}
