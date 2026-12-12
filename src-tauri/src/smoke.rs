//! What the smoke suite (`bun run test:smoke`) needs from the app and release
//! builds must not have: compiled only with the `smoke` feature, which refuses
//! to build without debug assertions.
//!
//! WebDriver can't drive a native file chooser, so the dialog plugin is
//! swapped for one that answers `open` with a path from the environment. The
//! call still crosses IPC and the capability check like the real one.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use tauri::plugin::TauriPlugin;
use tauri::Wry;

// Still linked: its build script declares the `dialog:` permissions the
// capability grants, so the stand-in is checked against the real ones.
use tauri_plugin_dialog as _;

#[cfg(not(debug_assertions))]
compile_error!("the `smoke` feature is for debug builds of the smoke suite only");

/// The run's temporary folder: everything the app reads or writes is in it.
const ROOT_VAR: &str = "SPENDO_SMOKE_DIR";
/// The file the next "open" dialog picks; unset means the user cancelled.
const PICKED_FILE_VAR: &str = "SPENDO_SMOKE_PICKED_FILE";
/// Every variable the app's folders (data, config, cache, logs) derive from.
const FOLDER_VARS: [&str; 4] = ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"];

/// Quit before anything reads a folder unless all of them are in the run's
/// temporary one: startup reopens the remembered book and migrates it, so a
/// check after launch would come too late for a real book. Logging isn't set
/// up yet, hence stderr.
#[expect(clippy::disallowed_macros, reason = "logging isn't set up yet")]
pub fn require_isolation() {
    let folder = |var: &str| std::env::var_os(var).map(PathBuf::from);
    let root = folder(ROOT_VAR).filter(|root| is_plain_absolute(root));
    for var in FOLDER_VARS {
        let inside = match (&root, folder(var)) {
            (Some(root), Some(dir)) => {
                is_plain_absolute(&dir) && dir != *root && dir.starts_with(root)
            }
            _ => false,
        };
        if !inside {
            eprintln!("smoke build: {var} is not inside {ROOT_VAR}; run `bun run test:smoke`");
            std::process::exit(1);
        }
    }
}

/// Absolute, without `..` (which `Path::starts_with` would let escape).
fn is_plain_absolute(path: &Path) -> bool {
    path.is_absolute() && path.components().all(|c| c != Component::ParentDir)
}

#[tauri::command]
fn open(options: Value) -> Option<String> {
    log::info!("smoke: answering an open dialog ({options})");
    std::env::var(PICKED_FILE_VAR).ok()
}

/// Stands in for `tauri_plugin_dialog`, under its name so the app's own
/// capabilities decide whether the window may call it.
pub fn dialog_plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("dialog")
        .invoke_handler(tauri::generate_handler![open])
        .build()
}
