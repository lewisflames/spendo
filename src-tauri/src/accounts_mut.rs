use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use tauri::State;

use crate::db::{run_blocking, with_tx_err, AppError, AppState};
use crate::reconcile;
use crate::utils::{self, opt_text};

/// Creatable account types (mirrors `TYPE_TO_CATEGORY` keys minus the
/// internal ROOT, kept in sync with `$lib/features/accounts/account-types`).
pub const ACCOUNT_TYPES: [&str; 15] = [
    "ASSET",
    "BANK",
    "CASH",
    "STOCK",
    "MUTUAL",
    "FUND",
    "CURRENCY",
    "RECEIVABLE",
    "LIABILITY",
    "CREDIT",
    "PAYABLE",
    "INCOME",
    "EXPENSE",
    "EQUITY",
    "TRADING",
];

/// Shared create/update payload. `parent_guid = None` means top-level (stored
/// as the internal ROOT's guid).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub name: String,
    pub account_type: String,
    #[serde(default)]
    pub parent_guid: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub commodity_guid: Option<String>,
    pub placeholder: bool,
}

fn root_guid(conn: &Connection) -> Result<String, AppError> {
    conn.query_row(
        "SELECT guid FROM accounts WHERE account_type = 'ROOT' LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| {
        AppError::NotFound(
            "This book is missing its main account. Starting fresh is easiest".to_string(),
        )
    })
}

/// Trimmed name plus all scalar field constraints (required, lengths and
/// allowed account type).
fn validate_scalar_fields(input: &AccountInput) -> Result<&str, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation("Give this account a name".to_string()));
    }
    if name.len() > 200 {
        return Err(AppError::Validation(
            "Keep the account name under 200 characters".to_string(),
        ));
    }
    if !ACCOUNT_TYPES.contains(&input.account_type.as_str()) {
        return Err(AppError::Validation(format!(
            "That account type doesn't look right: {}",
            input.account_type
        )));
    }
    // A postable account without a currency would be dropped from ledger/split
    // queries (INNER JOIN commodities) while still counting in balances —
    // require one. Placeholders are never posted to, so they may stay bare.
    if !input.placeholder && input.commodity_guid.is_none() {
        return Err(AppError::Validation(
            "Pick a currency for this account".to_string(),
        ));
    }
    if let Some(ref code) = input.code {
        if code.len() > 100 {
            return Err(AppError::Validation(
                "Keep the code under 100 characters".to_string(),
            ));
        }
    }
    if let Some(ref d) = input.description {
        if d.len() > 500 {
            return Err(AppError::Validation(
                "Keep the description under 500 characters".to_string(),
            ));
        }
    }
    Ok(name)
}

fn validate_commodity_exists(
    conn: &Connection,
    commodity_guid: Option<&str>,
) -> Result<(), AppError> {
    if let Some(cg) = commodity_guid {
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM commodities WHERE guid = ?1",
                params![cg],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Err(AppError::Validation(
                "That currency isn't in this book".to_string(),
            ));
        }
    }
    Ok(())
}

/// Resolve the stored parent guid (`None` = top-level under ROOT) and reject
/// self/descendant parents with a cycle-guarded ancestor walk.
fn resolve_parent(
    conn: &Connection,
    parent_guid: Option<String>,
    self_guid: Option<&str>,
) -> Result<String, AppError> {
    match parent_guid {
        None => root_guid(conn),
        Some(p) => {
            if Some(p.as_str()) == self_guid {
                return Err(AppError::Validation(
                    "An account can't be its own parent".to_string(),
                ));
            }
            let parent_type: Option<String> = conn
                .query_row(
                    "SELECT account_type FROM accounts WHERE guid = ?1",
                    params![p],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(pt) = parent_type else {
                return Err(AppError::NotFound(
                    "Parent account not found. It may have been removed".to_string(),
                ));
            };
            if pt == "ROOT" {
                root_guid(conn)
            } else {
                // Cycle guard: walk the ancestor chain in one UNION CTE; it must never reach self.
                if let Some(self_g) = self_guid {
                    let mut stmt = conn.prepare_cached(
                        "WITH RECURSIVE anc(guid) AS (
                             SELECT parent_guid FROM accounts
                             WHERE guid = ?1 AND parent_guid IS NOT NULL
                             UNION
                             SELECT a.parent_guid FROM accounts a
                             JOIN anc ON a.guid = anc.guid
                             WHERE a.parent_guid IS NOT NULL
                         )
                         SELECT 1 FROM anc WHERE guid = ?2 LIMIT 1",
                    )?;
                    let reaches_self = stmt
                        .query_row(params![p, self_g], |_| Ok(()))
                        .optional()?
                        .is_some();
                    if reaches_self {
                        return Err(AppError::Validation(
                            "You can't tuck an account under one of its own children".to_string(),
                        ));
                    }
                }
                Ok(p)
            }
        }
    }
}

/// Sibling-name uniqueness: same parent, different row.
fn validate_sibling_name_unique(
    conn: &Connection,
    parent: &str,
    name: &str,
    self_guid: Option<&str>,
) -> Result<(), AppError> {
    let clash: bool = conn
        .query_row(
            "SELECT 1 FROM accounts
             WHERE parent_guid = ?1 AND name = ?2 AND (?3 IS NULL OR guid != ?3)
             LIMIT 1",
            params![parent, name, self_guid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if clash {
        return Err(AppError::Validation(
            "There's already an account with that name here. Try another".to_string(),
        ));
    }
    Ok(())
}

fn validate_account_input(
    conn: &Connection,
    input: &AccountInput,
    self_guid: Option<&str>,
) -> Result<String, AppError> {
    let name = validate_scalar_fields(input)?;
    validate_commodity_exists(conn, input.commodity_guid.as_deref())?;
    let parent = resolve_parent(conn, opt_text(&input.parent_guid), self_guid)?;
    validate_sibling_name_unique(conn, &parent, name, self_guid)?;
    Ok(parent)
}

fn create_account_inner(conn: &Connection, input: AccountInput) -> Result<String, AppError> {
    let parent = validate_account_input(conn, &input, None)?;
    let guid = uuid::Uuid::new_v4().to_string();

    with_tx_err(conn, || {
        conn.execute(
            "INSERT INTO accounts
              (guid, name, account_type, parent_guid, code, description,
               placeholder, commodity_guid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                guid,
                input.name.trim(),
                input.account_type,
                parent,
                opt_text(&input.code),
                opt_text(&input.description),
                input.placeholder as i64,
                opt_text(&input.commodity_guid),
            ],
        )?;
        Ok(guid.clone())
    })
}

/// Minimal subset of `schedules::StoredTemplate` for exact `accountGuid`
/// matching when guarding account deletion.
#[derive(Deserialize)]
struct ScheduleTemplateAccounts {
    #[serde(default)]
    splits: Vec<ScheduleSplitAccount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleSplitAccount {
    #[serde(default)]
    account_guid: String,
}

fn account_has_rows(conn: &Connection, sql: &str, guid: &str) -> Result<bool, AppError> {
    let mut stmt = conn.prepare_cached(sql)?;
    Ok(stmt.query_row(params![guid], |row| row.get(0))?)
}

fn account_types_split_compatible(from: &str, to: &str) -> bool {
    utils::category_for_type(from) == utils::category_for_type(to)
        && utils::INVESTMENT_TYPES.contains(&from) == utils::INVESTMENT_TYPES.contains(&to)
}

fn update_account_inner(
    conn: &Connection,
    guid: &str,
    input: AccountInput,
) -> Result<(), AppError> {
    let existing: Option<(String, bool, Option<String>)> = conn
        .query_row(
            "SELECT account_type, COALESCE(placeholder, 0), commodity_guid
             FROM accounts WHERE guid = ?1",
            params![guid],
            |row| Ok((row.get(0)?, row.get::<_, i64>(1)? != 0, row.get(2)?)),
        )
        .optional()?;
    let Some((existing_type, existing_placeholder, existing_commodity)) = existing else {
        return Err(AppError::NotFound(
            "Account not found. It may have been removed".to_string(),
        ));
    };
    if existing_type == "ROOT" {
        return Err(AppError::Validation(
            "The root account is special. It can't be edited".to_string(),
        ));
    }
    if input.account_type == "ROOT" {
        return Err(AppError::Validation(
            "An account can't become the root account".to_string(),
        ));
    }
    let parent = validate_account_input(conn, &input, Some(guid))?;
    let new_commodity = opt_text(&input.commodity_guid);

    let flipping_to_placeholder = input.placeholder && !existing_placeholder;
    let commodity_changed = new_commodity != existing_commodity;
    let type_changed = input.account_type != existing_type;

    if flipping_to_placeholder || commodity_changed || type_changed {
        let has_splits = account_has_rows(
            conn,
            "SELECT EXISTS (SELECT 1 FROM splits WHERE account_guid = ?1)",
            guid,
        )?;
        if flipping_to_placeholder && has_splits {
            return Err(AppError::Validation(
                "This account already has transactions, so it can't be marked as a placeholder"
                    .to_string(),
            ));
        }
        if commodity_changed && has_splits {
            return Err(AppError::Validation(
                "This account already has transactions, so its currency or commodity can't be changed"
                    .to_string(),
            ));
        }
        if type_changed
            && has_splits
            && !account_types_split_compatible(&existing_type, &input.account_type)
        {
            return Err(AppError::Validation(
                "This account already has transactions, so its type can't change across incompatible categories"
                    .to_string(),
            ));
        }
        if (flipping_to_placeholder || (type_changed && input.account_type != "INCOME"))
            && account_has_rows(
                conn,
                "SELECT EXISTS (SELECT 1 FROM dividend_links WHERE account_guid = ?1)",
                guid,
            )?
        {
            return Err(AppError::Validation(
                "This account is linked to a holding for dividends, so it must stay a postable income account"
                    .to_string(),
            ));
        }
        if type_changed
            && account_has_rows(
                conn,
                "SELECT EXISTS (SELECT 1 FROM tax_roles WHERE account_guid = ?1)",
                guid,
            )?
        {
            return Err(AppError::Validation(
                "This account has a tax role, so its type can't be changed. Clear the tax role first"
                    .to_string(),
            ));
        }
        if (flipping_to_placeholder
            || (type_changed && !reconcile::is_reconcilable_type(&input.account_type)))
            && (account_has_rows(
                conn,
                "SELECT EXISTS (SELECT 1 FROM reconcile_batches WHERE account_guid = ?1)",
                guid,
            )? || account_has_rows(
                conn,
                "SELECT EXISTS (SELECT 1 FROM reconcile_statement_files WHERE account_guid = ?1)",
                guid,
            )?)
        {
            return Err(AppError::Validation(
                "This account has reconciled statements, so it must stay a postable cash-like or liability account"
                    .to_string(),
            ));
        }
        if type_changed
            && input.account_type != "EXPENSE"
            && account_has_rows(
                conn,
                "SELECT EXISTS (SELECT 1 FROM budgets WHERE account_guid = ?1)",
                guid,
            )?
        {
            return Err(AppError::Validation(
                "This account has budgets attached, so it must stay an expense account".to_string(),
            ));
        }
    }

    with_tx_err(conn, || {
        conn.execute(
            "UPDATE accounts SET name = ?1, account_type = ?2, parent_guid = ?3,
                    code = ?4, description = ?5, placeholder = ?6,
                    commodity_guid = ?7
             WHERE guid = ?8",
            params![
                input.name.trim(),
                input.account_type,
                parent,
                opt_text(&input.code),
                opt_text(&input.description),
                input.placeholder as i64,
                new_commodity,
                guid,
            ],
        )?;
        Ok(())
    })
}

fn delete_account_inner(conn: &Connection, guid: &str) -> Result<(), AppError> {
    let account_type: Option<String> = conn
        .query_row(
            "SELECT account_type FROM accounts WHERE guid = ?1",
            params![guid],
            |row| row.get(0),
        )
        .optional()?;
    let Some(account_type) = account_type else {
        return Err(AppError::NotFound(
            "Account not found. It may have been removed".to_string(),
        ));
    };
    if account_type == "ROOT" {
        return Err(AppError::Validation(
            "The root account holds everything together. It can't be deleted".to_string(),
        ));
    }
    let children: i64 = conn.query_row(
        "SELECT COUNT(*) FROM accounts WHERE parent_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if children > 0 {
        return Err(AppError::Validation(format!(
            "This one still has {children} sub-account{}. Move or delete those first.",
            if children == 1 { "" } else { "s" }
        )));
    }
    let splits: i64 = conn.query_row(
        "SELECT COUNT(*) FROM splits WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if splits > 0 {
        return Err(AppError::Validation(format!(
            "This one’s still used by {splits} split{}. Delete or move those transactions first.",
            if splits == 1 { "" } else { "s" }
        )));
    }
    let budgets: i64 = conn.query_row(
        "SELECT COUNT(*) FROM budgets WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if budgets > 0 {
        return Err(AppError::Validation(
            "This one still has budgets attached. Remove those budgets first.".to_string(),
        ));
    }
    // Import rules are book config; the FK cascade would drop them silently,
    // so guard like budgets.
    let rules: i64 = conn.query_row(
        "SELECT COUNT(*) FROM import_rules WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if rules > 0 {
        return Err(AppError::Validation(
            "This one still has import rules pointing at it. Remove those rules first.".to_string(),
        ));
    }
    // Dividend links are book config too; same guard as import rules.
    let links: i64 = conn.query_row(
        "SELECT COUNT(*) FROM dividend_links WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if links > 0 {
        return Err(AppError::Validation(
            "This one is linked to a holding for dividends. Unlink it on that holding first."
                .to_string(),
        ));
    }
    // Tax roles are book config too.
    let roles: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tax_roles WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if roles > 0 {
        return Err(AppError::Validation(
            "This one has a tax role. Clear it on the Tax summary page first.".to_string(),
        ));
    }
    // Statement files are user documents; the FK cascade would drop them
    // silently (including files waiting after Undo last statement).
    let statement_files: i64 = conn.query_row(
        "SELECT COUNT(*) FROM reconcile_statement_files WHERE account_guid = ?1",
        params![guid],
        |row| row.get(0),
    )?;
    if statement_files > 0 {
        return Err(AppError::Validation(
            "This one still has reconciliation statement files attached. Delete those files first."
                .to_string(),
        ));
    }
    // Schedule templates embed account GUIDs in JSON (no FK), so deleting would
    // leave them failing at posting time. Parse the JSON structurally so a
    // short GUID never false-positives on a longer GUID or description text.
    let mut sched_stmt = conn.prepare_cached("SELECT template_json FROM recurring_schedules")?;
    let templates = sched_stmt.query_map([], |row| row.get::<_, String>(0))?;
    for row in templates {
        let json = row?;
        match serde_json::from_str::<ScheduleTemplateAccounts>(&json) {
            Ok(parsed) if parsed.splits.iter().any(|s| s.account_guid == guid) => {
                return Err(AppError::Validation(
                    "This one is still used by schedules. Update those schedules first."
                        .to_string(),
                ));
            }
            Ok(_) => {}
            Err(e) => {
                log::warn!(
                    "skipping unreadable schedule template_json while checking account delete: {e}"
                );
            }
        }
    }

    with_tx_err(conn, || {
        conn.execute("DELETE FROM accounts WHERE guid = ?1", params![guid])?;
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub async fn create_account(
    state: State<'_, AppState>,
    input: AccountInput,
) -> Result<String, AppError> {
    run_blocking(state.db.clone(), move |conn| {
        create_account_inner(conn, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn update_account(
    state: State<'_, AppState>,
    guid: String,
    input: AccountInput,
) -> Result<(), AppError> {
    run_blocking(state.db.clone(), move |conn| {
        update_account_inner(conn, &guid, input)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_account(state: State<'_, AppState>, guid: String) -> Result<(), AppError> {
    run_blocking(state.db.clone(), move |conn| {
        delete_account_inner(conn, &guid)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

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
                    ('assets', 'Assets', 'ASSET', 'root', 1, 'c-eur'),
                    ('checking', 'Checking', 'BANK', 'assets', 0, 'c-eur')",
            [],
        )
        .unwrap();
        conn
    }

    fn input(name: &str, parent: Option<&str>) -> AccountInput {
        AccountInput {
            name: name.to_string(),
            account_type: "EXPENSE".to_string(),
            parent_guid: parent.map(str::to_string),
            code: None,
            description: None,
            commodity_guid: Some("c-eur".to_string()),
            placeholder: false,
        }
    }

    #[test]
    fn create_requires_currency_for_postable_accounts() {
        let conn = setup();
        let mut no_currency = input("Food", None);
        no_currency.commodity_guid = None;
        let err = create_account_inner(&conn, no_currency).unwrap_err();
        assert!(err.to_string().contains("currency"), "unexpected: {err}");

        // Placeholders are never posted to, so they may stay currency-less.
        let mut placeholder = input("Reserved", None);
        placeholder.commodity_guid = None;
        placeholder.placeholder = true;
        assert!(create_account_inner(&conn, placeholder).is_ok());
    }

    #[test]
    fn delete_blocks_accounts_linked_for_dividends() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES ('c-aapl', 'AAPL', 'NASDAQ');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('div', 'Dividends', 'INCOME', 'root', 0, 'c-eur');
             INSERT INTO dividend_links (account_guid, commodity_guid) VALUES ('div', 'c-aapl');",
        )
        .unwrap();
        let err = delete_account_inner(&conn, "div").unwrap_err();
        assert!(err.to_string().contains("dividends"));
        conn.execute("DELETE FROM dividend_links", []).unwrap();
        delete_account_inner(&conn, "div").unwrap();
    }

    #[test]
    fn delete_blocks_accounts_referenced_by_schedules() {
        let conn = setup();
        let guid = create_account_inner(&conn, input("Food", Some("assets"))).unwrap();
        conn.execute(
            "INSERT INTO recurring_schedules
               (guid, name, frequency, start_date, template_json, created_at)
             VALUES ('s1', 'Rent', 'monthly', '2024-01-01', ?1, '2024-01-01T00:00:00Z')",
            params![format!(
                r#"{{"splits":[{{"accountGuid":"{guid}","amount":-100.0}}]}}"#
            )],
        )
        .unwrap();

        let err = delete_account_inner(&conn, &guid).unwrap_err();
        assert!(err.to_string().contains("schedules"), "unexpected: {err}");
    }

    #[test]
    fn create_validates_and_update_round_trips() {
        let conn = setup();
        assert!(create_account_inner(&conn, input("", None)).is_err());
        let mut bad = input("Food", None);
        bad.account_type = "NOPE".to_string();
        assert!(create_account_inner(&conn, bad).is_err());
        // Sibling-name clash.
        let g1 = create_account_inner(&conn, input("Food", Some("assets"))).expect("create runs");
        assert!(create_account_inner(&conn, input("Food", Some("assets"))).is_err());
        // Same name under a different parent is fine.
        create_account_inner(&conn, input("Food", None)).expect("create runs");
        // Update round-trips.
        let upd = input("Food", Some("assets"));
        update_account_inner(&conn, &g1, upd).expect("update runs");
        let name: String = conn
            .query_row(
                "SELECT name FROM accounts WHERE guid = ?1",
                params![g1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(name, "Food");
    }

    #[test]
    fn move_rejects_cycles_and_delete_guards_splits_children_budgets() {
        let conn = setup();
        let parent = create_account_inner(&conn, input("Parent", Some("assets"))).expect("create");
        let child = create_account_inner(&conn, input("Child", Some(&parent))).expect("create");
        // Self-parent and descendant-parent both blocked.
        assert!(update_account_inner(&conn, &parent, input("Parent", Some(&parent))).is_err());
        assert!(update_account_inner(&conn, &parent, input("Parent", Some(&child))).is_err());
        // Delete blocked while children exist.
        assert!(delete_account_inner(&conn, &parent).is_err());
        // Delete blocked with splits.
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t1', '2024-01-10')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s1', 't1', 'checking', 10000, 100000000)",
            [],
        )
        .unwrap();
        assert!(delete_account_inner(&conn, "checking")
            .unwrap_err()
            .to_string()
            .contains("split"));
        // Delete blocked with budgets (the FK cascade would drop them silently).
        conn.execute(
            "INSERT INTO budgets (guid, account_guid, year, amount_cents, created_at)
             VALUES ('b1', 'assets', 2024, 10000, '2024-01-01')",
            [],
        )
        .unwrap();
        // `assets` has children too; use a fresh leaf with a budget instead.
        let leaf = create_account_inner(&conn, input("Leaf", Some("assets"))).expect("create");
        conn.execute(
            "INSERT INTO budgets (guid, account_guid, year, amount_cents, created_at)
             VALUES ('b2', ?1, 2024, 5000, '2024-01-01')",
            params![leaf],
        )
        .unwrap();
        assert!(delete_account_inner(&conn, &leaf)
            .unwrap_err()
            .to_string()
            .contains("budget"));
        // Clean leaf deletes.
        delete_account_inner(&conn, &child).expect("delete runs");
    }

    #[test]
    fn update_blocks_placeholder_commodity_and_incompatible_type_when_referenced() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
               ('c-usd', 'USD', 'CURRENCY'),
               ('c-aapl', 'AAPL', 'NASDAQ');
             INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('div', 'Dividends', 'INCOME', 'root', 0, 'c-eur'),
                    ('sal', 'Salary', 'INCOME', 'root', 0, 'c-eur'),
                    ('rec', 'Bank Rec', 'BANK', 'assets', 0, 'c-eur');
             INSERT INTO transactions (guid, post_date) VALUES ('t1', '2024-01-10');
             INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s1', 't1', 'checking', 10000, 100000000);
             INSERT INTO dividend_links (account_guid, commodity_guid) VALUES ('div', 'c-aapl');
             INSERT INTO tax_roles (account_guid, role) VALUES ('sal', 'employment_income');
             INSERT INTO reconcile_batches (guid, account_guid, finished_at, through_date)
             VALUES ('b1', 'rec', '2024-01-31T00:00:00Z', '2024-01-31');",
        )
        .unwrap();

        // 1. Account with splits cannot flip to placeholder.
        let mut to_ph = input("Checking", Some("assets"));
        to_ph.account_type = "BANK".to_string();
        to_ph.placeholder = true;
        let err = update_account_inner(&conn, "checking", to_ph).unwrap_err();
        assert!(err.to_string().contains("placeholder"), "{err}");

        // 2. Account with splits cannot change commodity_guid.
        let mut diff_curr = input("Checking", Some("assets"));
        diff_curr.account_type = "BANK".to_string();
        diff_curr.commodity_guid = Some("c-usd".to_string());
        let err = update_account_inner(&conn, "checking", diff_curr).unwrap_err();
        assert!(err.to_string().contains("currency"), "{err}");

        // 3. Account with splits cannot change to an incompatible type (BANK -> EXPENSE or STOCK).
        for bad_type in ["EXPENSE", "STOCK", "CREDIT"] {
            let mut bad = input("Checking", Some("assets"));
            bad.account_type = bad_type.to_string();
            let err = update_account_inner(&conn, "checking", bad).unwrap_err();
            assert!(
                err.to_string().contains("incompatible"),
                "{bad_type}: {err}"
            );
        }

        // Compatible subtype change (BANK -> CASH) IS allowed even with splits.
        let mut ok_sub = input("Checking", Some("assets"));
        ok_sub.account_type = "CASH".to_string();
        update_account_inner(&conn, "checking", ok_sub).expect("compatible subtype change allowed");

        // 4. Account with dividend_links must stay a postable INCOME account.
        let mut div_bad = input("Dividends", None);
        div_bad.account_type = "EXPENSE".to_string();
        assert!(update_account_inner(&conn, "div", div_bad).is_err());

        // 5. Account with tax_roles cannot change type.
        let mut sal_bad = input("Salary", None);
        sal_bad.account_type = "EXPENSE".to_string();
        assert!(update_account_inner(&conn, "sal", sal_bad).is_err());

        // 6. Account with reconcile_batches cannot become non-reconcilable (e.g. EXPENSE).
        let mut rec_bad = input("Bank Rec", Some("assets"));
        rec_bad.account_type = "EXPENSE".to_string();
        assert!(update_account_inner(&conn, "rec", rec_bad).is_err());
    }

    #[test]
    fn delete_parses_schedule_json_structurally_and_guards_statement_files() {
        let conn = setup();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('acct-1', 'Short Id', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('acct-10', 'Longer Id', 'EXPENSE', 'root', 0, 'c-eur'),
                    ('stmt-acct', 'With Stmt', 'BANK', 'assets', 0, 'c-eur');
             INSERT INTO recurring_schedules
               (guid, name, frequency, start_date, template_json, created_at)
             VALUES ('s1', 'Rent', 'monthly', '2024-01-01',
                     '{\"description\":\"ref acct-1\",\"splits\":[{\"accountGuid\":\"acct-10\",\"amount\":-100.0}]}',
                     '2024-01-01T00:00:00Z');
             INSERT INTO reconcile_statement_files
               (guid, account_guid, batch_guid, filename, mime_type, byte_size, data, created_at)
             VALUES ('sf1', 'stmt-acct', NULL, 'jan.pdf', 'application/pdf', 2, X'2550', '2024-01-31T00:00:00Z');",
        )
        .unwrap();

        // Short GUID `acct-1` is a substring of `acct-10` and appears in
        // `description`, yet is NOT referenced by any split `accountGuid`.
        delete_account_inner(&conn, "acct-1").expect("short guid must not false-positive");
        // `acct-10` IS referenced by a split `accountGuid` and must be blocked.
        let err = delete_account_inner(&conn, "acct-10").unwrap_err();
        assert!(err.to_string().contains("schedules"), "{err}");

        // Account with statement files cannot be deleted until files are removed.
        let err = delete_account_inner(&conn, "stmt-acct").unwrap_err();
        assert!(err.to_string().contains("statement files"), "{err}");
        conn.execute(
            "DELETE FROM reconcile_statement_files WHERE guid = 'sf1'",
            [],
        )
        .unwrap();
        delete_account_inner(&conn, "stmt-acct").expect("deletes once files removed");
    }
}
