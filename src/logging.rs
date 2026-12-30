//! Structured logging to a local, daily-rotated file. Nothing leaves the machine.

use std::path::Path;

use tracing_appender::{
    non_blocking::WorkerGuard,
    rolling::{RollingFileAppender, Rotation},
};
use tracing_subscriber::{EnvFilter, fmt};

/// Log files older than this many days are removed by the appender.
const KEEP_DAYS: usize = 7;

/// Starts logging. Returns `None` when the log folder cannot be used; the app
/// still runs, and messages go to stderr instead.
#[must_use = "dropping the guard stops the log writer"]
pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_env("ESSENTIALKIT_LOG")
        .or_else(|_| EnvFilter::try_from_env("RUMBLE_LOG"))
        .unwrap_or_else(|_| EnvFilter::new("info"));

    // The appender creates this itself, but only after complaining on stderr.
    let _ = std::fs::create_dir_all(logs_dir);
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("essentialkit")
        .filename_suffix("log")
        .max_log_files(KEEP_DAYS)
        .build(logs_dir);

    match appender {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            fmt().with_env_filter(filter).with_ansi(false).with_writer(writer).init();
            Some(guard)
        }
        Err(error) => {
            fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
            tracing::warn!(%error, path = %logs_dir.display(), "log file unavailable");
            None
        }
    }
}
