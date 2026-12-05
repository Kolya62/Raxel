// SPDX-License-Identifier: GPL-3.0-or-later

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use raxel_core::filetype::FileKind;

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub bar: Color32,
    pub bar_text: Color32,
    pub bg: Color32,
    pub surface: Color32,
    pub divider: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub selection: Color32,
    pub danger: Color32,
    pub folder: Color32,
    pub folder_tab: Color32,
    pub scrim: Color32,
}

pub const LIGHT: Palette = Palette {
    dark: false,
    bar: Color32::from_rgb(0x1E, 0x2A, 0x3A),
    bar_text: Color32::WHITE,
    bg: Color32::from_rgb(0xF6, 0xF7, 0xF9),
    surface: Color32::WHITE,
    divider: Color32::from_rgb(0xE3, 0xE6, 0xEA),
    text: Color32::from_rgb(0x1B, 0x1F, 0x24),
    text_dim: Color32::from_rgb(0x6B, 0x74, 0x80),
    accent: Color32::from_rgb(0x2F, 0x7D, 0xF6),
    accent_soft: Color32::from_rgb(0xE3, 0xEE, 0xFF),
    selection: Color32::from_rgb(0xDC, 0xE8, 0xFD),
    danger: Color32::from_rgb(0xE5, 0x48, 0x4D),
    folder: Color32::from_rgb(0x5B, 0x8D, 0xEF),
    folder_tab: Color32::from_rgb(0x44, 0x73, 0xD4),
    scrim: Color32::from_rgba_premultiplied(0, 0, 0, 110),
};

pub const DARK: Palette = Palette {
    dark: true,
    bar: Color32::from_rgb(0x15, 0x1B, 0x24),
    bar_text: Color32::from_rgb(0xE6, 0xE9, 0xED),
    bg: Color32::from_rgb(0x0F, 0x13, 0x18),
    surface: Color32::from_rgb(0x17, 0x1C, 0x23),
    divider: Color32::from_rgb(0x26, 0x2D, 0x36),
    text: Color32::from_rgb(0xE6, 0xE9, 0xED),
    text_dim: Color32::from_rgb(0x8B, 0x95, 0xA1),
    accent: Color32::from_rgb(0x5A, 0x9B, 0xFF),
    accent_soft: Color32::from_rgb(0x1C, 0x2B, 0x44),
    selection: Color32::from_rgb(0x1F, 0x33, 0x55),
    danger: Color32::from_rgb(0xFF, 0x63, 0x69),
    folder: Color32::from_rgb(0x4C, 0x7F, 0xE0),
    folder_tab: Color32::from_rgb(0x39, 0x66, 0xC2),
    scrim: Color32::from_rgba_premultiplied(0, 0, 0, 150),
};

/// Accent color for a file type: used for file tiles and category tiles.
pub fn kind_color(kind: FileKind) -> Color32 {
    match kind {
        FileKind::Folder => LIGHT.folder,
        FileKind::Image => Color32::from_rgb(0x8E, 0x5B, 0xD9),
        FileKind::Audio => Color32::from_rgb(0x12, 0xA5, 0x94),
        FileKind::Video => Color32::from_rgb(0xE5, 0x48, 0x4D),
        FileKind::Text => Color32::from_rgb(0x60, 0x70, 0x80),
        FileKind::Document => Color32::from_rgb(0x2F, 0x7D, 0xF6),
        FileKind::Spreadsheet => Color32::from_rgb(0x2E, 0x9E, 0x58),
        FileKind::Presentation => Color32::from_rgb(0xF0, 0x7A, 0x2A),
        FileKind::Pdf => Color32::from_rgb(0xD9, 0x3A, 0x3A),
        FileKind::Archive => Color32::from_rgb(0xB7, 0x83, 0x2F),
        FileKind::Apk => Color32::from_rgb(0x3D, 0xAA, 0x5C),
        FileKind::Code => Color32::from_rgb(0x58, 0x65, 0xF2),
        FileKind::Ebook => Color32::from_rgb(0xA0, 0x62, 0x2D),
        FileKind::Font => Color32::from_rgb(0x6E, 0x56, 0xCF),
        FileKind::Other => Color32::from_rgb(0x7A, 0x85, 0x92),
    }
}

/// Mixes `c` with `base` (alpha 0..=1 of `c`).
pub fn tint(c: Color32, base: Color32, alpha: f32) -> Color32 {
    let m = |a: u8, b: u8| (a as f32 * alpha + b as f32 * (1.0 - alpha)).round() as u8;
    Color32::from_rgb(m(c.r(), base.r()), m(c.g(), base.g()), m(c.b(), base.b()))
}

pub const MEDIUM: &str = "medium";
pub const ICONS: &str = "icons";

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

pub fn install_fonts(ctx: &egui::Context) {
    static ROBOTO: &[u8] = include_bytes!("../../../../assets/fonts/Roboto-Variable.ttf");
    static ICON_FONT: &[u8] = include_bytes!("../../../../assets/fonts/MaterialIconsRound-Regular.otf");

    let mut defs = FontDefinitions::default();
    let weight = |w: f32| {
        let mut tweak = egui::FontTweak::default();
        tweak.coords.push("wght", w);
        tweak
    };
    defs.font_data.insert("roboto".into(), FontData::from_static(ROBOTO).tweak(weight(400.0)).into());
    defs.font_data.insert("roboto-medium".into(), FontData::from_static(ROBOTO).tweak(weight(560.0)).into());
    defs.font_data.insert("icons".into(), FontData::from_static(ICON_FONT).into());

    // Roboto has no CJK glyphs: pull in a system CJK font as a fallback.
    let cjk = if crate::i18n::lang().cjk {
        const CJK_PATHS: [&str; 4] = [
            "/system/fonts/NotoSansCJK-Regular.ttc",
            "/system/fonts/NotoSansSC-Regular.otf",
            "/system/fonts/DroidSansFallback.ttf",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        ];
        CJK_PATHS.iter().find_map(|p| std::fs::read(p).ok()).map(|bytes| {
            defs.font_data.insert("cjk".into(), FontData::from_owned(bytes).into());
            "cjk".to_owned()
        })
    } else {
        None
    };

    let fallbacks: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let prop = defs.families.get_mut(&FontFamily::Proportional).unwrap();
    prop.insert(0, "roboto".into());
    if let Some(c) = &cjk {
        prop.insert(1, c.clone());
    }
    let mut med = vec!["roboto-medium".to_owned()];
    if let Some(c) = &cjk {
        med.push(c.clone());
    }
    med.extend(fallbacks.iter().cloned());
    defs.families.insert(FontFamily::Name(MEDIUM.into()), med);
    defs.families.insert(FontFamily::Name(ICONS.into()), vec!["icons".into()]);
    ctx.set_fonts(defs);
}

pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.5)),
        (TextStyle::Body, FontId::proportional(15.5)),
        (TextStyle::Button, FontId::proportional(15.5)),
        (TextStyle::Heading, medium(20.0)),
        (TextStyle::Monospace, FontId::monospace(13.5)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.interact_size = egui::vec2(48.0, 40.0);
    style.spacing.scroll.bar_width = 4.0;
    style.spacing.scroll.floating = true;
    style.interaction.tooltip_delay = 10.0;

    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.extreme_bg_color = if p.dark { Color32::from_rgb(0x0B, 0x0E, 0x12) } else { Color32::from_rgb(0xF0, 0xF2, 0xF5) };
    v.faint_bg_color = p.bg;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = egui::Stroke::new(1.5, p.accent);
    v.window_corner_radius = 16.into();
    v.menu_corner_radius = 12.into();
    v.window_stroke = egui::Stroke::NONE;
    v.window_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(60) };
    v.popup_shadow = v.window_shadow;
    v.text_cursor.stroke = egui::Stroke::new(2.0, p.accent);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = 10.into();
    }
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_fill = p.divider;
    v.widgets.hovered.weak_bg_fill = p.accent_soft;
    v.widgets.active.weak_bg_fill = p.selection;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.divider);
    style.visuals = v;
    ctx.all_styles_mut(|s| *s = style.clone());
}
