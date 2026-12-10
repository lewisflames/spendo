//! Whether this install may update itself through `tauri-plugin-updater`.
//!
//! The bundler stamps the binary of each package with its type (the
//! `__TAURI_BUNDLE_TYPE` marker read by [`platform::bundle_type`]), and the
//! release builds the deb and the AppImage from one binary, each stamped
//! before it is packed. The AUR's `spendo-bin` unpacks the deb as it is, so its
//! binary says `Deb`. The updater plugin reads the same marker to pick an
//! installer and falls back to replacing an AppImage for anything it doesn't
//! know, so an unmarked binary must never be offered a self-update.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::utils::{config::BundleType, platform};

/// Who replaces this install's files with a new release.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum InstallKind {
    /// The updater can: the macOS app bundle, a running AppImage, or a
    /// Windows installer.
    SelfUpdate,
    /// A system package (deb or rpm, such as the AUR's `spendo-bin`) owns the
    /// files, so updates come through the package manager.
    PackageManager,
    /// Nothing to update through: a development or `--no-bundle` build, or an
    /// AppImage that was extracted and runs without its runtime.
    Unbundled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Os {
    Mac,
    Linux,
    Windows,
    Other,
}

/// What [`decide`] looks at, gathered once from the running process.
#[derive(Debug)]
struct InstallFacts {
    os: Os,
    bundle: Option<BundleType>,
    /// The AppImage runtime sets `APPIMAGE` to the file it mounted; the
    /// updater replaces that file, so an AppImage without it can't update.
    appimage_env: bool,
    exe: PathBuf,
}

fn current_os() -> Os {
    if cfg!(target_os = "macos") {
        Os::Mac
    } else if cfg!(target_os = "linux") {
        Os::Linux
    } else if cfg!(target_os = "windows") {
        Os::Windows
    } else {
        Os::Other
    }
}

/// `/usr` (but not `/usr/local`) belongs to the system package manager.
fn under_system_prefix(exe: &Path) -> bool {
    exe.starts_with("/usr") && !exe.starts_with("/usr/local")
}

/// Whether the binary runs from inside a `.app` bundle (`…/X.app/Contents/MacOS/x`).
fn inside_app_bundle(exe: &Path) -> bool {
    let mut parents = exe.ancestors().skip(1);
    let (Some(macos), Some(contents), Some(app)) = (parents.next(), parents.next(), parents.next())
    else {
        return false;
    };
    macos.file_name().is_some_and(|n| n == "MacOS")
        && contents.file_name().is_some_and(|n| n == "Contents")
        && app.extension().is_some_and(|e| e == "app")
}

fn decide(facts: &InstallFacts) -> InstallKind {
    match facts.bundle {
        Some(BundleType::Deb | BundleType::Rpm) => InstallKind::PackageManager,
        Some(BundleType::AppImage) if facts.appimage_env => InstallKind::SelfUpdate,
        Some(BundleType::Msi | BundleType::Nsis) => InstallKind::SelfUpdate,
        // Every macOS binary reports `App`, `tauri dev` included: only one
        // inside an app bundle has something the updater can replace.
        Some(BundleType::App | BundleType::Dmg)
            if facts.os == Os::Mac && inside_app_bundle(&facts.exe) =>
        {
            InstallKind::SelfUpdate
        }
        // An unmarked binary in /usr was put there by a package built
        // without the bundler.
        None if facts.os == Os::Linux && under_system_prefix(&facts.exe) => {
            InstallKind::PackageManager
        }
        _ => InstallKind::Unbundled,
    }
}

/// How this install gets new releases (see [`InstallKind`]).
#[tauri::command]
#[specta::specta]
pub fn fetch_install_kind() -> InstallKind {
    let facts = InstallFacts {
        os: current_os(),
        bundle: platform::bundle_type(),
        appimage_env: std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty()),
        // The path the updater itself would replace.
        exe: platform::current_exe().unwrap_or_default(),
    };
    let kind = decide(&facts);
    log::info!("install kind {kind:?} (bundle {:?})", facts.bundle);
    kind
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(os: Os, bundle: Option<BundleType>, appimage_env: bool, exe: &str) -> InstallFacts {
        InstallFacts {
            os,
            bundle,
            appimage_env,
            exe: PathBuf::from(exe),
        }
    }

    #[test]
    fn deb_and_rpm_belong_to_the_package_manager() {
        // The AUR's spendo-bin is the release deb unpacked into /usr.
        for bundle in [BundleType::Deb, BundleType::Rpm] {
            let f = facts(Os::Linux, Some(bundle), false, "/usr/bin/spendo");
            assert_eq!(decide(&f), InstallKind::PackageManager);
        }
        // Even with a stray APPIMAGE in the environment.
        let f = facts(Os::Linux, Some(BundleType::Deb), true, "/usr/bin/spendo");
        assert_eq!(decide(&f), InstallKind::PackageManager);
    }

    #[test]
    fn a_running_appimage_updates_itself() {
        let f = facts(
            Os::Linux,
            Some(BundleType::AppImage),
            true,
            "/tmp/.mount_SpendoX/usr/bin/spendo",
        );
        assert_eq!(decide(&f), InstallKind::SelfUpdate);
    }

    #[test]
    fn an_extracted_appimage_cannot() {
        let f = facts(
            Os::Linux,
            Some(BundleType::AppImage),
            false,
            "/home/a/squashfs-root/usr/bin/spendo",
        );
        assert_eq!(decide(&f), InstallKind::Unbundled);
    }

    #[test]
    fn unmarked_linux_binaries_never_self_update() {
        let dev = facts(
            Os::Linux,
            None,
            false,
            "/home/a/spendo/src-tauri/target/debug/spendo",
        );
        assert_eq!(decide(&dev), InstallKind::Unbundled);
        let local = facts(Os::Linux, None, true, "/usr/local/bin/spendo");
        assert_eq!(decide(&local), InstallKind::Unbundled);
        let packaged = facts(Os::Linux, None, false, "/usr/bin/spendo");
        assert_eq!(decide(&packaged), InstallKind::PackageManager);
    }

    #[test]
    fn macos_updates_only_inside_an_app_bundle() {
        let app = facts(
            Os::Mac,
            Some(BundleType::App),
            false,
            "/Applications/Spendo.app/Contents/MacOS/spendo",
        );
        assert_eq!(decide(&app), InstallKind::SelfUpdate);
        // `tauri dev` reports App too, from the target folder.
        let dev = facts(
            Os::Mac,
            Some(BundleType::App),
            false,
            "/Users/a/spendo/src-tauri/target/debug/spendo",
        );
        assert_eq!(decide(&dev), InstallKind::Unbundled);
    }

    #[test]
    fn windows_installers_update_themselves() {
        for bundle in [BundleType::Msi, BundleType::Nsis] {
            let f = facts(
                Os::Windows,
                Some(bundle),
                false,
                r"C:\Program Files\Spendo\spendo.exe",
            );
            assert_eq!(decide(&f), InstallKind::SelfUpdate);
        }
    }

    #[test]
    fn app_bundle_paths() {
        assert!(inside_app_bundle(Path::new(
            "/Applications/Spendo.app/Contents/MacOS/spendo"
        )));
        assert!(!inside_app_bundle(Path::new(
            "/Applications/Spendo.app/spendo"
        )));
        assert!(!inside_app_bundle(Path::new("/usr/bin/spendo")));
        assert!(!inside_app_bundle(Path::new("spendo")));
    }
}
