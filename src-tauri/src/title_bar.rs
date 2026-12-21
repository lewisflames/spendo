//! Which title bar the main window gets on Linux: the desktop's own
//! decorations (the default) or Spendo's frameless bar with its own window
//! controls. The choice is per device, in `<app config dir>/title-bar.json`
//! beside `.window-state.json`, never in the book, and Rust reads it before
//! the window exists, so a change applies after a restart. macOS keeps its
//! Overlay title bar from `tauri.macos.conf.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::db::{run_io, AppError};

const FILE_NAME: &str = "title-bar.json";

#[derive(Serialize, Deserialize, specta::Type, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TitleBarStyle {
    /// The desktop's decorations; the in-app toolbar has no window controls.
    #[default]
    Native,
    /// Undecorated window: the toolbar drags the window and carries the
    /// minimize, maximize and close buttons.
    Custom,
}

impl TitleBarStyle {
    /// Whether the window keeps the platform's decorations.
    pub fn decorated(self) -> bool {
        self == TitleBarStyle::Native
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Stored {
    style: TitleBarStyle,
}

/// The style the main window was created with, which the frontend follows
/// until the next launch whatever is saved since.
pub struct LaunchTitleBar(pub TitleBarStyle);

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TitleBarInfo {
    /// Only Linux offers the choice.
    pub configurable: bool,
    /// The saved choice, used from the next launch.
    pub style: TitleBarStyle,
    /// The style this window was created with.
    pub current: TitleBarStyle,
}

fn file_path(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE_NAME)
}

/// The saved style. A missing or unreadable file means the default: the
/// window must open whatever is on disk.
pub fn load(config_dir: &Path) -> TitleBarStyle {
    let path = file_path(config_dir);
    match std::fs::read_to_string(&path) {
        Ok(body) => match serde_json::from_str::<Stored>(&body) {
            Ok(stored) => stored.style,
            Err(e) => {
                log::warn!("ignoring unreadable {FILE_NAME}: {e}");
                TitleBarStyle::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => TitleBarStyle::default(),
        Err(e) => {
            log::warn!("couldn't read {FILE_NAME}: {e}");
            TitleBarStyle::default()
        }
    }
}

/// Write through a temporary file renamed into place, so a crash never
/// leaves half a file behind.
fn save(config_dir: &Path, style: TitleBarStyle) -> Result<(), AppError> {
    let failed = |e: std::io::Error| AppError::Io(format!("We couldn't save the title bar: {e}"));
    std::fs::create_dir_all(config_dir).map_err(failed)?;
    let body = serde_json::to_string(&Stored { style })
        .map_err(|e| AppError::Internal(format!("title bar setting: {e}")))?;
    let tmp = config_dir.join(format!(".{FILE_NAME}.tmp"));
    std::fs::write(&tmp, body).map_err(failed)?;
    std::fs::rename(&tmp, file_path(config_dir)).map_err(failed)
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    app.path()
        .app_config_dir()
        .map_err(|e| AppError::Io(format!("We couldn't find the settings folder: {e}")))
}

fn info(app: &AppHandle, style: TitleBarStyle) -> TitleBarInfo {
    let current = app
        .try_state::<LaunchTitleBar>()
        .map(|s| s.0)
        .unwrap_or(TitleBarStyle::Custom);
    TitleBarInfo {
        configurable: cfg!(target_os = "linux"),
        style,
        current,
    }
}

/// The saved title bar and the one this window has (shared by
/// `fetch_title_bar` and `home::bootstrap_session`).
pub(crate) async fn title_bar_info(app: &AppHandle) -> Result<TitleBarInfo, AppError> {
    if !cfg!(target_os = "linux") {
        return Ok(info(app, TitleBarStyle::Custom));
    }
    let dir = config_dir(app)?;
    let style = run_io(move || Ok(load(&dir))).await?;
    Ok(info(app, style))
}

/// The saved title bar and the one this window has.
#[tauri::command]
#[specta::specta]
pub async fn fetch_title_bar(app: AppHandle) -> Result<TitleBarInfo, AppError> {
    title_bar_info(&app).await
}

/// Save the title bar for the next launch (Linux only).
#[tauri::command]
#[specta::specta]
pub async fn set_title_bar_style(
    app: AppHandle,
    style: TitleBarStyle,
) -> Result<TitleBarInfo, AppError> {
    if !cfg!(target_os = "linux") {
        return Err(AppError::Validation(
            "Only Linux lets you choose the title bar.".into(),
        ));
    }
    let dir = config_dir(&app)?;
    run_io(move || save(&dir, style)).await?;
    log::info!("title bar set to {style:?} from the next launch");
    Ok(info(&app, style))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("spendo-title-bar-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn a_missing_file_means_native() {
        let dir = scratch();
        assert_eq!(load(&dir), TitleBarStyle::Native);
        assert!(TitleBarStyle::Native.decorated());
        assert!(!TitleBarStyle::Custom.decorated());
    }

    #[test]
    fn a_saved_style_reads_back() {
        let dir = scratch();
        save(&dir, TitleBarStyle::Custom).unwrap();
        assert_eq!(load(&dir), TitleBarStyle::Custom);
        save(&dir, TitleBarStyle::Native).unwrap();
        assert_eq!(load(&dir), TitleBarStyle::Native);
        assert!(!dir.join(format!(".{FILE_NAME}.tmp")).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_file_means_native() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        for body in ["{ half a fi", r#"{"style":"sideways"}"#, "[]"] {
            std::fs::write(file_path(&dir), body).unwrap();
            assert_eq!(load(&dir), TitleBarStyle::Native, "{body}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
