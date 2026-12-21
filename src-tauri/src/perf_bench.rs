//! Synthetic large-book stress benchmark (`cargo test --release --lib perf_bench -- --ignored --nocapture`).
//!
//! Builds a realistic in-memory `.spendo` book:
//! - 30,000 transactions (~60,000 splits)
//! - 80 accounts (nested asset/liability/income/expense + 20 investment accounts)
//! - 29 FX currencies x 5,000 days = 145,000 FX price rows
//! - 20 securities x 1,500 days = 30,000 security price rows
//! - Runs `ANALYZE` so SQLite uses realistic index statistics.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Instant;

use chrono::{Datelike, Duration, Local, NaiveDate};
use rusqlite::{params, Connection};

use crate::account_detail::{self, TxQuery};
use crate::accounts::{self, BalanceSheetInput};
use crate::budgets;
use crate::db::{self, AppError};
use crate::home;
use crate::nav;
use crate::portfolio;
use crate::reports;
use crate::search;
use crate::spending::{self, SpendingInput};
use crate::tax;
use crate::transactions::{self, Filters};
use crate::undo::{self, UndoStack};
use crate::utils::{SortDir, TxSortKey};

const FX_CURRENCIES: [&str; 29] = [
    "USD", "GBP", "CHF", "JPY", "CAD", "AUD", "SEK", "NOK", "DKK", "PLN", "CZK", "HUF", "RON",
    "BGN", "TRY", "BRL", "CNY", "HKD", "IDR", "ILS", "INR", "KRW", "MXN", "MYR", "NZD", "PHP",
    "SGD", "THB", "ZAR",
];

const FX_DAYS: usize = 5_000;
const SECURITY_COUNT: usize = 20;
const SECURITY_DAYS: usize = 1_500;
const TX_COUNT: usize = 30_000;

struct BenchBook {
    conn: Connection,
    today: NaiveDate,
    current_year: i32,
    prior_year: i32,
    sample_account: String,
    sample_parent_expense: String,
    sample_holding: String,
    sample_tx: String,
}

/// Deterministic xorshift64 so benchmark datasets are 100% reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next() as usize) % upper
    }
}

fn seed_stress_book() -> BenchBook {
    let conn = db::open_placeholder().expect("open in-memory book");
    let today = Local::now().date_naive();
    let current_year = today.year();
    let prior_year = current_year - 1;
    let mut rng = Rng(0x5EED_CAFE_BABE_1234);

    db::with_tx_err(&conn, || -> Result<(), AppError> {
        // 1. Commodities: EUR (report currency) + 29 FX currencies + 20 securities.
        {
            let mut stmt = conn.prepare(
                "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES (?1, ?2, ?3, ?4)",
            )?;
            stmt.execute(params!["cur-eur", "EUR", "CURRENCY", "Euro"])?;
            for cur in FX_CURRENCIES {
                stmt.execute(params![
                    format!("cur-{}", cur.to_ascii_lowercase()),
                    cur,
                    "CURRENCY",
                    format!("{cur} Currency")
                ])?;
            }
            for i in 0..SECURITY_COUNT {
                stmt.execute(params![
                    format!("sec-{i:02}"),
                    format!("STK{i:02}"),
                    "NASDAQ",
                    format!("Benchmark Equity {i:02} Corp")
                ])?;
            }
        }

        // 2. 80 Accounts:
        //    - 1 ROOT
        //    - 5 section placeholders (Assets, Liabilities, Equity, Income, Expenses)
        //    - 8 cash/bank/credit accounts (incl. USD and GBP foreign accounts)
        //    - 20 investment accounts (1 per security)
        //    - 2 equity accounts
        //    - 10 income accounts (salary, bonus, dividends, linked dividend accounts, freelance USD)
        //    - 34 expense accounts (4 parent groups + 30 leaves, incl. fees & withholding)
        //    Total = 1 + 5 + 8 + 20 + 2 + 10 + 34 = 80 accounts.
        type AccountSeed = (String, String, &'static str, Option<String>, i32, String);
        let mut accounts_to_insert: Vec<AccountSeed> = Vec::with_capacity(80);

        accounts_to_insert.push(("root".into(), "Root".into(), "ROOT", None, 0, "cur-eur".into()));
        accounts_to_insert.push(("sec-assets".into(), "Assets".into(), "ASSET", Some("root".into()), 1, "cur-eur".into()));
        accounts_to_insert.push(("sec-liab".into(), "Liabilities".into(), "LIABILITY", Some("root".into()), 1, "cur-eur".into()));
        accounts_to_insert.push(("sec-equity".into(), "Equity".into(), "EQUITY", Some("root".into()), 1, "cur-eur".into()));
        accounts_to_insert.push(("sec-income".into(), "Income".into(), "INCOME", Some("root".into()), 1, "cur-eur".into()));
        accounts_to_insert.push(("sec-expense".into(), "Expenses".into(), "EXPENSE", Some("root".into()), 1, "cur-eur".into()));

        // 8 cash/bank/credit accounts
        let cash_defs = [
            ("acc-checking", "Checking EUR", "BANK", "sec-assets", "cur-eur"),
            ("acc-savings", "Savings EUR", "BANK", "sec-assets", "cur-eur"),
            ("acc-wallet", "Cash Wallet", "CASH", "sec-assets", "cur-eur"),
            ("acc-usd-bank", "USD Checking", "BANK", "sec-assets", "cur-usd"),
            ("acc-gbp-bank", "GBP Travel", "BANK", "sec-assets", "cur-gbp"),
            ("acc-card-eur", "Main Credit Card", "CREDIT", "sec-liab", "cur-eur"),
            ("acc-card-usd", "USD Credit Card", "CREDIT", "sec-liab", "cur-usd"),
            ("acc-mortgage", "Mortgage Loan", "LIABILITY", "sec-liab", "cur-eur"),
        ];
        for (g, name, ty, parent, cur) in cash_defs {
            accounts_to_insert.push((g.into(), name.into(), ty, Some(parent.into()), 0, cur.into()));
        }

        // 20 investment accounts
        for i in 0..SECURITY_COUNT {
            let ty = if i % 4 == 0 { "MUTUAL" } else { "STOCK" };
            accounts_to_insert.push((
                format!("acc-inv-{i:02}"),
                format!("Broker STK{i:02}"),
                ty,
                Some("sec-assets".into()),
                0,
                format!("sec-{i:02}"),
            ));
        }

        // 2 equity accounts
        accounts_to_insert.push(("acc-opening".into(), "Opening Balances".into(), "EQUITY", Some("sec-equity".into()), 0, "cur-eur".into()));
        accounts_to_insert.push(("acc-retained".into(), "Retained Earnings".into(), "EQUITY", Some("sec-equity".into()), 0, "cur-eur".into()));

        // 10 income accounts
        let income_defs = [
            ("acc-salary", "Salary", "cur-eur"),
            ("acc-bonus", "Annual Bonus", "cur-eur"),
            ("acc-freelance-usd", "Freelance USD", "cur-usd"),
            ("acc-interest", "Bank Interest", "cur-eur"),
            ("acc-div-general", "General Dividends", "cur-eur"),
            ("acc-div-link-0", "STK00 Payouts", "cur-eur"),
            ("acc-div-link-1", "STK01 Payouts", "cur-usd"),
            ("acc-div-link-2", "STK02 Payouts", "cur-eur"),
            ("acc-rental", "Rental Income", "cur-eur"),
            ("acc-other-inc", "Other Income", "cur-eur"),
        ];
        for (g, name, cur) in income_defs {
            accounts_to_insert.push((g.into(), name.into(), "INCOME", Some("sec-income".into()), 0, cur.into()));
        }

        // 34 expense accounts: 4 parent categories + 30 leaf categories
        let exp_parents = [
            ("exp-grp-living", "Living"),
            ("exp-grp-food", "Food & Dining"),
            ("exp-grp-travel", "Travel & Transport"),
            ("exp-grp-finance", "Finance & Tax"),
        ];
        for (g, name) in exp_parents {
            accounts_to_insert.push((g.into(), name.into(), "EXPENSE", Some("sec-expense".into()), 1, "cur-eur".into()));
        }
        let mut leaf_expenses: Vec<String> = Vec::with_capacity(30);
        for i in 0..30 {
            let guid = format!("exp-leaf-{i:02}");
            let parent = exp_parents[i % exp_parents.len()].0;
            let cur = if i == 27 { "cur-usd" } else if i == 28 { "cur-gbp" } else { "cur-eur" };
            let name = match i {
                0 => "Groceries".to_string(),
                1 => "Rent".to_string(),
                2 => "Utilities".to_string(),
                3 => "Restaurants".to_string(),
                4 => "Brokerage Fees".to_string(),
                5 => "Tax Withholding".to_string(),
                6 => "Tax Settlement".to_string(),
                7 => "Deductible Office".to_string(),
                _ => format!("Expense Category {i:02}"),
            };
            accounts_to_insert.push((guid.clone(), name, "EXPENSE", Some(parent.into()), 0, cur.into()));
            leaf_expenses.push(guid);
        }
        assert_eq!(accounts_to_insert.len(), 80);

        {
            let mut stmt = conn.prepare(
                "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (g, name, ty, parent, ph, cur) in &accounts_to_insert {
                stmt.execute(params![g, name, ty, parent, ph, cur])?;
            }
        }

        // 3. Payees (200), Tags (15), Tax roles, Dividend links, Budgets, App settings.
        {
            let mut stmt = conn.prepare(
                "INSERT INTO payees (guid, name, created_at) VALUES (?1, ?2, '2016-01-01T00:00:00Z')",
            )?;
            for i in 0..200 {
                stmt.execute(params![format!("payee-{i:03}"), format!("Merchant {i:03} Store")])?;
            }
        }
        {
            let mut stmt = conn.prepare(
                "INSERT INTO tags (guid, name, created_at) VALUES (?1, ?2, '2016-01-01T00:00:00Z')",
            )?;
            stmt.execute(params!["dedcab1e", "deductible"])?;
            for i in 1..15 {
                stmt.execute(params![format!("tag-{i:02}"), format!("project-{i:02}")])?;
            }
        }
        conn.execute_batch(
            "INSERT INTO tax_roles (account_guid, role) VALUES
               ('acc-salary', 'employment_income'),
               ('acc-bonus', 'employment_income'),
               ('acc-freelance-usd', 'other_income'),
               ('acc-div-general', 'investment_income'),
               ('exp-leaf-05', 'tax_withholding'),
               ('exp-leaf-06', 'tax_settlement');
             INSERT INTO dividend_links (account_guid, commodity_guid) VALUES
               ('acc-div-link-0', 'sec-00'),
               ('acc-div-link-1', 'sec-01'),
               ('acc-div-link-2', 'sec-02');
             INSERT INTO app_settings (key, value) VALUES
               ('tax_deductible_tag', 'dedcab1e');",
        )?;

        {
            let mut stmt = conn.prepare(
                "INSERT INTO budgets (guid, account_guid, year, amount_cents, created_at)
                 VALUES (?1, ?2, ?3, ?4, '2020-01-01T00:00:00Z')",
            )?;
            for year in [prior_year, current_year] {
                for (i, acc) in leaf_expenses.iter().take(15).enumerate() {
                    stmt.execute(params![
                        format!("bud-{year}-{i:02}"),
                        acc,
                        year,
                        ((i as i64) + 1) * 50_000
                    ])?;
                }
            }
        }

        // 4. Prices: 29 FX currencies x 5,000 days = 145,000 rows
        //            20 securities x 1,500 days = 30,000 rows
        {
            let mut stmt = conn.prepare(
                "INSERT INTO prices (guid, commodity_guid, currency_guid, value_num, value_denom, date, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;

            let fx_start = today - Duration::days(FX_DAYS as i64);
            let mut fx_dates: Vec<String> = Vec::with_capacity(FX_DAYS);
            for d in 0..FX_DAYS {
                fx_dates.push((fx_start + Duration::days(d as i64)).format("%Y-%m-%d").to_string());
            }
            for (ci, cur) in FX_CURRENCIES.iter().enumerate() {
                let com_guid = format!("cur-{}", cur.to_ascii_lowercase());
                let base_rate = 5000_i64 + ((ci as i64) * 370);
                for (di, day) in fx_dates.iter().enumerate() {
                    let drift = ((di as i64 * 7 + ci as i64 * 13) % 400) - 200;
                    let val_num = (base_rate + drift).max(100);
                    stmt.execute(params![
                        format!("fx-{ci:02}-{di:04}"),
                        com_guid,
                        "cur-eur",
                        val_num,
                        10_000_i64,
                        day,
                        "ecb"
                    ])?;
                }
            }

            let sec_start = today - Duration::days(SECURITY_DAYS as i64);
            let mut sec_dates: Vec<String> = Vec::with_capacity(SECURITY_DAYS);
            for d in 0..SECURITY_DAYS {
                sec_dates.push((sec_start + Duration::days(d as i64)).format("%Y-%m-%d").to_string());
            }
            for si in 0..SECURITY_COUNT {
                let com_guid = format!("sec-{si:02}");
                // 12 EUR securities, 8 USD securities
                let quote_cur = if si < 12 { "cur-eur" } else { "cur-usd" };
                let base_price = 5_000_i64 + (si as i64) * 1_200;
                for (di, day) in sec_dates.iter().enumerate() {
                    let trend = (di as i64) * 3 + (((di as i64 * 11 + si as i64 * 19) % 500) - 250);
                    let val_num = (base_price + trend).max(500);
                    stmt.execute(params![
                        format!("px-{si:02}-{di:04}"),
                        com_guid,
                        quote_cur,
                        val_num,
                        100_i64,
                        day,
                        "yahoo"
                    ])?;
                }
                // One manual price override on the last day for every 5th security.
                if si % 5 == 0 {
                    let last_day = &sec_dates[SECURITY_DAYS - 1];
                    stmt.execute(params![
                        format!("{com_guid}-{last_day}-manual"),
                        com_guid,
                        quote_cur,
                        base_price + 5_000,
                        100_i64,
                        last_day,
                        "manual"
                    ])?;
                }
            }
        }

        // 5. 30,000 transactions (~60,000+ splits) spread over 10 years up to today.
        {
            let mut tx_stmt = conn.prepare(
                "INSERT INTO transactions (guid, post_date, description, num, notes, payee_guid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut split_stmt = conn.prepare(
                "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units, reconcile_state, memo)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            let mut tag_stmt = conn.prepare(
                "INSERT INTO transaction_tags (tx_guid, tag_guid) VALUES (?1, ?2)",
            )?;

            let span_days: i64 = 3_650;
            let start_date = today - Duration::days(span_days);

            // Opening balance tx
            let open_date = start_date.format("%Y-%m-%d").to_string();
            tx_stmt.execute(params!["tx-00000", open_date, "Opening balance", Option::<&str>::None, Option::<&str>::None, Option::<&str>::None])?;
            split_stmt.execute(params![
                "sp-00000-0",
                "tx-00000",
                "acc-checking",
                500_000_000_i64,
                5_000_000_000_000_i64,
                "y",
                Option::<&str>::None
            ])?;
            split_stmt.execute(params![
                "sp-00000-1",
                "tx-00000",
                "acc-opening",
                -500_000_000_i64,
                -5_000_000_000_000_i64,
                "y",
                Option::<&str>::None
            ])?;

            // Track shares held per security so sells stay valid.
            let mut shares_held = [0_i64; SECURITY_COUNT];

            for i in 1..TX_COUNT {
                let day_offset = ((i as i64) * span_days) / (TX_COUNT as i64);
                let post_date = (start_date + Duration::days(day_offset))
                    .format("%Y-%m-%d")
                    .to_string();
                let tx_guid = format!("tx-{i:05}");
                let rec = if i < TX_COUNT - 500 { "y" } else if i < TX_COUNT - 100 { "c" } else { "n" };

                let kind = i % 100;
                if kind == 0 {
                    // Salary
                    tx_stmt.execute(params![tx_guid, post_date, "Monthly Salary Deposit", Option::<&str>::None, Option::<&str>::None, Some("payee-000")])?;
                    let amt = 45_000_000_i64; // 4500.00 in Units (1/10000)
                    split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, "acc-checking", amt, amt * 10_000, rec, Option::<&str>::None])?;
                    split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "acc-salary", -amt, -amt * 10_000, "n", Option::<&str>::None])?;
                } else if kind == 5 {
                    // Foreign currency freelance income (USD)
                    tx_stmt.execute(params![tx_guid, post_date, "USD Consulting Invoice", Option::<&str>::None, Option::<&str>::None, Some("payee-001")])?;
                    let amt = 12_000_000_i64;
                    split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, "acc-usd-bank", amt, amt * 10_000, rec, Option::<&str>::None])?;
                    split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "acc-freelance-usd", -amt, -amt * 10_000, "n", Option::<&str>::None])?;
                } else if kind == 10 || kind == 35 || kind == 60 {
                    // Investment buy (with fee split)
                    let si = (i / 25) % SECURITY_COUNT;
                    let shares = 5 + (rng.range(10) as i64);
                    shares_held[si] += shares;
                    let cost = shares * (100 + (si as i64) * 15) * 10_000;
                    let fee = 49_500_i64;
                    tx_stmt.execute(params![tx_guid, post_date, format!("Buy STK{si:02}"), Option::<&str>::None, Option::<&str>::None, Some("payee-002")])?;
                    split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, format!("acc-inv-{si:02}"), cost, shares * 100_000_000, rec, Option::<&str>::None])?;
                    split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "exp-leaf-04", fee, fee * 10_000, "n", Some("commission")])?;
                    split_stmt.execute(params![format!("sp-{i:05}-2"), tx_guid, "acc-checking", -(cost + fee), -(cost + fee) * 10_000, rec, Option::<&str>::None])?;
                } else if kind == 50 {
                    // Investment partial sell
                    let si = (i / 100) % SECURITY_COUNT;
                    if shares_held[si] >= 4 {
                        let shares = 2_i64;
                        shares_held[si] -= shares;
                        let proceeds = shares * (125 + (si as i64) * 18) * 10_000;
                        let fee = 49_500_i64;
                        tx_stmt.execute(params![tx_guid, post_date, format!("Sell STK{si:02}"), Option::<&str>::None, Option::<&str>::None, Some("payee-002")])?;
                        split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, format!("acc-inv-{si:02}"), -proceeds, -shares * 100_000_000, rec, Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "exp-leaf-04", fee, fee * 10_000, "n", Some("commission")])?;
                        split_stmt.execute(params![format!("sp-{i:05}-2"), tx_guid, "acc-checking", proceeds - fee, (proceeds - fee) * 10_000, rec, Option::<&str>::None])?;
                    } else {
                        let amt = 350_000_i64;
                        tx_stmt.execute(params![tx_guid, post_date, "Supermarket Grocery Run", Option::<&str>::None, Option::<&str>::None, Some("payee-010")])?;
                        split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, "acc-checking", -amt, -amt * 10_000, rec, Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "exp-leaf-00", amt, amt * 10_000, "n", Option::<&str>::None])?;
                    }
                } else if kind == 75 {
                    // Dividend payout (half via zero-split, half via linked income account)
                    let si = (i / 100) % SECURITY_COUNT;
                    let gross = 250_000_i64;
                    let tax_wh = 37_500_i64;
                    if si < 3 {
                        tx_stmt.execute(params![tx_guid, post_date, format!("Dividend STK{si:02}"), Option::<&str>::None, Option::<&str>::None, Some("payee-003")])?;
                        split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, "acc-checking", gross - tax_wh, (gross - tax_wh) * 10_000, rec, Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, format!("acc-div-link-{si}"), -gross, -gross * 10_000, "n", Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-2"), tx_guid, "exp-leaf-05", tax_wh, tax_wh * 10_000, "n", Option::<&str>::None])?;
                    } else {
                        tx_stmt.execute(params![tx_guid, post_date, format!("Dividend STK{si:02}"), Option::<&str>::None, Option::<&str>::None, Some("payee-003")])?;
                        split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, "acc-checking", gross - tax_wh, (gross - tax_wh) * 10_000, rec, Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, "acc-div-general", -gross, -gross * 10_000, "n", Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-2"), tx_guid, "exp-leaf-05", tax_wh, tax_wh * 10_000, "n", Option::<&str>::None])?;
                        split_stmt.execute(params![format!("sp-{i:05}-3"), tx_guid, format!("acc-inv-{si:02}"), 0_i64, 0_i64, "n", Option::<&str>::None])?;
                    }
                } else {
                    // Regular expense / foreign expense / transfer
                    let payee_idx = rng.range(200);
                    let exp_idx = rng.range(leaf_expenses.len());
                    let cents = 250_i64 + (rng.range(25_000) as i64);
                    let amt = cents * 100; // Units (1/10000)
                    let (src_acc, dst_acc, desc) = if exp_idx == 27 {
                        ("acc-card-usd", leaf_expenses[27].as_str(), "Cloud Subscription USD")
                    } else if exp_idx == 28 {
                        ("acc-gbp-bank", leaf_expenses[28].as_str(), "London Hotel GBP")
                    } else {
                        let src = if i % 3 == 0 {
                            "acc-card-eur"
                        } else if i % 7 == 0 {
                            "acc-wallet"
                        } else {
                            "acc-checking"
                        };
                        let desc = match i % 8 {
                            0 => "Supermarket Groceries Weekly",
                            1 => "Coffee Bakery Morning",
                            2 => "Electric Utility Monthly",
                            3 => "Restaurant Dinner Friends",
                            4 => "Train Commute Ticket",
                            5 => "Online Hardware Order",
                            6 => "Pharmacy Health Supplies",
                            _ => "Neighborhood Shop Purchase",
                        };
                        (src, leaf_expenses[exp_idx].as_str(), desc)
                    };
                    tx_stmt.execute(params![
                        tx_guid,
                        post_date,
                        desc,
                        Option::<&str>::None,
                        Option::<&str>::None,
                        format!("payee-{payee_idx:03}")
                    ])?;
                    split_stmt.execute(params![format!("sp-{i:05}-0"), tx_guid, src_acc, -amt, -amt * 10_000, rec, Option::<&str>::None])?;
                    split_stmt.execute(params![format!("sp-{i:05}-1"), tx_guid, dst_acc, amt, amt * 10_000, "n", Option::<&str>::None])?;
                    if i % 20 == 0 {
                        tag_stmt.execute(params![tx_guid, "dedcab1e"])?;
                    } else if i % 11 == 0 {
                        tag_stmt.execute(params![tx_guid, format!("tag-{:02}", 1 + (i % 14))])?;
                    }
                }
            }
        }

        conn.execute_batch("ANALYZE;")?;
        Ok(())
    })
    .expect("seed stress book");

    BenchBook {
        conn,
        today,
        current_year,
        prior_year,
        sample_account: "acc-checking".into(),
        sample_parent_expense: "exp-grp-food".into(),
        sample_holding: "sec-00".into(),
        sample_tx: format!("tx-{:05}", TX_COUNT - 2),
    }
}

fn measure<T>(iters: usize, mut f: impl FnMut() -> T) -> f64 {
    // 1 warmup + `iters` measured runs, returning median ms.
    let _ = std::hint::black_box(f());
    let mut times = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        let out = f();
        std::hint::black_box(out);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    times[times.len() / 2]
}

#[test]
#[ignore]
#[expect(
    clippy::disallowed_macros,
    reason = "benchmark suite prints timing table for --nocapture"
)]
fn stress_benchmark() {
    let seed_t0 = Instant::now();
    let book = seed_stress_book();
    let seed_ms = seed_t0.elapsed().as_secs_f64() * 1000.0;

    let c = &book.conn;
    let today_str = book.today.format("%Y-%m-%d").to_string();
    let year_from = format!("{}-01-01", book.current_year);
    let prior_from = format!("{}-01-01", book.prior_year);
    let prior_to = format!("{}-12-31", book.prior_year);
    let mid_date = format!("{}-06-30", book.prior_year);

    let iters = 3;
    let mut results: Vec<(&'static str, f64)> = Vec::new();

    results.push((
        "get_summary",
        measure(iters, || home::get_summary(c).unwrap()),
    ));
    results.push((
        "fetch_net_worth_trend",
        measure(iters, || home::fetch_net_worth_trend_inner(c).unwrap()),
    ));
    results.push((
        "fetch_accounts",
        measure(iters, || accounts::fetch_accounts_inner(c).unwrap()),
    ));
    results.push((
        "fetch_balance_sheet",
        measure(iters, || {
            accounts::fetch_balance_sheet_inner(
                c,
                BalanceSheetInput {
                    as_of: Some(today_str.clone()),
                    compare_to: Some(mid_date.clone()),
                },
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_pnl_report",
        measure(iters, || {
            reports::fetch_pnl_report_inner(
                c,
                &year_from,
                &today_str,
                Some(&prior_from),
                Some(&prior_to),
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_spending_report (all)",
        measure(iters, || {
            spending::fetch_spending_report_inner(
                c,
                &SpendingInput {
                    date_from: year_from.clone(),
                    date_to: today_str.clone(),
                    prev_date_from: Some(prior_from.clone()),
                    prev_date_to: Some(prior_to.clone()),
                    parent_guid: None,
                },
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_spending_report (parent)",
        measure(iters, || {
            spending::fetch_spending_report_inner(
                c,
                &SpendingInput {
                    date_from: year_from.clone(),
                    date_to: today_str.clone(),
                    prev_date_from: Some(prior_from.clone()),
                    prev_date_to: Some(prior_to.clone()),
                    parent_guid: Some(book.sample_parent_expense.clone()),
                },
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_tax_summary",
        measure(iters, || {
            tax::fetch_tax_summary_inner(c, book.prior_year).unwrap()
        }),
    ));
    results.push((
        "fetch_budget_vs_actual",
        measure(iters, || {
            budgets::fetch_budget_vs_actual_inner(c, book.current_year).unwrap()
        }),
    ));
    results.push((
        "fetch_portfolio_data",
        measure(iters, || portfolio::fetch_portfolio_data_inner(c).unwrap()),
    ));
    results.push((
        "fetch_holding_detail",
        measure(iters, || {
            portfolio::fetch_holding_detail_inner(c, &book.sample_holding, 1, 50, None).unwrap()
        }),
    ));
    results.push((
        "fetch_holding_overview",
        measure(iters, || {
            portfolio::fetch_holding_overview_inner(c, &book.sample_holding).unwrap()
        }),
    ));
    results.push((
        "fetch_holding_transactions",
        measure(iters, || {
            portfolio::fetch_holding_transactions_inner(c, &book.sample_holding, 1, 50, None)
                .unwrap()
        }),
    ));
    results.push((
        "fetch_holding_meta",
        measure(iters, || {
            portfolio::fetch_holding_meta_inner(c, &book.sample_holding).unwrap()
        }),
    ));
    results.push((
        "fetch_realized_gains",
        measure(iters, || {
            portfolio::realized_gains_inner(c, book.prior_year).unwrap()
        }),
    ));
    results.push((
        "fetch_account_detail",
        measure(iters, || {
            account_detail::fetch_account_detail_inner(
                c,
                &book.sample_account,
                TxQuery {
                    page: 1,
                    page_size: 50,
                    date_from: None,
                    date_to: None,
                    search: None,
                    sort_by: None,
                    sort_dir: None,
                },
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_account_overview",
        measure(iters, || {
            account_detail::fetch_account_overview_inner(c, &book.sample_account).unwrap()
        }),
    ));
    results.push((
        "fetch_account_transactions",
        measure(iters, || {
            account_detail::fetch_account_transactions_inner(
                c,
                &book.sample_account,
                TxQuery {
                    page: 1,
                    page_size: 50,
                    date_from: None,
                    date_to: None,
                    search: None,
                    sort_by: None,
                    sort_dir: None,
                },
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_transactions (default)",
        measure(iters, || {
            transactions::fetch_transactions_inner(c, 1, 50, None, None, None).unwrap()
        }),
    ));
    results.push((
        "fetch_transactions (search)",
        measure(iters, || {
            transactions::fetch_transactions_inner(
                c,
                1,
                50,
                Some(Filters {
                    search: Some("Groceries".into()),
                    ..Default::default()
                }),
                None,
                None,
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_transactions (amount)",
        measure(iters, || {
            transactions::fetch_transactions_inner(
                c,
                1,
                50,
                None,
                Some(TxSortKey::Amount),
                Some(SortDir::Desc),
            )
            .unwrap()
        }),
    ));
    results.push((
        "fetch_transactions (desc)",
        measure(iters, || {
            transactions::fetch_transactions_inner(
                c,
                1,
                50,
                None,
                Some(TxSortKey::Description),
                Some(SortDir::Asc),
            )
            .unwrap()
        }),
    ));
    results.push((
        "search_global",
        measure(iters, || {
            search::search_global_inner(c, "Groceries", None).unwrap()
        }),
    ));
    results.push((
        "nav_badges",
        measure(iters, || nav::nav_badges_inner(c).unwrap()),
    ));

    // Benchmark undo_change: record a single transaction update, then measure undo_inner.
    let gen = Arc::new(AtomicU64::new(0));
    let stack = UndoStack::new(gen);
    let undo_ms = {
        let mut times = Vec::with_capacity(iters + 1);
        for k in 0..=iters {
            let label = format!("Edit tx {k}");
            let new_desc = format!("Updated desc {k}");
            let tx_guid = book.sample_tx.clone();
            undo::record(
                c,
                &stack,
                false,
                |_| Some(label),
                || {
                    db::with_tx_err(c, || {
                        c.execute(
                            "UPDATE transactions SET description = ?1 WHERE guid = ?2",
                            params![new_desc, tx_guid],
                        )?;
                        Ok(())
                    })
                },
            )
            .unwrap();
            let t0 = Instant::now();
            let undone = undo::undo_inner(c, &stack, None, None).unwrap();
            std::hint::black_box(undone);
            if k > 0 {
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
        }
        times.sort_by(|a, b| a.total_cmp(b));
        times[times.len() / 2]
    };
    results.push(("undo_change", undo_ms));

    println!("\n=== Spendo Stress Benchmark (seed: {seed_ms:.1} ms) ===");
    println!("{:<34} {:>10}", "Command", "Median ms");
    println!("{:-<45}", "");
    let mut total = 0.0;
    for (name, ms) in &results {
        total += *ms;
        println!("{name:<34} {ms:>8.2} ms");
    }
    println!("{:-<45}", "");
    println!("{:<34} {total:>8.2} ms\n", "TOTAL");
}
