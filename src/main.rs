// Release builds are GUI programs: no console window behind the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::audio_engine::Output,
    logging,
    ui::liquid_glass_gl,
};

fn main() -> eframe::Result {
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
        return Ok(());
    }
    essentialkit::utils::updater::cleanup_stale_old_beside_exe();
    let _gui_guard = essentialkit::utils::fl_startup::GuiInstanceGuard::acquire();

    let paths = AppPaths::discover();
    // Held until exit so buffered log lines are flushed.
    let _log_guard = logging::init(&paths.logs_dir);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting EssentialKit");

    let loaded = Settings::load(&paths.settings_file);
    let window = loaded.settings.window.clone();

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("EssentialKit")
        .with_inner_size([window.width, window.height])
        .with_min_inner_size([880.0, 540.0])
        .with_maximized(window.maximized);
    if cfg!(windows) {
        // Frameless Win11 rounded window with macOS Tahoe traffic lights (matches OpenSound/OpenExplorer).
        viewport = viewport.with_decorations(false);
    }
    match eframe::icon_data::from_png_bytes(include_bytes!("../assets/rumble.png")) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(error) => tracing::warn!(%error, "window icon could not be decoded"),
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        // `ui::clipboard` does this, because eframe can't paste files.
        clipboard_shortcuts: false,
        ..Default::default()
    };

    let result = eframe::run_native(
        "EssentialKit",
        options,
        Box::new(move |cc| {
            liquid_glass_gl::set_gpu_enabled(cc.gl.is_some());
            Ok(Box::new(RumbleApp::new(&cc.egui_ctx, paths, loaded, Output::System)))
        }),
    );
    match &result {
        Ok(()) => tracing::info!("clean shutdown"),
        Err(error) => tracing::error!(%error, "the window could not be created"),
    }
    result
}
