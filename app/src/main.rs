#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ach_tab;
mod achievements;
mod apollo;
mod avif;
mod capture;
mod dialog;
mod dlc_view;
mod dlss_ui;
mod editor;
mod gallery;
mod gray;
mod gamepad;
mod glyphs;
mod health_ui;
mod keycheck;
mod link;
mod sessions_view;
mod logging;
mod osk;
mod overlay;
mod popup;
mod replay;
mod replay_view;
mod rom_ui;
mod scan_ui;
mod search_pop;
mod sharp;
mod shots;
mod shots_view;
mod signin;
mod lookup;
mod notify;
mod page_images;
mod palette;
mod phonebox;
mod picker;
mod sound;
mod startup;
mod stats_tab;
mod theme;
mod thumbs;
mod tint;
mod tools;
mod tray;
mod volume;
mod ui;
mod util;
mod video;
mod web;
mod workers;

/// A backup restored at startup (or why it failed), shown as a toast.
pub static RESTORED: std::sync::Mutex<Option<Result<String, String>>> = std::sync::Mutex::new(None);

fn main() -> eframe::Result {
    // A gamut:// link comes alone: nothing else on that command line is acted on.
    let all: Vec<String> = std::env::args().collect();
    let Some(link) = link::from_args(&all) else { return Ok(()) };
    if link.is_none() && std::env::args().any(|a| a == "--quit") {
        tray::signal_quit();
        return Ok(());
    }
    // A store's sign-in window: its own process, before the lock and the log.
    let mut args = std::env::args().skip(1);
    if link.is_none() && args.next().as_deref() == Some("--signin") {
        signin::run(&args.next().unwrap_or_default());
        return Ok(());
    }
    let paths = gamut_core::Paths::resolve().expect("cannot create data folder");
    // One instance at a time: two would fight over the library and settings.
    let mut lock = paths.lock();
    // Restarting (to restore a backup): the old instance is still exiting.
    if std::env::args().any(|a| a == "--restarting") {
        let t = std::time::Instant::now();
        while lock.is_none() && t.elapsed() < std::time::Duration::from_secs(30) {
            std::thread::sleep(std::time::Duration::from_millis(250));
            lock = paths.lock();
        }
    }
    let Some(_lock) = lock else {
        // Gamut is running: hand it the link.
        if let Some((verb, id)) = link {
            if gamut_core::links::leave(&paths.root, verb, id).is_ok() {
                tray::signal_link();
            }
            return Ok(());
        }
        // Running (maybe hidden in the tray): bring it back instead of complaining.
        if tray::signal_running() {
            return Ok(());
        }
        rfd::MessageDialog::new()
            .set_title("Gamut")
            .set_description("Gamut is already running.")
            .show();
        return Ok(());
    };
    // After the lock, so a second instance doesn't rotate the running one's log.
    logging::init(&paths.root);
    // Links left for an earlier run don't count; the one we were started with does, once the window is up.
    gamut_core::links::clear(&paths.root);
    *link::PENDING.lock().unwrap() = link;
    link::register();
    // Before anything opens the database.
    if let Some(r) = gamut_core::backup::apply_pending(&paths) {
        match &r {
            Ok(m) => log::info!("{m}"),
            Err(e) => log::error!("restore failed: {e:#}"),
        }
        *RESTORED.lock().unwrap() = Some(r.map_err(|e| format!("{e:#}")));
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Gamut")
        .with_inner_size([1440.0, 880.0])
        .with_min_inner_size([720.0, 480.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/gamut.png")) {
        viewport = viewport.with_icon(icon);
    }
    // Restore last placement; skip obviously bogus values (e.g. a disconnected monitor far away).
    if let Some(w) = gamut_core::Config::load(&paths.config).window {
        if w.width >= 720.0 && w.height >= 480.0 {
            viewport = viewport.with_inner_size([w.width, w.height]);
        }
        if w.x.abs() < 20_000.0 && w.y.abs() < 20_000.0 {
            viewport = viewport.with_position([w.x, w.y]);
        }
        // Maximizing happens after the first frame (see startup.rs) to avoid a white flash.
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Gamut",
        options,
        Box::new(move |cc| {
            // Loaders for images in game descriptions (http URLs).
            avif::register();
            std::thread::spawn(video::remove_old_cache);
            web::install(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            // Drops an image's bytes and pixels once it's on the GPU.
            cc.egui_ctx.options_mut(|o| o.reduce_texture_memory = true);
            gray::install(&cc.egui_ctx);
            let mut app = ui::GamutApp::new(cc, paths)?;
            if link.is_none() && std::env::args().any(|a| a == "--tray") {
                app.start_in_tray();
            }
            Ok(Box::new(app))
        }),
    )
}
