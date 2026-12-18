use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tauri::State;

use crate::db::{run_blocking, run_io, with_tx_err, AppError, AppState};
use crate::utils;

/// Files attached to a transaction. Up to `MAX_ATTACHMENTS_PER_TX` files per
/// transaction (PDF or images); files accumulate — adding never replaces or
/// clears existing ones. Bytes live in the `.spendo`
/// book (see the `attachments` table comment in `db.rs`) so the file stays
/// portable; deleting a transaction removes its attachments permanently.
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_ATTACHMENTS_PER_TX: usize = 10;

/// Extension → MIME allowlist. The frontend file-dialog filter mirrors this,
/// but the backend is the source of truth — never trust the caller.
pub(crate) const ALLOWED_TYPES: [(&str, &str); 6] = [
    ("pdf", "application/pdf"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
];

/// Folder (under the app cache dir) holding the plaintext copies
/// `open_attachment` hands to the system viewer, named `<guid>-<file name>`.
pub const PREVIEW_DIR_NAME: &str = "attachment-previews";

/// How long a preview survives a cleanup: a viewer may still be opening a file
/// it was just handed when the book switches or the app quits.
pub const PREVIEW_GRACE: Duration = Duration::from_secs(2 * 60);

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    pub guid: String,
    pub filename: String,
    pub mime_type: String,
    pub byte_size: i64,
    pub created_at: String,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentAddInput {
    pub tx_guid: String,
    pub paths: Vec<String>,
}

/// A file read from disk and validated, ready to insert.
#[derive(Debug)]
pub(crate) struct PreparedAttachment {
    pub(crate) filename: String,
    pub(crate) mime_type: &'static str,
    pub(crate) data: Vec<u8>,
}

fn mime_for_path(
    path: &Path,
    allowed: &[(&'static str, &'static str)],
) -> Result<&'static str, AppError> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    allowed
        .iter()
        .find(|(candidate, _)| *candidate == extension)
        .map(|(_, mime)| *mime)
        .ok_or_else(|| {
            AppError::Validation(if extension.is_empty() {
                format!("Unsupported file type: {}", path.display())
            } else {
                format!("Unsupported file type: .{extension}")
            })
        })
}

/// Read + validate one picked/dropped transaction attachment.
fn prepare_attachment(path: &str) -> Result<PreparedAttachment, AppError> {
    prepare_file(path, &ALLOWED_TYPES)
}

/// Read + validate one picked/dropped file whose extension is in `allowed`
/// (extension → MIME). Runs before the DB lock is taken (disk I/O never
/// happens while holding the connection).
pub(crate) fn prepare_file(
    path: &str,
    allowed: &[(&'static str, &'static str)],
) -> Result<PreparedAttachment, AppError> {
    let source = Path::new(path);
    let filename = source
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            AppError::Validation(format!("Unreadable file name: {}", source.display()))
        })?;
    let mime_type = mime_for_path(source, allowed)?;
    let metadata = std::fs::metadata(source)
        .map_err(|e| AppError::Io(format!("Failed to read {}: {e}", source.display())))?;
    if !metadata.is_file() {
        return Err(AppError::Validation(format!(
            "Not a file: {}",
            source.display()
        )));
    }
    if metadata.len() == 0 {
        return Err(AppError::Validation(format!("{filename} is empty")));
    }
    if metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err(AppError::Validation(format!(
            "{filename} is larger than {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    let data = std::fs::read(source)
        .map_err(|e| AppError::Io(format!("Failed to read {}: {e}", source.display())))?;
    // The file could have grown between `metadata` and `read`.
    if data.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(AppError::Validation(format!(
            "{filename} is larger than {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    let filename: String = filename.chars().take(255).collect();
    Ok(PreparedAttachment {
        filename,
        mime_type,
        data,
    })
}

/// Safe basename for the cache file `open_attachment` writes before handing it
/// to the OS. Strips path separators and dot runs so a crafted attachment name
/// can never escape the preview folder.
pub(crate) fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.replace("..", "_");
    let trimmed = collapsed.trim().trim_matches('.');
    let capped: String = trimmed.chars().take(120).collect();
    if capped.is_empty() {
        "attachment".to_string()
    } else {
        capped
    }
}

/// Delete the preview copies in `dir` last modified before `now - grace`
/// (every one with a zero grace). Only plain files directly inside `dir` are
/// removed: subfolders are never entered and a symlink loses only the link,
/// so nothing outside the folder is touched. Returns how many were deleted;
/// a missing folder is nothing to clean, and a file that can't be removed
/// waits for the next cleanup.
pub(crate) fn clear_previews(dir: &Path, grace: Duration, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let cutoff = now.checked_sub(grace).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        // An unreadable mtime counts as old: a preview must not linger.
        let recent = meta.modified().is_ok_and(|m| m > cutoff);
        if !recent && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// [`clear_previews`] for the app's preview folder, logging what it removed.
/// Runs on startup, on every book switch or close and on quit.
pub(crate) fn clear_preview_dir(dir: &Path) {
    let removed = clear_previews(dir, PREVIEW_GRACE, SystemTime::now());
    if removed > 0 {
        log::info!("removed {removed} attachment preview file(s)");
    }
}

/// Delete the preview copies of one attachment (`<guid>-*`), all of them
/// whatever their age: the attachment is gone.
pub(crate) fn remove_previews_for(dir: &Path, guid: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{guid}-");
    for entry in entries.flatten() {
        let is_file = entry.path().symlink_metadata().is_ok_and(|m| !m.is_dir());
        if is_file && entry.file_name().to_string_lossy().starts_with(&prefix) {
            if let Err(e) = std::fs::remove_file(entry.path()) {
                log::warn!("could not remove attachment preview: {e}");
            }
        }
    }
}

/// Write one preview copy, readable by this user only on Unix (folder `0700`,
/// file `0600`, also when either already existed with looser modes).
fn write_preview(dir: &Path, file_name: &str, data: &[u8]) -> Result<PathBuf, AppError> {
    let dir_err = |e: std::io::Error| AppError::Io(format!("Failed to create preview folder: {e}"));
    let file_err = |e: std::io::Error| AppError::Io(format!("Failed to write preview file: {e}"));
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(dir_err)?;
    let file = dir.join(file_name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(dir_err)?;
        options.mode(0o600);
        // `mode` only applies to a new file; tighten one left by an older version.
        if file.exists() {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .map_err(file_err)?;
        }
    }
    let mut handle = options.open(&file).map_err(file_err)?;
    std::io::Write::write_all(&mut handle, data).map_err(file_err)?;
    Ok(file)
}

pub(crate) fn list_attachments(
    conn: &Connection,
    tx_guid: &str,
) -> Result<Vec<AttachmentInfo>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT guid, filename, mime_type, byte_size, created_at
         FROM attachments
         WHERE tx_guid = ?1
         ORDER BY created_at ASC, guid ASC",
    )?;
    let rows = stmt
        .query_map(params![tx_guid], |row| {
            Ok(AttachmentInfo {
                guid: row.get(0)?,
                filename: row.get(1)?,
                mime_type: row.get(2)?,
                byte_size: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Insert validated files for one transaction: existence and per-transaction
/// count checks run inside the same transaction as the inserts, so a batch
/// that would exceed the limit fails atomically. Files accumulate — existing
/// rows are never deleted here.
fn insert_attachments(
    conn: &Connection,
    tx_guid: &str,
    prepared: Vec<PreparedAttachment>,
) -> Result<Vec<AttachmentInfo>, AppError> {
    if prepared.is_empty() {
        return Err(AppError::Validation(
            "Pick a file to attach first".to_string(),
        ));
    }
    if prepared.len() > MAX_ATTACHMENTS_PER_TX {
        return Err(AppError::Validation(format!(
            "Keep it to at most {MAX_ATTACHMENTS_PER_TX} attachments per transaction"
        )));
    }
    with_tx_err(conn, || {
        let exists = conn
            .query_row(
                "SELECT 1 FROM transactions WHERE guid = ?1",
                params![tx_guid],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Err(AppError::NotFound(
                "Transaction not found. It may have been removed".to_string(),
            ));
        }

        let existing: i64 = conn.query_row(
            "SELECT COUNT(*) FROM attachments WHERE tx_guid = ?1",
            params![tx_guid],
            |row| row.get(0),
        )?;
        if existing as usize + prepared.len() > MAX_ATTACHMENTS_PER_TX {
            return Err(AppError::Validation(format!(
                "Keep it to at most {MAX_ATTACHMENTS_PER_TX} attachments per transaction"
            )));
        }

        let mut infos = Vec::with_capacity(prepared.len());
        for attachment in prepared {
            let guid = uuid::Uuid::new_v4().to_string();
            let byte_size = attachment.data.len() as i64;
            let created_at = utils::iso_now();
            let insert = conn.execute(
                "INSERT INTO attachments
                 (guid, tx_guid, filename, mime_type, byte_size, data, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    &guid,
                    tx_guid,
                    &attachment.filename,
                    attachment.mime_type,
                    byte_size,
                    attachment.data,
                    &created_at,
                ],
            );
            if let Err(e) = insert {
                // Books created before the multi-attachment schema still carry
                // `UNIQUE(tx_guid)` (no migrations by design). Surface that as
                // guidance instead of a raw constraint message.
                return Err(match AppError::from(e) {
                    AppError::Db(db) if db.is_unique() => AppError::Validation(
                        "This book holds one attachment per transaction. Clear your data or start a new book to add more"
                            .to_string(),
                    ),
                    other => other,
                });
            }
            infos.push(AttachmentInfo {
                guid,
                filename: attachment.filename,
                mime_type: attachment.mime_type.to_string(),
                byte_size,
                created_at,
            });
        }
        Ok(infos)
    })
}

fn delete_attachment_inner(conn: &Connection, guid: &str) -> Result<(), AppError> {
    let deleted = conn.execute("DELETE FROM attachments WHERE guid = ?1", params![guid])?;
    if deleted == 0 {
        return Err(AppError::NotFound(
            "Attachment not found. It may have been removed".to_string(),
        ));
    }
    Ok(())
}

/// `(filename, mime_type, bytes)` for one attachment, or `NotFound`.
fn fetch_blob(conn: &Connection, guid: &str) -> Result<(String, String, Vec<u8>), AppError> {
    conn.query_row(
        "SELECT filename, mime_type, data FROM attachments WHERE guid = ?1",
        params![guid],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()?
    .ok_or_else(|| AppError::NotFound("Attachment not found. It may have been removed".to_string()))
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_attachments(
    state: State<'_, AppState>,
    tx_guid: String,
) -> Result<Vec<AttachmentInfo>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        list_attachments(conn, &tx_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn add_attachments(
    state: State<'_, AppState>,
    input: AttachmentAddInput,
) -> Result<Vec<AttachmentInfo>, AppError> {
    let tx_guid = input.tx_guid;
    // Disk I/O first (house rule): read + validate the file before touching
    // the DB lock; a bad file fails with its own message.
    let prepared = run_io(move || {
        input
            .paths
            .iter()
            .map(|path| prepare_attachment(path))
            .collect::<Result<Vec<_>, _>>()
    })
    .await?;
    run_blocking(state.db.clone(), move |conn| {
        insert_attachments(conn, &tx_guid, prepared)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_attachment(state: State<'_, AppState>, guid: String) -> Result<(), AppError> {
    let delete_guid = guid.clone();
    run_blocking(state.db.clone(), move |conn| {
        delete_attachment_inner(conn, &delete_guid)
    })
    .await?;
    // Best effort: the attachment is already gone, so a leftover copy is
    // logged and swept by the next cleanup rather than failing the delete.
    let dir = state.preview_dir.clone();
    run_io(move || {
        remove_previews_for(&dir, &guid);
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn export_attachment(
    state: State<'_, AppState>,
    guid: String,
    dest_path: String,
) -> Result<(), AppError> {
    state.ensure_not_active_book(Path::new(dest_path.trim()))?;
    let (_, _, data) = run_blocking(state.db.clone(), move |conn| fetch_blob(conn, &guid)).await?;
    run_io(move || {
        std::fs::write(&dest_path, data)
            .map_err(|e| AppError::Io(format!("Failed to write file: {e}")))
    })
    .await
}

/// Write the bytes to the preview folder (`AppState::preview_dir`) and hand
/// the file to the OS default application. The copy is deleted with the
/// attachment and by the cleanup on book switch, close, quit and startup
/// (`clear_preview_dir`). The opener runs in Rust, so no new capability scopes
/// are needed for arbitrary user-chosen paths.
#[tauri::command]
#[specta::specta]
pub async fn open_attachment(state: State<'_, AppState>, guid: String) -> Result<(), AppError> {
    let blob_guid = guid.clone();
    let (filename, _, data) =
        run_blocking(state.db.clone(), move |conn| fetch_blob(conn, &blob_guid)).await?;
    let dir = state.preview_dir.clone();
    run_io(move || open_preview(&dir, &guid, &filename, &data)).await
}

/// Write a preview copy of `data` as `<guid>-<file name>` in `dir` and hand
/// it to the OS default application. Runs inside `run_io`.
pub(crate) fn open_preview(
    dir: &Path,
    guid: &str,
    filename: &str,
    data: &[u8],
) -> Result<(), AppError> {
    let path = write_preview(
        dir,
        &format!("{guid}-{}", sanitize_file_name(filename)),
        data,
    )?;
    tauri_plugin_opener::open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| AppError::Io(format!("Failed to open file: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use std::path::PathBuf;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t1', '2024-01-10')",
            [],
        )
        .unwrap();
        conn
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spendo-attachments-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> String {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().to_string()
    }

    fn prepared(path: &str) -> PreparedAttachment {
        prepare_attachment(path).expect("file must prepare")
    }

    #[test]
    fn add_list_fetch_and_delete_round_trip() {
        let conn = setup();
        let dir = tmp_dir("roundtrip");
        let path = write_file(&dir, "receipt.pdf", b"fake-pdf-bytes");

        let infos = insert_attachments(&conn, "t1", vec![prepared(&path)]).unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].filename, "receipt.pdf");
        assert_eq!(infos[0].mime_type, "application/pdf");
        assert_eq!(infos[0].byte_size, 14);

        let listed = list_attachments(&conn, "t1").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], infos[0]);

        let (filename, mime_type, data) = fetch_blob(&conn, &infos[0].guid).unwrap();
        assert_eq!(filename, "receipt.pdf");
        assert_eq!(mime_type, "application/pdf");
        assert_eq!(data, b"fake-pdf-bytes");

        delete_attachment_inner(&conn, &infos[0].guid).unwrap();
        assert!(list_attachments(&conn, "t1").unwrap().is_empty());
        let err = delete_attachment_inner(&conn, &infos[0].guid).unwrap_err();
        assert!(err.to_string().contains("not found"), "unexpected: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prepare_rejects_unsupported_empty_missing_and_oversized() {
        let dir = tmp_dir("reject");
        // Unsupported extensions (text is not accepted; PDF + images are).
        let txt = write_file(&dir, "notes.txt", b"hi");
        assert!(prepare_attachment(&txt)
            .unwrap_err()
            .to_string()
            .contains("Unsupported"));
        // Accepted image types prepare fine.
        for name in [
            "photo.png",
            "photo.jpg",
            "photo.jpeg",
            "anim.gif",
            "img.webp",
        ] {
            let path = write_file(&dir, name, b"hi");
            let ok = prepared(&path);
            assert!(!ok.filename.is_empty(), "unexpected empty name for {name}");
        }
        // Empty file.
        let empty = write_file(&dir, "empty.pdf", b"");
        assert!(prepare_attachment(&empty)
            .unwrap_err()
            .to_string()
            .contains("empty"));
        // Missing file.
        let missing = dir.join("nope.pdf");
        assert!(prepare_attachment(&missing.to_string_lossy()).is_err());
        // Oversized file: sparse on disk, no need to materialize 10 MB.
        let big = dir.join("big.pdf");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_ATTACHMENT_BYTES + 1)
            .unwrap();
        assert!(prepare_attachment(&big.to_string_lossy())
            .unwrap_err()
            .to_string()
            .contains("larger than"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn add_enforces_tx_existence_limit_and_appends() {
        let conn = setup();
        let dir = tmp_dir("append");
        let first = write_file(&dir, "a.pdf", b"x");
        let second = write_file(&dir, "b.png", b"yy");

        let err = insert_attachments(&conn, "nope", vec![prepared(&first)]).unwrap_err();
        assert!(err.to_string().contains("not found"), "unexpected: {err}");

        // More than the per-transaction limit in a single call is rejected.
        let too_many: Vec<PreparedAttachment> = (0..MAX_ATTACHMENTS_PER_TX + 1)
            .map(|_| prepared(&first))
            .collect();
        let err = insert_attachments(&conn, "t1", too_many).unwrap_err();
        assert!(err.to_string().contains("at most"), "unexpected: {err}");

        // Adding files accumulates instead of replacing.
        let infos = insert_attachments(&conn, "t1", vec![prepared(&first)]).unwrap();
        assert_eq!(infos.len(), 1);
        let more = insert_attachments(&conn, "t1", vec![prepared(&second)]).unwrap();
        assert_eq!(more.len(), 1);
        assert_eq!(more[0].filename, "b.png");
        assert_eq!(more[0].mime_type, "image/png");
        let listed = list_attachments(&conn, "t1").unwrap();
        assert_eq!(listed.len(), 2);

        // Filling up to the limit works; one more is rejected.
        for i in 2..MAX_ATTACHMENTS_PER_TX {
            let path = write_file(&dir, &format!("f{i}.pdf"), b"z");
            insert_attachments(&conn, "t1", vec![prepared(&path)]).unwrap();
        }
        assert_eq!(
            list_attachments(&conn, "t1").unwrap().len(),
            MAX_ATTACHMENTS_PER_TX
        );
        let err = insert_attachments(&conn, "t1", vec![prepared(&first)]).unwrap_err();
        assert!(err.to_string().contains("at most"), "unexpected: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn deleting_transaction_cascades_to_attachments() {
        let conn = setup();
        let dir = tmp_dir("cascade");
        let path = write_file(&dir, "a.pdf", b"x");
        insert_attachments(&conn, "t1", vec![prepared(&path)]).unwrap();

        conn.execute("DELETE FROM transactions WHERE guid = 't1'", [])
            .unwrap();
        assert!(list_attachments(&conn, "t1").unwrap().is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// Set a file's mtime to `age` before `now`.
    fn age_file(path: &Path, now: SystemTime, age: Duration) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(now - age)
            .unwrap();
    }

    #[test]
    fn clear_previews_removes_old_files_only_inside_the_folder() {
        let root = tmp_dir("previews");
        let dir = root.join(PREVIEW_DIR_NAME);
        let now = SystemTime::now();
        let old = write_preview(&dir, "g1-old.pdf", b"old").unwrap();
        let fresh = write_preview(&dir, "g2-fresh.pdf", b"new").unwrap();
        age_file(&old, now, PREVIEW_GRACE + Duration::from_secs(1));
        age_file(&fresh, now, Duration::from_secs(10));
        // Neighbours of the folder and a subfolder inside it stay put.
        let sibling = PathBuf::from(write_file(&root, "sibling.pdf", b"keep"));
        age_file(&sibling, now, Duration::from_secs(3600));
        let nested_dir = dir.join("nested");
        std::fs::create_dir(&nested_dir).unwrap();
        let nested = PathBuf::from(write_file(&nested_dir, "inner.pdf", b"keep"));
        age_file(&nested, now, Duration::from_secs(3600));

        assert_eq!(clear_previews(&dir, PREVIEW_GRACE, now), 1);
        assert!(!old.exists());
        assert!(fresh.exists(), "a preview inside the grace period survives");
        assert!(sibling.exists() && nested.exists());

        // Without a grace period every preview goes, still nothing else.
        assert_eq!(clear_previews(&dir, Duration::ZERO, now), 1);
        assert!(!fresh.exists());
        assert!(sibling.exists() && nested.exists() && dir.is_dir());

        // A missing folder is nothing to clean.
        assert_eq!(
            clear_previews(&root.join("missing"), Duration::ZERO, now),
            0
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn clear_previews_removes_a_symlink_but_not_its_target() {
        let root = tmp_dir("previews-link");
        let dir = root.join(PREVIEW_DIR_NAME);
        std::fs::create_dir(&dir).unwrap();
        let target = PathBuf::from(write_file(&root, "target.pdf", b"keep"));
        let link = dir.join("g1-link.pdf");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert_eq!(clear_previews(&dir, Duration::ZERO, SystemTime::now()), 1);
        assert!(link.symlink_metadata().is_err());
        assert!(target.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remove_previews_for_deletes_only_that_attachment() {
        let root = tmp_dir("previews-guid");
        let dir = root.join(PREVIEW_DIR_NAME);
        let mine = write_preview(&dir, "g1-receipt.pdf", b"a").unwrap();
        let again = write_preview(&dir, "g1-renamed.pdf", b"b").unwrap();
        let other = write_preview(&dir, "g10-receipt.pdf", b"c").unwrap();

        remove_previews_for(&dir, "g1");
        assert!(!mine.exists() && !again.exists());
        assert!(other.exists(), "another guid sharing a prefix is kept");
        remove_previews_for(&root.join("missing"), "g1");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn write_preview_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmp_dir("previews-mode");
        let dir = root.join(PREVIEW_DIR_NAME);
        // Tightens a folder and file an older version created world-readable.
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let stale = dir.join("g1-old.pdf");
        std::fs::write(&stale, b"old").unwrap();
        std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o644)).unwrap();

        let rewritten = write_preview(&dir, "g1-old.pdf", b"new").unwrap();
        let created = write_preview(&dir, "g2-new.pdf", b"new").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&rewritten), 0o600);
        assert_eq!(mode(&created), 0o600);
        assert_eq!(std::fs::read(&rewritten).unwrap(), b"new");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sanitize_file_name_never_yields_path_parts() {
        assert_eq!(sanitize_file_name("receipt.pdf"), "receipt.pdf");
        for name in ["../../etc/passwd", "..", "a/b\\c:d.pdf", "", "   ", "..."] {
            let out = sanitize_file_name(name);
            assert!(!out.is_empty(), "empty sanitized name for {name:?}");
            assert!(
                !out.contains('/') && !out.contains('\\') && !out.contains(".."),
                "unsafe sanitized name {out:?} for {name:?}"
            );
        }
    }
}
