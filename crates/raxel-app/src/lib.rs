// SPDX-License-Identifier: GPL-3.0-or-later

mod app;
#[cfg(target_os = "android")]
mod filelog;
#[cfg(not(target_os = "android"))]
mod devtools;
mod i18n;
mod platform;
mod settings;
mod thumbs;
mod ui;

pub use app::RaxelApp;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(android_app: winit::platform::android::activity::AndroidApp) {
    filelog::init(&android_app.internal_data_path().unwrap_or_default());
    platform::init(android_app.clone());
    log::info!("start");
    let options = eframe::NativeOptions { android_app: Some(android_app), ..Default::default() };
    if let Err(e) = eframe::run_native("Raxel", options, Box::new(|cc| Ok(Box::new(RaxelApp::new(cc))))) {
        log::error!("eframe: {e}");
    }
}

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result {
    env_logger::init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([412.0, 860.0]),
        ..Default::default()
    };
    eframe::run_native("Raxel", options, Box::new(|cc| Ok(Box::new(RaxelApp::new(cc)))))
}
