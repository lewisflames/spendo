//! Exchange rates from the European Central Bank's euro foreign exchange
//! reference rates: a free, documented feed of how many units of about thirty
//! currencies one euro buys, published each TARGET business day, with history
//! back to 1999.
//!
//! Every rate is quoted against the euro, so any other pair is a cross rate
//! through it (see [`EcbRates::cross_rates`]). The feed is one document for
//! every currency: [`Ecb`] downloads it at most once per refresh, the last 90
//! days first and the full history only when a pair needs older days.

use chrono::NaiveDate;
use std::borrow::Cow;
use tokio::sync::OnceCell;

use crate::db;
use crate::price_source::{FetchedHistory, PriceSource};

const RECENT_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml";
const FULL_URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.xml";
const CONNECT_TIMEOUT_SECS: u64 = 10;
/// The last 90 days are about 70 KB.
const RECENT_TIMEOUT_SECS: u64 = 15;
/// The full history is about 8 MB.
const FULL_TIMEOUT_SECS: u64 = 120;

static HTTP_CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

fn http_client() -> Result<&'static reqwest::Client, String> {
    if let Some(client) = HTTP_CLIENT.get() {
        return Ok(client);
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .user_agent(concat!("Spendo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;
    // `set` only fails if another thread won the race; reuse its client then.
    let _ = HTTP_CLIENT.set(client);
    HTTP_CLIENT
        .get()
        .ok_or_else(|| "Failed to create HTTP client".to_string())
}

/// Three-letter uppercase ISO currency code stored inline without heap allocation.
type CurrencyCode = [u8; 3];

fn parse_currency_code(s: &str) -> Option<CurrencyCode> {
    let bytes = s.as_bytes();
    if bytes.len() == 3 && bytes.iter().all(u8::is_ascii_uppercase) {
        Some([bytes[0], bytes[1], bytes[2]])
    } else {
        None
    }
}

fn day_rate(day: &[(CurrencyCode, f64)], code: CurrencyCode) -> Option<f64> {
    day.binary_search_by_key(&code, |(c, _)| *c)
        .ok()
        .map(|i| day[i].1)
}

/// One reference-rate feed: per day (oldest first), sorted units of each
/// currency one euro buys.
#[derive(Debug, Clone, PartialEq)]
pub struct EcbRates {
    days: Vec<(NaiveDate, Vec<(CurrencyCode, f64)>)>,
}

impl EcbRates {
    /// Parse the feed's XML (`eurofxref-hist*.xml`): a `Cube` per day with a
    /// `time`, holding a `Cube` per currency with its `rate`. Anything else
    /// that doesn't fit (a rate outside a day, an unreadable date or rate, a
    /// repeated day or currency, no days at all) is an error rather than a
    /// guess.
    pub fn parse(xml: &str) -> Result<EcbRates, String> {
        let xml = strip_comments(xml)?;
        let mut days: Vec<(NaiveDate, Vec<(CurrencyCode, f64)>)> = Vec::new();
        let mut rest: &str = xml.as_ref();
        while let Some(start) = rest.find("<Cube") {
            let after = &rest[start + "<Cube".len()..];
            // `<CubeX` would be another element.
            if !after.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
                rest = after;
                continue;
            }
            let end = after
                .find('>')
                .ok_or_else(|| "The ECB sent a cut-off feed".to_string())?;
            let attrs = parse_attributes(after[..end].trim_end_matches('/'))?;
            rest = &after[end + 1..];

            let get = |name: &str| attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
            match (get("time"), get("currency"), get("rate")) {
                (None, None, None) => {}
                (Some(time), None, None) => {
                    let date = NaiveDate::parse_from_str(time, "%Y-%m-%d")
                        .map_err(|_| format!("The ECB sent an unreadable date ({time})"))?;
                    days.push((date, Vec::new()));
                }
                (None, Some(currency), Some(rate)) => {
                    let Some(code) = parse_currency_code(currency) else {
                        return Err(format!("The ECB sent an unknown currency ({currency})"));
                    };
                    let rate: f64 = rate
                        .parse()
                        .ok()
                        .filter(|r: &f64| r.is_finite() && *r > 0.0)
                        .ok_or_else(|| format!("The ECB sent an unreadable rate for {currency}"))?;
                    let Some((_, day)) = days.last_mut() else {
                        return Err(format!("The ECB sent a {currency} rate without a date"));
                    };
                    if day.iter().any(|(c, _)| *c == code) {
                        return Err(format!("The ECB sent {currency} twice for one day"));
                    }
                    day.push((code, rate));
                }
                _ => return Err("The ECB sent a feed in an unknown shape".to_string()),
            }
        }
        if days.is_empty() {
            return Err("The ECB sent no rates".to_string());
        }
        for (_, day) in &mut days {
            day.sort_unstable_by_key(|(c, _)| *c);
        }
        days.sort_by_key(|(date, _)| *date);
        if days.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err("The ECB sent the same day twice".to_string());
        }
        Ok(EcbRates { days })
    }

    fn first_date(&self) -> Option<NaiveDate> {
        self.days.first().map(|(date, _)| *date)
    }

    /// Whether the ECB still publishes `currency`: the euro, or a currency on
    /// the feed's latest day. The history also holds currencies it stopped
    /// publishing (`TRL`, `BGN`…); those would freeze at their last rate, so
    /// they're left to another source.
    pub fn publishes(&self, currency: &str) -> bool {
        if currency == "EUR" {
            return true;
        }
        let Some(code) = parse_currency_code(currency) else {
            return false;
        };
        self.days
            .last()
            .is_some_and(|(_, day)| day_rate(day, code).is_some())
    }

    /// Price of one `from` in `to` on each day from `since` (every day when
    /// `None`) whose rates cover both: `rate(to) / rate(from)`, the euro
    /// being 1. Days missing either currency are left out.
    pub fn cross_rates(
        &self,
        from: &str,
        to: &str,
        since: Option<NaiveDate>,
    ) -> Vec<(NaiveDate, f64)> {
        enum Lookup {
            Eur,
            Code(CurrencyCode),
        }
        let resolve = |currency: &str| {
            if currency == "EUR" {
                Some(Lookup::Eur)
            } else {
                parse_currency_code(currency).map(Lookup::Code)
            }
        };
        let (Some(from), Some(to)) = (resolve(from), resolve(to)) else {
            return Vec::new();
        };
        let per_euro = |day: &[(CurrencyCode, f64)], lookup: &Lookup| match lookup {
            Lookup::Eur => Some(1.0),
            Lookup::Code(code) => day_rate(day, *code),
        };
        let start = since.map_or(0, |s| self.days.partition_point(|(date, _)| *date < s));
        self.days[start..]
            .iter()
            .filter_map(|(date, day)| {
                let rate = per_euro(day, &to)? / per_euro(day, &from)?;
                (rate.is_finite() && rate > 0.0).then_some((*date, rate))
            })
            .collect()
    }
}

/// `xml` without its `<!-- … -->` comments. Borrows `xml` untouched when there
/// are no comments (the common case for the ~8 MB full ECB history).
fn strip_comments(xml: &str) -> Result<Cow<'_, str>, String> {
    if !xml.contains("<!--") {
        return Ok(Cow::Borrowed(xml));
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find("-->")
            .ok_or_else(|| "The ECB sent a cut-off feed".to_string())?;
        rest = &rest[start + end + "-->".len()..];
    }
    out.push_str(rest);
    Ok(Cow::Owned(out))
}

/// `name="value"` pairs (single or double quotes) of one tag.
fn parse_attributes(s: &str) -> Result<Vec<(&str, &str)>, String> {
    let malformed = || "The ECB sent a feed in an unknown shape".to_string();
    let mut attrs = Vec::new();
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        let eq = rest.find('=').ok_or_else(malformed)?;
        let name = rest[..eq].trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(malformed());
        }
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
        let quote = quote.ok_or_else(malformed)?;
        let close = after[1..].find(quote).ok_or_else(malformed)?;
        attrs.push((name, &after[1..1 + close]));
        rest = after[close + 2..].trim_start();
    }
    Ok(attrs)
}

async fn download(url: &str, timeout_secs: u64) -> Result<EcbRates, String> {
    let response = http_client()?
        .get(url)
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the ECB (network hiccup: {e})"))?;
    if !response.status().is_success() {
        return Err(format!(
            "The ECB hiccupped (HTTP {}). Try again in a bit",
            response.status().as_u16()
        ));
    }
    let xml = response
        .text()
        .await
        .map_err(|e| format!("The ECB sent something odd: {e}"))?;
    // Offload parsing (~8 MB full feed) off the Tokio async worker thread.
    db::run_io(move || Ok(EcbRates::parse(&xml)))
        .await
        .map_err(|e| e.to_string())?
}

async fn load(url: &str, timeout_secs: u64) -> Result<EcbRates, String> {
    let result = download(url, timeout_secs).await;
    if let Err(e) = &result {
        log::warn!("ECB reference rates unavailable from {url}, using Yahoo instead: {e}");
    }
    result
}

/// The ECB as a [`PriceSource`] for currency pairs (`USD/EUR`: one US dollar
/// in euros). Holds the feeds it downloaded, so one value serves one refresh.
pub struct Ecb {
    recent: OnceCell<Result<EcbRates, String>>,
    full: OnceCell<Result<EcbRates, String>>,
}

impl Ecb {
    pub fn new() -> Ecb {
        Ecb {
            recent: OnceCell::new(),
            full: OnceCell::new(),
        }
    }

    /// The symbol for the price of one `from` in `to`.
    pub fn pair(from: &str, to: &str) -> String {
        format!("{from}/{to}")
    }

    async fn recent(&self) -> Result<&EcbRates, String> {
        self.recent
            .get_or_init(|| load(RECENT_URL, RECENT_TIMEOUT_SECS))
            .await
            .as_ref()
            .map_err(Clone::clone)
    }

    async fn full(&self) -> Result<&EcbRates, String> {
        self.full
            .get_or_init(|| load(FULL_URL, FULL_TIMEOUT_SECS))
            .await
            .as_ref()
            .map_err(Clone::clone)
    }
}

impl PriceSource for Ecb {
    fn name(&self) -> &'static str {
        "ECB"
    }

    /// Cross rates for a `FROM/TO` pair from the day of `period1` (every day
    /// since 1999 when `None`). An empty history is no error: the ECB has
    /// published nothing since. Pairs with a currency it doesn't publish fail,
    /// so the caller can ask another source.
    async fn fetch_history(
        &self,
        symbol: &str,
        period1: Option<i64>,
        _period2: i64,
    ) -> Result<FetchedHistory, String> {
        let (from, to) = symbol
            .split_once('/')
            .ok_or_else(|| format!("Not a currency pair: {symbol}"))?;
        let recent = self.recent().await?;
        if let Some(missing) = [from, to].into_iter().find(|c| !recent.publishes(c)) {
            return Err(format!("The ECB doesn't publish {missing}"));
        }
        let since = period1
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            .map(|dt| dt.date_naive());
        let rates = match (since, recent.first_date()) {
            (Some(since), Some(first)) if since >= first => recent,
            _ => self.full().await?,
        };
        let prices = rates
            .cross_rates(from, to, since)
            .into_iter()
            .filter_map(|(date, rate)| {
                date.and_hms_opt(0, 0, 0)
                    .map(|t| (t.and_utc().timestamp(), rate))
            })
            .collect();
        Ok(FetchedHistory {
            prices,
            currency: Some(to.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three trimmed days of the real feed (see the file's header).
    const FIXTURE: &str = include_str!("ecb/fixtures/eurofxref-hist.xml");

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    fn assert_rates(got: &[(NaiveDate, f64)], want: &[(&str, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for ((d, r), (wd, wr)) in got.iter().zip(want) {
            assert_eq!(*d, date(wd));
            assert!(close(*r, *wr), "{d}: {r} != {wr}");
        }
    }

    #[test]
    fn parses_the_feed_oldest_day_first() {
        let rates = EcbRates::parse(FIXTURE).unwrap();
        let days: Vec<_> = rates.days.iter().map(|(d, day)| (*d, day.len())).collect();
        assert_eq!(
            days,
            [
                (date("2026-12-08"), 6),
                (date("2026-12-09"), 4),
                (date("2026-12-10"), 5)
            ]
        );
        assert_eq!(day_rate(&rates.days[2].1, *b"USD"), Some(1.0855));
        assert_eq!(day_rate(&rates.days[0].1, *b"BGN"), Some(1.9558));
        assert_eq!(day_rate(&rates.days[1].1, *b"GBP"), None);
    }

    #[test]
    fn parses_the_single_line_feed_too() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref"><gesmes:subject>Reference rates</gesmes:subject><Cube><Cube time='2026-12-10'><Cube rate="1.0855" currency="USD"/></Cube></Cube></gesmes:Envelope>"#;
        assert!(matches!(strip_comments(xml).unwrap(), Cow::Borrowed(_)));
        let rates = EcbRates::parse(xml).unwrap();
        assert_eq!(rates.days.len(), 1);
        assert_eq!(day_rate(&rates.days[0].1, *b"USD"), Some(1.0855));
    }

    #[test]
    fn refuses_feeds_it_cannot_read() {
        let day = |inner: &str| format!("<Cube><Cube time=\"2026-12-10\">{inner}</Cube></Cube>");
        for (xml, why) in [
            (String::new(), "no rates"),
            (
                "<Cube><Cube currency=\"USD\" rate=\"1.1\"/></Cube>".to_string(),
                "without a date",
            ),
            (
                day("<Cube currency=\"USD\" rate=\"abc\"/>"),
                "unreadable rate",
            ),
            (
                day("<Cube currency=\"USD\" rate=\"0\"/>"),
                "unreadable rate",
            ),
            (
                day("<Cube currency=\"USD\" rate=\"NaN\"/>"),
                "unreadable rate",
            ),
            (
                day("<Cube currency=\"usd\" rate=\"1.1\"/>"),
                "unknown currency",
            ),
            (
                day("<Cube currency=\"USD\" rate=\"1.1\"/><Cube currency=\"USD\" rate=\"1.2\"/>"),
                "twice",
            ),
            (day("<Cube currency=\"USD\"/>"), "unknown shape"),
            (day("<Cube currency=USD rate=\"1.1\"/>"), "unknown shape"),
            (
                "<Cube><Cube time=\"2026-13-01\"></Cube></Cube>".to_string(),
                "unreadable date",
            ),
            (format!("{}{}", day(""), day("")), "same day twice"),
            ("<Cube><Cube time=\"2026-12-10\"".to_string(), "cut-off"),
            ("<!-- <Cube time=\"2026-12-10\">".to_string(), "cut-off"),
        ] {
            let err = EcbRates::parse(&xml).unwrap_err();
            assert!(err.contains(why), "{xml}: {err}");
        }
    }

    #[test]
    fn publishes_only_what_the_latest_day_has() {
        let rates = EcbRates::parse(FIXTURE).unwrap();
        assert!(rates.publishes("EUR"));
        assert!(rates.publishes("USD"));
        assert!(rates.publishes("GBP"));
        // In the history, but no longer published.
        assert!(!rates.publishes("BGN"));
        assert!(!rates.publishes("ARS"));
    }

    #[test]
    fn cross_rates_go_through_the_euro() {
        let rates = EcbRates::parse(FIXTURE).unwrap();
        // Into euros: the inverse of the reference rate.
        assert_rates(
            &rates.cross_rates("USD", "EUR", None),
            &[
                ("2026-12-08", 1.0 / 1.0846),
                ("2026-12-09", 1.0 / 1.088),
                ("2026-12-10", 1.0 / 1.0855),
            ],
        );
        // Out of euros: the reference rate itself.
        assert_rates(
            &rates.cross_rates("EUR", "SEK", None),
            &[
                ("2026-12-08", 11.2315),
                ("2026-12-09", 11.243),
                ("2026-12-10", 11.2745),
            ],
        );
        // Between two other currencies, skipping the day without GBP.
        assert_rates(
            &rates.cross_rates("USD", "GBP", None),
            &[
                ("2026-12-08", 0.8349 / 1.0846),
                ("2026-12-10", 0.83418 / 1.0855),
            ],
        );
        assert!(close(
            rates.cross_rates("JPY", "CHF", None)[2].1 * 174.98,
            0.9324
        ));
        // From a day on, inclusive.
        assert_rates(
            &rates.cross_rates("CHF", "EUR", Some(date("2026-12-09"))),
            &[("2026-12-09", 1.0 / 0.9303), ("2026-12-10", 1.0 / 0.9324)],
        );
        assert!(rates.cross_rates("ARS", "EUR", None).is_empty());
    }

    /// An `Ecb` with its feeds already loaded, so nothing reaches the network.
    fn offline(recent: Result<EcbRates, String>, full: Result<EcbRates, String>) -> Ecb {
        Ecb {
            recent: OnceCell::new_with(Some(recent)),
            full: OnceCell::new_with(Some(full)),
        }
    }

    fn ts(day: &str) -> i64 {
        date(day)
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp()
    }

    #[tokio::test]
    async fn fetches_pairs_from_the_recent_feed_and_history_only_when_needed() {
        let recent = EcbRates::parse(FIXTURE).unwrap();
        let mut older = recent.clone();
        older
            .days
            .insert(0, (date("2026-12-07"), vec![(*b"USD", 1.08)]));
        let ecb = offline(Ok(recent), Ok(older));

        // Up to date since the recent feed's first day: the recent feed.
        let got = ecb
            .fetch_history(&Ecb::pair("USD", "EUR"), Some(ts("2026-12-09")), 0)
            .await
            .unwrap();
        assert_eq!(got.currency.as_deref(), Some("EUR"));
        assert_eq!(
            got.prices,
            vec![
                (ts("2026-12-09"), 1.0 / 1.088),
                (ts("2026-12-10"), 1.0 / 1.0855)
            ]
        );
        // Never fetched, or older than it: the full history.
        assert_eq!(
            ecb.fetch_history("USD/EUR", None, 0)
                .await
                .unwrap()
                .prices
                .len(),
            4
        );
        assert_eq!(
            ecb.fetch_history("USD/EUR", Some(ts("2026-12-07")), 0)
                .await
                .unwrap()
                .prices[0],
            (ts("2026-12-07"), 1.0 / 1.08)
        );
        // Nothing new since is no error.
        assert!(ecb
            .fetch_history("USD/EUR", Some(ts("2026-12-11")), 0)
            .await
            .unwrap()
            .prices
            .is_empty());
        // Currencies it doesn't publish (any more) are left to others.
        assert!(ecb
            .fetch_history("BGN/EUR", None, 0)
            .await
            .unwrap_err()
            .contains("BGN"));
        assert!(ecb
            .fetch_history("USD/ARS", None, 0)
            .await
            .unwrap_err()
            .contains("ARS"));
        assert!(ecb.fetch_history("USDEUR=X", None, 0).await.is_err());
    }

    #[tokio::test]
    async fn a_feed_that_failed_fails_every_pair() {
        let ecb = offline(Err("offline".to_string()), Err("offline".to_string()));
        let got = ecb.fetch_history("USD/EUR", None, 0).await;
        assert_eq!(got.unwrap_err(), "offline");
        // The full history is only asked for once the recent feed allows it.
        let recent = EcbRates::parse(FIXTURE).unwrap();
        let ecb = offline(Ok(recent), Err("offline".to_string()));
        let got = ecb.fetch_history("USD/EUR", None, 0).await;
        assert_eq!(got.unwrap_err(), "offline");
    }
}
