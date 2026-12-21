mod bulk;
mod mutate;
mod query;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::db::{
    ensure_same_book, run_blocking, run_io, run_read_blocking, run_read_blocking_ro, AppError,
    AppState,
};
use crate::payees::PayeeRef;
use crate::tags::TagRef;
use crate::undo::{self, UndoEntry};
use crate::units::{Quantity, Units};
use crate::utils::{SortDir, TxSortKey};

pub use bulk::{BulkEditInput, BulkEditResult};
pub(crate) use mutate::{
    account_info_lookup, insert_split_rows, split_units, validate_tx_body_with, validate_tx_input,
    validate_tx_input_with, validate_tx_input_with_today, SplitAccountInfo,
};
pub(crate) use query::{
    fetch_payee_template_inner, fetch_transaction_heatmap_inner, fetch_transaction_inner,
    fetch_transactions_inner,
};

/// One split as entered in the manual editor. `amount` is the raw native
/// amount exactly as displayed in the detail view (debits/credits sum to
/// zero); `quantity` defaults to `amount` for cash accounts and carries share
/// counts for investments. Both are exact integers, so nothing is rounded.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SplitInput {
    /// The stored split this row edits. Updates keep that split (its GUID,
    /// reconcile state and statement batch) unless its account or amount
    /// changed; `None`, or a GUID the transaction doesn't have, adds a split.
    /// Create ignores it.
    #[serde(default)]
    pub guid: Option<String>,
    pub account_guid: String,
    pub amount: Units,
    #[serde(default)]
    pub quantity: Option<Quantity>,
    #[serde(default)]
    pub memo: Option<String>,
}

/// Manual transaction payload (create + update share this shape).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TxInput {
    pub post_date: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub num: Option<String>,
    /// `None` leaves an edited transaction's notes as they are (the edit form
    /// no longer shows them); a blank string clears them.
    #[serde(default)]
    pub notes: Option<String>,
    pub splits: Vec<SplitInput>,
    /// Set by the edit form once the user confirms the unreconcile warning.
    /// Lets an update remove a cleared/reconciled split or change its account
    /// or amount, which resets it to `'n'`. Create ignores the flag.
    #[serde(default)]
    pub unreconcile: bool,
    /// Tag names. `None` leaves an edited transaction's tags as they are
    /// (callers that don't know about tags), `Some(vec![])` clears them.
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// Payee name, matched ignoring case and created when missing. `None`
    /// leaves an edited transaction's payee as it is (callers that don't know
    /// about payees); a blank name clears it.
    #[serde(default)]
    pub payee: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SplitInfo {
    pub guid: String,
    pub account_guid: String,
    pub account_name: String,
    pub amount: Units,
    pub memo: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SplitDetail {
    pub guid: String,
    pub account_guid: String,
    pub account_name: String,
    pub account_type: String,
    pub amount: Units,
    /// `None` when the quantity equals the amount (a split in its account's
    /// currency), so only share counts and foreign-currency amounts cross IPC.
    pub quantity: Option<Quantity>,
    pub commodity: Option<String>,
    pub memo: Option<String>,
    pub reconcile_state: Option<String>,
    pub account_description: Option<String>,
    pub account_code: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionRow {
    pub guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    pub splits: Vec<SplitInfo>,
    pub total_amount: Units,
    pub tags: Vec<TagRef>,
    pub payee: Option<PayeeRef>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionDetail {
    pub guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub num: Option<String>,
    pub notes: Option<String>,
    pub splits: Vec<SplitDetail>,
    pub total_amount: Units,
    /// Number of attached receipts/documents. Cheap COUNT so the editor can
    /// warn that deleting the transaction deletes them permanently.
    pub attachment_count: i64,
    pub tags: Vec<TagRef>,
    pub payee: Option<PayeeRef>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionDetailResult {
    pub transaction: TransactionDetail,
    /// Neighbor following the ledger list ordering (post_date DESC, guid
    /// DESC): `prev` is the row displayed above (more recent), `next` the row
    /// below (older). Both respect the same visibility window as the list.
    pub prev_guid: Option<String>,
    pub next_guid: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub date_from: Option<String>,
    #[serde(default)]
    pub date_to: Option<String>,
    /// Only transactions carrying this tag.
    #[serde(default)]
    pub tag_guid: Option<String>,
    /// Only transactions with this payee.
    #[serde(default)]
    pub payee_guid: Option<String>,
    /// Only transactions with a split in this account or one of its
    /// sub-accounts (the list's Account filter).
    #[serde(default)]
    pub account_guid: Option<String>,
    /// Same rule as `account_guid`, for the list's Category filter (an income
    /// or expense account), so both can narrow at once: "Card" + "Groceries".
    #[serde(default)]
    pub category_guid: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransactionsResult {
    pub transactions: Vec<TransactionRow>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub total_pages: i64,
}

/// Per-day transaction count for the activity heatmap. `date` is `YYYY-MM-DD`.
#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapPoint {
    pub date: String,
    pub count: i64,
}

/// One split of a [`PayeeTemplate`]: what a new transaction copies.
#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSplit {
    pub account_guid: String,
    pub amount: Units,
    /// `None` when the quantity equals the amount, as in [`SplitDetail`].
    pub quantity: Option<Quantity>,
}

/// The splits of a payee's most recent visible transaction, for prefilling a
/// new one.
#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PayeeTemplate {
    pub transaction_guid: String,
    /// `YYYY-MM-DD` of the transaction the splits come from.
    pub post_date: String,
    pub splits: Vec<TemplateSplit>,
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_transactions(
    state: State<'_, AppState>,
    page: i64,
    page_size: i64,
    filters: Option<Filters>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
) -> Result<TransactionsResult, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_transactions_inner(conn, page, page_size, filters, sort_by, sort_dir)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_transaction_heatmap(
    state: State<'_, AppState>,
    filters: Option<Filters>,
) -> Result<Vec<HeatmapPoint>, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_transaction_heatmap_inner(conn, filters)
    })
    .await
}

/// `None` when no transaction with that GUID exists (the frontend shows a
/// not-found state instead of an error card).
#[tauri::command]
#[specta::specta]
pub async fn fetch_transaction(
    state: State<'_, AppState>,
    guid: String,
) -> Result<Option<TransactionDetailResult>, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_transaction_inner(conn, &guid)
    })
    .await
}

/// `None` when the payee has no visible transaction (or no longer exists).
#[tauri::command]
#[specta::specta]
pub async fn fetch_payee_template(
    state: State<'_, AppState>,
    payee_guid: String,
) -> Result<Option<PayeeTemplate>, AppError> {
    run_read_blocking(state.db.clone(), move |conn| {
        fetch_payee_template_inner(conn, &payee_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn create_transaction(
    state: State<'_, AppState>,
    input: TxInput,
) -> Result<String, AppError> {
    let stack = state.undo.clone();
    run_blocking(state.db.clone(), move |conn| {
        let (guid, _) = undo::record(
            conn,
            &stack,
            false,
            |_| Some("Transaction added".to_string()),
            || mutate::create_transaction_inner(conn, input),
        )?;
        Ok(guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn update_transaction(
    state: State<'_, AppState>,
    guid: String,
    input: TxInput,
) -> Result<Option<UndoEntry>, AppError> {
    let stack = state.undo.clone();
    run_blocking(state.db.clone(), move |conn| {
        let ((), entry) = undo::record(
            conn,
            &stack,
            false,
            |_| Some("Transaction edited".to_string()),
            || mutate::update_transaction_inner(conn, &guid, input),
        )?;
        Ok(entry)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_transaction(
    state: State<'_, AppState>,
    guid: String,
    unreconcile: Option<bool>,
) -> Result<Option<UndoEntry>, AppError> {
    let unreconcile = unreconcile.unwrap_or(false);
    let stack = state.undo.clone();
    run_blocking(state.db.clone(), move |conn| {
        let ((), entry) = undo::record(
            conn,
            &stack,
            false,
            |_| Some("Transaction deleted".to_string()),
            || mutate::delete_transaction_inner(conn, &guid, unreconcile),
        )?;
        Ok(entry)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn bulk_edit_transactions(
    state: State<'_, AppState>,
    input: BulkEditInput,
) -> Result<BulkEditResult, AppError> {
    let generation = state.book_generation.clone();
    let (input, noop, book_path, expected_gen) =
        run_read_blocking_ro(state.db.clone(), move |conn, read_only| {
            let gen = generation.load(std::sync::atomic::Ordering::SeqCst);
            let noop = bulk::precheck_bulk_edit(conn, &input)?;
            let book_path = if read_only {
                None
            } else {
                crate::backups::book_path_for_conn(conn)
            };
            Ok((input, noop, book_path, gen))
        })
        .await?;
    if let Some(result) = noop {
        return Ok(result);
    }

    let prepared_safety = match book_path {
        Some(path) => {
            let app_data_dir = state.app_data_dir.clone();
            Some(
                run_io(move || {
                    crate::backups::prepare_safety_snapshot(
                        &app_data_dir,
                        &path,
                        crate::backups::BackupReason::BeforeBulkEdit,
                    )
                })
                .await?,
            )
        }
        None => None,
    };

    let app_data_dir = state.app_data_dir.clone();
    let stack = state.undo.clone();
    let generation = state.book_generation.clone();
    let (result, safety_to_publish) = run_blocking(state.db.clone(), move |conn| {
        ensure_same_book(&generation, expected_gen)?;
        let (result, wrote_prepared) = bulk::bulk_edit_with_prepared_safety(
            conn,
            &app_data_dir,
            &stack,
            input,
            prepared_safety.as_ref(),
        )?;
        Ok((
            result,
            if wrote_prepared {
                prepared_safety
            } else {
                None
            },
        ))
    })
    .await?;

    if let Some(safety) = safety_to_publish {
        let _ = run_io(move || {
            if let Err(e) = crate::backups::publish_safety_snapshot(safety, None) {
                log::warn!("couldn't publish before-bulk-edit safety backup: {e}");
            }
            Ok(())
        })
        .await;
    }
    Ok(result)
}

#[cfg(test)]
pub(super) mod test_helpers {
    use super::*;
    use crate::db::init_db;
    use rusqlite::{params, Connection};

    pub(super) fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        for (tag, date, value) in [("t1", "2024-01-10", 5_000i64), ("t2", "2024-02-05", -1_500)] {
            conn.execute(
                "INSERT INTO transactions (guid, post_date) VALUES (?1, ?2)",
                params![tag, date],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
                 VALUES (?1, ?2, 'checking', ?3 * 100, ?3 * 1000000)",
                params![format!("s-{tag}"), tag, value],
            )
            .unwrap();
        }
        conn
    }

    pub(super) fn setup_two_accounts() -> Connection {
        let conn = setup();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('placeholder', 'Parent', 'EXPENSE', 'root', 1, 'c-eur')",
            [],
        )
        .unwrap();
        conn
    }

    pub(super) fn setup_bulk() -> Connection {
        let conn = setup_two_accounts();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-usd', 'USD', 'CURRENCY');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('dining', 'Dining', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('travel-usd', 'Travel', 'EXPENSE', 'root', 0, 'c-usd');",
        )
        .unwrap();
        conn
    }

    pub(super) fn balanced_input() -> TxInput {
        TxInput {
            post_date: "2024-03-01".to_string(),
            description: Some("Manual groceries".to_string()),
            num: None,
            notes: Some("test".to_string()),
            tags: None,
            payee: None,
            splits: vec![
                SplitInput {
                    guid: None,
                    account_guid: "checking".to_string(),
                    amount: Units::from_cents(-4_210),
                    quantity: None,
                    memo: None,
                },
                SplitInput {
                    guid: None,
                    account_guid: "groceries".to_string(),
                    amount: Units::from_cents(4_210),
                    quantity: None,
                    memo: Some("food".to_string()),
                },
            ],
            unreconcile: false,
        }
    }

    pub(super) fn split(account: &str, amount: Units, quantity: Option<Quantity>) -> SplitInput {
        SplitInput {
            guid: None,
            account_guid: account.to_string(),
            amount,
            quantity,
            memo: None,
        }
    }

    pub(super) fn tagged_input(tags: &[&str]) -> TxInput {
        TxInput {
            tags: Some(tags.iter().map(|t| t.to_string()).collect()),
            ..balanced_input()
        }
    }

    pub(super) fn payee_input(payee: &str) -> TxInput {
        TxInput {
            payee: Some(payee.to_string()),
            ..balanced_input()
        }
    }

    pub(super) fn tag_names(conn: &Connection, guid: &str) -> Vec<String> {
        fetch_transaction_inner(conn, guid)
            .unwrap()
            .unwrap()
            .transaction
            .tags
            .into_iter()
            .map(|t| t.name)
            .collect()
    }

    pub(super) fn payee_of(conn: &Connection, guid: &str) -> Option<String> {
        fetch_transaction_inner(conn, guid)
            .unwrap()
            .unwrap()
            .transaction
            .payee
            .map(|p| p.name)
    }
}
