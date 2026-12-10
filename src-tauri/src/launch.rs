//! One running Spendo: a second launch hands its arguments to this process
//! and exits (`tauri-plugin-single-instance`), so two processes never hold the
//! same book with their own generation, file identity, backup timer and
//! auto-post run.
//!
//! A book path among those arguments waits in [`PendingOpen`] until the
//! frontend takes it (`take_pending_book_open`) and opens it through
//! `book-actions.ts` like any other switch. The slot plus a payload-less
//! [`BOOK_OPEN_REQUESTED`] nudge means a request made before the webview
//! listens is still picked up once the layout mounts.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::db;

/// Frontend event: a book is waiting in [`PendingOpen`].
pub const BOOK_OPEN_REQUESTED: &str = "book-open-requested";

/// The book a launch asked to open, until the frontend takes it. A newer
/// request replaces an untaken one.
#[derive(Default)]
pub struct PendingOpen(Mutex<Option<PathBuf>>);

impl PendingOpen {
    fn request(&self, path: PathBuf) {
        *db::lock(&self.0) = Some(path);
    }

    fn take(&self) -> Option<PathBuf> {
        db::lock(&self.0).take()
    }
}

/// Register before every other plugin: a second instance exits while this
/// plugin sets up, before the others start.
pub fn single_instance_plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_single_instance::init(|app, argv, cwd| {
        log::info!("another launch handed over to this instance");
        focus_main_window(app);
        if let Some(path) = book_arg(&argv, Path::new(&cwd)) {
            request_open(app, path);
        }
    })
}

/// Queue a book for the frontend to open and nudge it.
pub fn request_open<R: Runtime>(app: &AppHandle<R>, path: PathBuf) {
    log::info!("open requested for {}", path.display());
    app.state::<PendingOpen>().request(path);
    if let Err(e) = app.emit(BOOK_OPEN_REQUESTED, ()) {
        log::warn!("couldn't notify the window of an open request: {e}");
    }
}

/// Bring the window forward, even when minimized or hidden. Each step is best
/// effort: a window manager may refuse focus, and the handoff still counts.
fn focus_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window("main") else {
        log::warn!("no main window to focus");
        return;
    };
    let steps = [window.unminimize(), window.show(), window.set_focus()];
    for e in steps.into_iter().filter_map(Result::err) {
        log::warn!("couldn't focus the main window: {e}");
    }
}

/// The book path in a launch's arguments: the first one after the executable
/// that isn't empty or a flag (macOS can add `-psn_…`), resolved against the
/// launch's working directory. Whether it is a book is `open_book`'s call.
pub fn book_arg(argv: &[String], cwd: &Path) -> Option<PathBuf> {
    let arg = argv
        .iter()
        .skip(1)
        .find(|a| !a.is_empty() && !a.starts_with('-'))?;
    Some(cwd.join(arg))
}

/// Take the book a launch asked to open, if any (`null` otherwise).
#[tauri::command]
#[specta::specta]
pub fn take_pending_book_open(pending: State<'_, PendingOpen>) -> Option<String> {
    pending
        .take()
        .map(|path| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_means_no_book() {
        assert_eq!(book_arg(&args(&["spendo"]), Path::new("/home/a")), None);
        assert_eq!(book_arg(&[], Path::new("/home/a")), None);
    }

    #[test]
    fn the_executable_is_never_the_book() {
        assert_eq!(
            book_arg(&args(&["/usr/bin/spendo.spendo"]), Path::new("/")),
            None
        );
    }

    #[test]
    fn relative_paths_resolve_against_the_launch_directory() {
        assert_eq!(
            book_arg(
                &args(&["spendo", "books/home.spendo"]),
                Path::new("/home/a")
            ),
            Some(PathBuf::from("/home/a/books/home.spendo"))
        );
    }

    #[test]
    fn absolute_paths_stay_as_they_are() {
        assert_eq!(
            book_arg(
                &args(&["spendo", "/data/home.spendo"]),
                Path::new("/home/a")
            ),
            Some(PathBuf::from("/data/home.spendo"))
        );
    }

    #[test]
    fn flags_and_empty_arguments_are_skipped() {
        assert_eq!(
            book_arg(
                &args(&["spendo", "-psn_0_12345", "", "--verbose", "home.spendo"]),
                Path::new("/home/a")
            ),
            Some(PathBuf::from("/home/a/home.spendo"))
        );
    }

    #[test]
    fn a_pending_request_is_taken_once_and_the_newest_wins() {
        let pending = PendingOpen::default();
        assert_eq!(pending.take(), None);
        pending.request(PathBuf::from("/a.spendo"));
        pending.request(PathBuf::from("/b.spendo"));
        assert_eq!(pending.take(), Some(PathBuf::from("/b.spendo")));
        assert_eq!(pending.take(), None);
    }
}
