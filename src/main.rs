// Release builds are GUI programs: no console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::audio_engine::Output,
    logging,
    ui::{d3d11_backend, liquid_glass_gl},
};

fn decode_icon(bytes: &[u8]) -> Option<egui::IconData> {
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}

fn main() {
    // Clean up previous executable after an in-app self-update restart.
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--cleanup-old"
            && let Some(old) = args.next()
        {
            essentialkit::utils::updater::cleanup_old_binary_async(std::path::PathBuf::from(old));
        }
    }

    // Lightweight headless mode launched at Windows login when FL Studio auto-start is opted in.
    if std::env::args().any(|arg| arg == "--fl-watcher") {
        essentialkit::utils::fl_startup::run_fl_watcher_loop();
        return;
    }
    essentialkit::utils::updater::cleanup_stale_old_beside_exe();
    let _gui_guard = essentialkit::utils::fl_startup::GuiInstanceGuard::acquire();

    let paths = AppPaths::discover();
    // Held until exit so buffered log lines are flushed.
    let _log_guard = logging::init(&paths.logs_dir);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting EssentialKit");

    let loaded = Settings::load(&paths.settings_file);
    let window = loaded.settings.window.clone();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("EssentialKit")
        .with_inner_size([window.width, window.height])
        .with_min_inner_size([880.0, 540.0])
        .with_maximized(window.maximized);
    if cfg!(windows) {
        // Frameless Win11 rounded window with macOS Tahoe traffic lights (matches OpenSound/OpenExplorer).
        viewport = viewport.with_decorations(false);
    }
    match decode_icon(include_bytes!("../assets/rumble.png")) {
        Some(icon) => viewport = viewport.with_icon(icon),
        None => tracing::warn!("window icon could not be decoded"),
    }

    let result = d3d11_backend::run(viewport, move |ctx| {
        liquid_glass_gl::set_gpu_enabled(true);
        RumbleApp::new(ctx, paths, loaded, Output::System)
    });
    match &result {
        Ok(()) => tracing::info!("clean shutdown"),
        Err(error) => {
            tracing::error!(%error, "the window could not be created");
            eprintln!("EssentialKit failed to start: {error}");
            std::process::exit(1);
        }
    }
}
