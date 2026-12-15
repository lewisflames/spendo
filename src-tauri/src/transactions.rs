use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::db::{run_blocking, with_tx_err, AppError, AppState};
use crate::fx;
use crate::payees::{self, PayeeRef};
use crate::sql;
use crate::tags::{self, TagRef};
use crate::undo::{self, UndoEntry};
use crate::units::{Quantity, Units, QUANTITY_UNITS, VALUE_UNITS};
use crate::utils;
use crate::utils::opt_text;
use crate::utils::{SortDir, TxSortKey};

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

/// Split row enriched with fields only the transaction-detail view renders.
#[derive(Debug, Clone)]
struct SplitData {
    info: SplitInfo,
    /// Raw signed quantity (`quantity_units`) — share counts for
    /// investment accounts; equals `amount` for plain currency accounts.
    quantity: Quantity,
    /// Reconcile state ('n' new, 'c' cleared, 'y' reconciled).
    reconcile_state: Option<String>,
    /// Description of the split's account (falls back to its name in the UI).
    account_description: Option<String>,
    /// Optional code of the split's account, shown as a chip in the detail view.
    account_code: Option<String>,
    /// Mnemonic of the split account's commodity. Drives FX conversion of the
    /// transaction total and quantity display on the detail page.
    commodity: Option<String>,
}

impl SplitData {
    fn to_detail(&self) -> SplitDetail {
        SplitDetail {
            guid: self.info.guid.clone(),
            account_guid: self.info.account_guid.clone(),
            account_name: self.info.account_name.clone(),
            amount: self.info.amount,
            quantity: (self.quantity != Quantity::from_units(self.info.amount))
                .then_some(self.quantity),
            commodity: self.commodity.clone(),
            memo: self.info.memo.clone(),
            reconcile_state: self.reconcile_state.clone(),
            account_description: self.account_description.clone(),
            account_code: self.account_code.clone(),
        }
    }
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SplitDetail {
    pub guid: String,
    pub account_guid: String,
    pub account_name: String,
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

// ── Manual editor: validation + rational conversion ─────────────────────────

/// Validate `YYYY-MM-DD`, reject empty/malformed and future dates (hard-block
/// preserves the `VISIBLE_TX_FILTER` invariant: manually created rows are
/// always visible in balances immediately).
fn validate_post_date(post_date: &str) -> Result<String, AppError> {
    let trimmed = post_date.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Pick a date for this transaction".to_string(),
        ));
    }
    let normalized = utils::validate_iso_date(trimmed)?;
    // Local "today" so users east of UTC can post their current day (matches
    // the frontend's `todayStr` and the visibility window).
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if normalized > today {
        return Err(AppError::Validation(
            "Future dates stay out of balances. Use today or earlier".to_string(),
        ));
    }
    Ok(normalized)
}

/// Largest whole amount a split may hold.
const MAX_SPLIT_AMOUNT: i64 = 1_000_000_000;

/// A split amount checked for size, the only thing left to validate now that
/// amounts arrive as exact [`Units`].
pub(crate) fn split_units(amount: Units) -> Result<Units, AppError> {
    if amount.raw().unsigned_abs() > (MAX_SPLIT_AMOUNT * Units::SCALE) as u64 {
        return Err(AppError::Validation(
            "That split amount is huge. Keep it under 1,000,000,000".to_string(),
        ));
    }
    Ok(amount)
}

/// The quantity a split stores: the one entered, or its amount. An entered
/// quantity stays within [`Quantity::MAX_ABS`], which the frontend carries
/// exactly; one derived from the amount is bounded by the amount's limit and
/// never crosses IPC (see [`SplitDetail::quantity`]).
fn split_input_quantity(s: &SplitInput) -> Result<Quantity, AppError> {
    match s.quantity {
        Some(qty) if !qty.in_range() => Err(AppError::Validation(
            "That quantity is huge. Keep it under 90,000,000".to_string(),
        )),
        Some(qty) => Ok(qty),
        None => Ok(Quantity::from_units(s.amount)),
    }
}

/// Shared validation for create/update: ≥2 splits, accounts exist and are not
/// placeholders, finite amounts, zero-sum balance. Returns the normalized
/// post-date string.
/// Full manual validation including the future-date block. `pub(crate)` for
/// `schedules.rs`: posting a due occurrence must pass the same gate as a
/// hand-entered transaction (due dates are always ≤ today by construction).
pub(crate) fn validate_tx_input(conn: &Connection, input: &TxInput) -> Result<String, AppError> {
    let post_date = validate_post_date(&input.post_date)?;
    validate_tx_body(conn, input)?;
    Ok(post_date)
}

/// [`validate_tx_input`] with the account lookup injected, so bulk callers
/// (e.g. CSV parsing) can memoize account facts across thousands of rows.
pub(crate) fn validate_tx_input_with(
    input: &TxInput,
    lookup: &dyn Fn(&str) -> Result<Option<SplitAccountInfo>, AppError>,
) -> Result<String, AppError> {
    let post_date = validate_post_date(&input.post_date)?;
    validate_tx_body_with(input, lookup)?;
    Ok(post_date)
}

/// The account facts split validation needs. Resolved through a lookup so
/// callers validating many rows (CSV preview) can cache it.
#[derive(Debug, Clone)]
pub(crate) struct SplitAccountInfo {
    pub placeholder: i64,
    pub account_type: String,
}

/// DB-backed account lookup for [`validate_tx_body_with`].
pub(crate) fn account_info_lookup(
    conn: &Connection,
    guid: &str,
) -> Result<Option<SplitAccountInfo>, AppError> {
    conn.query_row(
        "SELECT COALESCE(placeholder, 0), account_type FROM accounts WHERE guid = ?1",
        params![guid],
        |row| {
            Ok(SplitAccountInfo {
                placeholder: row.get(0)?,
                account_type: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(AppError::from)
}

/// Body-only half of [`validate_tx_input`] (no post-date check): schedule
/// templates reuse it because a template is future intent, not a posting.
/// `pub(crate)` for `schedules.rs`; the post path re-validates with the full
/// date-aware check at posting time.
pub(crate) fn validate_tx_body(conn: &Connection, input: &TxInput) -> Result<(), AppError> {
    validate_tx_body_with(input, &|guid| account_info_lookup(conn, guid))
}

/// [`validate_tx_body`] with the account lookup injected: identical rules,
/// callable without a live destination row (import preview).
pub(crate) fn validate_tx_body_with(
    input: &TxInput,
    lookup: &dyn Fn(&str) -> Result<Option<SplitAccountInfo>, AppError>,
) -> Result<(), AppError> {
    if input.splits.len() < 2 {
        return Err(AppError::Validation(
            "A transaction needs at least two splits so both sides balance".to_string(),
        ));
    }
    if input.splits.len() > 50 {
        return Err(AppError::Validation(
            "Keep it to 50 splits or fewer".to_string(),
        ));
    }
    let mut sum = Units::ZERO;
    for (i, s) in input.splits.iter().enumerate() {
        let n = i + 1;
        if s.account_guid.trim().is_empty() {
            return Err(AppError::Validation(format!(
                "Split {n}: choose an account"
            )));
        }
        let account = lookup(s.account_guid.trim())?;
        let Some(SplitAccountInfo {
            placeholder,
            account_type,
        }) = account
        else {
            return Err(AppError::NotFound(format!(
                "Split {n}: account not found. It may have been removed"
            )));
        };
        // The internal ROOT is not a real account: posting to it corrupts the
        // balance-sheet identity (the picker never offers it).
        if account_type == "ROOT" {
            return Err(AppError::Validation(format!(
                "Split {n}: the root account just holds everything together. Pick one below it"
            )));
        }
        if placeholder != 0 {
            return Err(AppError::Validation(format!(
                "Split {n}: placeholder accounts just group things. Pick a real one"
            )));
        }
        // Balance on the stored integers, so what passes here sums to exactly
        // zero on disk.
        sum += split_units(s.amount).map_err(|e| prefix_split(n, e))?;
        split_input_quantity(s).map_err(|e| prefix_split(n, e))?;
        if let Some(ref memo) = s.memo {
            if memo.len() > 500 {
                return Err(AppError::Validation(format!(
                    "Split {n}: keep the memo under 500 characters"
                )));
            }
        }
    }
    if !sum.is_zero() {
        return Err(AppError::Validation(format!(
            "Splits are out of balance by {sum}. Debits should equal credits"
        )));
    }
    if let Some(ref d) = input.description {
        if d.len() > 500 {
            return Err(AppError::Validation(
                "Keep the description under 500 characters".to_string(),
            ));
        }
    }
    if let Some(ref n) = input.num {
        if n.len() > 100 {
            return Err(AppError::Validation(
                "Keep the number under 100 characters".to_string(),
            ));
        }
    }
    if let Some(ref n) = input.notes {
        if n.len() > 2000 {
            return Err(AppError::Validation(
                "Keep notes under 2000 characters".to_string(),
            ));
        }
    }

    Ok(())
}

/// Name the split a validation error is about.
fn prefix_split(n: usize, e: AppError) -> AppError {
    match e {
        AppError::Validation(msg) => {
            let mut chars = msg.chars();
            let first = chars
                .next()
                .map(|c| c.to_lowercase().to_string())
                .unwrap_or_default();
            AppError::Validation(format!("Split {n}: {first}{}", chars.as_str()))
        }
        other => other,
    }
}

/// A split in the bound account or any of its descendants. `UNION` (not
/// `UNION ALL`) so a corrupt `parent_guid` cycle still terminates.
const TOUCHES_ACCOUNT_SUBTREE: &str = "EXISTS(SELECT 1 FROM splits s
    WHERE s.tx_guid = t.guid AND s.account_guid IN (
        WITH RECURSIVE sub(guid) AS (
            SELECT {}
            UNION
            SELECT a.guid FROM accounts a JOIN sub ON a.parent_guid = sub.guid
        )
        SELECT guid FROM sub))";

/// Shared transaction-list WHERE builder. `param_offset` reserves leading
/// placeholder indices already used by the surrounding query. Date window and
/// search come from `sql::push_tx_date_search`; date bounds are validated so a
/// malformed value can't silently NULL out the comparison.
fn build_filter_conditions(
    filters: &Option<Filters>,
    param_offset: usize,
) -> Result<sql::WhereBuilder, AppError> {
    let mut w = sql::WhereBuilder::new(param_offset);
    w.visible();

    if let Some(ref f) = filters {
        let from = utils::validate_optional_iso_date(f.date_from.as_deref())?;
        let to = utils::validate_optional_iso_date(f.date_to.as_deref())?;
        sql::push_tx_date_search(&mut w, from.as_deref(), to.as_deref(), f.search.as_deref());
        if let Some(tag) = f.tag_guid.as_deref().filter(|g| !g.is_empty()) {
            w.add(
                "EXISTS(SELECT 1 FROM transaction_tags tt WHERE tt.tx_guid = t.guid AND tt.tag_guid = {})",
                vec![Box::new(tag.to_string())],
            );
        }
        if let Some(payee) = f.payee_guid.as_deref().filter(|g| !g.is_empty()) {
            w.add("t.payee_guid = {}", vec![Box::new(payee.to_string())]);
        }
        for account in [&f.account_guid, &f.category_guid] {
            if let Some(account) = account.as_deref().filter(|g| !g.is_empty()) {
                w.add(TOUCHES_ACCOUNT_SUBTREE, vec![Box::new(account.to_string())]);
            }
        }
    }

    Ok(w)
}

/// Per-transaction split rows plus the FX-converted transaction total.
type SplitMaps = (
    std::collections::HashMap<String, Vec<SplitData>>,
    std::collections::HashMap<String, Units>,
);

/// Report currency + FX history shared by one list/detail command (loading the
/// full history once instead of once per helper).
struct FxContext {
    report_currency: String,
    history: fx::FxHistory,
}

fn load_fx_context(conn: &Connection) -> Result<FxContext, AppError> {
    Ok(FxContext {
        report_currency: fx::report_currency_or_empty(conn)?,
        history: fx::FxHistory::load(conn)?,
    })
}

/// SQLite caps bound parameters per statement; chunk large GUID lists so a
/// full-width transaction page (or export) can never hit "too many SQL
/// variables". Each chunk holds whole transaction GUIDs, so per-transaction
/// ordering/totals are unaffected.
const MAX_IN_PARAMS: usize = sql::MAX_IN_PARAMS;

fn fetch_splits_for_txns(conn: &Connection, guids: &[String]) -> Result<SplitMaps, AppError> {
    let ctx = load_fx_context(conn)?;
    fetch_splits_for_txns_with(conn, guids, &ctx)
}

fn fetch_splits_for_txns_with(
    conn: &Connection,
    guids: &[String],
    ctx: &FxContext,
) -> Result<SplitMaps, AppError> {
    if guids.is_empty() {
        return Ok((
            std::collections::HashMap::new(),
            std::collections::HashMap::new(),
        ));
    }

    let report_currency = &ctx.report_currency;
    let fx_history = &ctx.history;

    let mut map: std::collections::HashMap<String, Vec<SplitData>> =
        std::collections::HashMap::new();
    let mut totals: std::collections::HashMap<String, Units> = std::collections::HashMap::new();

    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let sql = format!(
            "SELECT s.guid, s.tx_guid, s.account_guid, a.name as account_name,
                    s.memo,
                    {} as amount,
                    {} as signed_amount,
                    t.post_date,
                    c.mnemonic as commodity,
                    {} as quantity,
                    a.description as account_description,
                    s.reconcile_state,
                    a.code as account_code
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE s.tx_guid IN ({})
             ORDER BY s.tx_guid,
                      ABS(s.value_units) DESC,
                      signed_amount ASC,
                      s.guid ASC",
            VALUE_UNITS,
            utils::signed_amount_expr(VALUE_UNITS, "a.account_type"),
            QUANTITY_UNITS,
            sql::in_clause(chunk.len())
        );

        let mut stmt = conn.prepare(&sql)?;
        let param_refs = sql::string_param_refs(chunk);

        let rows: Vec<(String, SplitData, Units, String)> = stmt
            .query_map(param_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(1)?, // tx_guid
                    SplitData {
                        info: SplitInfo {
                            guid: row.get(0)?,
                            account_guid: row.get(2)?,
                            account_name: row.get(3)?,
                            amount: row.get(5)?,
                            memo: row.get(4)?,
                        },
                        commodity: row.get::<_, Option<String>>(8)?,
                        quantity: row.get(9)?,
                        account_description: row.get::<_, Option<String>>(10)?,
                        account_code: row.get::<_, Option<String>>(12)?,
                        reconcile_state: row.get::<_, Option<String>>(11)?,
                    },
                    row.get::<_, Units>(6)?,  // signed_amount
                    row.get::<_, String>(7)?, // post_date
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (tx_guid, split, signed_amount, post_date) in rows {
            // Sorted by rational magnitude desc, then signed asc (outflow leg
            // first), so the first split per transaction is deterministic: its
            // signed value is the transaction total, converted to the report
            // currency at the transaction date's FX.
            totals.entry(tx_guid.clone()).or_insert_with(|| {
                let fx_at = fx_history.map_for_date(&post_date);
                let currency = split.commodity.as_deref().unwrap_or(report_currency);
                fx::convert_units(signed_amount, currency, report_currency, &fx_at)
            });
            map.entry(tx_guid).or_default().push(split);
        }
    }
    Ok((map, totals))
}

#[derive(Debug)]
struct TxRow {
    guid: String,
    post_date: String,
    description: Option<String>,
    num: Option<String>,
    notes: Option<String>,
}

fn map_tx_rows(conn: &Connection, rows: Vec<TxRow>) -> Result<Vec<TransactionRow>, AppError> {
    let ctx = load_fx_context(conn)?;
    map_tx_rows_with(conn, rows, &ctx)
}

fn map_tx_rows_with(
    conn: &Connection,
    rows: Vec<TxRow>,
    ctx: &FxContext,
) -> Result<Vec<TransactionRow>, AppError> {
    let guids: Vec<String> = rows.iter().map(|r| r.guid.clone()).collect();
    let (split_map, total_map) = fetch_splits_for_txns_with(conn, &guids, ctx)?;
    let mut tag_map = tags::tags_for_txns(conn, &guids)?;
    let mut payee_map = payees::payees_for_txns(conn, &guids)?;

    Ok(rows
        .into_iter()
        .map(|r| TransactionRow {
            tags: tag_map.remove(&r.guid).unwrap_or_default(),
            payee: payee_map.remove(&r.guid),
            splits: split_map
                .get(&r.guid)
                .map(|v| v.iter().map(|d| d.info.clone()).collect())
                .unwrap_or_default(),
            total_amount: total_map.get(&r.guid).copied().unwrap_or(Units::ZERO),
            guid: r.guid,
            post_date: r.post_date,
            description: r.description,
            num: r.num,
            notes: r.notes,
        })
        .collect())
}

/// FX-converted total per transaction, matching the totals computed by
/// [`fetch_splits_for_txns_with`] (leading split = largest rational magnitude,
/// then signed ascending, then guid) but returning one row per transaction
/// instead of every split. Used to sort by amount before paginating.
fn fetch_tx_totals(
    conn: &Connection,
    where_clause: &str,
    params: &[Box<dyn rusqlite::types::ToSql>],
    ctx: &FxContext,
) -> Result<Vec<(String, Units)>, AppError> {
    let signed = utils::signed_amount_expr(VALUE_UNITS, "a.account_type");
    let sql = format!(
        "SELECT guid, post_date, signed_amount, commodity FROM (
             SELECT t.guid, t.post_date,
                    {signed} AS signed_amount,
                    c.mnemonic AS commodity,
                    ROW_NUMBER() OVER (
                        PARTITION BY t.guid
                        ORDER BY ABS({raw}) DESC, {signed} ASC, s.guid ASC
                    ) AS rn
             FROM transactions t
             LEFT JOIN splits s ON s.tx_guid = t.guid
             LEFT JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             {where_clause}
         ) WHERE rn = 1",
        raw = utils::RAW_AMOUNT,
    );
    let mut stmt = conn.prepare(&sql)?;
    let refs = sql::param_refs(params);
    let rows: Vec<(String, String, Option<Units>, Option<String>)> = stmt
        .query_map(refs.as_slice(), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows
        .into_iter()
        .map(|(guid, post_date, signed_amount, commodity)| {
            let amount = signed_amount.unwrap_or(Units::ZERO);
            let currency = commodity.as_deref().unwrap_or(&ctx.report_currency);
            let fx_at = ctx.history.map_for_date(&post_date);
            (
                guid,
                fx::convert_units(amount, currency, &ctx.report_currency, &fx_at),
            )
        })
        .collect())
}

pub(crate) fn fetch_transactions_inner(
    conn: &Connection,
    page: i64,
    page_size: i64,
    filters: Option<Filters>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
) -> Result<TransactionsResult, AppError> {
    let w = build_filter_conditions(&filters, 0)?;
    let where_clause = w.where_clause();

    let count_sql = format!("SELECT COUNT(*) as cnt FROM transactions t{where_clause}");
    let mut count_stmt = conn.prepare(&count_sql)?;
    let param_refs = sql::param_refs(&w.params);

    let total: i64 = count_stmt.query_row(param_refs.as_slice(), |row| row.get(0))?;

    let (page_size, total_pages, safe_page, offset) = utils::paginate(total, page, page_size);

    // Amount sorting needs the FX-converted totals, which are computed in
    // Rust. Fetch one lightweight total row per matching transaction, sort,
    // paginate, then enrich only the page's transactions.
    if sort_by == Some(TxSortKey::Amount) {
        let ctx = load_fx_context(conn)?;
        let mut totals = fetch_tx_totals(conn, &where_clause, &w.params, &ctx)?;

        let ascending = sort_dir == Some(SortDir::Asc);
        totals.sort_by(|a, b| {
            let cmp = a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0));
            if ascending {
                cmp
            } else {
                cmp.reverse()
            }
        });

        let page_guids: Vec<String> = totals
            .into_iter()
            .skip(offset as usize)
            .take(page_size as usize)
            .map(|(guid, _)| guid)
            .collect();

        // Fetch the page's transaction headers, preserving the sorted order.
        let mut rows_by_guid: std::collections::HashMap<String, TxRow> =
            std::collections::HashMap::new();
        for chunk in page_guids.chunks(MAX_IN_PARAMS) {
            let sql = format!(
                "SELECT guid, post_date, description, num, notes
                 FROM transactions
                 WHERE guid IN ({})",
                sql::in_clause(chunk.len())
            );
            let mut stmt = conn.prepare(&sql)?;
            let param_refs = sql::string_param_refs(chunk);
            let rows = stmt
                .query_map(param_refs.as_slice(), |row| {
                    Ok(TxRow {
                        guid: row.get(0)?,
                        post_date: row.get(1)?,
                        description: row.get(2)?,
                        num: row.get(3)?,
                        notes: row.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for row in rows {
                rows_by_guid.insert(row.guid.clone(), row);
            }
        }
        let page_rows: Vec<TxRow> = page_guids
            .iter()
            .filter_map(|guid| rows_by_guid.remove(guid))
            .collect();

        let transactions = map_tx_rows_with(conn, page_rows, &ctx)?;

        return Ok(TransactionsResult {
            transactions,
            total,
            page: safe_page,
            page_size,
            total_pages,
        });
    }

    let order_clause = match (sort_by, sort_dir) {
        (Some(TxSortKey::Description), Some(SortDir::Asc)) => {
            "ORDER BY COALESCE(LOWER(description), '') ASC, guid ASC"
        }
        (Some(TxSortKey::Description), _) => {
            "ORDER BY COALESCE(LOWER(description), '') DESC, guid DESC"
        }
        (Some(TxSortKey::Date), Some(SortDir::Asc)) => "ORDER BY post_date ASC, guid ASC",
        _ => "ORDER BY post_date DESC, guid DESC",
    };

    let query_sql = format!(
        "SELECT guid, post_date, description, num, notes FROM transactions t{where_clause} {order_clause} LIMIT ? OFFSET ?"
    );

    let mut query_stmt = conn.prepare(&query_sql)?;
    let all_params: Vec<Box<dyn rusqlite::types::ToSql>> = w
        .params
        .into_iter()
        .chain(vec![
            Box::new(page_size) as Box<dyn rusqlite::types::ToSql>,
            Box::new(offset) as Box<dyn rusqlite::types::ToSql>,
        ])
        .collect();
    let all_refs = sql::param_refs(&all_params);

    let rows: Vec<TxRow> = query_stmt
        .query_map(all_refs.as_slice(), |row| {
            Ok(TxRow {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                notes: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let transactions = map_tx_rows(conn, rows)?;

    Ok(TransactionsResult {
        transactions,
        total,
        page: safe_page,
        page_size,
        total_pages,
    })
}

/// Per-day transaction counts for the activity heatmap, honoring the same
/// filters and visibility window as the ledger list.
pub(crate) fn fetch_transaction_heatmap_inner(
    conn: &Connection,
    filters: Option<Filters>,
) -> Result<Vec<HeatmapPoint>, AppError> {
    let w = build_filter_conditions(&filters, 0)?;
    let where_clause = w.where_clause();

    let sql = format!(
        "SELECT substr(t.post_date, 1, 10) AS day, COUNT(*) AS cnt
         FROM transactions t{where_clause}
         GROUP BY day
         ORDER BY day"
    );
    let mut stmt = conn.prepare(&sql)?;
    let param_refs = sql::param_refs(&w.params);

    let points = stmt
        .query_map(param_refs.as_slice(), |row| {
            Ok(HeatmapPoint {
                date: row.get(0)?,
                count: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(points)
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
    run_blocking(state.db.clone(), move |conn| {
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
    run_blocking(state.db.clone(), move |conn| {
        fetch_transaction_heatmap_inner(conn, filters)
    })
    .await
}

/// Nearest neighbor of a transaction in the ledger list ordering
/// (`post_date DESC, guid DESC`), restricted to the same visibility window as
/// the list. `above = true` finds the row displayed above (more recent),
/// `false` the row below (older).
fn neighbor_guid(
    conn: &Connection,
    post_date: &str,
    guid: &str,
    above: bool,
) -> Result<Option<String>, AppError> {
    let (op, order) = if above {
        (">", "ORDER BY t.post_date ASC, t.guid ASC")
    } else {
        ("<", "ORDER BY t.post_date DESC, t.guid DESC")
    };
    let sql = format!(
        // Alias the table: VISIBLE_TX_FILTER qualifies its column as `t`.
        "SELECT t.guid FROM transactions t
         WHERE {}
           AND (t.post_date {op} ?1 OR (t.post_date = ?1 AND t.guid {op} ?2))
         {order}
         LIMIT 1",
        utils::VISIBLE_TX_FILTER
    );
    conn.query_row(&sql, rusqlite::params![post_date, guid], |row| row.get(0))
        .optional()
        .map_err(AppError::from)
}

pub(crate) fn fetch_transaction_inner(
    conn: &Connection,
    guid: &str,
) -> Result<Option<TransactionDetailResult>, AppError> {
    let base = conn
        .query_row(
            &format!(
                "SELECT t.guid, t.post_date, t.description, t.num, t.notes
                 FROM transactions t
                 WHERE t.guid = ?1 AND {}",
                utils::VISIBLE_TX_FILTER
            ),
            [guid],
            |row| {
                Ok(TxRow {
                    guid: row.get(0)?,
                    post_date: row.get(1)?,
                    description: row.get(2)?,
                    num: row.get(3)?,
                    notes: row.get(4)?,
                })
            },
        )
        .optional()?;

    let Some(base) = base else {
        return Ok(None);
    };

    let guids = [base.guid.clone()];
    let (split_map, total_map) = fetch_splits_for_txns(conn, &guids)?;
    let attachment_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM attachments WHERE tx_guid = ?1",
        [&base.guid],
        |row| row.get(0),
    )?;
    let tags = tags::tags_for_txns(conn, &guids)?
        .remove(&base.guid)
        .unwrap_or_default();
    let payee = payees::payees_for_txns(conn, &guids)?.remove(&base.guid);

    let transaction = TransactionDetail {
        tags,
        payee,
        guid: base.guid.clone(),
        post_date: base.post_date.clone(),
        description: base.description,
        num: base.num,
        notes: base.notes,
        splits: split_map
            .get(&base.guid)
            .map(|v| v.iter().map(|d| d.to_detail()).collect())
            .unwrap_or_default(),
        total_amount: total_map.get(&base.guid).copied().unwrap_or(Units::ZERO),
        attachment_count,
    };

    let prev_guid = neighbor_guid(conn, &base.post_date, &base.guid, true)?;
    let next_guid = neighbor_guid(conn, &base.post_date, &base.guid, false)?;

    Ok(Some(TransactionDetailResult {
        transaction,
        prev_guid,
        next_guid,
    }))
}

/// `None` when no transaction with that GUID exists (the frontend shows a
/// not-found state instead of an error card).
#[tauri::command]
#[specta::specta]
pub async fn fetch_transaction(
    state: State<'_, AppState>,
    guid: String,
) -> Result<Option<TransactionDetailResult>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        fetch_transaction_inner(conn, &guid)
    })
    .await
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

/// Latest visible transaction with this payee (same-day ties go to the one
/// entered last), `None` when it has none. Memos stay behind: they describe
/// that one occurrence.
pub(crate) fn fetch_payee_template_inner(
    conn: &Connection,
    payee_guid: &str,
) -> Result<Option<PayeeTemplate>, AppError> {
    let latest: Option<(String, String)> = conn
        .query_row(
            &format!(
                "SELECT t.guid, t.post_date FROM transactions t
                 WHERE t.payee_guid = ?1 AND {}
                 ORDER BY t.post_date DESC, t.rowid DESC
                 LIMIT 1",
                utils::VISIBLE_TX_FILTER
            ),
            [payee_guid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((tx_guid, post_date)) = latest else {
        return Ok(None);
    };
    let (mut split_map, _) = fetch_splits_for_txns(conn, std::slice::from_ref(&tx_guid))?;
    let splits = split_map
        .remove(&tx_guid)
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let detail = s.to_detail();
            TemplateSplit {
                account_guid: detail.account_guid,
                amount: detail.amount,
                quantity: detail.quantity,
            }
        })
        .collect();
    Ok(Some(PayeeTemplate {
        transaction_guid: tx_guid,
        post_date: post_date.get(..10).unwrap_or(&post_date).to_string(),
        splits,
    }))
}

/// `None` when the payee has no visible transaction (or no longer exists).
#[tauri::command]
#[specta::specta]
pub async fn fetch_payee_template(
    state: State<'_, AppState>,
    payee_guid: String,
) -> Result<Option<PayeeTemplate>, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        fetch_payee_template_inner(conn, &payee_guid)
    })
    .await
}

// ── Manual editor: create / update / delete ─────────────────────────────────

/// A split's amounts as stored: `(value_units, quantity_units)`.
type StoredAmounts = (Units, Quantity);

/// Check every leg's amounts and require the values to sum to zero. `validate_tx_body_with` already checks the same integers; this
/// guards callers that skip it.
fn stored_amounts(splits: &[SplitInput]) -> Result<Vec<StoredAmounts>, AppError> {
    let converted: Vec<StoredAmounts> = splits
        .iter()
        .map(|s| {
            let value = split_units(s.amount)?;
            let qty = split_input_quantity(s)?;
            Ok((value, qty))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    if converted.len() > 1 {
        let sum: Units = converted.iter().map(|(value, _)| *value).sum();
        if !sum.is_zero() {
            return Err(AppError::Validation(
                "Splits are out of balance. Debits should equal credits".to_string(),
            ));
        }
    }
    Ok(converted)
}

/// Insert already converted splits as new `'n'` rows; returns their GUIDs.
fn insert_converted_splits(
    conn: &Connection,
    tx_guid: &str,
    splits: &[(&SplitInput, StoredAmounts)],
) -> Result<Vec<String>, AppError> {
    // One prepared statement reused for every split (and across calls through
    // the connection-level cache), instead of re-preparing per leg.
    let mut insert = conn.prepare_cached(
        "INSERT INTO splits
              (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state, memo)
              VALUES (?1, ?2, ?3, ?4, ?5, 'n', ?6)",
    )?;
    let mut guids = Vec::with_capacity(splits.len());
    for (s, (value, quantity)) in splits {
        let split_guid = uuid::Uuid::new_v4().to_string();
        insert.execute(params![
            split_guid,
            tx_guid,
            s.account_guid,
            value,
            quantity,
            opt_text(&s.memo),
        ])?;
        guids.push(split_guid);
    }
    Ok(guids)
}

/// `pub(crate)` for `schedules.rs` (posting a due occurrence reuses the exact
/// manual-entry split encoding: exact units, `'n'` reconcile state).
pub(crate) fn insert_split_rows(
    conn: &Connection,
    tx_guid: &str,
    splits: &[SplitInput],
) -> Result<Vec<String>, AppError> {
    let converted = stored_amounts(splits)?;
    let rows: Vec<_> = splits.iter().zip(converted).collect();
    insert_converted_splits(conn, tx_guid, &rows)
}

/// Deleting a cleared/reconciled transaction needs the user's confirmation:
/// those transitions belong to the reconcile workflow.
fn reject_when_reconciled(conn: &Connection, tx_guid: &str, action: &str) -> Result<(), AppError> {
    let locked: i64 = conn.query_row(
        "SELECT COUNT(*) FROM splits
         WHERE tx_guid = ?1 AND reconcile_state IN ('c', 'y')",
        params![tx_guid],
        |row| row.get(0),
    )?;
    if locked > 0 {
        return Err(AppError::Validation(format!(
            "Cannot {action}. This transaction has cleared or reconciled splits. Unreconcile it first"
        )));
    }
    Ok(())
}

/// A split of the transaction being edited, as stored.
struct StoredSplit {
    guid: String,
    account_guid: String,
    amounts: StoredAmounts,
    memo: Option<String>,
    locked: bool,
}

fn stored_splits(conn: &Connection, tx_guid: &str) -> Result<Vec<StoredSplit>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT guid, account_guid, value_units, quantity_units,
                memo, COALESCE(reconcile_state IN ('c', 'y'), 0)
         FROM splits WHERE tx_guid = ?1",
    )?;
    let rows = stmt
        .query_map(params![tx_guid], |row| {
            Ok(StoredSplit {
                guid: row.get(0)?,
                account_guid: row.get(1)?,
                amounts: (row.get(2)?, row.get(3)?),
                memo: row.get(4)?,
                locked: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// What an update does to each split, matched by GUID.
struct SplitPlan<'a> {
    /// Same account and amounts: only the memo may change. Reconcile state and
    /// statement batch stay.
    kept: Vec<(&'a StoredSplit, &'a SplitInput)>,
    /// Account or amounts changed: rewritten and reset to `'n'`.
    changed: Vec<(&'a StoredSplit, &'a SplitInput, StoredAmounts)>,
    added: Vec<(&'a SplitInput, StoredAmounts)>,
    removed: Vec<&'a StoredSplit>,
}

impl SplitPlan<'_> {
    /// Whether the edit removes or resets a cleared or reconciled split.
    fn unreconciles(&self) -> bool {
        self.changed.iter().any(|(old, _, _)| old.locked) || self.removed.iter().any(|s| s.locked)
    }
}

fn plan_split_changes<'a>(
    stored: &'a [StoredSplit],
    inputs: &'a [SplitInput],
    amounts: Vec<StoredAmounts>,
) -> SplitPlan<'a> {
    let mut unmatched: std::collections::HashMap<&str, &StoredSplit> =
        stored.iter().map(|s| (s.guid.as_str(), s)).collect();
    let mut plan = SplitPlan {
        kept: Vec::new(),
        changed: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
    };
    for (input, new_amounts) in inputs.iter().zip(amounts) {
        // Taken out of the map, so a GUID sent twice edits its split once and
        // adds the other rows.
        let old = input.guid.as_deref().and_then(|g| unmatched.remove(g));
        match old {
            Some(old) if old.account_guid == input.account_guid && old.amounts == new_amounts => {
                plan.kept.push((old, input));
            }
            Some(old) => plan.changed.push((old, input, new_amounts)),
            None => plan.added.push((input, new_amounts)),
        }
    }
    plan.removed = stored
        .iter()
        .filter(|s| unmatched.contains_key(s.guid.as_str()))
        .collect();
    plan
}

/// Write `plan`. A header-only edit leaves every split as it is, so a
/// reconciled transaction keeps its state and its statement batch.
fn apply_split_plan(conn: &Connection, tx_guid: &str, plan: &SplitPlan) -> Result<(), AppError> {
    for old in &plan.removed {
        conn.execute("DELETE FROM splits WHERE guid = ?1", params![old.guid])?;
    }
    for (old, input) in &plan.kept {
        let memo = opt_text(&input.memo);
        if memo.as_deref() != old.memo.as_deref() {
            conn.execute(
                "UPDATE splits SET memo = ?1 WHERE guid = ?2",
                params![memo, old.guid],
            )?;
        }
    }
    for (old, input, (value, quantity)) in &plan.changed {
        conn.execute(
            "UPDATE splits SET account_guid = ?1, value_units = ?2, quantity_units = ?3,
                    memo = ?4, reconcile_state = 'n'
             WHERE guid = ?5",
            params![
                input.account_guid,
                value,
                quantity,
                opt_text(&input.memo),
                old.guid,
            ],
        )?;
        // No longer what its statement reconciled, so Undo must not reopen it.
        conn.execute(
            "DELETE FROM reconcile_batch_splits WHERE split_guid = ?1",
            params![old.guid],
        )?;
    }
    insert_converted_splits(conn, tx_guid, &plan.added)?;
    Ok(())
}

/// `None` when the caller sent no payee, `Some(None)` to clear it.
fn normalize_payee_input(input: &TxInput) -> Result<Option<Option<String>>, AppError> {
    input
        .payee
        .as_deref()
        .map(payees::normalize_payee_name)
        .transpose()
}

fn create_transaction_inner(conn: &Connection, input: TxInput) -> Result<String, AppError> {
    let post_date = validate_tx_input(conn, &input)?;
    let tag_names = tags::normalize_tag_names(input.tags.as_deref().unwrap_or_default())?;
    let payee = normalize_payee_input(&input)?.flatten();
    let tx_guid = uuid::Uuid::new_v4().to_string();

    with_tx_err(conn, || {
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description, num, notes)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                tx_guid,
                post_date,
                opt_text(&input.description),
                opt_text(&input.num),
                opt_text(&input.notes),
            ],
        )?;
        insert_split_rows(conn, &tx_guid, &input.splits)?;
        tags::set_transaction_tags(conn, &tx_guid, &tag_names)?;
        payees::set_transaction_payee(conn, &tx_guid, payee.as_deref())?;
        Ok(tx_guid.clone())
    })
}

fn update_transaction_inner(conn: &Connection, guid: &str, input: TxInput) -> Result<(), AppError> {
    let post_date = validate_tx_input(conn, &input)?;
    let tag_names = input
        .tags
        .as_deref()
        .map(tags::normalize_tag_names)
        .transpose()?;
    let payee = normalize_payee_input(&input)?;
    let exists: bool = conn
        .query_row(
            "SELECT 1 FROM transactions WHERE guid = ?1",
            params![guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(AppError::NotFound(
            "Transaction not found. It may have been deleted or replaced".to_string(),
        ));
    }
    let amounts = stored_amounts(&input.splits)?;
    let stored = stored_splits(conn, guid)?;
    let plan = plan_split_changes(&stored, &input.splits, amounts);
    // Removing a cleared or reconciled split, or changing its account or
    // amounts, resets it to `'n'`. The edit form confirms that and sets
    // `unreconcile`; callers that skip the confirmation stay blocked.
    if !input.unreconcile && plan.unreconciles() {
        return Err(AppError::Validation(
            "Cannot change the account or amount of a cleared or reconciled split. Unreconcile it first"
                .to_string(),
        ));
    }

    with_tx_err(conn, || {
        conn.execute(
            "UPDATE transactions SET post_date = ?1, description = ?2, num = ?3
             WHERE guid = ?4",
            params![
                post_date,
                opt_text(&input.description),
                opt_text(&input.num),
                guid,
            ],
        )?;
        if input.notes.is_some() {
            conn.execute(
                "UPDATE transactions SET notes = ?1 WHERE guid = ?2",
                params![opt_text(&input.notes), guid],
            )?;
        }
        apply_split_plan(conn, guid, &plan)?;
        if let Some(ref names) = tag_names {
            tags::set_transaction_tags(conn, guid, names)?;
        }
        if let Some(ref name) = payee {
            payees::set_transaction_payee(conn, guid, name.as_deref())?;
        }
        Ok(())
    })
}

fn delete_transaction_inner(
    conn: &Connection,
    guid: &str,
    unreconcile: bool,
) -> Result<(), AppError> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM transactions WHERE guid = ?1",
            params![guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Err(AppError::NotFound(
            "Transaction not found. It may have been deleted or replaced".to_string(),
        ));
    }
    if !unreconcile {
        reject_when_reconciled(conn, guid, "delete")?;
    }

    with_tx_err(conn, || {
        conn.execute("DELETE FROM splits WHERE tx_guid = ?1", params![guid])?;
        conn.execute("DELETE FROM transactions WHERE guid = ?1", params![guid])?;
        Ok(())
    })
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
            || create_transaction_inner(conn, input),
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
            || update_transaction_inner(conn, &guid, input),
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
            || delete_transaction_inner(conn, &guid, unreconcile),
        )?;
        Ok(entry)
    })
    .await
}

// ── Bulk edit ───────────────────────────────────────────────────────────────

/// Which transactions a bulk edit touches: an explicit selection, or every row
/// matching the list filters ("Select all matching"). `expected_count` is the
/// total the user saw; a mismatch means the list changed underneath them
/// (another edit, an import, a book switch) and the edit is refused.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BulkTarget {
    Guids {
        guids: Vec<String>,
    },
    Matching {
        filters: Option<Filters>,
        expected_count: i64,
    },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BulkAction {
    /// Delete whole transactions; attachments go with them (FK cascade).
    Delete,
    /// Repoint the splits posted to `from_account_guid` at `to_account_guid`
    /// (e.g. recategorize imported rows). Amounts stay as they are, so both
    /// accounts must share a commodity.
    MoveSplits {
        from_account_guid: String,
        to_account_guid: String,
    },
    /// Overwrite the description. Splits are untouched, so cleared and
    /// reconciled transactions are renamed too.
    SetDescription { description: String },
    /// Add a tag by name (created when missing). Tags live on the
    /// transaction, so cleared and reconciled ones are tagged too.
    AddTag { name: String },
    /// Remove one tag; the tag itself stays for other transactions.
    RemoveTag { tag_guid: String },
    /// Set the payee by name (created when missing); a blank name clears it.
    /// Splits are untouched, so cleared and reconciled ones change too.
    SetPayee { name: String },
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BulkEditInput {
    pub target: BulkTarget,
    pub action: BulkAction,
}

#[derive(Debug, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BulkEditResult {
    /// Transactions the action changed.
    pub changed: i64,
    /// Transactions left alone because the splits the action would rewrite
    /// are cleared or reconciled (that state belongs to the reconcile flow).
    pub skipped_locked: i64,
    /// The change as an undo entry (`undo`); `None` when nothing changed.
    pub undo: Option<UndoEntry>,
}

fn resolve_bulk_guids(conn: &Connection, target: &BulkTarget) -> Result<Vec<String>, AppError> {
    let guids = match target {
        BulkTarget::Guids { guids } => {
            let mut guids = guids.clone();
            guids.sort();
            guids.dedup();
            guids
        }
        BulkTarget::Matching {
            filters,
            expected_count,
        } => {
            let w = build_filter_conditions(filters, 0)?;
            let sql = format!("SELECT t.guid FROM transactions t{}", w.where_clause());
            let mut stmt = conn.prepare(&sql)?;
            let guids = stmt
                .query_map(sql::param_refs(&w.params).as_slice(), |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            if guids.len() as i64 != *expected_count {
                return Err(AppError::Validation(
                    "The list changed since you selected it. Check the selection and try again"
                        .to_string(),
                ));
            }
            guids
        }
    };
    if guids.is_empty() {
        return Err(AppError::Validation(
            "Select at least one transaction".to_string(),
        ));
    }
    Ok(guids)
}

/// Transactions among `guids` with a cleared or reconciled split, limited to
/// splits in `account_guid` when given.
fn locked_tx_guids(
    conn: &Connection,
    guids: &[String],
    account_guid: Option<&str>,
) -> Result<std::collections::HashSet<String>, AppError> {
    let mut locked = std::collections::HashSet::new();
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut sql = format!(
            "SELECT DISTINCT tx_guid FROM splits
             WHERE tx_guid IN ({}) AND reconcile_state IN ('c', 'y')",
            sql::in_clause(chunk.len())
        );
        let mut params = sql::string_param_refs(chunk);
        if let Some(ref account) = account_guid {
            sql.push_str(&format!(" AND account_guid = ?{}", chunk.len() + 1));
            params.push(account);
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;
        for row in rows {
            locked.insert(row?);
        }
    }
    Ok(locked)
}

/// Commodity of a postable account, with the same rules the editor applies
/// (no ROOT, no placeholders).
fn postable_account_commodity(
    conn: &Connection,
    guid: &str,
    role: &str,
) -> Result<Option<String>, AppError> {
    let row = conn
        .query_row(
            "SELECT COALESCE(placeholder, 0), account_type, commodity_guid
             FROM accounts WHERE guid = ?1",
            params![guid],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((placeholder, account_type, commodity)) = row else {
        return Err(AppError::NotFound(format!(
            "The {role} account wasn't found. It may have been removed"
        )));
    };
    if account_type == "ROOT" || placeholder != 0 {
        return Err(AppError::Validation(format!(
            "The {role} account just groups others. Pick a real one"
        )));
    }
    Ok(commodity)
}

fn bulk_delete(conn: &Connection, guids: &[String]) -> Result<BulkEditResult, AppError> {
    let locked = locked_tx_guids(conn, guids, None)?;
    let open: Vec<String> = guids
        .iter()
        .filter(|g| !locked.contains(*g))
        .cloned()
        .collect();
    let mut changed = 0;
    for chunk in open.chunks(MAX_IN_PARAMS) {
        let in_list = sql::in_clause(chunk.len());
        let params = sql::string_param_refs(chunk);
        conn.execute(
            &format!("DELETE FROM splits WHERE tx_guid IN ({in_list})"),
            params.as_slice(),
        )?;
        changed += conn.execute(
            &format!("DELETE FROM transactions WHERE guid IN ({in_list})"),
            params.as_slice(),
        )? as i64;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: locked.len() as i64,
        undo: None,
    })
}

fn bulk_move_splits(
    conn: &Connection,
    guids: &[String],
    from: &str,
    to: &str,
) -> Result<BulkEditResult, AppError> {
    if from == to {
        return Err(AppError::Validation(
            "Pick a different account to move to".to_string(),
        ));
    }
    // The source may be a placeholder (imported books post to them); only the
    // target has to accept new postings.
    let from_commodity: Option<String> = conn
        .query_row(
            "SELECT commodity_guid FROM accounts WHERE guid = ?1",
            params![from],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            AppError::NotFound(
                "The account to move from wasn't found. It may have been removed".to_string(),
            )
        })?;
    let to_commodity = postable_account_commodity(conn, to, "target")?;
    if from_commodity != to_commodity {
        return Err(AppError::Validation(
            "Both accounts need the same currency or commodity".to_string(),
        ));
    }

    let locked = locked_tx_guids(conn, guids, Some(from))?;
    let open: Vec<String> = guids
        .iter()
        .filter(|g| !locked.contains(*g))
        .cloned()
        .collect();
    let mut changed = 0;
    for chunk in open.chunks(MAX_IN_PARAMS) {
        let in_list = sql::in_clause(chunk.len());
        let n = chunk.len();
        let mut params = sql::string_param_refs(chunk);
        params.push(&from);
        changed += conn.query_row(
            &format!(
                "SELECT COUNT(DISTINCT tx_guid) FROM splits
                 WHERE tx_guid IN ({in_list}) AND account_guid = ?{}",
                n + 1
            ),
            params.as_slice(),
            |row| row.get::<_, i64>(0),
        )?;
        params.push(&to);
        conn.execute(
            &format!(
                "UPDATE splits SET account_guid = ?{}
                 WHERE tx_guid IN ({in_list}) AND account_guid = ?{}",
                n + 2,
                n + 1
            ),
            params.as_slice(),
        )?;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: locked.len() as i64,
        undo: None,
    })
}

fn bulk_set_description(
    conn: &Connection,
    guids: &[String],
    description: &str,
) -> Result<BulkEditResult, AppError> {
    let description = description.trim();
    if description.is_empty() {
        return Err(AppError::Validation("Enter a description".to_string()));
    }
    if description.len() > 500 {
        return Err(AppError::Validation(
            "Keep the description under 500 characters".to_string(),
        ));
    }
    let mut changed = 0;
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut params = sql::string_param_refs(chunk);
        params.push(&description);
        changed += conn.execute(
            &format!(
                "UPDATE transactions SET description = ?{} WHERE guid IN ({})",
                chunk.len() + 1,
                sql::in_clause(chunk.len())
            ),
            params.as_slice(),
        )? as i64;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: 0,
        undo: None,
    })
}

fn bulk_add_tag(
    conn: &Connection,
    guids: &[String],
    name: &str,
) -> Result<BulkEditResult, AppError> {
    let name = tags::normalize_tag_name(name)?;
    let tag_guid = tags::ensure_tag(conn, &name)?;
    // Same cap the editor enforces, counted against the tags each
    // transaction would end up with.
    let mut full = 0;
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut params = sql::string_param_refs(chunk);
        params.push(&tag_guid);
        full += conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM (
                     SELECT tx_guid FROM transaction_tags
                     WHERE tx_guid IN ({}) GROUP BY tx_guid
                     HAVING COUNT(*) >= {} AND SUM(tag_guid = ?{}) = 0
                 )",
                sql::in_clause(chunk.len()),
                tags::MAX_TAGS_PER_TX,
                chunk.len() + 1
            ),
            params.as_slice(),
            |row| row.get::<_, i64>(0),
        )?;
    }
    if full > 0 {
        return Err(AppError::Validation(format!(
            "{full} of these already carry {} tags, the most one can have",
            tags::MAX_TAGS_PER_TX
        )));
    }
    let mut changed = 0;
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut params = sql::string_param_refs(chunk);
        params.push(&tag_guid);
        changed += conn.execute(
            &format!(
                "INSERT OR IGNORE INTO transaction_tags (tx_guid, tag_guid)
                 SELECT guid, ?{} FROM transactions WHERE guid IN ({})",
                chunk.len() + 1,
                sql::in_clause(chunk.len())
            ),
            params.as_slice(),
        )? as i64;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: 0,
        undo: None,
    })
}

fn bulk_remove_tag(
    conn: &Connection,
    guids: &[String],
    tag_guid: &str,
) -> Result<BulkEditResult, AppError> {
    if tags::tag_name(conn, tag_guid)?.is_none() {
        return Err(AppError::NotFound(
            "That tag is gone. It may have been deleted".to_string(),
        ));
    }
    let mut changed = 0;
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut params = sql::string_param_refs(chunk);
        params.push(&tag_guid);
        changed += conn.execute(
            &format!(
                "DELETE FROM transaction_tags WHERE tx_guid IN ({}) AND tag_guid = ?{}",
                sql::in_clause(chunk.len()),
                chunk.len() + 1
            ),
            params.as_slice(),
        )? as i64;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: 0,
        undo: None,
    })
}

fn bulk_set_payee(
    conn: &Connection,
    guids: &[String],
    name: &str,
) -> Result<BulkEditResult, AppError> {
    let payee_guid = payees::normalize_payee_name(name)?
        .map(|name| payees::ensure_payee(conn, &name))
        .transpose()?;
    let mut changed = 0;
    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let mut params = sql::string_param_refs(chunk);
        params.push(&payee_guid);
        // Only rows whose payee actually changes count as changed.
        changed += conn.execute(
            &format!(
                "UPDATE transactions SET payee_guid = ?{n}
                 WHERE guid IN ({}) AND payee_guid IS NOT ?{n}",
                sql::in_clause(chunk.len()),
                n = chunk.len() + 1
            ),
            params.as_slice(),
        )? as i64;
    }
    Ok(BulkEditResult {
        changed,
        skipped_locked: 0,
        undo: None,
    })
}

fn bulk_edit_transactions_inner(
    conn: &Connection,
    input: BulkEditInput,
) -> Result<BulkEditResult, AppError> {
    let guids = resolve_bulk_guids(conn, &input.target)?;
    with_tx_err(conn, || match &input.action {
        BulkAction::Delete => bulk_delete(conn, &guids),
        BulkAction::MoveSplits {
            from_account_guid,
            to_account_guid,
        } => bulk_move_splits(conn, &guids, from_account_guid, to_account_guid),
        BulkAction::SetDescription { description } => {
            bulk_set_description(conn, &guids, description)
        }
        BulkAction::AddTag { name } => bulk_add_tag(conn, &guids, name),
        BulkAction::RemoveTag { tag_guid } => bulk_remove_tag(conn, &guids, tag_guid),
        BulkAction::SetPayee { name } => bulk_set_payee(conn, &guids, name),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn bulk_edit_transactions(
    state: State<'_, AppState>,
    input: BulkEditInput,
) -> Result<BulkEditResult, AppError> {
    let app_data_dir = state.app_data_dir.clone();
    let stack = state.undo.clone();
    run_blocking(state.db.clone(), move |conn| {
        crate::backups::before_change(
            conn,
            &app_data_dir,
            crate::backups::BackupReason::BeforeBulkEdit,
        )?;
        let label = bulk_undo_label(&input.action);
        let (mut result, entry) = undo::record(
            conn,
            &stack,
            true,
            |r: &BulkEditResult| (r.changed > 0).then(|| label(r.changed)),
            || bulk_edit_transactions_inner(conn, input),
        )?;
        result.undo = entry;
        Ok(result)
    })
    .await
}

/// Undo label of a bulk edit that changed `n` transactions.
fn bulk_undo_label(action: &BulkAction) -> impl FnOnce(i64) -> String {
    let what: fn(&str) -> String = match action {
        BulkAction::Delete => |n| format!("{n} deleted"),
        BulkAction::MoveSplits { .. } => |n| format!("{n} moved to another account"),
        BulkAction::SetDescription { .. } => |n| format!("{n} renamed"),
        BulkAction::AddTag { .. } => |n| format!("Tag added to {n}"),
        BulkAction::RemoveTag { .. } => |n| format!("Tag removed from {n}"),
        BulkAction::SetPayee { .. } => |n| format!("Payee set on {n}"),
    };
    move |n| {
        let noun = if n == 1 {
            "transaction"
        } else {
            "transactions"
        };
        what(&format!("{n} {noun}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;
    use rusqlite::params;

    fn setup() -> Connection {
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

    /// Exercises neighbor_guid's visibility-window query, which must alias
    /// `transactions` as `t` to match the shared filter fragment.
    #[test]
    fn detail_returns_neighbors_in_ledger_order() {
        let conn = setup();

        // Ledger order is newest-first: `prev` is the more recent row.
        let oldest = fetch_transaction_inner(&conn, "t1")
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(oldest.prev_guid.as_deref(), Some("t2"));
        assert_eq!(oldest.next_guid, None);

        let newest = fetch_transaction_inner(&conn, "t2")
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(newest.prev_guid, None);
        assert_eq!(newest.next_guid.as_deref(), Some("t1"));
    }

    /// The heatmap must reuse the shared visibility-window filter: future-dated
    /// transactions stay out of the per-day counts.
    #[test]
    fn heatmap_counts_visible_transactions_per_day() {
        let conn = setup();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t3', '2099-01-01')",
            [],
        )
        .unwrap();

        let points = fetch_transaction_heatmap_inner(&conn, None).expect("query runs");
        assert_eq!(
            points,
            vec![
                HeatmapPoint {
                    date: "2024-01-10".into(),
                    count: 1
                },
                HeatmapPoint {
                    date: "2024-02-05".into(),
                    count: 1
                }
            ]
        );
    }

    fn setup_two_accounts() -> Connection {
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

    fn balanced_input() -> TxInput {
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

    #[test]
    fn payee_template_copies_the_latest_visible_transaction() {
        let conn = setup_two_accounts();
        let create = |date: &str, cents: i64| {
            let mut input = balanced_input();
            input.post_date = date.to_string();
            input.payee = Some("Mercadona".to_string());
            input.splits[0].amount = Units::from_cents(-cents);
            input.splits[1].amount = Units::from_cents(cents);
            create_transaction_inner(&conn, input).expect("create runs")
        };
        create("2024-03-01", 1_000);
        let same_day_later = create("2024-03-05", 2_000);
        create("2024-03-05", 3_000);
        let payee: String = conn
            .query_row("SELECT guid FROM payees", [], |r| r.get(0))
            .unwrap();
        // A future-dated transaction stays outside the visibility window.
        let future = create("2024-03-10", 9_000);
        conn.execute(
            "UPDATE transactions SET post_date = '2099-01-01' WHERE guid = ?1",
            [&future],
        )
        .unwrap();

        let template = fetch_payee_template_inner(&conn, &payee)
            .expect("query runs")
            .expect("payee has transactions");
        assert_ne!(template.transaction_guid, same_day_later);
        assert_eq!(template.post_date, "2024-03-05");
        let mut splits: Vec<(String, Units)> = template
            .splits
            .iter()
            .map(|s| (s.account_guid.clone(), s.amount))
            .collect();
        splits.sort();
        assert_eq!(
            splits,
            [
                ("checking".to_string(), Units::from_cents(-3_000)),
                ("groceries".to_string(), Units::from_cents(3_000)),
            ],
            "same-day ties go to the transaction entered last"
        );
        assert!(template.splits.iter().all(|s| s.quantity.is_none()));

        assert_eq!(
            fetch_payee_template_inner(&conn, "no-such-payee").unwrap(),
            None
        );
    }

    #[test]
    fn create_balanced_transaction_persists() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).expect("create runs");
        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(detail.transaction.splits.len(), 2);
        assert_eq!(detail.transaction.post_date, "2024-03-01");
        let mut amounts: Vec<Units> = detail.transaction.splits.iter().map(|s| s.amount).collect();
        amounts.sort();
        assert_eq!(
            amounts,
            [Units::from_cents(-4_210), Units::from_cents(4_210)]
        );
    }

    #[test]
    fn validate_post_date_accepts_local_today() {
        // Canary: backend "today" must match the frontend's local `todayStr`,
        // not UTC, or users east of UTC cannot enter today's transactions.
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert_eq!(validate_post_date(&today).unwrap(), today);
    }

    /// Regression: the total used an unstable magnitude-only tie-break, so a
    /// balanced purchase could total +42.10 (income-colored) depending on the
    /// order its splits were inserted.
    #[test]
    fn transaction_total_is_deterministic_for_balanced_splits() {
        let conn = setup_two_accounts();

        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        assert_eq!(detail.transaction.total_amount, Units::from_cents(-4_210));

        // Same transaction, splits inserted in reverse order: same total sign.
        let mut reversed = balanced_input();
        reversed.splits.reverse();
        let guid2 = create_transaction_inner(&conn, reversed).unwrap();
        let detail2 = fetch_transaction_inner(&conn, &guid2).unwrap().unwrap();
        assert_eq!(detail2.transaction.total_amount, Units::from_cents(-4_210));
    }

    fn split(account: &str, amount: Units, quantity: Option<Quantity>) -> SplitInput {
        SplitInput {
            guid: None,
            account_guid: account.to_string(),
            amount,
            quantity,
            memo: None,
        }
    }

    /// Amounts and quantities are stored and read back as the exact integers
    /// the form sent: `0.10 + 0.20` is `0.30`, and 8-decimal share counts
    /// survive up to the largest allowed quantity.
    #[test]
    fn split_amounts_and_quantities_round_trip_exactly() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('fund', 'Fund', 'MUTUAL', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let max_quantity = Quantity::new(Quantity::MAX_ABS * Quantity::SCALE - 1);
        let mut input = balanced_input();
        input.splits = vec![
            split("groceries", Units::new(1_000), None),
            split("groceries", Units::new(2_000), None),
            split("fund", Units::new(1), Some(Quantity::new(12_345_678))),
            split("fund", Units::new(1), Some(max_quantity)),
            split("checking", Units::new(-3_002), None),
        ];
        let guid = create_transaction_inner(&conn, input).unwrap();
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        let mut got: Vec<(String, Units, Option<Quantity>)> = detail
            .transaction
            .splits
            .iter()
            .map(|s| (s.account_guid.clone(), s.amount, s.quantity))
            .collect();
        got.sort();
        let row = |a: &str, units: i64, q| (a.to_string(), Units::new(units), q);
        // Quantities equal to the amount stay off the wire.
        assert_eq!(
            got,
            [
                row("checking", -3_002, None),
                row("fund", 1, Some(Quantity::new(12_345_678))),
                row("fund", 1, Some(max_quantity)),
                row("groceries", 1_000, None),
                row("groceries", 2_000, None),
            ]
        );
        let stored: i64 = conn
            .query_row(
                "SELECT SUM(value_units) FROM splits WHERE tx_guid = ?1 AND account_guid = 'groceries'",
                params![guid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, 3_000);
    }

    #[test]
    fn oversized_amounts_and_quantities_are_rejected() {
        let conn = setup_two_accounts();
        let limit = Units::new(1_000_000_000 * Units::SCALE);
        let mut input = balanced_input();
        input.splits = vec![
            split("groceries", limit, None),
            split("checking", -limit, None),
        ];
        assert!(validate_tx_input(&conn, &input).is_ok());

        let over = limit + Units::new(1);
        input.splits = vec![
            split("groceries", over, None),
            split("checking", -over, None),
        ];
        let err = validate_tx_input(&conn, &input).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Split 1: that split amount is huge. Keep it under 1,000,000,000"
        );

        let too_many = Quantity::new(Quantity::MAX_ABS * Quantity::SCALE + 1);
        input.splits = vec![
            split("groceries", Units::new(1), Some(too_many)),
            split("checking", Units::new(-1), None),
        ];
        let err = validate_tx_input(&conn, &input).unwrap_err();
        assert!(err.to_string().contains("quantity is huge"), "{err}");
        // A quantity derived from a large amount only has the amount's limit.
        input.splits = vec![
            split("groceries", limit, None),
            split("checking", -limit, None),
        ];
        assert!(validate_tx_input(&conn, &input).is_ok());
    }

    /// Regression: malformed filter dates used to make `date(?, '+1 day')`
    /// NULL and silently return zero rows instead of an error.
    #[test]
    fn list_rejects_malformed_date_filters() {
        let conn = setup();
        let err = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: None,
                date_from: Some("2024-1-5".to_string()),
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Invalid date"),
            "unexpected: {err}"
        );

        let err = fetch_transaction_heatmap_inner(
            &conn,
            Some(Filters {
                search: None,
                date_from: None,
                date_to: Some("01/02/2024".to_string()),
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Invalid date"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn create_rejects_splits_on_the_root_account() {
        let conn = setup_two_accounts();
        let mut input = balanced_input();
        input.splits[0].account_guid = "root".to_string();
        let err = create_transaction_inner(&conn, input).unwrap_err();
        assert!(
            err.to_string().contains("root account"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn create_rejects_unbalanced_placeholder_future_and_single_split() {
        let conn = setup_two_accounts();
        // Unbalanced.
        let mut bad = balanced_input();
        bad.splits[1].amount = Units::from_cents(4_211);
        assert!(create_transaction_inner(&conn, bad).is_err());
        // Placeholder account.
        let mut bad = balanced_input();
        bad.splits[1].account_guid = "placeholder".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("placeholder"));
        // Future date hard-block.
        let mut bad = balanced_input();
        bad.post_date = "2099-01-01".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("Future"));
        // Single split.
        let mut bad = balanced_input();
        bad.splits.truncate(1);
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("two splits"));
        // Unknown account.
        let mut bad = balanced_input();
        bad.splits[0].account_guid = "nope".to_string();
        assert!(create_transaction_inner(&conn, bad)
            .unwrap_err()
            .to_string()
            .contains("not found"));
    }

    #[test]
    fn update_replaces_splits_and_delete_removes() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).expect("create runs");
        let mut edited = balanced_input();
        edited.description = Some("Edited".to_string());
        edited.splits[0].amount = Units::from_cents(-1_000);
        edited.splits[1].amount = Units::from_cents(1_000);
        update_transaction_inner(&conn, &guid, edited).expect("update runs");
        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(detail.transaction.description.as_deref(), Some("Edited"));
        assert_eq!(detail.transaction.splits.len(), 2);

        delete_transaction_inner(&conn, &guid, false).expect("delete runs");
        assert!(fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .is_none());
    }

    #[test]
    fn list_filters_sorts_and_paginates_visible_transactions() {
        let conn = setup_two_accounts();
        conn.execute(
            "UPDATE transactions SET description = 'Coffee' WHERE guid = 't1'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE transactions SET description = 'Rent' WHERE guid = 't2'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t3', '2099-01-01', 'Future')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t3', 't3', 'checking', 10000, 100000000)",
            [],
        )
        .unwrap();

        // Future-dated rows stay hidden from the list.
        let all = fetch_transactions_inner(&conn, 1, 50, None, None, None).unwrap();
        assert_eq!(all.total, 2);
        assert_eq!(
            all.transactions
                .iter()
                .map(|t| t.guid.as_str())
                .collect::<Vec<_>>(),
            vec!["t2", "t1"]
        );

        // Search and date range combine with AND.
        let filtered = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("coffee".into()),
                date_from: Some("2024-02-01".into()),
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(filtered.total, 0);

        let search = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("coffee".into()),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(search.total, 1);
        assert_eq!(search.transactions[0].guid, "t1");

        // Page 2 of size 1 holds the older transaction.
        let page2 = fetch_transactions_inner(&conn, 2, 1, None, None, None).unwrap();
        assert_eq!(page2.page, 2);
        assert_eq!(page2.total_pages, 2);
        assert_eq!(page2.transactions.len(), 1);
        assert_eq!(page2.transactions[0].guid, "t1");

        // Amount sorting uses the FX-converted transaction total.
        let asc = fetch_transactions_inner(
            &conn,
            1,
            50,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Asc),
        )
        .unwrap();
        assert_eq!(asc.transactions[0].guid, "t2");
        let desc = fetch_transactions_inner(
            &conn,
            1,
            50,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(desc.transactions[0].guid, "t1");

        // Amount-sorted pagination slices the sorted list and still enriches
        // only the page's transactions with their totals.
        let amount_page_1 = fetch_transactions_inner(
            &conn,
            1,
            1,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(amount_page_1.total_pages, 2);
        assert_eq!(amount_page_1.transactions[0].guid, "t1");
        assert_eq!(
            amount_page_1.transactions[0].total_amount,
            Units::from_cents(5_000)
        );
        let amount_page_2 = fetch_transactions_inner(
            &conn,
            2,
            1,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(amount_page_2.transactions[0].guid, "t2");
        assert_eq!(
            amount_page_2.transactions[0].total_amount,
            Units::from_cents(-1_500)
        );
    }

    #[test]
    fn reconciled_or_cleared_splits_block_edit_and_delete() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let set_state = |state: &str| {
            conn.execute("UPDATE splits SET reconcile_state = ?1", params![state])
                .unwrap();
        };

        for state in ["c", "y"] {
            set_state(state);
            let err = update_transaction_inner(&conn, &guid, balanced_input()).unwrap_err();
            assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
            let err = delete_transaction_inner(&conn, &guid, false).unwrap_err();
            assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
        }

        set_state("n");
        update_transaction_inner(&conn, &guid, balanced_input()).expect("unlocked edit runs");
        delete_transaction_inner(&conn, &guid, false).expect("unlocked delete runs");
    }

    #[test]
    fn confirmed_unreconcile_save_resets_split_states() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();

        let mut edited = balanced_input();
        edited.description = Some("Fixed description".to_string());
        edited.unreconcile = true;
        update_transaction_inner(&conn, &guid, edited).expect("confirmed edit runs");

        let detail = fetch_transaction_inner(&conn, &guid)
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(
            detail.transaction.description.as_deref(),
            Some("Fixed description")
        );
        for split in &detail.transaction.splits {
            assert_eq!(split.reconcile_state.as_deref(), Some("n"));
        }

        // Delete takes the same confirmation flag.
        conn.execute(
            "UPDATE splits SET reconcile_state = 'c' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        delete_transaction_inner(&conn, &guid, true).expect("confirmed delete runs");
    }

    #[test]
    fn failed_confirmed_save_keeps_reconciliation_state() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();

        let mut edited = balanced_input();
        edited.unreconcile = true;
        // Break the balance check so the save fails before writing anything.
        edited.splits[0].amount = Units::from_cents(-100);
        update_transaction_inner(&conn, &guid, edited).unwrap_err();

        let locks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = ?1 AND reconcile_state = 'y'",
                params![guid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locks, 2);
    }

    /// `(guid, account, value_units, reconcile_state)` per split, ordered by
    /// account.
    fn split_rows(conn: &Connection, tx_guid: &str) -> Vec<(String, String, i64, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT guid, account_guid, value_units, reconcile_state
                 FROM splits WHERE tx_guid = ?1 ORDER BY account_guid",
            )
            .unwrap();
        stmt.query_map(params![tx_guid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// A transaction whose splits a finished statement reconciled.
    fn reconciled_tx(conn: &Connection) -> String {
        let guid = create_transaction_inner(conn, balanced_input()).unwrap();
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y' WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('batch', 'checking', '2024-03-31T00:00:00Z', '2024-03-31')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reconcile_batch_splits (batch_guid, split_guid)
             SELECT 'batch', guid FROM splits WHERE tx_guid = ?1",
            params![guid],
        )
        .unwrap();
        guid
    }

    /// `balanced_input` editing the stored splits (`checking`, `groceries`).
    fn input_for(conn: &Connection, tx_guid: &str) -> TxInput {
        let rows = split_rows(conn, tx_guid);
        let mut input = balanced_input();
        for split in &mut input.splits {
            let row = rows.iter().find(|r| r.1 == split.account_guid).unwrap();
            split.guid = Some(row.0.clone());
        }
        input
    }

    fn batch_links(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM reconcile_batch_splits", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn header_only_edit_keeps_reconciled_splits() {
        let conn = setup_two_accounts();
        let guid = reconciled_tx(&conn);
        let before = split_rows(&conn, &guid);

        let mut edited = input_for(&conn, &guid);
        edited.description = Some("Renamed".to_string());
        edited.post_date = "2024-03-02".to_string();
        edited.num = Some("42".to_string());
        edited.payee = Some("Corner shop".to_string());
        edited.tags = Some(vec!["food".to_string()]);
        edited.splits[1].memo = Some("weekly shop".to_string());
        // No `unreconcile`: nothing reconciled changes.
        update_transaction_inner(&conn, &guid, edited).expect("header edit runs");

        assert_eq!(split_rows(&conn, &guid), before);
        assert_eq!(batch_links(&conn), 2);
        let detail = fetch_transaction_inner(&conn, &guid).unwrap().unwrap();
        assert_eq!(detail.transaction.description.as_deref(), Some("Renamed"));
        assert_eq!(detail.transaction.post_date, "2024-03-02");
        let groceries = detail
            .transaction
            .splits
            .iter()
            .find(|s| s.account_guid == "groceries")
            .unwrap();
        assert_eq!(groceries.memo.as_deref(), Some("weekly shop"));
    }

    #[test]
    fn changing_one_split_amount_resets_only_that_split() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('household', 'Household', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let guid = reconciled_tx(&conn);
        let before = split_rows(&conn, &guid);
        let checking = before.iter().find(|r| r.1 == "checking").unwrap().clone();

        // Groceries 42.10 becomes 40.00 + a new 2.10 household split; the
        // reconciled checking side is untouched.
        let mut edited = input_for(&conn, &guid);
        edited.splits[1].amount = Units::from_cents(4_000);
        edited.splits.push(SplitInput {
            guid: None,
            account_guid: "household".to_string(),
            amount: Units::from_cents(210),
            quantity: None,
            memo: None,
        });
        let err = update_transaction_inner(&conn, &guid, edited.clone()).unwrap_err();
        assert!(err.to_string().contains("reconcile"), "unexpected: {err}");
        assert_eq!(
            split_rows(&conn, &guid),
            before,
            "refused edit wrote nothing"
        );

        edited.unreconcile = true;
        update_transaction_inner(&conn, &guid, edited).expect("confirmed edit runs");
        let after = split_rows(&conn, &guid);
        assert_eq!(after.len(), 3);
        assert!(after.contains(&checking), "checking split kept as it was");
        let groceries = after.iter().find(|r| r.1 == "groceries").unwrap();
        let old_groceries = before.iter().find(|r| r.1 == "groceries").unwrap();
        assert_eq!(groceries.0, old_groceries.0, "edited split keeps its GUID");
        assert_eq!((groceries.2, groceries.3.as_str()), (400_000, "n"));
        let household = after.iter().find(|r| r.1 == "household").unwrap();
        assert_eq!((household.2, household.3.as_str()), (21_000, "n"));

        // Only the checking split still belongs to the statement.
        let linked: Vec<String> = conn
            .prepare("SELECT split_guid FROM reconcile_batch_splits")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(linked, vec![checking.0]);
    }

    #[test]
    fn moving_or_removing_a_reconciled_split_needs_confirmation() {
        let conn = setup_two_accounts();
        conn.execute(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('household', 'Household', 'EXPENSE', 'root', 0, 'c-eur')",
            [],
        )
        .unwrap();
        let guid = reconciled_tx(&conn);

        let mut moved = input_for(&conn, &guid);
        moved.splits[1].account_guid = "household".to_string();
        assert!(update_transaction_inner(&conn, &guid, moved).is_err());

        // A GUID the transaction doesn't have counts as a new split, so the
        // stored one it replaces is removed.
        let mut replaced = input_for(&conn, &guid);
        replaced.splits[1].guid = Some("not-a-split".to_string());
        assert!(update_transaction_inner(&conn, &guid, replaced).is_err());

        // An unlocked split moves freely.
        conn.execute(
            "UPDATE splits SET reconcile_state = 'n'
             WHERE tx_guid = ?1 AND account_guid = 'groceries'",
            params![guid],
        )
        .unwrap();
        let mut moved = input_for(&conn, &guid);
        moved.splits[1].account_guid = "household".to_string();
        update_transaction_inner(&conn, &guid, moved).expect("unlocked split moves");
        let after = split_rows(&conn, &guid);
        let checking = after.iter().find(|r| r.1 == "checking").unwrap();
        assert_eq!(checking.3, "y");
        assert!(after.iter().any(|r| r.1 == "household"));
    }

    fn setup_bulk() -> Connection {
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

    fn guids_target(guids: &[&str]) -> BulkTarget {
        BulkTarget::Guids {
            guids: guids.iter().map(|g| g.to_string()).collect(),
        }
    }

    fn lock_tx(conn: &Connection, tx_guid: &str, account: &str) {
        conn.execute(
            "UPDATE splits SET reconcile_state = 'y'
             WHERE tx_guid = ?1 AND account_guid = ?2",
            params![tx_guid, account],
        )
        .unwrap();
    }

    fn split_accounts(conn: &Connection, tx_guid: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT account_guid FROM splits WHERE tx_guid = ?1 ORDER BY account_guid")
            .unwrap();
        stmt.query_map(params![tx_guid], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    #[test]
    fn bulk_input_deserializes_from_ipc_shape() {
        let input: BulkEditInput = serde_json::from_value(serde_json::json!({
            "target": { "kind": "matching", "filters": { "search": "x" }, "expectedCount": 3 },
            "action": { "kind": "moveSplits", "fromAccountGuid": "a", "toAccountGuid": "b" }
        }))
        .unwrap();
        assert!(matches!(
            input.target,
            BulkTarget::Matching {
                expected_count: 3,
                ..
            }
        ));
        assert!(matches!(
            input.action,
            BulkAction::MoveSplits { ref from_account_guid, .. } if from_account_guid == "a"
        ));
    }

    #[test]
    fn deletes_edits_and_bulk_edits_can_be_undone() {
        let conn = setup_bulk();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        let generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let stack = undo::UndoStack::new(generation);
        let mut input = balanced_input();
        input.tags = Some(vec!["Trip".to_string()]);
        input.payee = Some("Gadis".to_string());
        let a = create_transaction_inner(&conn, input).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        let before = fetch_transaction_inner(&conn, &a).unwrap().unwrap();

        // Single delete: splits, tags and payee link come back.
        let ((), entry) = undo::record(
            &conn,
            &stack,
            false,
            |_| Some("Transaction deleted".into()),
            || delete_transaction_inner(&conn, &a, false),
        )
        .unwrap();
        let entry = entry.unwrap();
        assert!(fetch_transaction_inner(&conn, &a).unwrap().is_none());
        assert_eq!(
            undo::undo_inner(&conn, &stack, Some(entry.id), None).unwrap(),
            entry
        );
        let restored = fetch_transaction_inner(&conn, &a).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&restored).unwrap(),
            serde_json::to_value(&before).unwrap()
        );

        // Bulk move, labelled with what changed.
        let label = bulk_undo_label(&BulkAction::MoveSplits {
            from_account_guid: String::new(),
            to_account_guid: String::new(),
        });
        let (result, entry) = undo::record(
            &conn,
            &stack,
            true,
            |r: &BulkEditResult| (r.changed > 0).then(|| label(r.changed)),
            || {
                bulk_edit_transactions_inner(
                    &conn,
                    BulkEditInput {
                        target: guids_target(&[&a, &b]),
                        action: BulkAction::MoveSplits {
                            from_account_guid: "groceries".into(),
                            to_account_guid: "dining".into(),
                        },
                    },
                )
            },
        )
        .unwrap();
        assert_eq!(result.changed, 2);
        let entry = entry.unwrap();
        assert_eq!(entry.label, "2 transactions moved to another account");
        // An edit since touches one of the moved splits: the bulk undo is refused
        // whole, and nothing is overwritten.
        let mut edit = balanced_input();
        let stored = stored_splits(&conn, &b).unwrap();
        let guid_on = |account: &str| {
            stored
                .iter()
                .find(|s| s.account_guid == account)
                .map(|s| s.guid.clone())
        };
        edit.splits[0].guid = guid_on("checking");
        edit.splits[1].guid = guid_on("dining");
        update_transaction_inner(&conn, &b, edit).unwrap();
        assert!(undo::undo_inner(&conn, &stack, None, None).is_err());
        assert_eq!(split_accounts(&conn, &a), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &b), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_delete_skips_locked_transactions() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b, &a]),
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(
            result,
            BulkEditResult {
                changed: 1,
                skipped_locked: 1,
                undo: None,
            }
        );
        assert!(fetch_transaction_inner(&conn, &a).unwrap().is_none());
        assert!(fetch_transaction_inner(&conn, &b).unwrap().is_some());
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM splits WHERE tx_guid = ?1",
                params![a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0);
    }

    #[test]
    fn bulk_move_repoints_only_open_splits_in_the_source_account() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        // Locked on the *other* side: the groceries split still moves.
        lock_tx(&conn, &b, "checking");
        let c = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &c, "groceries");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b, &c, "t1"]),
                action: BulkAction::MoveSplits {
                    from_account_guid: "groceries".into(),
                    to_account_guid: "dining".into(),
                },
            },
        )
        .unwrap();
        // t1 has no groceries split, so it is neither changed nor skipped.
        assert_eq!(
            result,
            BulkEditResult {
                changed: 2,
                skipped_locked: 1,
                undo: None,
            }
        );
        assert_eq!(split_accounts(&conn, &a), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &b), ["checking", "dining"]);
        assert_eq!(split_accounts(&conn, &c), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_move_rejects_bad_targets() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        for to in ["groceries", "placeholder", "root", "travel-usd", "missing"] {
            let err = bulk_edit_transactions_inner(
                &conn,
                BulkEditInput {
                    target: guids_target(&[&a]),
                    action: BulkAction::MoveSplits {
                        from_account_guid: "groceries".into(),
                        to_account_guid: to.into(),
                    },
                },
            )
            .unwrap_err();
            let expected_kind = if to == "missing" {
                "notFound"
            } else {
                "validation"
            };
            assert_eq!(err.kind(), expected_kind, "{to}: {err}");
        }
        assert_eq!(split_accounts(&conn, &a), ["checking", "groceries"]);
    }

    #[test]
    fn bulk_set_description_renames_locked_transactions_too() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &a, "checking");
        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, "t1"]),
                action: BulkAction::SetDescription {
                    description: "  Supermarket ".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(result.changed, 2);
        let detail = fetch_transaction_inner(&conn, &a).unwrap().unwrap();
        assert_eq!(
            detail.transaction.description.as_deref(),
            Some("Supermarket")
        );

        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::SetDescription {
                    description: "   ".into(),
                },
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    #[test]
    fn bulk_matching_target_uses_list_filters_and_expected_count() {
        let conn = setup_bulk();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('future', '2099-01-01')",
            [],
        )
        .unwrap();
        let filters = || {
            Some(Filters {
                search: None,
                date_from: Some("2024-01-01".into()),
                date_to: Some("2024-01-31".into()),
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            })
        };
        // Stale count: refuse instead of touching a different set of rows.
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: filters(),
                    expected_count: 2,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");

        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: filters(),
                    expected_count: 1,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(result.changed, 1);
        assert!(fetch_transaction_inner(&conn, "t1").unwrap().is_none());
        assert!(fetch_transaction_inner(&conn, "t2").unwrap().is_some());

        // No filters still respects the visibility window: `future` is not
        // part of "all matching".
        let result = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: BulkTarget::Matching {
                    filters: None,
                    expected_count: 1,
                },
                action: BulkAction::Delete,
            },
        )
        .unwrap();
        assert_eq!(result.changed, 1);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn bulk_edit_requires_a_selection() {
        let conn = setup_bulk();
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[]),
                action: BulkAction::Delete,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    fn tag_names(conn: &Connection, guid: &str) -> Vec<String> {
        fetch_transaction_inner(conn, guid)
            .unwrap()
            .unwrap()
            .transaction
            .tags
            .into_iter()
            .map(|t| t.name)
            .collect()
    }

    fn tagged_input(tags: &[&str]) -> TxInput {
        TxInput {
            tags: Some(tags.iter().map(|t| t.to_string()).collect()),
            ..balanced_input()
        }
    }

    #[test]
    fn create_and_update_carry_tags() {
        let conn = setup_bulk();
        let guid = create_transaction_inner(&conn, tagged_input(&["Trip", "work"])).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip", "work"]);

        // `None` leaves tags alone; `Some` replaces them.
        update_transaction_inner(&conn, &guid, balanced_input()).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip", "work"]);
        update_transaction_inner(&conn, &guid, tagged_input(&["trip"])).unwrap();
        assert_eq!(tag_names(&conn, &guid), vec!["Trip"]);

        // A bad tag fails the whole save.
        let err = create_transaction_inner(&conn, tagged_input(&["a,b"])).unwrap_err();
        assert_eq!(err.kind(), "validation");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 3, "two seeded rows plus the one created above");
    }

    #[test]
    fn update_without_notes_keeps_them() {
        let conn = setup_two_accounts();
        let guid = create_transaction_inner(&conn, balanced_input()).unwrap();
        let notes = |conn: &Connection| -> Option<String> {
            conn.query_row(
                "SELECT notes FROM transactions WHERE guid = ?1",
                params![guid],
                |r| r.get(0),
            )
            .unwrap()
        };

        // `None` leaves notes alone; a blank string clears them.
        let without = TxInput {
            notes: None,
            ..balanced_input()
        };
        update_transaction_inner(&conn, &guid, without).unwrap();
        assert_eq!(notes(&conn).as_deref(), Some("test"));
        let blank = TxInput {
            notes: Some(String::new()),
            ..balanced_input()
        };
        update_transaction_inner(&conn, &guid, blank).unwrap();
        assert_eq!(notes(&conn), None);
    }

    #[test]
    fn list_filters_by_tag_and_searches_tag_names() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, tagged_input(&["Summer trip"])).unwrap();
        create_transaction_inner(&conn, tagged_input(&["work"])).unwrap();
        let trip = tags::ensure_tag(&conn, "Summer trip").unwrap();

        let by_tag = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: None,
                date_from: None,
                date_to: None,
                tag_guid: Some(trip),
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(by_tag.total, 1);
        assert_eq!(by_tag.transactions[0].guid, a);
        assert_eq!(by_tag.transactions[0].tags[0].name, "Summer trip");

        let by_search = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("summer".into()),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(by_search.total, 1);
    }

    #[test]
    fn bulk_tags_apply_to_locked_transactions_too() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, tagged_input(&["work"])).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let added = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::AddTag {
                    name: " Deductible ".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(
            added,
            BulkEditResult {
                changed: 2,
                skipped_locked: 0,
                undo: None,
            }
        );
        assert_eq!(tag_names(&conn, &a), vec!["Deductible", "work"]);
        assert_eq!(tag_names(&conn, &b), vec!["Deductible"]);

        let work = tags::ensure_tag(&conn, "work").unwrap();
        let removed = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::RemoveTag { tag_guid: work },
            },
        )
        .unwrap();
        assert_eq!(removed.changed, 1, "only `a` carried it");
        assert_eq!(tag_names(&conn, &a), vec!["Deductible"]);
    }

    #[test]
    fn bulk_add_tag_respects_the_per_transaction_cap() {
        let conn = setup_bulk();
        let full: Vec<String> = (0..tags::MAX_TAGS_PER_TX)
            .map(|i| format!("t{i}"))
            .collect();
        let a = create_transaction_inner(
            &conn,
            TxInput {
                tags: Some(full),
                ..balanced_input()
            },
        )
        .unwrap();
        let err = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::AddTag {
                    name: "one more".into(),
                },
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), "validation");
        // Re-adding a tag it already has is fine.
        let again = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a]),
                action: BulkAction::AddTag { name: "t0".into() },
            },
        )
        .unwrap();
        assert_eq!(again.changed, 0);
    }

    fn payee_of(conn: &Connection, guid: &str) -> Option<String> {
        fetch_transaction_inner(conn, guid)
            .unwrap()
            .unwrap()
            .transaction
            .payee
            .map(|p| p.name)
    }

    fn payee_input(payee: &str) -> TxInput {
        TxInput {
            payee: Some(payee.to_string()),
            ..balanced_input()
        }
    }

    #[test]
    fn create_and_update_carry_the_payee() {
        let conn = setup_bulk();
        let guid = create_transaction_inner(&conn, payee_input(" Mercadona ")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));

        // `None` leaves the payee alone, a name replaces it, blank clears it.
        update_transaction_inner(&conn, &guid, balanced_input()).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));
        update_transaction_inner(&conn, &guid, payee_input("mercadona")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Mercadona"));
        update_transaction_inner(&conn, &guid, payee_input("Gadis")).unwrap();
        assert_eq!(payee_of(&conn, &guid).as_deref(), Some("Gadis"));
        update_transaction_inner(&conn, &guid, payee_input("  ")).unwrap();
        assert_eq!(payee_of(&conn, &guid), None);

        let err = create_transaction_inner(&conn, payee_input(&"x".repeat(101))).unwrap_err();
        assert_eq!(err.kind(), "validation");
    }

    #[test]
    fn list_filters_by_account_and_category_take_in_sub_accounts() {
        let conn = setup_bulk();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('food', 'Food', 'EXPENSE', 'root', 1, 'c-eur'),
                    ('snacks', 'Snacks', 'EXPENSE', 'food', 0, 'c-eur');",
        )
        .unwrap();
        let spend = |category: &str| TxInput {
            splits: vec![
                split("checking", Units::from_cents(-500), None),
                split(category, Units::from_cents(500), None),
            ],
            ..balanced_input()
        };
        let groceries = create_transaction_inner(&conn, spend("groceries")).unwrap();
        let snacks = create_transaction_inner(&conn, spend("snacks")).unwrap();
        create_transaction_inner(&conn, spend("dining")).unwrap();

        let listed = |account: Option<&str>, category: Option<&str>| {
            let filters = Some(Filters {
                account_guid: account.map(str::to_string),
                category_guid: category.map(str::to_string),
                ..Filters::default()
            });
            let mut guids: Vec<String> =
                fetch_transactions_inner(&conn, 1, 50, filters, None, None)
                    .unwrap()
                    .transactions
                    .into_iter()
                    .map(|t| t.guid)
                    .collect();
            guids.sort();
            guids
        };
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };

        // A parent category lists its children's transactions.
        assert_eq!(listed(None, Some("food")), vec![snacks.clone()]);
        // Split amounts stay signed as stored: the paying account is negative,
        // which the list's "from → to" label relies on.
        let food = Some(Filters {
            category_guid: Some("food".to_string()),
            ..Filters::default()
        });
        let row = fetch_transactions_inner(&conn, 1, 50, food, None, None)
            .unwrap()
            .transactions
            .remove(0);
        let amount_in = |account: &str| {
            row.splits
                .iter()
                .find(|s| s.account_guid == account)
                .unwrap()
                .amount
        };
        assert_eq!(amount_in("checking"), Units::from_cents(-500));
        assert_eq!(amount_in("snacks"), Units::from_cents(500));
        // Sorting by amount runs its own query around the same conditions.
        let by_amount = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                category_guid: Some("food".to_string()),
                ..Filters::default()
            }),
            Some(TxSortKey::Amount),
            None,
        )
        .unwrap();
        assert_eq!(by_amount.total, 1);
        assert_eq!(by_amount.transactions[0].guid, snacks);
        // Both filters must hold at once.
        assert_eq!(
            listed(Some("checking"), Some("groceries")),
            vec![groceries.clone()]
        );
        // Every account hangs off the root, so it lists everything.
        let everything = listed(None, None);
        assert_eq!(listed(Some("root"), None), everything);
        assert!(listed(Some("placeholder"), None).is_empty());
        // Empty strings mean "any", like the other guid filters.
        assert_eq!(listed(Some(""), Some("")), everything);

        // The heatmap and bulk "all matching" share the same WHERE builder.
        let heat = fetch_transaction_heatmap_inner(
            &conn,
            Some(Filters {
                category_guid: Some("food".to_string()),
                ..Filters::default()
            }),
        )
        .unwrap();
        assert_eq!(heat.iter().map(|p| p.count).sum::<i64>(), 1);
        let matched = resolve_bulk_guids(
            &conn,
            &BulkTarget::Matching {
                filters: Some(Filters {
                    category_guid: Some("food".to_string()),
                    ..Filters::default()
                }),
                expected_count: 1,
            },
        )
        .unwrap();
        assert_eq!(sorted(matched), vec![snacks]);
    }

    #[test]
    fn list_filters_by_payee_and_searches_payee_names() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, payee_input("Corte Inglés")).unwrap();
        create_transaction_inner(&conn, payee_input("Renfe")).unwrap();
        let corte = payees::ensure_payee(&conn, "Corte Inglés").unwrap();

        let filters = |search: Option<&str>, payee_guid: Option<String>| {
            Some(Filters {
                search: search.map(str::to_string),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid,
                account_guid: None,
                category_guid: None,
            })
        };
        let by_payee =
            fetch_transactions_inner(&conn, 1, 50, filters(None, Some(corte)), None, None).unwrap();
        assert_eq!(by_payee.total, 1);
        assert_eq!(by_payee.transactions[0].guid, a);
        assert_eq!(
            by_payee.transactions[0]
                .payee
                .as_ref()
                .map(|p| p.name.as_str()),
            Some("Corte Inglés")
        );

        let by_search =
            fetch_transactions_inner(&conn, 1, 50, filters(Some("ingl"), None), None, None)
                .unwrap();
        assert_eq!(by_search.total, 1);
    }

    #[test]
    fn bulk_set_payee_applies_to_locked_transactions_and_clears() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, payee_input("Kraken")).unwrap();
        let b = create_transaction_inner(&conn, balanced_input()).unwrap();
        lock_tx(&conn, &b, "checking");

        let set = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::SetPayee {
                    name: "kraken".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(set.changed, 1, "`a` already had Kraken");
        assert_eq!(payee_of(&conn, &b).as_deref(), Some("Kraken"));

        let cleared = bulk_edit_transactions_inner(
            &conn,
            BulkEditInput {
                target: guids_target(&[&a, &b]),
                action: BulkAction::SetPayee { name: " ".into() },
            },
        )
        .unwrap();
        assert_eq!(cleared.changed, 2);
        assert_eq!(payee_of(&conn, &a), None);
    }

    mod exact_balances {
        use super::*;
        use crate::accounts::fetch_accounts_inner;
        use crate::units::{Units, VALUE_UNITS};
        use proptest::prelude::*;

        const ACCOUNTS: [(&str, &str); 6] = [
            ("bank", "BANK"),
            ("cash", "CASH"),
            ("card", "CREDIT"),
            ("food", "EXPENSE"),
            ("salary", "INCOME"),
            ("opening", "EQUITY"),
        ];

        fn book() -> Connection {
            let conn = Connection::open_in_memory().unwrap();
            init_db(&conn).unwrap();
            conn.execute(
                "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-eur', 'EUR', 'CURRENCY')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
                 VALUES ('root', 'Root', 'ROOT', NULL, 0, 'c-eur')",
                [],
            )
            .unwrap();
            for (guid, kind) in ACCOUNTS {
                conn.execute(
                    "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
                     VALUES (?1, ?1, ?2, 'root', 0, 'c-eur')",
                    params![guid, kind],
                )
                .unwrap();
            }
            conn
        }

        /// Up to 10M per leg with any of the 4 allowed decimals, plus the
        /// balancing leg, as the editor sends them (exact `Units`).
        fn balanced_splits() -> impl Strategy<Value = Vec<SplitInput>> {
            prop::collection::vec(
                (0..ACCOUNTS.len(), -100_000_000_000i64..=100_000_000_000),
                1..8,
            )
            .prop_flat_map(|legs| (Just(legs), 0..ACCOUNTS.len()))
            .prop_map(|(legs, last_account)| {
                let rest: i64 = legs.iter().map(|(_, units)| units).sum();
                legs.into_iter()
                    .chain(std::iter::once((last_account, -rest)))
                    .map(|(account, units)| SplitInput {
                        guid: None,
                        account_guid: ACCOUNTS[account].0.to_string(),
                        amount: Units::new(units),
                        quantity: None,
                        memo: None,
                    })
                    .collect()
            })
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(64))]

            /// Any balanced set of manual splits is accepted and sums to
            /// exactly zero, on disk and in the account balances.
            #[test]
            fn balanced_manual_splits_sum_to_exactly_zero(
                txs in prop::collection::vec(balanced_splits(), 1..5)
            ) {
                let conn = book();
                for splits in txs {
                    let guid = create_transaction_inner(
                        &conn,
                        TxInput {
                            post_date: "2024-03-01".to_string(),
                            description: None,
                            num: None,
                            notes: None,
                            splits,
                            unreconcile: false,
                            tags: None,
                            payee: None,
                        },
                    )
                    .expect("balanced splits are accepted");
                    let total: Units = conn
                        .query_row(
                            &format!("SELECT SUM({VALUE_UNITS}) FROM splits s WHERE s.tx_guid = ?1"),
                            params![guid],
                            |r| r.get(0),
                        )
                        .unwrap();
                    prop_assert_eq!(total, Units::ZERO);
                }
                let accounts = fetch_accounts_inner(&conn).unwrap();
                prop_assert_eq!(accounts.balance_check, Units::ZERO);
                let leaves: Units = accounts.trees.iter().map(|n| {
                    if utils::is_credit_normal(&n.account_type) { -n.balance } else { n.balance }
                }).sum();
                prop_assert_eq!(leaves, Units::ZERO);
            }
        }
    }
}
