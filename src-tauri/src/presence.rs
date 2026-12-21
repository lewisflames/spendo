//! Which device has the book open. Sync tools have no locking and SQLite's
//! locks don't cross devices, so a book edited on two devices at once loses
//! one side's changes (or ends up in a conflict copy). While a book is open
//! writable, each device keeps its own marker next to it,
//! `.<file name>-presence/<device id>.json`, with a heartbeat refreshed every
//! few minutes and on focus. One file per device means two devices never
//! write the same file, so the markers themselves never conflict.
//!
//! The most recent claim holds the book: an open that finds another device's
//! fresh marker opens read-only (`db::connect_book_read_only`), "Take over"
//! claims it anew, and the device that claimed earlier switches to read-only
//! at its next focus check. A marker whose heartbeat is older than
//! [`STALE_AFTER`] (crash, sleep, no sync) is ignored, so nobody gets locked
//! out. The book setting `device_presence` (`off`) turns all of it off.
//! Presence never fails an open: marker I/O errors are logged.

use chrono::{DateTime, Utc};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::db;

/// How often the open book's marker is refreshed.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2 * 60);

/// Minimum interval between focus-triggered marker rewrites in [`Presence::needs_reopen`].
/// Peer markers are still read on every focus check to detect takeovers immediately.
const FOCUS_HEARTBEAT_MIN_INTERVAL: Duration = Duration::from_secs(45);

/// A heartbeat older than this no longer holds the book: several missed
/// heartbeats, plus room for the sync tool's delay.
const STALE_AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(10);

/// Maximum size of a presence marker JSON file we will read from disk. Real
/// markers are ~200 bytes; capping reads prevents a huge or corrupt file in a
/// synced folder from allocating unbounded memory.
const MAX_MARKER_BYTES: u64 = 16 * 1024;

/// One device's marker file, as written to the presence folder.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub device_id: String,
    pub device_name: String,
    pub app_version: String,
    /// When this device claimed the book (open or take over).
    pub since: DateTime<Utc>,
    pub heartbeat: DateTime<Utc>,
}

impl Marker {
    fn is_fresh(&self, now: DateTime<Utc>) -> bool {
        // Either direction: another device's clock may run a little ahead.
        (now - self.heartbeat).abs() <= STALE_AFTER
    }
}

/// Another device that holds the active book, for the read-only banner.
#[derive(Debug, Clone, PartialEq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BookHolder {
    pub device_name: String,
    /// RFC 3339 UTC instant of its claim.
    pub since: String,
}

/// This installation: a random id kept in the app data dir, and the host
/// name shown to other devices.
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
}

impl Device {
    /// Read (or create) `<app data>/device.json`. An unwritable app data dir
    /// still gets an id, valid for this run only.
    pub fn load(app_data_dir: &Path) -> Device {
        let file = app_data_dir.join("device.json");
        let stored = std::fs::read_to_string(&file)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.get("id")?.as_str().map(str::to_string))
            .filter(|id| valid_id(id));
        let id = stored.unwrap_or_else(|| {
            let id = uuid::Uuid::new_v4().to_string();
            let body = serde_json::json!({ "id": id }).to_string();
            if let Err(e) = std::fs::write(&file, body) {
                log::warn!("couldn't save this device's id: {e}");
            }
            id
        });
        Device {
            id,
            name: host_name(),
        }
    }
}

/// Device ids become file names: only what `Uuid` prints.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn host_name() -> String {
    let name = gethostname::gethostname()
        .to_string_lossy()
        .trim()
        .to_string();
    // macOS reports `Name.local`.
    let name = name.strip_suffix(".local").unwrap_or(&name).to_string();
    if name.is_empty() {
        "Another device".to_string()
    } else {
        name
    }
}

/// How this device holds the active book.
#[derive(Debug, Clone, PartialEq)]
pub enum Access {
    /// No marker: presence is off for this book, or the book is read-only
    /// for another reason (saved by a newer Spendo).
    Untracked,
    /// Open writable here, claimed at `since`; our marker is kept fresh.
    Holding { since: DateTime<Utc> },
    /// Another device holds it, so it opened read-only here.
    Elsewhere(Marker),
}

impl Access {
    /// The other device holding the book when [`Access::Elsewhere`].
    pub fn holder(&self) -> Option<BookHolder> {
        match self {
            Access::Elsewhere(marker) => Some(BookHolder {
                device_name: marker.device_name.clone(),
                since: marker.since.to_rfc3339(),
            }),
            _ => None,
        }
    }
}

/// How an open treats other devices' markers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Claim {
    /// A fresh open: any other device's fresh marker wins.
    Open,
    /// Reopening the active book: our own claim, if we hold it, stays and
    /// only a later claim wins.
    Keep,
    /// Take over (or a new file): claim it now whatever the markers say.
    TakeOver,
}

pub struct Presence {
    device: Device,
    /// Serializes marker disk operations (`adopt`, `release`, `set_enabled`,
    /// `needs_reopen`, `heartbeat`) and remembers when our own marker was last
    /// written so rapid focus checks don't churn the synced marker file while
    /// keeping `state` free of disk I/O.
    /// Lock ordering: always acquire `io` before `state`.
    io: Mutex<Option<Instant>>,
    /// The active book and how we hold it; `None` while book-less.
    /// Never held across filesystem I/O, so [`Self::holder`] never blocks an
    /// async worker on disk activity.
    state: Mutex<Option<(PathBuf, Access)>>,
}

impl Presence {
    pub fn new(device: Device) -> Presence {
        Presence {
            device,
            io: Mutex::new(None),
            state: Mutex::new(None),
        }
    }

    /// How an open of `book` should hold it. `enabled` is the book's
    /// `device_presence` setting.
    pub fn decide(&self, book: &Path, enabled: bool, claim: Claim) -> Access {
        if !enabled {
            return Access::Untracked;
        }
        let now = Utc::now();
        let own_since = match claim {
            Claim::TakeOver => return Access::Holding { since: now },
            Claim::Open => None,
            Claim::Keep => match &*db::lock(&self.state) {
                Some((held, Access::Holding { since })) if held == book => Some(*since),
                _ => None,
            },
        };
        let markers = read_markers(&presence_dir(book));
        match holder_elsewhere(&markers, &self.device.id, own_since, now) {
            Some(marker) => Access::Elsewhere(marker),
            None => Access::Holding {
                since: own_since.unwrap_or(now),
            },
        }
    }

    /// Record the book now active (`None`: book-less) and how we hold it:
    /// writes our marker when holding, and removes the one we left for the
    /// previous book when that claim ended.
    pub fn adopt(&self, book: Option<&Path>, access: Access) {
        let mut io = db::lock(&self.io);
        self.adopt_locked(&mut io, book, access);
    }

    fn adopt_locked(
        &self,
        last_heartbeat: &mut MutexGuard<'_, Option<Instant>>,
        book: Option<&Path>,
        access: Access,
    ) {
        let previous_held = match &*db::lock(&self.state) {
            Some((previous, Access::Holding { .. })) => Some(previous.clone()),
            _ => None,
        };
        if let Some(previous) = previous_held {
            let still_held =
                book == Some(previous.as_path()) && matches!(access, Access::Holding { .. });
            if !still_held {
                remove_marker(&previous, &self.device.id);
            }
        }
        if let (Some(book), Access::Holding { since }) = (book, &access) {
            self.write(book, *since);
            **last_heartbeat = Some(Instant::now());
        } else {
            **last_heartbeat = None;
        }
        *db::lock(&self.state) = book.map(|b| (b.to_path_buf(), access));
    }

    /// Drop our claim on the active book (quit). Its marker is removed.
    pub fn release(&self) {
        self.adopt(None, Access::Untracked);
    }

    /// The book setting changed on this device: start or stop holding the
    /// active (writable) book. Serialized with `adopt`/`release` via `self.io`
    /// so a concurrent book switch or close can never be clobbered by a stale
    /// path read before the transition.
    pub fn set_enabled(&self, enabled: bool) {
        let mut io = db::lock(&self.io);
        let current = db::lock(&self.state).clone();
        let Some((book, access)) = current else {
            return;
        };
        match (enabled, access) {
            (false, Access::Holding { .. }) => {
                self.adopt_locked(&mut io, Some(&book), Access::Untracked);
            }
            (true, Access::Untracked) => {
                self.adopt_locked(&mut io, Some(&book), Access::Holding { since: Utc::now() });
            }
            _ => {}
        }
    }

    /// The other device holding the active book, if it opened read-only
    /// because of one. Touches only the in-memory `state` mutex (never `io`
    /// or disk), so it is safe to call from an async command.
    pub fn holder(&self) -> Option<BookHolder> {
        db::lock(&self.state)
            .as_ref()
            .and_then(|(_, access)| access.holder())
    }

    /// Focus check: refresh our heartbeat (throttled to
    /// [`FOCUS_HEARTBEAT_MIN_INTERVAL`]), and tell whether the active book
    /// must be reopened because who holds it changed: another device took
    /// it over from us, or the one holding it let go (closed it, or its
    /// marker went stale). A new holder elsewhere only updates the banner.
    pub fn needs_reopen(&self) -> bool {
        let mut last_heartbeat = db::lock(&self.io);
        let Some((book, access)) = db::lock(&self.state).clone() else {
            return false;
        };
        if matches!(access, Access::Untracked) {
            return false;
        }
        let now = Utc::now();
        let markers = read_markers(&presence_dir(&book));
        match access {
            Access::Untracked => false,
            Access::Holding { since } => {
                if holder_elsewhere(&markers, &self.device.id, Some(since), now).is_some() {
                    return true;
                }
                if last_heartbeat.is_none_or(|prev| prev.elapsed() >= FOCUS_HEARTBEAT_MIN_INTERVAL)
                {
                    write_marker(&book, &self.marker(since, now));
                    *last_heartbeat = Some(Instant::now());
                }
                false
            }
            Access::Elsewhere(_) => match holder_elsewhere(&markers, &self.device.id, None, now) {
                None => true,
                Some(marker) => {
                    *db::lock(&self.state) = Some((book, Access::Elsewhere(marker)));
                    false
                }
            },
        }
    }

    fn heartbeat(&self) {
        let mut last_heartbeat = db::lock(&self.io);
        let held = match &*db::lock(&self.state) {
            Some((book, Access::Holding { since })) => Some((book.clone(), *since)),
            _ => None,
        };
        if let Some((book, since)) = held {
            write_marker(&book, &self.marker(since, Utc::now()));
            *last_heartbeat = Some(Instant::now());
        }
    }

    fn write(&self, book: &Path, since: DateTime<Utc>) {
        write_marker(book, &self.marker(since, Utc::now()));
    }

    fn marker(&self, since: DateTime<Utc>, now: DateTime<Utc>) -> Marker {
        Marker {
            device_id: self.device.id.clone(),
            device_name: self.device.name.clone(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            since,
            heartbeat: now,
        }
    }
}

/// Background thread refreshing the active book's marker.
pub fn start_heartbeat_thread(presence: Arc<Presence>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(HEARTBEAT_INTERVAL);
        presence.heartbeat();
    });
}

/// `.<file name>-presence` next to the book (`.book.spendo-presence`).
pub fn presence_dir(book: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(book.file_name().unwrap_or_default());
    name.push("-presence");
    book.with_file_name(name)
}

fn marker_path(book: &Path, device_id: &str) -> PathBuf {
    presence_dir(book).join(format!("{device_id}.json"))
}

/// Read one marker file, capping the read at [`MAX_MARKER_BYTES`] so an
/// oversized file cannot allocate unbounded memory.
fn read_marker_file(path: &Path) -> Option<Marker> {
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_MARKER_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > MAX_MARKER_BYTES {
        log::warn!("ignoring oversized presence marker");
        return None;
    }
    serde_json::from_slice::<Marker>(&buf).ok()
}

/// Every readable marker in `dir`; a missing folder, non-regular entries
/// (symlinks, directories), oversized or invalid files (half-synced, another
/// tool's) are skipped.
fn read_markers(dir: &Path) -> Vec<Marker> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| read_marker_file(&path))
        .collect()
}

/// The other device holding the book: the latest fresh claim of another
/// device, if it is later than ours (`own_since`; `None` when we hold
/// nothing, so any fresh claim wins).
fn holder_elsewhere(
    markers: &[Marker],
    own_id: &str,
    own_since: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<Marker> {
    markers
        .iter()
        .filter(|m| m.device_id != own_id && m.is_fresh(now))
        .filter(|m| own_since.is_none_or(|own| m.since > own))
        .max_by_key(|m| m.since)
        .cloned()
}

/// Write through a temporary file renamed into place, so the sync tool (and
/// the other device) never reads half a marker.
fn write_marker(book: &Path, marker: &Marker) {
    let result = (|| -> std::io::Result<()> {
        let dir = presence_dir(book);
        std::fs::create_dir_all(&dir)?;
        let body = serde_json::to_string_pretty(marker).map_err(std::io::Error::other)?;
        let tmp = dir.join(format!(".{}.json.tmp", marker.device_id));
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, marker_path(book, &marker.device_id))
    })();
    if let Err(e) = result {
        log::warn!("couldn't write this device's presence marker: {e}");
    }
}

/// Remove our marker, and the folder once no device has one left.
fn remove_marker(book: &Path, device_id: &str) {
    match std::fs::remove_file(marker_path(book, device_id)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("couldn't remove this device's presence marker: {e}"),
    }
    std::fs::remove_dir(presence_dir(book)).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_book(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spendo-presence-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("book.spendo")
    }

    fn device(id: &str, name: &str) -> Presence {
        Presence::new(Device {
            id: id.to_string(),
            name: name.to_string(),
        })
    }

    fn marker(id: &str, since: DateTime<Utc>, heartbeat: DateTime<Utc>) -> Marker {
        Marker {
            device_id: id.to_string(),
            device_name: format!("{id}-host"),
            app_version: "0.0.0".to_string(),
            since,
            heartbeat,
        }
    }

    fn minutes(n: i64) -> chrono::TimeDelta {
        chrono::TimeDelta::minutes(n)
    }

    fn cleanup(book: &Path) {
        std::fs::remove_dir_all(book.parent().unwrap()).ok();
    }

    #[test]
    fn presence_dir_sits_next_to_the_book() {
        assert_eq!(
            presence_dir(Path::new("/sync/Household.spendo")),
            PathBuf::from("/sync/.Household.spendo-presence")
        );
    }

    #[test]
    fn holder_is_the_latest_fresh_claim_of_another_device() {
        let now = Utc::now();
        let markers = vec![
            marker("me", now - minutes(1), now),
            marker("a", now - minutes(30), now - minutes(1)),
            marker("b", now - minutes(20), now - minutes(2)),
            // Stale: its heartbeat stopped long ago.
            marker("c", now - minutes(5), now - minutes(11)),
        ];
        let holder = holder_elsewhere(&markers, "me", None, now).unwrap();
        assert_eq!(holder.device_id, "b");

        // Holding since before b's claim: b took over.
        let mine = now - minutes(25);
        assert_eq!(
            holder_elsewhere(&markers, "me", Some(mine), now)
                .unwrap()
                .device_id,
            "b"
        );
        // Our claim is the latest: older claims don't displace it.
        assert!(holder_elsewhere(&markers, "me", Some(now - minutes(1)), now).is_none());
        // Stale markers never hold the book.
        assert!(holder_elsewhere(&markers[3..], "me", None, now).is_none());
        // A clock running a little ahead still counts as fresh.
        let ahead = [marker("d", now, now + minutes(3))];
        assert!(holder_elsewhere(&ahead, "me", None, now).is_some());
    }

    #[test]
    fn a_fresh_marker_elsewhere_opens_read_only_and_take_over_displaces_it() {
        let book = tmp_book("takeover");
        let a = device("aaaa", "laptop");
        let b = device("bbbb", "desktop");

        // A opens: nobody else, so A holds it and writes its marker.
        let access = a.decide(&book, true, Claim::Open);
        assert!(matches!(access, Access::Holding { .. }));
        a.adopt(Some(&book), access);
        assert!(marker_path(&book, "aaaa").is_file());

        // B opens: A's fresh marker wins.
        let access = b.decide(&book, true, Claim::Open);
        let Access::Elsewhere(ref holder) = access else {
            panic!("expected read-only, got {access:?}");
        };
        assert_eq!(holder.device_name, "laptop");
        b.adopt(Some(&book), access);
        assert!(!marker_path(&book, "bbbb").exists());
        assert_eq!(b.holder().unwrap().device_name, "laptop");
        // Nothing changed for B yet.
        assert!(!b.needs_reopen());

        // B takes over; A notices on its next focus check.
        std::thread::sleep(Duration::from_millis(5));
        let access = b.decide(&book, true, Claim::TakeOver);
        b.adopt(Some(&book), access);
        assert!(b.holder().is_none());
        assert!(a.needs_reopen());
        let access = a.decide(&book, true, Claim::Keep);
        assert!(matches!(&access, Access::Elsewhere(m) if m.device_name == "desktop"));
        a.adopt(Some(&book), access);
        // A's claim ended: its marker is gone, B's stays.
        assert!(!marker_path(&book, "aaaa").exists());
        assert!(marker_path(&book, "bbbb").is_file());
        // B keeps holding through its own checks and reopens.
        assert!(!b.needs_reopen());
        assert!(matches!(
            b.decide(&book, true, Claim::Keep),
            Access::Holding { .. }
        ));

        // B closes: A is free again at its next check, and claims it.
        b.release();
        assert!(!presence_dir(&book).exists());
        assert!(a.needs_reopen());
        assert!(matches!(
            a.decide(&book, true, Claim::Keep),
            Access::Holding { .. }
        ));
        cleanup(&book);
    }

    #[test]
    fn stale_and_invalid_markers_are_ignored() {
        let book = tmp_book("stale");
        let dir = presence_dir(&book);
        std::fs::create_dir_all(&dir).unwrap();
        let now = Utc::now();
        let old = marker("cccc", now - minutes(60), now - minutes(30));
        std::fs::write(dir.join("cccc.json"), serde_json::to_string(&old).unwrap()).unwrap();
        std::fs::write(dir.join("dddd.json"), "{ half a fi").unwrap();

        let me = device("eeee", "here");
        assert!(matches!(
            me.decide(&book, true, Claim::Open),
            Access::Holding { .. }
        ));
        cleanup(&book);
    }

    #[test]
    fn presence_off_writes_nothing_and_ignores_markers() {
        let book = tmp_book("off");
        let a = device("aaaa", "laptop");
        let access = a.decide(&book, true, Claim::Open);
        a.adopt(Some(&book), access);

        let b = device("bbbb", "desktop");
        assert_eq!(b.decide(&book, false, Claim::Open), Access::Untracked);

        // Turning it off where it is held removes the marker; back on claims.
        a.set_enabled(false);
        assert!(!presence_dir(&book).exists());
        a.set_enabled(true);
        assert!(marker_path(&book, "aaaa").is_file());
        cleanup(&book);
    }

    #[test]
    fn switching_books_releases_the_previous_marker() {
        let first = tmp_book("first");
        let second = tmp_book("second");
        let me = device("aaaa", "laptop");
        me.adopt(Some(&first), me.decide(&first, true, Claim::Open));
        me.adopt(Some(&second), me.decide(&second, true, Claim::Open));
        assert!(!marker_path(&first, "aaaa").exists());
        assert!(marker_path(&second, "aaaa").is_file());
        me.release();
        assert!(!marker_path(&second, "aaaa").exists());
        cleanup(&first);
        cleanup(&second);
    }

    #[test]
    fn device_id_persists() {
        let dir = std::env::temp_dir().join(format!("spendo-device-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = Device::load(&dir);
        assert!(valid_id(&first.id));
        assert_eq!(Device::load(&dir).id, first.id);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn oversized_markers_are_ignored() {
        let book = tmp_book("cap");
        let dir = presence_dir(&book);
        std::fs::create_dir_all(&dir).unwrap();
        let now = Utc::now();

        // A valid marker padded beyond MAX_MARKER_BYTES with JSON whitespace
        // must be rejected without parsing.
        let big = marker("bbbb", now, now);
        let mut padded = serde_json::to_string(&big).unwrap();
        padded.push_str(&" ".repeat((MAX_MARKER_BYTES as usize) + 64));
        std::fs::write(dir.join("bbbb.json"), padded).unwrap();

        let small = marker("cccc", now - minutes(1), now);
        std::fs::write(
            dir.join("cccc.json"),
            serde_json::to_string(&small).unwrap(),
        )
        .unwrap();

        let markers = read_markers(&dir);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].device_id, "cccc");
        cleanup(&book);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_markers_are_ignored() {
        let book = tmp_book("symlink");
        let dir = presence_dir(&book);
        std::fs::create_dir_all(&dir).unwrap();
        let now = Utc::now();
        let real = book.parent().unwrap().join("outside.json");
        std::fs::write(
            &real,
            serde_json::to_string(&marker("bbbb", now, now)).unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(&real, dir.join("bbbb.json")).unwrap();

        assert!(read_markers(&dir).is_empty());
        cleanup(&book);
    }

    #[test]
    fn holder_does_not_block_on_io_lock() {
        let book = tmp_book("holder-lockfree");
        let me = device("aaaa", "laptop");
        let other = marker("bbbb", Utc::now(), Utc::now());
        me.adopt(Some(&book), Access::Elsewhere(other));

        // Simulate slow marker disk I/O holding `self.io`; `holder()` must read
        // purely from `self.state` without deadlocking on `self.io`.
        let _io = db::lock(&me.io);
        assert_eq!(me.holder().unwrap().device_name, "bbbb-host");
        drop(_io);
        cleanup(&book);
    }

    #[test]
    fn set_enabled_does_not_resurrect_closed_or_switched_book() {
        let first = tmp_book("race-first");
        let second = tmp_book("race-second");
        let me = Arc::new(device("aaaa", "laptop"));
        me.adopt(Some(&first), Access::Untracked);

        // Hold `io` to model an in-flight transition (close), start `set_enabled(true)`
        // on another thread, complete the close, and release `io`. `set_enabled`
        // must observe the closed state and must not write a marker for `first`.
        let mut io = db::lock(&me.io);
        let me_bg = me.clone();
        let handle = std::thread::spawn(move || {
            me_bg.set_enabled(true);
        });
        std::thread::sleep(Duration::from_millis(20));
        me.adopt_locked(&mut io, None, Access::Untracked);
        drop(io);
        handle.join().unwrap();

        assert!(db::lock(&me.state).is_none());
        assert!(!marker_path(&first, "aaaa").exists());

        // Same check for a switch from `first` (untracked) to `second` (holding):
        // a racing `set_enabled(false)` must operate on `second`, never `first`.
        me.adopt(Some(&first), Access::Untracked);
        let mut io = db::lock(&me.io);
        let me_bg = me.clone();
        let handle = std::thread::spawn(move || {
            me_bg.set_enabled(false);
        });
        std::thread::sleep(Duration::from_millis(20));
        me.adopt_locked(
            &mut io,
            Some(&second),
            Access::Holding { since: Utc::now() },
        );
        drop(io);
        handle.join().unwrap();

        assert!(matches!(
            &*db::lock(&me.state),
            Some((p, Access::Untracked)) if p == &second
        ));
        assert!(!marker_path(&first, "aaaa").exists());
        assert!(!marker_path(&second, "aaaa").exists());

        cleanup(&first);
        cleanup(&second);
    }

    #[test]
    fn needs_reopen_throttles_marker_rewrites_while_still_detecting_takeover() {
        let book = tmp_book("throttle");
        let a = device("aaaa", "laptop");
        let access = a.decide(&book, true, Claim::Open);
        a.adopt(Some(&book), access);

        let path = marker_path(&book, "aaaa");
        let first_body = std::fs::read_to_string(&path).unwrap();
        std::thread::sleep(Duration::from_millis(10));
        // Within FOCUS_HEARTBEAT_MIN_INTERVAL, focus check does not rewrite our marker.
        assert!(!a.needs_reopen());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first_body);

        // Once the throttle window has elapsed, focus check refreshes the marker.
        *db::lock(&a.io) =
            Some(Instant::now() - FOCUS_HEARTBEAT_MIN_INTERVAL - Duration::from_secs(1));
        assert!(!a.needs_reopen());
        let refreshed_body = std::fs::read_to_string(&path).unwrap();
        assert_ne!(refreshed_body, first_body);

        // Even right after a write, another device taking over is detected immediately.
        let b = device("bbbb", "desktop");
        std::thread::sleep(Duration::from_millis(5));
        b.adopt(Some(&book), b.decide(&book, true, Claim::TakeOver));
        assert!(a.needs_reopen());

        cleanup(&book);
    }
}
