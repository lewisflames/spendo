//! Statement files kept with a finished reconciliation
//! (`reconcile_statement_files`, schema version 8): the PDF, the statement CSV
//! or a picture a statement was checked against. Finish attaches them to the
//! batch it records; a finished batch takes more later. A file whose batch is
//! deleted (Undo last statement) keeps its account with a NULL `batch_guid`
//! (`ON DELETE SET NULL`) and the account's next Finish adopts it. Files are
//! read and validated like transaction attachments (`attachments::prepare_file`)
//! and open through the same preview folder.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::State;

use crate::attachments::{self, AttachmentInfo, PreparedAttachment};
use crate::db::{run_blocking, run_io, run_read_blocking, with_tx_err, AppError, AppState};
use crate::utils;

/// Most files one finished statement keeps. Finish never fails over files a
/// reopened statement left waiting: the cap applies only to new files.
pub const MAX_STATEMENT_FILES: usize = 5;

/// Extension → MIME allowlist: the transaction attachment types plus the
/// statement CSV kinds the reconcile page reads. Mirrored by
/// `$lib/features/reconcile/statement-files.ts`.
const STATEMENT_TYPES: [(&str, &str); 9] = [
    ("pdf", "application/pdf"),
    ("csv", "text/csv"),
    ("txt", "text/plain"),
    ("tsv", "text/tab-separated-values"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
];

/// One finished reconciliation of an account and the files kept with it.
#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FinishedStatement {
    pub guid: String,
    pub finished_at: String,
    /// The statement date it was reconciled through.
    pub through_date: String,
    /// Splits it promoted that are still reconciled.
    pub split_count: i64,
    pub files: Vec<AttachmentInfo>,
}

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileStatements {
    /// Files of reopened statements, waiting for the account's next Finish.
    pub pending: Vec<AttachmentInfo>,
    /// Finished statements, newest first.
    pub finished: Vec<FinishedStatement>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementFilesAddInput {
    pub batch_guid: String,
    pub paths: Vec<String>,
}

/// Read and validate statement files before the DB lock is taken.
pub(crate) fn prepare_statement_files(
    paths: &[String],
) -> Result<Vec<PreparedAttachment>, AppError> {
    attachments::prepare_files(
        paths,
        &STATEMENT_TYPES,
        MAX_STATEMENT_FILES,
        &too_many_message(),
    )
}

fn too_many_message() -> String {
    format!("Keep it to at most {MAX_STATEMENT_FILES} files per statement")
}

fn too_many() -> AppError {
    AppError::Validation(too_many_message())
}

fn insert_files(
    conn: &Connection,
    account_guid: &str,
    batch_guid: &str,
    prepared: Vec<PreparedAttachment>,
) -> Result<Vec<AttachmentInfo>, AppError> {
    let mut infos = Vec::with_capacity(prepared.len());
    for file in prepared {
        let guid = uuid::Uuid::new_v4().to_string();
        let byte_size = file.data.len() as i64;
        let created_at = utils::iso_now();
        conn.execute(
            "INSERT INTO reconcile_statement_files
             (guid, account_guid, batch_guid, filename, mime_type, byte_size, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                &guid,
                account_guid,
                batch_guid,
                &file.filename,
                file.mime_type,
                byte_size,
                file.data,
                &created_at,
            ],
        )?;
        infos.push(AttachmentInfo {
            guid,
            filename: file.filename,
            mime_type: file.mime_type.to_string(),
            byte_size,
            created_at,
        });
    }
    Ok(infos)
}

/// Inside Finish's transaction, once its batch row exists: adopt the files
/// reopened statements left waiting on the account, then add the new ones.
/// Returns how many files the batch keeps.
pub(crate) fn attach_to_new_batch(
    conn: &Connection,
    account_guid: &str,
    batch_guid: &str,
    prepared: Vec<PreparedAttachment>,
) -> Result<i64, AppError> {
    let adopted = conn.execute(
        "UPDATE reconcile_statement_files SET batch_guid = ?2
         WHERE account_guid = ?1 AND batch_guid IS NULL",
        params![account_guid, batch_guid],
    )?;
    if !prepared.is_empty() && adopted + prepared.len() > MAX_STATEMENT_FILES {
        return Err(too_many());
    }
    let added = insert_files(conn, account_guid, batch_guid, prepared)?.len();
    Ok((adopted + added) as i64)
}

pub(crate) fn fetch_reconcile_statements_inner(
    conn: &Connection,
    account_guid: &str,
) -> Result<ReconcileStatements, AppError> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM accounts WHERE guid = ?1",
            params![account_guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(AppError::NotFound(
            "Account not found. It may have been removed".to_string(),
        ));
    }

    let mut finished: Vec<FinishedStatement> = {
        let mut stmt = conn.prepare(
            "SELECT b.guid, b.finished_at, b.through_date,
                    (SELECT COUNT(*) FROM reconcile_batch_splits k
                     JOIN splits s ON s.guid = k.split_guid
                     WHERE k.batch_guid = b.guid AND s.reconcile_state = 'y')
             FROM reconcile_batches b
             WHERE b.account_guid = ?1
             ORDER BY b.finished_at DESC, b.rowid DESC",
        )?;
        let rows = stmt
            .query_map(params![account_guid], |row| {
                Ok(FinishedStatement {
                    guid: row.get(0)?,
                    finished_at: row.get(1)?,
                    through_date: row.get(2)?,
                    split_count: row.get(3)?,
                    files: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };

    let mut pending = Vec::new();
    // A book another device holds opens unmigrated: one from before version 8
    // lists its statements without files.
    if !has_statement_files(conn)? {
        return Ok(ReconcileStatements { pending, finished });
    }
    let mut stmt = conn.prepare(
        "SELECT batch_guid, guid, filename, mime_type, byte_size, created_at
         FROM reconcile_statement_files
         WHERE account_guid = ?1
         ORDER BY created_at ASC, guid ASC",
    )?;
    let files = stmt
        .query_map(params![account_guid], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                attachments::attachment_info_from_row(row, 1)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut by_batch: HashMap<String, Vec<AttachmentInfo>> = HashMap::new();
    for (batch, info) in files {
        match batch {
            None => pending.push(info),
            Some(batch) => by_batch.entry(batch).or_default().push(info),
        }
    }
    for statement in &mut finished {
        if let Some(batch_files) = by_batch.remove(&statement.guid) {
            statement.files = batch_files;
        }
    }
    Ok(ReconcileStatements { pending, finished })
}

fn add_statement_files_inner(
    conn: &Connection,
    batch_guid: &str,
    prepared: Vec<PreparedAttachment>,
) -> Result<Vec<AttachmentInfo>, AppError> {
    if prepared.is_empty() {
        return Err(AppError::Validation(
            "Pick a file to attach first".to_string(),
        ));
    }
    with_tx_err(conn, || {
        let account_guid: String = conn
            .query_row(
                "SELECT account_guid FROM reconcile_batches WHERE guid = ?1",
                params![batch_guid],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                AppError::NotFound("Statement not found. It may have been reopened".to_string())
            })?;
        let existing: i64 = conn.query_row(
            "SELECT COUNT(*) FROM reconcile_statement_files WHERE batch_guid = ?1",
            params![batch_guid],
            |row| row.get(0),
        )?;
        if existing as usize + prepared.len() > MAX_STATEMENT_FILES {
            return Err(too_many());
        }
        insert_files(conn, &account_guid, batch_guid, prepared)
    })
}

fn delete_statement_file_inner(conn: &Connection, guid: &str) -> Result<(), AppError> {
    let deleted = conn.execute(
        "DELETE FROM reconcile_statement_files WHERE guid = ?1",
        params![guid],
    )?;
    if deleted == 0 {
        return Err(not_found());
    }
    Ok(())
}

fn not_found() -> AppError {
    AppError::NotFound("Statement file not found. It may have been removed".to_string())
}

/// `(filename, bytes)` of one statement file, or `NotFound`.
fn fetch_blob(conn: &Connection, guid: &str) -> Result<(String, Vec<u8>), AppError> {
    conn.query_row(
        "SELECT filename, data FROM reconcile_statement_files WHERE guid = ?1",
        params![guid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?
    .ok_or_else(not_found)
}

/// Whether the book has `reconcile_statement_files`: a book another device
/// holds opens unmigrated, so one from before version 8 has none.
fn has_statement_files(conn: &Connection) -> Result<bool, AppError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                        WHERE type = 'table' AND name = 'reconcile_statement_files')",
        [],
        |row| row.get(0),
    )?)
}

/// Bytes of statement files in the book (none before version 8).
pub(crate) fn statement_file_bytes(conn: &Connection) -> Result<u64, AppError> {
    if !has_statement_files(conn)? {
        return Ok(0);
    }
    let bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(byte_size), 0) FROM reconcile_statement_files",
        [],
        |row| row.get(0),
    )?;
    Ok(bytes.max(0) as u64)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_reconcile_statements(
    state: State<'_, AppState>,
    account_guid: String,
) -> Result<ReconcileStatements, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_reconcile_statements_inner(conn, &account_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn add_reconcile_statement_files(
    state: State<'_, AppState>,
    input: StatementFilesAddInput,
) -> Result<Vec<AttachmentInfo>, AppError> {
    if input.paths.is_empty() {
        return Err(AppError::Validation(
            "Pick a file to attach first".to_string(),
        ));
    }
    if input.paths.len() > MAX_STATEMENT_FILES {
        return Err(too_many());
    }
    let batch_guid = input.batch_guid;
    let paths = input.paths;
    let prepared = run_io(move || prepare_statement_files(&paths)).await?;
    run_blocking(state.db.clone(), move |conn| {
        add_statement_files_inner(conn, &batch_guid, prepared)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_reconcile_statement_file(
    state: State<'_, AppState>,
    guid: String,
) -> Result<(), AppError> {
    let delete_guid = guid.clone();
    run_blocking(state.db.clone(), move |conn| {
        delete_statement_file_inner(conn, &delete_guid)
    })
    .await?;
    // Best effort, as for attachments: the next cleanup sweeps a leftover.
    let dir = state.preview_dir.clone();
    run_io(move || {
        attachments::remove_previews_for(&dir, &guid);
        Ok(())
    })
    .await
}

/// Open a statement file with the OS default application, through the same
/// preview folder as attachments (`attachments::open_preview`).
#[tauri::command]
#[specta::specta]
pub async fn open_reconcile_statement_file(
    state: State<'_, AppState>,
    guid: String,
) -> Result<(), AppError> {
    let blob_guid = guid.clone();
    let (filename, data) =
        run_read_blocking(state.db.clone(), move |conn| fetch_blob(conn, &blob_guid)).await?;
    let dir = state.preview_dir.clone();
    run_io(move || attachments::open_preview(&dir, &guid, &filename, &data, &STATEMENT_TYPES)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use std::path::{Path, PathBuf};

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('eur', 'EUR', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, commodity_guid)
               VALUES ('bank', 'Bank', 'BANK', 'eur'), ('card', 'Card', 'CREDIT', 'eur');
             INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date) VALUES
               ('b1', 'bank', '2025-01-05T00:00:00Z', '2024-12-31'),
               ('b2', 'bank', '2025-02-05T00:00:00Z', '2025-01-31');",
        )
        .unwrap();
        conn
    }

    fn file(name: &str) -> PreparedAttachment {
        PreparedAttachment {
            filename: name.to_string(),
            mime_type: "application/pdf",
            data: vec![0x25, 0x50],
        }
    }

    fn files(n: usize) -> Vec<PreparedAttachment> {
        (0..n).map(|i| file(&format!("s{i}.pdf"))).collect()
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spendo-statement-files-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> String {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().to_string()
    }

    #[test]
    fn statement_types_cover_every_attachment_type() {
        for (ext, mime) in attachments::ALLOWED_TYPES {
            assert!(STATEMENT_TYPES.contains(&(ext, mime)), "{ext}");
        }
    }

    #[test]
    fn prepare_accepts_statement_csvs_and_refuses_other_types() {
        let dir = tmp_dir("prepare");
        let csv = write_file(&dir, "statement.CSV", b"date,amount\n");
        let pdf = write_file(&dir, "statement.pdf", b"%PDF");
        let doc = write_file(&dir, "notes.docx", b"x");
        let prepared = prepare_statement_files(&[csv, pdf]).unwrap();
        assert_eq!(prepared[0].mime_type, "text/csv");
        assert_eq!(prepared[1].mime_type, "application/pdf");
        let err = prepare_statement_files(&[doc]).unwrap_err();
        assert_eq!(err.kind(), "validation");
        let many: Vec<String> = (0..=MAX_STATEMENT_FILES)
            .map(|i| write_file(&dir, &format!("s{i}.pdf"), b"%PDF"))
            .collect();
        assert_eq!(
            prepare_statement_files(&many).unwrap_err().kind(),
            "validation"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_lists_batches_newest_first_with_their_files() {
        let conn = setup();
        add_statement_files_inner(&conn, "b1", vec![file("dec.pdf")]).unwrap();
        add_statement_files_inner(&conn, "b2", vec![file("jan.pdf"), file("jan.csv")]).unwrap();
        let out = fetch_reconcile_statements_inner(&conn, "bank").unwrap();
        assert!(out.pending.is_empty());
        let names: Vec<(&str, Vec<&str>)> = out
            .finished
            .iter()
            .map(|s| {
                (
                    s.guid.as_str(),
                    s.files.iter().map(|f| f.filename.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            names,
            vec![("b2", vec!["jan.pdf", "jan.csv"]), ("b1", vec!["dec.pdf"])]
        );
        assert_eq!(out.finished[0].through_date, "2025-01-31");
        assert_eq!(out.finished[0].files[0].byte_size, 2);

        assert!(fetch_reconcile_statements_inner(&conn, "card")
            .unwrap()
            .finished
            .is_empty());
        assert_eq!(
            fetch_reconcile_statements_inner(&conn, "missing")
                .unwrap_err()
                .kind(),
            "notFound"
        );
    }

    #[test]
    fn adding_respects_the_per_statement_cap_and_a_missing_batch() {
        let conn = setup();
        add_statement_files_inner(&conn, "b1", files(MAX_STATEMENT_FILES - 1)).unwrap();
        let err = add_statement_files_inner(&conn, "b1", files(2)).unwrap_err();
        assert_eq!(err.kind(), "validation");
        add_statement_files_inner(&conn, "b1", files(1)).unwrap();
        assert_eq!(
            add_statement_files_inner(&conn, "gone", files(1))
                .unwrap_err()
                .kind(),
            "notFound"
        );
        assert_eq!(
            add_statement_files_inner(&conn, "b1", Vec::new())
                .unwrap_err()
                .kind(),
            "validation"
        );
    }

    #[test]
    fn a_deleted_batch_leaves_its_files_for_the_next_finish() {
        let conn = setup();
        add_statement_files_inner(&conn, "b2", vec![file("jan.pdf")]).unwrap();
        conn.execute("DELETE FROM reconcile_batches WHERE guid = 'b2'", [])
            .unwrap();
        let out = fetch_reconcile_statements_inner(&conn, "bank").unwrap();
        assert_eq!(out.pending.len(), 1);
        assert_eq!(out.finished.len(), 1);

        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('b3', 'bank', '2025-02-06T00:00:00Z', '2025-01-31')",
            [],
        )
        .unwrap();
        let kept = attach_to_new_batch(&conn, "bank", "b3", vec![file("jan.csv")]).unwrap();
        assert_eq!(kept, 2);
        let out = fetch_reconcile_statements_inner(&conn, "bank").unwrap();
        assert!(out.pending.is_empty());
        assert_eq!(out.finished[0].guid, "b3");
        assert_eq!(out.finished[0].files.len(), 2);
    }

    #[test]
    fn finish_adopts_more_waiting_files_than_the_cap_but_adds_none_past_it() {
        let conn = setup();
        // Two reopened statements left their files waiting.
        add_statement_files_inner(&conn, "b1", files(3)).unwrap();
        add_statement_files_inner(&conn, "b2", files(3)).unwrap();
        conn.execute("DELETE FROM reconcile_batches", []).unwrap();
        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('b3', 'bank', '2025-02-06T00:00:00Z', '2025-01-31')",
            [],
        )
        .unwrap();
        let err = with_tx_err(&conn, || {
            attach_to_new_batch(&conn, "bank", "b3", vec![file("new.pdf")])
        })
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        // Rolled back: still waiting.
        let pending = fetch_reconcile_statements_inner(&conn, "bank")
            .unwrap()
            .pending
            .len();
        assert_eq!(pending, 6);
        assert_eq!(
            attach_to_new_batch(&conn, "bank", "b3", Vec::new()).unwrap(),
            6
        );
    }

    #[test]
    fn delete_removes_one_file_and_account_deletion_removes_the_rest() {
        let conn = setup();
        let added = add_statement_files_inner(&conn, "b1", files(2)).unwrap();
        delete_statement_file_inner(&conn, &added[0].guid).unwrap();
        assert_eq!(
            delete_statement_file_inner(&conn, &added[0].guid)
                .unwrap_err()
                .kind(),
            "notFound"
        );
        assert_eq!(
            fetch_blob(&conn, &added[1].guid).unwrap().1,
            vec![0x25, 0x50]
        );
        assert_eq!(statement_file_bytes(&conn).unwrap(), 2);
        conn.execute("DELETE FROM accounts WHERE guid = 'bank'", [])
            .unwrap();
        assert_eq!(statement_file_bytes(&conn).unwrap(), 0);
    }

    #[test]
    fn a_book_from_before_version_8_lists_statements_without_files() {
        let conn = setup();
        conn.execute_batch("DROP TABLE reconcile_statement_files;")
            .unwrap();
        assert_eq!(statement_file_bytes(&conn).unwrap(), 0);
        let out = fetch_reconcile_statements_inner(&conn, "bank").unwrap();
        assert!(out.pending.is_empty());
        assert_eq!(out.finished.len(), 2);
        assert!(out.finished.iter().all(|s| s.files.is_empty()));
    }

    #[test]
    fn statement_preview_allows_csv_and_rejects_disallowed_extensions() {
        let root = tmp_dir("preview-types");
        let dir = root.join(attachments::PREVIEW_DIR_NAME);
        let csv = attachments::stage_preview(
            &dir,
            "sf-1",
            "statement.csv",
            b"date,amount\n",
            &STATEMENT_TYPES,
        )
        .unwrap();
        assert_eq!(csv.parent(), Some(dir.as_path()));
        let err = attachments::open_preview(
            &dir,
            "sf-2",
            "statement.desktop",
            b"[Desktop Entry]\n",
            &STATEMENT_TYPES,
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        std::fs::remove_dir_all(root).unwrap();
    }
}
