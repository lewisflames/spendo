use std::collections::{HashMap, HashSet, VecDeque};

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::State;

use crate::db::{run_read_blocking, AppError, AppState};
use crate::sql;
use crate::units::{Units, VALUE_UNITS};
use crate::utils;

/// Two legs of one transfer through the clearing account must land within
/// this many days of each other to pair up (bank transfers take 1–4 days).
const MATCH_WINDOW_DAYS: i64 = 14;

/// A clearing-account leg with no opposite leg within the window: money that
/// left one account and hasn't been recorded arriving (or vice versa).
#[derive(Debug, Serialize, Clone, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenLeg {
    pub tx_guid: String,
    pub post_date: String,
    pub description: Option<String>,
    pub amount: Units,
    /// The other side of this transaction (its largest other split).
    pub counter_account: Option<String>,
    pub days_open: i64,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransitCheck {
    /// The `transit_account` book setting, when it names an existing account.
    pub account_guid: Option<String>,
    pub account_name: Option<String>,
    /// Oldest first.
    pub open_legs: Vec<OpenLeg>,
    /// Sum of the open legs: the clearing balance, since pairs cancel out.
    pub open_total: Units,
}

struct Leg {
    leg: OpenLeg,
    date: NaiveDate,
    /// Same as `leg.amount`; pairs compare exactly.
    value: Units,
}

/// Pair legs oldest first: each leg cancels the earliest still-open leg of
/// the opposite value at most `window` days older. What's left is open,
/// preserving the original oldest-first order.
fn unmatched(legs: Vec<Leg>, window: i64) -> Vec<Leg> {
    let mut open_by_value: HashMap<Units, VecDeque<(usize, Leg)>> = HashMap::new();
    let mut expired: Vec<(usize, Leg)> = Vec::new();

    for (seq, leg) in legs.into_iter().enumerate() {
        let mut matched = false;
        if let Some(opp) = leg.value.raw().checked_neg().map(Units::new) {
            if let Some(queue) = open_by_value.get_mut(&opp) {
                // Input is sorted oldest-first by date, so any queued leg older
                // than `window` days can never match a later leg either.
                while let Some((_, front)) = queue.front() {
                    if (leg.date - front.date).num_days() > window {
                        if let Some(old) = queue.pop_front() {
                            expired.push(old);
                        }
                    } else {
                        break;
                    }
                }
                if queue.pop_front().is_some() {
                    matched = true;
                }
            }
        }
        if !matched {
            open_by_value
                .entry(leg.value)
                .or_default()
                .push_back((seq, leg));
        }
    }

    let mut remaining: Vec<(usize, Leg)> = expired;
    for queue in open_by_value.into_values() {
        remaining.extend(queue);
    }
    remaining.sort_by_key(|(seq, _)| *seq);
    remaining.into_iter().map(|(_, leg)| leg).collect()
}

/// Batch-fetch the counter-account name (largest other split by magnitude,
/// tie-broken by split guid) for only the still-open legs.
fn attach_counter_accounts(
    conn: &Connection,
    transit_guid: &str,
    open: &mut [Leg],
) -> Result<(), AppError> {
    if open.is_empty() {
        return Ok(());
    }
    let mut tx_guids: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for leg in open.iter() {
        if seen.insert(leg.leg.tx_guid.as_str()) {
            tx_guids.push(leg.leg.tx_guid.clone());
        }
    }

    let mut counter_by_tx: HashMap<String, String> = HashMap::with_capacity(tx_guids.len());
    for chunk in tx_guids.chunks(sql::MAX_IN_PARAMS) {
        let placeholders = (2..2 + chunk.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let query = format!(
            "SELECT o.tx_guid, a.name
             FROM splits o
             JOIN accounts a ON a.guid = o.account_guid
             WHERE o.tx_guid IN ({placeholders}) AND o.account_guid <> ?1
             ORDER BY o.tx_guid, ABS(o.value_units) DESC, o.guid ASC"
        );
        let mut stmt = conn.prepare(&query)?;
        let mut bound: Vec<&dyn rusqlite::types::ToSql> = Vec::with_capacity(chunk.len() + 1);
        bound.push(&transit_guid);
        for g in chunk {
            bound.push(g);
        }
        let rows = stmt.query_map(bound.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (tx_guid, name) = row?;
            counter_by_tx.entry(tx_guid).or_insert(name);
        }
    }

    for leg in open.iter_mut() {
        leg.leg.counter_account = counter_by_tx.get(&leg.leg.tx_guid).cloned();
    }
    Ok(())
}

pub(crate) fn fetch_transit_check_inner(
    conn: &Connection,
    today: NaiveDate,
) -> Result<TransitCheck, AppError> {
    let setting: Option<String> = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'transit_account'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let account: Option<(String, String)> = match setting.filter(|g| !g.is_empty()) {
        Some(guid) => conn
            .query_row(
                "SELECT guid, name FROM accounts WHERE guid = ?1",
                [&guid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?,
        None => None,
    };
    let Some((guid, name)) = account else {
        return Ok(TransitCheck {
            account_guid: None,
            account_name: None,
            open_legs: Vec::new(),
            open_total: Units::ZERO,
        });
    };

    let query = format!(
        "SELECT t.guid, substr(t.post_date, 1, 10), t.description, {VALUE_UNITS}
         FROM splits s JOIN transactions t ON t.guid = s.tx_guid
         WHERE s.account_guid = ?1 AND {}
         ORDER BY t.post_date, t.guid, s.guid",
        utils::VISIBLE_TX_FILTER
    );
    let mut stmt = conn.prepare_cached(&query)?;
    let rows = stmt.query_map(params![guid], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Units>(3)?,
        ))
    })?;
    let mut legs = Vec::new();
    for row in rows {
        let (tx_guid, post_date, description, value) = row?;
        let date = NaiveDate::parse_from_str(&post_date, "%Y-%m-%d")
            .map_err(|_| AppError::Validation(format!("Corrupt transaction date: {post_date}")))?;
        legs.push(Leg {
            leg: OpenLeg {
                tx_guid,
                post_date,
                description,
                amount: value,
                counter_account: None,
                days_open: (today - date).num_days(),
            },
            date,
            value,
        });
    }
    let mut open = unmatched(legs, MATCH_WINDOW_DAYS);
    attach_counter_accounts(conn, &guid, &mut open)?;
    let open_total = open.iter().map(|l| l.value).sum();
    Ok(TransitCheck {
        account_guid: Some(guid),
        account_name: Some(name),
        open_legs: open.into_iter().map(|l| l.leg).collect(),
        open_total,
    })
}

/// Unpaired transfer legs in the book's clearing account (`transit_account`
/// setting); empty with no account when the setting is off.
#[tauri::command]
#[specta::specta]
pub async fn fetch_transit_check(state: State<'_, AppState>) -> Result<TransitCheck, AppError> {
    run_read_blocking(state.db.clone(), |conn| {
        fetch_transit_check_inner(conn, chrono::Local::now().date_naive())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, placeholder)
               VALUES ('transit', 'Transit', 'CASH', 0),
                      ('bank', 'Santander', 'BANK', 0),
                      ('broker', 'IBKR cash', 'BANK', 0);
             INSERT INTO app_settings (key, value) VALUES ('transit_account', 'transit');",
        )
        .unwrap();
        conn
    }

    /// One leg of a transfer: `amount` into the transit account from `other`.
    fn leg(conn: &Connection, tx: &str, date: &str, amount_cents: i64, other: &str) {
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES (?1, ?2, ?1)",
            params![tx, date],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES (?1 || '-t', ?1, 'transit', ?2 * 100, ?2 * 1000000),
                    (?1 || '-o', ?1, ?3, -?2 * 100, -?2 * 1000000)",
            params![tx, amount_cents, other],
        )
        .unwrap();
    }

    #[test]
    fn pairs_legs_within_the_window() {
        let conn = setup();
        // Paired: out of the bank on the 31st, into the broker on the 4th.
        leg(&conn, "out-1", "2026-07-31", 145_430, "bank");
        leg(&conn, "in-1", "2026-08-04", -145_430, "broker");
        // Legs with a time of day pair the same way.
        leg(&conn, "out-2", "2026-08-31 10:59:00", 102_249, "bank");
        leg(&conn, "in-2", "2026-09-01 10:59:00", -102_249, "broker");
        // Open: sent, never recorded arriving.
        leg(&conn, "out-3", "2026-09-30", 113_041, "bank");
        // Too far apart to be one transfer.
        leg(&conn, "out-4", "2024-09-15", 100, "bank");
        leg(&conn, "in-4", "2025-02-01", -100, "broker");

        let check = fetch_transit_check_inner(&conn, d("2026-10-24")).unwrap();
        assert_eq!(check.account_name.as_deref(), Some("Transit"));
        let open: Vec<&str> = check.open_legs.iter().map(|l| l.tx_guid.as_str()).collect();
        assert_eq!(open, ["out-4", "in-4", "out-3"]);
        let out3 = &check.open_legs[2];
        assert_eq!(out3.amount, Units::new(11_304_100));
        assert_eq!(out3.counter_account.as_deref(), Some("Santander"));
        assert_eq!(out3.days_open, 24);
        assert_eq!(check.open_total, Units::new(11_304_100));
    }

    #[test]
    fn each_leg_pairs_only_once() {
        let conn = setup();
        leg(&conn, "a", "2026-09-01", 5_000, "bank");
        leg(&conn, "b", "2026-09-01", 5_000, "bank");
        leg(&conn, "c", "2026-09-02", -5_000, "broker");
        let check = fetch_transit_check_inner(&conn, d("2026-09-03")).unwrap();
        assert_eq!(check.open_legs.len(), 1);
        assert_eq!(check.open_total, Units::new(500_000));
    }

    #[test]
    fn future_legs_and_unset_setting_are_ignored() {
        let conn = setup();
        leg(&conn, "future", "2099-01-01", 5_000, "bank");
        let check = fetch_transit_check_inner(&conn, d("2026-09-03")).unwrap();
        assert!(check.open_legs.is_empty());

        conn.execute(
            "UPDATE app_settings SET value = '' WHERE key = 'transit_account'",
            [],
        )
        .unwrap();
        let off = fetch_transit_check_inner(&conn, d("2026-09-03")).unwrap();
        assert_eq!(off.account_guid, None);
    }

    #[test]
    fn expired_leg_does_not_block_newer_same_value_pair_and_keeps_counter_accounts() {
        let conn = setup();
        // Old +50 expires (>14 days before in-2), newer +50 pairs with in-2.
        leg(&conn, "old-out", "2026-08-01", 5_000, "bank");
        leg(&conn, "new-out", "2026-08-20", 5_000, "bank");
        leg(&conn, "in-2", "2026-08-22", -5_000, "broker");

        let check = fetch_transit_check_inner(&conn, d("2026-08-25")).unwrap();
        assert_eq!(check.open_legs.len(), 1);
        assert_eq!(check.open_legs[0].tx_guid, "old-out");
        assert_eq!(
            check.open_legs[0].counter_account.as_deref(),
            Some("Santander")
        );
        assert_eq!(check.open_total, Units::new(500_000));
    }
}
