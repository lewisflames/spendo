use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};
use tauri::State;

use crate::db::{run_blocking, run_io, run_read_blocking, with_tx_err, AppError, AppState};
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

fn too_many_attachments_message() -> String {
    format!("Keep it to at most {MAX_ATTACHMENTS_PER_TX} attachments per transaction")
}

/// Shared `AttachmentInfo` row mapper for `attachments` and
/// `reconcile_statement_files`.
pub(crate) fn attachment_info_from_row(
    row: &rusqlite::Row<'_>,
    offset: usize,
) -> rusqlite::Result<AttachmentInfo> {
    Ok(AttachmentInfo {
        guid: row.get(offset)?,
        filename: row.get(offset + 1)?,
        mime_type: row.get(offset + 2)?,
        byte_size: row.get(offset + 3)?,
        created_at: row.get(offset + 4)?,
    })
}

/// Truncate a filename to at most `max_chars` characters while keeping its
/// `.ext` suffix intact when it has one, so long names still pass extension
/// checks on open.
fn cap_filename(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    if let Some((stem, ext)) = name.rsplit_once('.') {
        let ext_len = ext.chars().count();
        if !stem.is_empty() && !ext.is_empty() && ext_len + 2 <= max_chars {
            let keep = max_chars - ext_len - 1;
            let trimmed_stem: String = stem.chars().take(keep).collect();
            let trimmed_stem = trimmed_stem.trim_end_matches('.');
            if !trimmed_stem.is_empty() {
                return format!("{trimmed_stem}.{ext}");
            }
        }
    }
    name.chars().take(max_chars).collect()
}

/// Read + validate a batch of picked/dropped files whose extensions are in
/// `allowed`, refusing oversized batches before touching disk.
pub(crate) fn prepare_files(
    paths: &[String],
    allowed: &[(&'static str, &'static str)],
    max_count: usize,
    too_many_message: &str,
) -> Result<Vec<PreparedAttachment>, AppError> {
    if paths.len() > max_count {
        return Err(AppError::Validation(too_many_message.to_string()));
    }
    paths
        .iter()
        .map(|path| prepare_file(path, allowed))
        .collect()
}

/// Read + validate one picked/dropped transaction attachment.
#[cfg(test)]
fn prepare_attachment(path: &str) -> Result<PreparedAttachment, AppError> {
    prepare_file(path, &ALLOWED_TYPES)
}

/// Validate count and read + validate transaction attachments before taking
/// the DB lock.
fn prepare_attachments(paths: &[String]) -> Result<Vec<PreparedAttachment>, AppError> {
    prepare_files(
        paths,
        &ALLOWED_TYPES,
        MAX_ATTACHMENTS_PER_TX,
        &too_many_attachments_message(),
    )
}

/// Read + validate one picked/dropped file whose extension is in `allowed`
/// (extension → MIME). Runs before the DB lock is taken (disk I/O never
/// happens while holding the connection).
pub(crate) fn prepare_file(
    path: &str,
    allowed: &[(&'static str, &'static str)],
) -> Result<PreparedAttachment, AppError> {
    prepare_file_with_limit(path, allowed, MAX_ATTACHMENT_BYTES)
}

fn read_bounded(
    reader: impl Read,
    initial_cap: usize,
    max_bytes: u64,
    filename: &str,
    read_err: impl FnOnce(std::io::Error) -> AppError,
) -> Result<Vec<u8>, AppError> {
    let mut data = Vec::with_capacity(initial_cap);
    // Cap the read to `max_bytes + 1` so a file growing during read never
    // allocates unbounded memory.
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(read_err)?;
    if data.is_empty() {
        return Err(AppError::Validation(format!("{filename} is empty")));
    }
    if data.len() as u64 > max_bytes {
        return Err(AppError::Validation(format!(
            "{filename} is larger than {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    Ok(data)
}

fn prepare_file_with_limit(
    path: &str,
    allowed: &[(&'static str, &'static str)],
    max_bytes: u64,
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
    let read_err =
        |e: std::io::Error| AppError::Io(format!("Failed to read {}: {e}", source.display()));
    // Check path metadata first so non-regular paths (directories, FIFOs) are
    // rejected before `File::open` could block.
    let path_meta = std::fs::metadata(source).map_err(read_err)?;
    if !path_meta.is_file() {
        return Err(AppError::Validation(format!(
            "Not a file: {}",
            source.display()
        )));
    }
    if path_meta.len() == 0 {
        return Err(AppError::Validation(format!("{filename} is empty")));
    }
    if path_meta.len() > max_bytes {
        return Err(AppError::Validation(format!(
            "{filename} is larger than {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    let file = std::fs::File::open(source).map_err(read_err)?;
    let fd_meta = file.metadata().map_err(read_err)?;
    if !fd_meta.is_file() {
        return Err(AppError::Validation(format!(
            "Not a file: {}",
            source.display()
        )));
    }
    let initial_cap = usize::try_from(fd_meta.len().min(max_bytes)).unwrap_or(0);
    let data = read_bounded(file, initial_cap, max_bytes, &filename, read_err)?;
    let filename = cap_filename(&filename, 255);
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
    let capped = cap_filename(trimmed, 120);
    if capped.is_empty() {
        "attachment".to_string()
    } else {
        capped
    }
}

/// Safe filename prefix for a preview copy's `guid`. Keeps plain ASCII
/// identifiers (`[A-Za-z0-9_-]`, up to 64 chars) readable and hashes anything
/// else (path separators, dots, empty strings, oversized ids) into a
/// fixed-length hex digest so a crafted book can never traverse out of
/// `preview_dir` or collide on an empty prefix.
fn preview_guid_key(guid: &str) -> String {
    if !guid.is_empty()
        && guid.len() <= 64
        && guid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        guid.to_string()
    } else {
        use std::fmt::Write;
        let digest = Sha256::digest(guid.as_bytes());
        let mut hex = String::with_capacity(32);
        for byte in &digest[..16] {
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }
}

/// Validate that `file_name` is a single normal path component and resolves
/// directly inside `dir` (never escaping via `..`, separators, or an absolute
/// path).
fn checked_preview_path(dir: &Path, file_name: &str) -> Result<PathBuf, AppError> {
    let mut components = Path::new(file_name).components();
    let is_single_normal = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    if !is_single_normal {
        return Err(AppError::Validation(
            "Invalid preview file name".to_string(),
        ));
    }
    let file = dir.join(file_name);
    if file.parent() != Some(dir) {
        return Err(AppError::Validation("Invalid preview path".to_string()));
    }
    Ok(file)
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

/// Delete the preview copies of one attachment (`<safe-guid>-*`), all of them
/// whatever their age: the attachment is gone.
pub(crate) fn remove_previews_for(dir: &Path, guid: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{}-", preview_guid_key(guid));
    for entry in entries.flatten() {
        let path = entry.path();
        if path.parent() != Some(dir) {
            continue;
        }
        let is_file = path.symlink_metadata().is_ok_and(|m| !m.is_dir());
        if is_file && entry.file_name().to_string_lossy().starts_with(&prefix) {
            if let Err(e) = std::fs::remove_file(&path) {
                log::warn!("could not remove attachment preview: {e}");
            }
        }
    }
}

/// Write one preview copy, readable by this user only on Unix (folder `0700`,
/// file `0600`, also when either already existed with looser modes).
/// Removes any pre-existing file or symlink first and creates the file
/// exclusively (`create_new`, i.e. `O_CREAT | O_EXCL`), so a symlink at the
/// preview path is never followed.
fn write_preview(dir: &Path, file_name: &str, data: &[u8]) -> Result<PathBuf, AppError> {
    let dir_err = |e: std::io::Error| AppError::Io(format!("Failed to create preview folder: {e}"));
    let file_err = |e: std::io::Error| AppError::Io(format!("Failed to write preview file: {e}"));
    let file = checked_preview_path(dir, file_name)?;
    if dir
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(AppError::Io(
            "Preview folder must not be a symlink".to_string(),
        ));
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(dir_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(dir_err)?;
    }
    match std::fs::remove_file(&file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(file_err(e)),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(&file).map_err(file_err)?;
    if let Err(e) = std::io::Write::write_all(&mut handle, data) {
        drop(handle);
        let _ = std::fs::remove_file(&file);
        return Err(file_err(e));
    }
    Ok(file)
}

/// Write an exported attachment atomically via a temp file in the destination's
/// folder + rename, so a failed write never truncates an existing file.
fn write_export_file(dest: &Path, data: &[u8]) -> Result<(), AppError> {
    let err = |e: std::io::Error| AppError::Io(format!("Failed to write file: {e}"));
    let file_name = dest
        .file_name()
        .ok_or_else(|| AppError::Validation("Choose a valid destination file".to_string()))?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".{}.partial", uuid::Uuid::new_v4()));
    let temp = parent.join(temp_name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(err)?;
    if let Err(e) = std::io::Write::write_all(&mut file, data) {
        drop(file);
        let _ = std::fs::remove_file(&temp);
        return Err(err(e));
    }
    drop(file);
    std::fs::rename(&temp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        err(e)
    })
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
        .query_map(params![tx_guid], |row| attachment_info_from_row(row, 0))?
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
        return Err(AppError::Validation(too_many_attachments_message()));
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
            return Err(AppError::Validation(too_many_attachments_message()));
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
    run_read_blocking(state.db.clone(), move |conn| {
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
    if input.paths.is_empty() {
        return Err(AppError::Validation(
            "Pick a file to attach first".to_string(),
        ));
    }
    if input.paths.len() > MAX_ATTACHMENTS_PER_TX {
        return Err(AppError::Validation(too_many_attachments_message()));
    }
    let tx_guid = input.tx_guid;
    let paths = input.paths;
    // Disk I/O first (house rule): read + validate the file before touching
    // the DB lock; a bad file fails with its own message.
    let prepared = run_io(move || prepare_attachments(&paths)).await?;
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
    let dest_path = dest_path.trim().to_string();
    if dest_path.is_empty() {
        return Err(AppError::Validation(
            "Choose a destination file".to_string(),
        ));
    }
    state.ensure_not_active_book(Path::new(&dest_path))?;
    let (_, _, data) =
        run_read_blocking(state.db.clone(), move |conn| fetch_blob(conn, &guid)).await?;
    run_io(move || write_export_file(Path::new(&dest_path), &data)).await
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
        run_read_blocking(state.db.clone(), move |conn| fetch_blob(conn, &blob_guid)).await?;
    let dir = state.preview_dir.clone();
    run_io(move || open_preview(&dir, &guid, &filename, &data, &ALLOWED_TYPES)).await
}

/// Validate the sanitized filename against `allowed`, confine the path inside
/// `dir` with a sanitized `guid`, and write the preview file.
pub(crate) fn stage_preview(
    dir: &Path,
    guid: &str,
    filename: &str,
    data: &[u8],
    allowed: &[(&'static str, &'static str)],
) -> Result<PathBuf, AppError> {
    let safe_name = sanitize_file_name(filename);
    // Re-validate the sanitized filename's extension before writing or opening
    // so a crafted `.spendo` row (e.g. `receipt.desktop`) is never launched.
    mime_for_path(Path::new(&safe_name), allowed)?;
    let safe_guid = preview_guid_key(guid);
    write_preview(dir, &format!("{safe_guid}-{safe_name}"), data)
}

/// Write a validated preview copy of `data` in `dir` and hand it to the OS
/// default application. Runs inside `run_io`.
pub(crate) fn open_preview(
    dir: &Path,
    guid: &str,
    filename: &str,
    data: &[u8],
    allowed: &[(&'static str, &'static str)],
) -> Result<(), AppError> {
    let path = stage_preview(dir, guid, filename, data, allowed)?;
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
        // Long filenames preserve their extension so they remain openable.
        let long_name = format!("{}.pdf", "a".repeat(200));
        let capped = sanitize_file_name(&long_name);
        assert!(capped.chars().count() <= 120);
        assert!(capped.ends_with(".pdf"), "{capped}");
    }

    #[test]
    fn preview_confines_traversal_and_absolute_guids_inside_preview_dir() {
        let root = tmp_dir("previews-traversal");
        let dir = root.join(PREVIEW_DIR_NAME);
        let outside = root.join("evil-receipt.pdf");
        let abs_target = root.join("abs-target");
        let abs_guid = abs_target.to_string_lossy().to_string();

        for guid in [
            "../evil",
            "../../.config/autostart/evil",
            "/tmp/evil",
            &abs_guid,
            "..",
            "",
        ] {
            let written = stage_preview(&dir, guid, "receipt.pdf", b"%PDF", &ALLOWED_TYPES)
                .unwrap_or_else(|e| panic!("staging sanitized guid {guid:?} failed: {e}"));
            assert_eq!(
                written.parent(),
                Some(dir.as_path()),
                "escaped dir for {guid:?}"
            );
            assert_eq!(std::fs::read(&written).unwrap(), b"%PDF");
            remove_previews_for(&dir, guid);
            assert!(!written.exists(), "cleanup missed preview for {guid:?}");
        }
        assert!(
            !outside.exists(),
            "traversal guid wrote outside preview dir"
        );
        assert!(!Path::new("/tmp/evil-receipt.pdf").exists());
        assert!(!root.join("abs-target-receipt.pdf").exists());

        // `write_preview` itself rejects any non-normal or escaping filename.
        for bad in [
            "../evil-receipt.pdf",
            "/tmp/evil-receipt.pdf",
            "a/b.pdf",
            "..",
            ".",
        ] {
            let err = write_preview(&dir, bad, b"%PDF").unwrap_err();
            assert_eq!(err.kind(), "validation", "expected validation for {bad:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn open_preview_rejects_disallowed_extensions_before_writing() {
        let root = tmp_dir("previews-ext");
        let dir = root.join(PREVIEW_DIR_NAME);
        for bad in [
            "receipt.desktop",
            "receipt.command",
            "receipt.webloc",
            "receipt.sh",
            "receipt.pdf.desktop",
            "receipt",
            "...",
            ".pdf",
        ] {
            let err = open_preview(&dir, "g1", bad, b"#!/bin/sh\n", &ALLOWED_TYPES).unwrap_err();
            assert_eq!(err.kind(), "validation", "accepted {bad:?}");
            assert!(
                !dir.exists(),
                "disallowed filename {bad:?} must not create preview dir or file"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prepare_attachments_rejects_excess_count_before_reading_disk() {
        // Non-existent paths: if disk I/O happened first this would fail with `io`,
        // not the count limit's `validation`.
        let too_many: Vec<String> = (0..=MAX_ATTACHMENTS_PER_TX)
            .map(|i| format!("/definitely/missing/file-{i}.pdf"))
            .collect();
        let err = prepare_attachments(&too_many).unwrap_err();
        assert_eq!(err.kind(), "validation", "unexpected error: {err:?}");
        assert!(err.to_string().contains("at most"), "{err}");
    }

    #[test]
    fn prepare_file_caps_read_with_limit() {
        let dir = tmp_dir("bounded-read");
        let ok_path = write_file(&dir, "small.pdf", b"12345");
        let ok = prepare_file_with_limit(&ok_path, &ALLOWED_TYPES, 5).unwrap();
        assert_eq!(ok.data, b"12345");

        let big_path = write_file(&dir, "big.pdf", b"123456");
        let err = prepare_file_with_limit(&big_path, &ALLOWED_TYPES, 5).unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("larger than"), "{err}");

        // Even an unbounded stream stops immediately at `limit + 1`.
        let err = read_bounded(std::io::repeat(b'a'), 0, 5, "grow.pdf", |e| {
            AppError::Io(e.to_string())
        })
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        assert!(err.to_string().contains("larger than"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn write_preview_replaces_symlink_without_following_target() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmp_dir("previews-symlink");
        let dir = root.join(PREVIEW_DIR_NAME);
        std::fs::create_dir(&dir).unwrap();
        let target = PathBuf::from(write_file(&root, "secret.pdf", b"keep-me"));
        let link = dir.join("g1-receipt.pdf");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let written = write_preview(&dir, "g1-receipt.pdf", b"preview").unwrap();
        assert_eq!(written, link);
        assert!(
            !written.symlink_metadata().unwrap().file_type().is_symlink(),
            "preview must be a regular file, not the pre-existing symlink"
        );
        assert_eq!(
            written.symlink_metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&written).unwrap(), b"preview");
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"keep-me",
            "symlink target must never be overwritten"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn write_export_file_writes_atomically_and_overwrites_cleanly() {
        let dir = tmp_dir("export");
        let dest = dir.join("receipt.pdf");
        write_export_file(&dest, b"first").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"first");
        write_export_file(&dest, b"second").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"second");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
