//! The visibility window across every "current state" command.
//!
//! One book, plus a set of probe transactions that touch every shape the
//! commands key on (tags, payees, a tax role, a budget, a deductible tag, a
//! share buy and sale with a fee, dividends through the holding and through
//! `dividend_links`, a transit leg, a cleared split). Each command runs on the
//! book without and with the probes:
//!
//! - dated tomorrow (the first day outside `VISIBLE_TX_FILTER`), the probes
//!   must change nothing;
//! - dated today (the last day inside it), they must change every command, so
//!   a command the fixture can't reach fails here instead of passing vacuously.
//!
//! Every range a command takes includes the probe date, so only the window
//! can hide them. Breaking any filter site the probes can reach fails a test
//! here; the others are already capped at today by their own bound (the
//! reconcile statement date, the account balance trend's end). A new command must join `COVERED` (and `snapshots`) or one
//! of the other lists; `every_command_is_classified` fails until it does.

use chrono::{Local, NaiveDate};
use rusqlite::{params, Connection};
use serde::Serialize;

use crate::account_detail::{self, TxQuery};
use crate::accounts::{self, BalanceSheetInput};
use crate::db::{init_db, AppError};
use crate::spending::{self, SpendingInput};
use crate::transactions::{self, Filters};
use crate::{
    attachments, backups, budgets, export, fx, home, import_rules, nav, payees, portfolio, prices,
    reconcile, reports, schedules, search, settings, statement_files, sync_conflicts, tags, tax,
    transit,
};

/// Commands whose output must ignore future-dated transactions; each has at
/// least one entry in [`snapshots`]. `fetch_home_data` is `get_summary`, and
/// the tax and realized-gains CSV exports reuse their pages' cores.
const COVERED: &[&str] = &[
    "bootstrap_session",
    "fetch_home_data",
    "fetch_net_worth_trend",
    "fetch_accounts",
    "fetch_balance_sheet",
    "fetch_nav_badges",
    "fetch_transactions",
    "fetch_transaction",
    "fetch_payee_template",
    "fetch_transaction_heatmap",
    "fetch_tags",
    "fetch_payees",
    "fetch_tax_summary",
    "fetch_reconcile_info",
    "fetch_reconcile_summaries",
    "fetch_account_detail",
    "fetch_account_overview",
    "fetch_account_transactions",
    "fetch_account_balance_trend",
    "fetch_pnl_report",
    "fetch_pnl_trend",
    "fetch_spending_report",
    "fetch_budget_vs_actual",
    "fetch_budget_detail",
    "fetch_budget_date_range",
    "fetch_transit_check",
    "fetch_portfolio_data",
    "fetch_holding_detail",
    "fetch_holding_overview",
    "fetch_holding_transactions",
    "fetch_holding_meta",
    "fetch_realized_gains",
    "search_global",
];

/// Commands that reuse a covered core, so the core's snapshot covers them.
const REUSES_COVERED: &[&str] = &["export_tax_summary_csv", "export_realized_gains_csv"];

/// Deliberately includes future-dated rows (a round trip must keep them).
const INCLUDES_FUTURE: &[&str] = &["export_transactions_csv"];

/// Writes, book and file management, settings and configuration reads: none
/// reports transaction state. `review_sync_conflict` diffs another file by
/// GUID and shows every row it has.
const NOT_CURRENT_STATE: &[&str] = &[
    "fetch_active_book",
    "book_files_exist",
    "take_pending_book_open",
    "open_book",
    "create_book_at",
    "save_book_as",
    "close_book",
    "reload_changed_book",
    "take_over_book",
    "fetch_book_holder",
    "list_sync_conflicts",
    "review_sync_conflict",
    "check_journal_ignore",
    "fetch_backups",
    "create_backup",
    "delete_backup",
    "restore_backup",
    "set_base_currency",
    "clear_app_db",
    "get_book_settings",
    "set_book_setting",
    "csv_detect",
    "csv_preview",
    "csv_commit",
    "delete_csv_preset",
    "parse_statement_csv",
    "fetch_import_rules",
    "create_import_rule",
    "update_import_rule",
    "delete_import_rule",
    "move_import_rule",
    "fetch_account_list",
    "fetch_nav_roots",
    "fetch_book_currencies",
    "create_account",
    "update_account",
    "delete_account",
    "create_transaction",
    "update_transaction",
    "delete_transaction",
    "bulk_edit_transactions",
    "undo_change",
    "rename_tag",
    "delete_tag",
    "rename_payee",
    "delete_payee",
    "fetch_tax_roles",
    "save_tax_roles",
    "fetch_attachments",
    "add_attachments",
    "delete_attachment",
    "export_attachment",
    "open_attachment",
    "mark_reconcile_splits",
    "finish_reconciliation",
    "reopen_last_reconciliation",
    "fetch_reconcile_statements",
    "add_reconcile_statement_files",
    "delete_reconcile_statement_file",
    "open_reconcile_statement_file",
    "export_accounts_csv",
    "refresh_prices",
    "fetch_symbol_overrides",
    "set_symbol_override",
    "delete_symbol_override",
    "save_manual_price",
    "delete_manual_price",
    "set_manual_prices_only",
    "set_budget_year_amount",
    "fetch_budget_years",
    "delete_budget_year",
    "create_schedule",
    "update_schedule",
    "delete_schedule",
    "set_schedule_active",
    "fetch_schedules",
    "fetch_schedule",
    "post_schedule_occurrence",
    "skip_schedule_occurrence",
    "post_due_schedules",
    "fetch_allocation_targets",
    "save_allocation_targets",
    "set_dividend_links",
    "open_logs_folder",
    "fetch_install_kind",
    "fetch_title_bar",
    "set_title_bar_style",
];

/// Snapshots a today-dated row can't move, though a future one would:
/// the budget picker's range already reaches today.
const TODAY_INSENSITIVE: &[&str] = &["fetch_budget_date_range"];

const FROM: &str = "2024-01-01";

/// The probe date and what the commands derive from it.
struct Probe {
    date: String,
    year: i32,
    today: NaiveDate,
}

impl Probe {
    /// `date('now', 'localtime', <offset>)` from SQLite itself, so the probe
    /// sits exactly on the window's edge.
    fn at(conn: &Connection, offset: &str) -> Probe {
        let date: String = conn
            .query_row("SELECT date('now', 'localtime', ?1)", [offset], |r| {
                r.get(0)
            })
            .unwrap();
        let year = date[..4].parse().unwrap();
        Probe {
            date,
            year,
            today: Local::now().date_naive(),
        }
    }
}

/// (account, value in cents, shares for an investment split).
type Leg<'a> = (&'a str, i64, Option<i64>);

fn add_tx(conn: &Connection, guid: &str, date: &str, description: &str, payee: Option<&str>) {
    conn.execute(
        "INSERT INTO transactions (guid, post_date, description, payee_guid)
         VALUES (?1, ?2, ?3, ?4)",
        params![guid, date, description, payee],
    )
    .unwrap();
}

fn add_legs(conn: &Connection, tx: &str, legs: &[Leg]) {
    for (i, (account, cents, shares)) in legs.iter().enumerate() {
        let value = cents * 100;
        let quantity = shares.map_or(value * 10_000, |n| n * 100_000_000);
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state)
             VALUES (?1, ?2, ?3, ?4, ?5, 'n')",
            params![format!("{tx}-{i}"), tx, account, value, quantity],
        )
        .unwrap();
    }
}

fn tx(
    conn: &Connection,
    guid: &str,
    date: &str,
    description: &str,
    payee: Option<&str>,
    tags: &[&str],
    legs: &[Leg],
) {
    add_tx(conn, guid, date, description, payee);
    add_legs(conn, guid, legs);
    for tag in tags {
        conn.execute(
            "INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES (?1, ?2)",
            params![guid, tag],
        )
        .unwrap();
    }
}

/// A household with a brokerage account, a clearing account, a budget, a tax
/// role, a deductible tag and a linked dividend account. History is in 2024.
fn book(year: i32) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    init_db(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
           ('c-eur', 'EUR', 'CURRENCY', NULL),
           ('aapl', 'AAPL', 'NASDAQ', 'Apple Inc'),
           ('msft', 'MSFT', 'NASDAQ', 'Microsoft Corp');
         INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
           ('root', 'Root', 'ROOT', NULL, 0, 'c-eur'),
           ('checking', 'Checking', 'BANK', 'root', 0, 'c-eur'),
           ('card', 'Card', 'CREDIT', 'root', 0, 'c-eur'),
           ('transit', 'Transfers', 'ASSET', 'root', 0, 'c-eur'),
           ('broker', 'Brokerage', 'STOCK', 'root', 0, 'aapl'),
           ('broker-msft', 'Brokerage MSFT', 'STOCK', 'root', 0, 'msft'),
           ('equity', 'Opening', 'EQUITY', 'root', 0, 'c-eur'),
           ('salary', 'Salary', 'INCOME', 'root', 0, 'c-eur'),
           ('divinc', 'Dividends', 'INCOME', 'root', 0, 'c-eur'),
           ('divlink', 'Fund payouts', 'INCOME', 'root', 0, 'c-eur'),
           ('groceries', 'Groceries', 'EXPENSE', 'root', 0, 'c-eur'),
           ('fees', 'Fees', 'EXPENSE', 'root', 0, 'c-eur'),
           ('withholding', 'Withholding', 'EXPENSE', 'root', 0, 'c-eur');
         INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date)
           VALUES ('p1', 'aapl', 'c-eur', 12000, 100, '2024-01-01');
         INSERT INTO payees (guid, name, created_at) VALUES
           ('payee-acme', 'Acme', '2024-01-01T00:00:00Z'),
           ('payee-shop', 'Shop', '2024-01-01T00:00:00Z');
         -- Setting values must look like GUIDs (hex and dashes) to be read.
         INSERT INTO tags (guid, name, created_at) VALUES
           ('tag-trip', 'trip', '2024-01-01T00:00:00Z'),
           ('dedcab1e', 'deductible', '2024-01-01T00:00:00Z');
         INSERT INTO tax_roles (account_guid, role) VALUES
           ('salary', 'employment_income'),
           ('withholding', 'savings_withholding');
         INSERT INTO dividend_links (account_guid, commodity_guid) VALUES ('divlink', 'aapl');
         INSERT INTO app_settings (key, value) VALUES
           ('transit_account', 'transit'),
           ('tax_deductible_tag', 'dedcab1e');",
    )
    .unwrap();
    // The year after the probe's carries the probe year's actuals over.
    for (guid, y) in [("b-2024", 2024), ("b-probe", year), ("b-next", year + 1)] {
        conn.execute(
            "INSERT OR IGNORE INTO budgets (guid, account_guid, year, amount_cents, created_at)
             VALUES (?1, 'groceries', ?2, 120000, '2024-01-01T00:00:00Z')",
            params![guid, y],
        )
        .unwrap();
    }

    let c = &conn;
    tx(
        c,
        "open",
        "2024-01-02",
        "Opening balance",
        None,
        &[],
        &[("checking", 500_000, None), ("equity", -500_000, None)],
    );
    tx(
        c,
        "pay",
        "2024-01-25",
        "Salary",
        Some("payee-acme"),
        &[],
        &[("checking", 200_000, None), ("salary", -200_000, None)],
    );
    c.execute(
        "UPDATE splits SET reconcile_state = 'y' WHERE guid = 'pay-0'",
        [],
    )
    .unwrap();
    tx(
        c,
        "groc",
        "2024-02-03",
        "Groceries",
        Some("payee-shop"),
        &["tag-trip", "dedcab1e"],
        &[("card", -5_000, None), ("groceries", 5_000, None)],
    );
    tx(
        c,
        "buy",
        "2024-02-10",
        "Buy AAPL",
        None,
        &[],
        &[
            ("broker", 100_000, Some(10)),
            ("fees", 500, None),
            ("checking", -100_500, None),
        ],
    );
    tx(
        c,
        "out",
        "2024-03-01",
        "To card",
        None,
        &[],
        &[("checking", -10_000, None), ("transit", 10_000, None)],
    );
    tx(
        c,
        "in",
        "2024-03-03",
        "Card payment",
        None,
        &[],
        &[("transit", -10_000, None), ("card", 10_000, None)],
    );
    tx(
        c,
        "div",
        "2024-04-01",
        "AAPL dividend",
        None,
        &[],
        &[
            ("checking", 1_500, None),
            ("divinc", -1_500, None),
            ("broker", 0, Some(0)),
        ],
    );
    conn
}

/// The probe transactions, all on `date` and described "Visibility probe".
fn add_probes(c: &Connection, date: &str) {
    tx(
        c,
        "probe-pay",
        date,
        "Visibility probe salary",
        Some("payee-acme"),
        &["tag-trip"],
        &[("checking", 100_000, None), ("salary", -100_000, None)],
    );
    c.execute(
        "UPDATE splits SET reconcile_state = 'c' WHERE guid = 'probe-pay-0'",
        [],
    )
    .unwrap();
    tx(
        c,
        "probe-groc",
        date,
        "Visibility probe groceries",
        Some("payee-shop"),
        &["dedcab1e"],
        &[("card", -2_500, None), ("groceries", 2_500, None)],
    );
    // Reconciled outside Spendo (no batch): the card's last reconciled date.
    c.execute(
        "UPDATE splits SET reconcile_state = 'y' WHERE guid = 'probe-groc-0'",
        [],
    )
    .unwrap();
    tx(
        c,
        "probe-buy",
        date,
        "Visibility probe buy",
        None,
        &[],
        &[
            ("broker", 24_000, Some(2)),
            ("fees", 300, None),
            ("checking", -24_300, None),
        ],
    );
    // MSFT has no price and no earlier trade: only this makes it a holding.
    tx(
        c,
        "probe-msft",
        date,
        "Visibility probe first MSFT",
        None,
        &[],
        &[("broker-msft", 5_000, Some(1)), ("checking", -5_000, None)],
    );
    tx(
        c,
        "probe-sell",
        date,
        "Visibility probe sell",
        None,
        &[],
        &[("broker", -15_000, Some(-1)), ("checking", 15_000, None)],
    );
    tx(
        c,
        "probe-div",
        date,
        "Visibility probe dividend",
        None,
        &[],
        &[
            ("checking", 800, None),
            ("divinc", -800, None),
            ("broker", 0, Some(0)),
        ],
    );
    tx(
        c,
        "probe-payout",
        date,
        "Visibility probe payout",
        None,
        &[],
        &[
            ("checking", 600, None),
            ("divlink", -700, None),
            ("withholding", 100, None),
        ],
    );
    tx(
        c,
        "probe-transit",
        date,
        "Visibility probe transfer",
        None,
        &[],
        &[("checking", -4_000, None), ("transit", 4_000, None)],
    );
}

fn json<T: Serialize>(label: &str, r: Result<T, AppError>) -> String {
    let value = r.unwrap_or_else(|e| panic!("{label} failed: {e:?}"));
    // `Value` keeps objects in a `BTreeMap`, so `HashMap` order can't differ.
    serde_json::to_value(value).unwrap().to_string()
}

fn query(page_size: i64) -> TxQuery<'static> {
    TxQuery {
        page: 1,
        page_size,
        date_from: None,
        date_to: None,
        search: None,
        sort_by: None,
        sort_dir: None,
    }
}

/// One `fetch_transactions`/heatmap filter case.
#[derive(Clone, Copy, Default)]
struct ListCase {
    tag: Option<&'static str>,
    payee: Option<&'static str>,
    account: Option<&'static str>,
    category: Option<&'static str>,
    search: bool,
}

/// Every covered command's output, labelled `<command>` or `<command> <case>`.
fn snapshots(c: &Connection, p: &Probe) -> Vec<(String, String)> {
    let d = p.date.as_str();
    // `search` also bounds the dates, through the probe date.
    let filters = |case: &ListCase| {
        Some(Filters {
            search: case.search.then(|| "probe".to_string()),
            date_from: case.search.then(|| FROM.to_string()),
            date_to: case.search.then(|| d.to_string()),
            tag_guid: case.tag.map(str::to_string),
            payee_guid: case.payee.map(str::to_string),
            account_guid: case.account.map(str::to_string),
            category_guid: case.category.map(str::to_string),
        })
    };
    let statement_date = p.today.format("%Y-%m-%d").to_string();
    let mut out = Vec::new();
    let mut add = |label: &str, value: String| out.push((label.to_string(), value));

    add(
        "bootstrap_session",
        json("bootstrap", home::bootstrap_db_inner(c, false)),
    );
    add("fetch_home_data", json("summary", home::get_summary(c)));
    add(
        "fetch_net_worth_trend",
        json("trend", home::fetch_net_worth_trend_inner(c)),
    );
    add(
        "fetch_accounts",
        json("accounts", accounts::fetch_accounts_inner(c)),
    );
    add(
        "fetch_balance_sheet",
        json(
            "balance sheet",
            accounts::fetch_balance_sheet_inner(
                c,
                BalanceSheetInput {
                    as_of: Some(d.to_string()),
                    compare_to: Some(d.to_string()),
                },
            ),
        ),
    );
    add("fetch_nav_badges", json("badges", nav::nav_badges_inner(c)));
    let none = ListCase::default();
    for (case, filter) in [
        ("all", none),
        (
            "tag",
            ListCase {
                tag: Some("tag-trip"),
                ..none
            },
        ),
        (
            "payee",
            ListCase {
                tag: Some("dedcab1e"),
                payee: Some("payee-shop"),
                ..none
            },
        ),
        (
            "search",
            ListCase {
                search: true,
                ..none
            },
        ),
        // Through the root: the filter takes in sub-accounts.
        (
            "account",
            ListCase {
                account: Some("root"),
                category: Some("groceries"),
                ..none
            },
        ),
    ] {
        add(
            &format!("fetch_transactions {case}"),
            json(
                case,
                transactions::fetch_transactions_inner(c, 1, 100, filters(&filter), None, None),
            ),
        );
        add(
            &format!("fetch_transaction_heatmap {case}"),
            json(
                case,
                transactions::fetch_transaction_heatmap_inner(c, filters(&filter)),
            ),
        );
    }
    for guid in ["probe-pay", "div"] {
        // `div` is the latest visible transaction: its neighbours too.
        add(
            &format!("fetch_transaction {guid}"),
            json(guid, transactions::fetch_transaction_inner(c, guid)),
        );
    }
    for payee in ["payee-acme", "payee-shop"] {
        add(
            &format!("fetch_payee_template {payee}"),
            json(payee, transactions::fetch_payee_template_inner(c, payee)),
        );
    }
    add("fetch_tags", json("tags", tags::fetch_tags_inner(c)));
    add(
        "fetch_payees",
        json("payees", payees::fetch_payees_inner(c)),
    );
    add(
        "fetch_tax_summary",
        json("tax", tax::fetch_tax_summary_inner(c, p.year)),
    );
    // A statement can't be dated after today, so tomorrow's probes are also
    // past the statement: only the last reconciled date tests the window.
    for account in ["checking", "card"] {
        add(
            &format!("fetch_reconcile_info {account}"),
            json(
                account,
                reconcile::fetch_reconcile_info_inner(c, account, &statement_date),
            ),
        );
    }
    add(
        "fetch_reconcile_summaries",
        json("summaries", reconcile::fetch_reconcile_summaries_inner(c)),
    );
    for account in ["checking", "card", "broker", "transit", "root"] {
        add(
            &format!("fetch_account_detail {account}"),
            json(
                account,
                account_detail::fetch_account_detail_inner(c, account, query(100)),
            ),
        );
        add(
            &format!("fetch_account_overview {account}"),
            json(
                account,
                account_detail::fetch_account_overview_inner(c, account),
            ),
        );
        add(
            &format!("fetch_account_transactions {account}"),
            json(
                account,
                account_detail::fetch_account_transactions_inner(c, account, query(100)),
            ),
        );
        add(
            &format!("fetch_account_balance_trend {account}"),
            json(
                account,
                account_detail::fetch_account_balance_trend_inner(c, account),
            ),
        );
    }
    add(
        "fetch_account_detail search",
        json(
            "detail search",
            account_detail::fetch_account_detail_inner(
                c,
                "checking",
                TxQuery {
                    search: Some("probe"),
                    date_to: Some(d),
                    ..query(1)
                },
            ),
        ),
    );
    add(
        "fetch_account_transactions search",
        json(
            "txs search",
            account_detail::fetch_account_transactions_inner(
                c,
                "checking",
                TxQuery {
                    search: Some("probe"),
                    date_to: Some(d),
                    ..query(1)
                },
            ),
        ),
    );
    add(
        "fetch_pnl_report",
        json(
            "pnl",
            reports::fetch_pnl_report_inner(c, FROM, d, Some(FROM), Some(d)),
        ),
    );
    add(
        "fetch_pnl_trend",
        json("pnl trend", reports::fetch_pnl_trend_inner(c, FROM, d)),
    );
    add(
        "fetch_spending_report",
        json(
            "spending",
            spending::fetch_spending_report_inner(
                c,
                &SpendingInput {
                    date_from: FROM.into(),
                    date_to: d.into(),
                    prev_date_from: Some(FROM.into()),
                    prev_date_to: Some(d.into()),
                    parent_guid: None,
                },
            ),
        ),
    );
    for year in [p.year, p.year + 1] {
        add(
            &format!("fetch_budget_vs_actual {year}"),
            json("budgets", budgets::fetch_budget_vs_actual_inner(c, year)),
        );
        add(
            &format!("fetch_budget_detail {year}"),
            json(
                "budget detail",
                budgets::fetch_budget_detail_inner(c, "groceries", year),
            ),
        );
    }
    add(
        "fetch_budget_date_range",
        json("budget range", budgets::fetch_budget_date_range_inner(c)),
    );
    add(
        "fetch_transit_check",
        json("transit", transit::fetch_transit_check_inner(c, p.today)),
    );
    add(
        "fetch_portfolio_data",
        json("portfolio", portfolio::fetch_portfolio_data_inner(c)),
    );
    add(
        "fetch_holding_detail",
        json(
            "holding",
            portfolio::fetch_holding_detail_inner(c, "aapl", 1, 100, None),
        ),
    );
    add(
        "fetch_holding_overview",
        json(
            "holding overview",
            portfolio::fetch_holding_overview_inner(c, "aapl"),
        ),
    );
    add(
        "fetch_holding_transactions",
        json(
            "holding txs",
            portfolio::fetch_holding_transactions_inner(c, "aapl", 1, 100, None),
        ),
    );
    add(
        "fetch_holding_meta",
        json(
            "holding meta",
            portfolio::fetch_holding_meta_inner(c, "aapl"),
        ),
    );
    add(
        "fetch_realized_gains",
        json("gains", portfolio::realized_gains_inner(c, p.year)),
    );
    for term in ["probe", "MSFT"] {
        add(
            &format!("search_global {term}"),
            json(term, search::search_global_inner(c, term, None)),
        );
    }
    out
}

/// Runs every command on the book without and with the probes on `offset`
/// days from today; returns the labels whose output changed.
fn changed_by_probes(offset: &str) -> Vec<String> {
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, offset);
    let base = book(probe.year);
    let with = book(probe.year);
    add_probes(&with, &probe.date);

    let before = snapshots(&base, &probe);
    let after = snapshots(&with, &probe);
    assert_eq!(before.len(), after.len());
    before
        .into_iter()
        .zip(after)
        .filter(|((_, a), (_, b))| a != b)
        .map(|((label, _), _)| label)
        .collect()
}

fn command_of(label: &str) -> &str {
    label.split(' ').next().unwrap()
}

#[test]
fn future_transactions_change_no_current_state_command() {
    let leaked = changed_by_probes("+1 day");
    assert!(
        leaked.is_empty(),
        "tomorrow's transactions changed: {leaked:#?}"
    );
}

/// The control for the test above: the same rows dated today reach every
/// snapshot, so an unchanged one there means the fixture misses it.
#[test]
fn todays_transactions_change_every_current_state_command() {
    let changed = changed_by_probes("+0 days");
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, "+0 days");
    let unchanged: Vec<String> = snapshots(&book(probe.year), &probe)
        .into_iter()
        .map(|(label, _)| label)
        .filter(|label| !changed.contains(label) && !TODAY_INSENSITIVE.contains(&label.as_str()))
        .collect();
    assert!(
        unchanged.is_empty(),
        "today's transactions didn't reach: {unchanged:#?}"
    );
}

#[test]
fn snapshots_cover_exactly_the_covered_commands() {
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, "+0 days");
    let mut seen: Vec<&str> = Vec::new();
    let snaps = snapshots(&book(probe.year), &probe);
    for (label, _) in &snaps {
        let command = command_of(label);
        assert!(COVERED.contains(&command), "{label} isn't in COVERED");
        if !seen.contains(&command) {
            seen.push(command);
        }
    }
    let missing: Vec<_> = COVERED.iter().filter(|c| !seen.contains(c)).collect();
    assert!(
        missing.is_empty(),
        "COVERED without a snapshot: {missing:?}"
    );
}

/// The names in `lib.rs`'s `collect_commands!`.
fn registered_commands() -> Vec<&'static str> {
    let lib = include_str!("lib.rs");
    let start = lib.find("collect_commands![").expect("command list") + 18;
    let end = start + lib[start..].find(']').unwrap();
    lib[start..end]
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.rsplit("::").next().unwrap())
        .collect()
}

/// Every command registered in `lib.rs` is covered, reuses a covered core,
/// includes future rows by design, or doesn't report transaction state.
#[test]
fn every_command_is_classified() {
    let registered = registered_commands();
    assert!(registered.len() > 50, "parsed {registered:?}");

    let lists = [COVERED, REUSES_COVERED, INCLUDES_FUTURE, NOT_CURRENT_STATE];
    let unclassified: Vec<_> = registered
        .iter()
        .filter(|c| !lists.iter().any(|l| l.contains(c)))
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these in visibility_tests.rs: {unclassified:?}"
    );
    let stale: Vec<_> = lists
        .iter()
        .flat_map(|l| l.iter())
        .filter(|c| !registered.contains(c))
        .collect();
    assert!(stale.is_empty(), "no longer registered: {stale:?}");
}

/// Reads that never touch the book's connection.
const NOT_BOOK_READS: &[&str] = &[
    "fetch_active_book",
    "fetch_book_holder",
    "list_sync_conflicts",
    "check_journal_ignore",
    "fetch_install_kind",
    "fetch_title_bar",
];

/// A write emits `book-mutated`, which makes every mounted page refetch
/// (`db::with_conn`): a read that wrote would refetch itself in a loop. So
/// every read runs here on a connection that refuses writes.
#[test]
fn read_commands_write_nothing() {
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, "+0 days");
    let c = book(probe.year);
    add_probes(&c, &probe.date);
    c.execute(
        "INSERT INTO recurring_schedules
           (guid, name, frequency, interval_mult, start_date, next_due_date, active, template_json, created_at)
         VALUES ('rent', 'Rent', 'monthly', 1, '2024-01-01', '2024-01-01', 1,
           '{\"splits\":[]}', '2024-01-01')",
        [],
    )
    .unwrap();
    c.execute_batch("PRAGMA query_only = ON;").unwrap();
    let before = c.total_changes();

    // `json` fails on an error, a refused write included.
    let mut ran: Vec<String> = snapshots(&c, &probe)
        .iter()
        .map(|(label, _)| command_of(label).to_string())
        .collect();
    let mut read = |command: &str, _: String| ran.push(command.to_string());
    read(
        "fetch_account_list",
        json("account list", accounts::fetch_account_list_inner(&c)),
    );
    read(
        "fetch_nav_roots",
        json("roots", accounts::nav_roots_inner(&c)),
    );
    read(
        "fetch_book_currencies",
        json("currencies", accounts::fetch_book_currencies_inner(&c)),
    );
    read(
        "fetch_import_rules",
        json("rules", import_rules::fetch_import_rules_inner(&c)),
    );
    read(
        "fetch_tax_roles",
        json("roles", tax::fetch_tax_roles_inner(&c)),
    );
    read(
        "fetch_attachments",
        json("attachments", attachments::list_attachments(&c, "div")),
    );
    read(
        "fetch_reconcile_statements",
        json(
            "statements",
            statement_files::fetch_reconcile_statements_inner(&c, "checking"),
        ),
    );
    read(
        "fetch_symbol_overrides",
        json("overrides", prices::fetch_symbol_overrides_inner(&c)),
    );
    read(
        "fetch_budget_years",
        json("years", budgets::fetch_budget_years_inner(&c, "groceries")),
    );
    read(
        "fetch_schedules",
        json("schedules", schedules::fetch_schedules_inner(&c)),
    );
    read(
        "fetch_schedule",
        json("schedule", schedules::fetch_schedule_inner(&c, "rent")),
    );
    read(
        "fetch_allocation_targets",
        json("targets", portfolio::fetch_allocation_targets_inner(&c)),
    );
    read(
        "get_book_settings",
        json("settings", settings::get_book_settings_inner(&c)),
    );
    read(
        "fetch_backups",
        json("attachmentBytes", backups::attachment_bytes(&c)),
    );
    read(
        "review_sync_conflict",
        json(
            "snapshot",
            sync_conflicts::read_snapshot(&c).map(|s| s.len()),
        ),
    );
    assert_eq!(c.total_changes(), before);

    let unchecked: Vec<_> = registered_commands()
        .into_iter()
        .filter(|name| {
            ["fetch_", "get_", "search_", "list_", "review_", "check_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .filter(|name| !NOT_BOOK_READS.contains(name) && !ran.iter().any(|r| r == name))
        .collect();
    assert!(
        unchecked.is_empty(),
        "run these in read_commands_write_nothing: {unchecked:?}"
    );
}

/// The value trend starts at a book's first investment event, so a future
/// first purchase would add a point; with history before it, sampling stops
/// at today and hides the leak from the main fixture.
#[test]
fn future_first_trade_starts_no_value_trend() {
    let trend = |offset: &str| {
        let clock = Connection::open_in_memory().unwrap();
        let probe = Probe::at(&clock, offset);
        let conn = book(probe.year);
        conn.execute("DELETE FROM transactions WHERE guid IN ('buy', 'div')", [])
            .unwrap();
        add_probes(&conn, &probe.date);
        portfolio::fetch_portfolio_data_inner(&conn)
            .unwrap()
            .value_trend
            .len()
    };
    assert_eq!(trend("+1 day"), 0);
    assert_ne!(trend("+0 days"), 0, "the control: today's trade starts one");
}

#[test]
fn transactions_export_keeps_future_rows() {
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, "+1 day");
    let conn = book(probe.year);
    add_probes(&conn, &probe.date);
    let rows = export::fetch_export_transactions_inner(&conn).unwrap();
    let future: Vec<_> = rows.iter().filter(|r| r.post_date == probe.date).collect();
    assert_eq!(future.len(), 19, "every probe split is exported");
}

/// Without a currency on the root, the report currency is the one with the
/// most visible activity: a large future-only USD account can't take it.
#[test]
fn future_activity_does_not_pick_the_report_currency() {
    let clock = Connection::open_in_memory().unwrap();
    let probe = Probe::at(&clock, "+1 day");
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO commodities (guid, mnemonic, namespace) VALUES
           ('c-eur', 'EUR', 'CURRENCY'), ('c-usd', 'USD', 'CURRENCY');
         INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid) VALUES
           ('root', 'Root', 'ROOT', NULL, 0, NULL),
           ('eur', 'Euros', 'BANK', 'root', 0, 'c-eur'),
           ('usd', 'Dollars', 'BANK', 'root', 0, 'c-usd'),
           ('eq', 'Opening', 'EQUITY', 'root', 0, 'c-eur'),
           ('eq-usd', 'Opening USD', 'EQUITY', 'root', 0, 'c-usd');",
    )
    .unwrap();
    tx(
        &conn,
        "e",
        "2024-01-02",
        "Opening",
        None,
        &[],
        &[("eur", 1_000, None), ("eq", -1_000, None)],
    );
    // `USD` sorts after `EUR`, so only weighting by activity could pick it.
    tx(
        &conn,
        "u",
        &probe.date,
        "Visibility probe",
        None,
        &[],
        &[("usd", 10_000_000, None), ("eq-usd", -10_000_000, None)],
    );
    assert_eq!(
        fx::get_report_currency_guid(&conn).unwrap().as_deref(),
        Some("c-eur")
    );

    conn.execute(
        "UPDATE transactions SET post_date = date('now', 'localtime') WHERE guid = 'u'",
        [],
    )
    .unwrap();
    assert_eq!(
        fx::get_report_currency_guid(&conn).unwrap().as_deref(),
        Some("c-usd"),
        "the control: today's activity does pick it"
    );
}
