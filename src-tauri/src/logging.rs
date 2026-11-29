//! Diagnostics for packaged builds, which have no visible stderr: `log`
//! records (ours, the frontend's through `@tauri-apps/plugin-log`, and the
//! crates we use) go to `spendo.log` in the app log dir (macOS
//! `~/Library/Logs/<identifier>`, Linux `~/.local/share/<identifier>/logs`)
//! and to stderr. The file rotates at [`MAX_FILE_BYTES`], keeping
//! [`KEEP_ROTATED`] older ones; timestamps are UTC.
//!
//! Never log amounts, payees, descriptions, notes or file contents: a book
//! path is the most a record may say about the user's data, so people can
//! attach the file to a bug report.

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

use crate::db::{run_io, AppError};

const LOG_FILE_NAME: &str = "spendo";
const MAX_FILE_BYTES: u128 = 1_000_000;
const KEEP_ROTATED: usize = 4;

pub fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_log::Builder::new()
        .clear_targets()
        .targets([
            Target::new(TargetKind::LogDir {
                file_name: Some(LOG_FILE_NAME.to_string()),
            }),
            Target::new(TargetKind::Stderr),
        ])
        .level(log::LevelFilter::Info)
        .max_file_size(MAX_FILE_BYTES)
        .rotation_strategy(RotationStrategy::KeepSome(KEEP_ROTATED))
        .build()
}

/// Show the folder holding the log files in the system file manager. The
/// opener runs in Rust, so no capability scope is needed for the path.
#[tauri::command]
#[specta::specta]
pub async fn open_logs_folder(app: AppHandle) -> Result<(), AppError> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|e| AppError::Io(format!("We couldn't find the logs folder: {e}")))?;
    run_io(move || {
        // Logging may have failed to create it; an empty folder still opens.
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::Io(format!("We couldn't create the logs folder: {e}")))?;
        tauri_plugin_opener::open_path(dir.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| AppError::Io(format!("We couldn't open the logs folder: {e}")))
    })
    .await
}
