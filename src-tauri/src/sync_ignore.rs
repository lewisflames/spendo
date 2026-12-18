//! Does Syncthing ignore the open book's rollback journal?
//!
//! While a write is in flight, `<book>-journal` holds the pages it replaces.
//! If a sync tool ships that journal to another device without the matching
//! book file, SQLite there treats it as a hot journal and rolls pages of one
//! version back onto a file from another. Syncthing reads its ignore patterns
//! from `.stignore` at the folder root, so this module finds that file and
//! evaluates its patterns against the journal's path.
//!
//! The check is a hint, not a guarantee: it understands plain globs (`*`,
//! `**`, `?`, `[…]`, `{a,b}`), leading `/` anchors and the `!`, `(?i)` and
//! `(?d)` prefixes. Whenever it can't be sure (an `#include`, a negation that
//! matches the journal, a pattern it can't parse) it stays quiet rather than
//! guess. Nothing here writes the ignore file.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use crate::db::{self, AppError, AppState};

const IGNORE_FILE: &str = ".stignore";
/// Syncthing's marker directory at a folder root.
const FOLDER_MARKER: &str = ".stfolder";
/// Brace alternatives expanded per pattern before giving up on it.
const MAX_ALTERNATIVES: usize = 256;
/// Maximum brace nesting (and expansion recursion) depth before giving up.
const MAX_BRACE_DEPTH: usize = 16;
/// A larger ignore file isn't read: it's not something a person wrote.
const MAX_IGNORE_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct JournalIgnoreWarning {
    /// The `.stignore` that lets the journal sync.
    pub ignore_file: String,
    /// The line to add to it.
    pub line: String,
}

/// What the ignore patterns say about the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ignored,
    /// No pattern matches: the journal syncs.
    Synced,
    /// The file uses something this check can't evaluate.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Lit(char),
    /// `?`: one character other than `/`.
    One,
    /// `*`: any run without `/`.
    Star,
    /// `**`: any run, `/` included.
    Super,
    /// `[…]`: one character in (or, negated, outside) the ranges.
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

struct Rule {
    negated: bool,
    /// Matched against the lowercased path (`(?i)`, or the platform default).
    folds: bool,
    globs: Vec<Vec<Tok>>,
}

/// Expand `{a,b}` alternatives (nested too) into separate patterns. `None`
/// for an unbalanced brace, excessive nesting/recursion, or too many alternatives.
fn expand_braces(pattern: &str, escapes: bool) -> Option<Vec<String>> {
    expand_braces_inner(pattern, escapes, 0)
}

fn expand_braces_inner(pattern: &str, escapes: bool, recursion: usize) -> Option<Vec<String>> {
    if recursion > MAX_BRACE_DEPTH {
        return None;
    }
    let chars: Vec<char> = pattern.chars().collect();
    // The first top-level `{` and its matching `}`.
    let mut open = None;
    let mut depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if escapes => i += 1,
            '{' => {
                if depth == 0 {
                    open = Some(i);
                }
                depth += 1;
                if depth > MAX_BRACE_DEPTH {
                    return None;
                }
            }
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let start = open?;
                    let prefix: String = chars[..start].iter().collect();
                    let suffix: String = chars[i + 1..].iter().collect();
                    let alts = split_alternatives(&chars[start + 1..i], escapes);
                    if alts.len() > MAX_ALTERNATIVES {
                        return None;
                    }
                    let mut out = Vec::new();
                    for alt in alts {
                        for tail in expand_braces_inner(
                            &format!("{prefix}{alt}{suffix}"),
                            escapes,
                            recursion + 1,
                        )? {
                            out.push(tail);
                            if out.len() > MAX_ALTERNATIVES {
                                return None;
                            }
                        }
                    }
                    return Some(out);
                }
            }
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then(|| vec![pattern.to_string()])
}

/// Split a brace body on its top-level commas.
fn split_alternatives(body: &[char], escapes: bool) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut depth = 0usize;
    let mut i = 0;
    while i < body.len() {
        let c = body[i];
        let last = parts.last_mut().expect("parts is never empty");
        match c {
            '\\' if escapes && i + 1 < body.len() => {
                last.push(c);
                last.push(body[i + 1]);
                i += 1;
            }
            '{' => {
                depth += 1;
                last.push(c);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                last.push(c);
            }
            ',' if depth == 0 => parts.push(String::new()),
            _ => last.push(c),
        }
        i += 1;
    }
    parts
}

/// Tokenize one brace-free glob. `None` for an unclosed `[` or a dangling `\`.
fn tokenize(glob: &str, escapes: bool) -> Option<Vec<Tok>> {
    let chars: Vec<char> = glob.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if escapes => {
                toks.push(Tok::Lit(*chars.get(i + 1)?));
                i += 1;
            }
            '*' if chars.get(i + 1) == Some(&'*') => {
                match toks.last_mut() {
                    Some(Tok::Super) => {}
                    Some(last @ Tok::Star) => *last = Tok::Super,
                    _ => toks.push(Tok::Super),
                }
                i += 1;
            }
            '*' => {
                if !matches!(toks.last(), Some(Tok::Star | Tok::Super)) {
                    toks.push(Tok::Star);
                }
            }
            '?' => toks.push(Tok::One),
            '[' => {
                let mut j = i + 1;
                let negated = matches!(chars.get(j), Some('!' | '^'));
                if negated {
                    j += 1;
                }
                let mut ranges = Vec::new();
                loop {
                    let c = *chars.get(j)?;
                    if c == ']' && !ranges.is_empty() {
                        break;
                    }
                    let c = if c == '\\' && escapes {
                        j += 1;
                        *chars.get(j)?
                    } else {
                        c
                    };
                    if chars.get(j + 1) == Some(&'-') && chars.get(j + 2).is_some_and(|&e| e != ']')
                    {
                        ranges.push((c, chars[j + 2]));
                        j += 3;
                    } else {
                        ranges.push((c, c));
                        j += 1;
                    }
                }
                toks.push(Tok::Class { negated, ranges });
                i = j;
            }
            c => toks.push(Tok::Lit(c)),
        }
        i += 1;
    }
    Some(toks)
}

/// Iterative O(|toks| * |s|) two-row DP glob matcher (no exponential
/// backtracking on repeated `*`/`**` wildcards).
fn matches(toks: &[Tok], s: &[char]) -> bool {
    let n = s.len();
    let mut prev = vec![false; n + 1];
    let mut curr = vec![false; n + 1];
    prev[0] = true;

    for tok in toks {
        match tok {
            Tok::Super => {
                let mut seen = false;
                for j in 0..=n {
                    seen |= prev[j];
                    curr[j] = seen;
                }
            }
            Tok::Star => {
                curr[0] = prev[0];
                for j in 1..=n {
                    curr[j] = if s[j - 1] == '/' {
                        prev[j]
                    } else {
                        prev[j] || curr[j - 1]
                    };
                }
            }
            Tok::Lit(_) | Tok::One | Tok::Class { .. } => {
                curr[0] = false;
                for j in 1..=n {
                    let c = s[j - 1];
                    let hit = match tok {
                        Tok::Lit(l) => *l == c,
                        Tok::One => c != '/',
                        Tok::Class { negated, ranges } => {
                            c != '/'
                                && ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *negated
                        }
                        Tok::Star | Tok::Super => unreachable!(),
                    };
                    curr[j] = prev[j - 1] && hit;
                }
            }
        }
        std::mem::swap(&mut prev, &mut curr);
        if !prev.iter().any(|&v| v) {
            return false;
        }
    }

    prev[n]
}

/// Parse one `.stignore` line the way Syncthing does. `Ok(None)` for blank
/// lines and comments, `Err(())` for what this check can't evaluate.
fn parse_line(line: &str, fold_by_default: bool) -> Result<Option<Rule>, ()> {
    let mut line = line.trim();
    if line.is_empty() || line.starts_with("//") {
        return Ok(None);
    }
    let (mut negated, mut fold) = (false, fold_by_default);
    loop {
        if let Some(rest) = line.strip_prefix('!') {
            negated = true;
            line = rest;
        } else if let Some(rest) = line.strip_prefix("(?i)") {
            fold = true;
            line = rest;
        } else if let Some(rest) = line.strip_prefix("(?d)") {
            line = rest;
        } else {
            break;
        }
    }
    // `#include` pulls in other files, `#escape` changes the escape character.
    if line.starts_with('#') {
        return Err(());
    }
    if line.is_empty() {
        return Ok(None);
    }
    let escapes = !cfg!(windows);
    let line = if escapes {
        line.to_string()
    } else {
        line.replace('\\', "/")
    };
    let line = if fold { line.to_lowercase() } else { line };

    // A name also covers everything beneath it.
    let bases = if line.ends_with("/**") {
        vec![line]
    } else if line.ends_with('/') {
        vec![format!("{line}**")]
    } else {
        vec![line.clone(), format!("{line}/**")]
    };
    let mut globs = Vec::new();
    for base in bases {
        // A leading `/` anchors at the folder root; anything else matches at
        // any depth.
        let anchored = match base.strip_prefix('/') {
            Some(rest) => vec![rest.to_string()],
            None if base.starts_with("**/") => vec![base],
            None => vec![base.clone(), format!("**/{base}")],
        };
        for pattern in anchored {
            for glob in expand_braces(&pattern, escapes).ok_or(())? {
                globs.push(tokenize(&glob, escapes).ok_or(())?);
            }
        }
    }
    Ok(Some(Rule {
        negated,
        folds: fold,
        globs,
    }))
}

/// Evaluate `.stignore` text against `rel`, a `/`-separated path from the
/// folder root. The first matching pattern decides, as in Syncthing.
fn evaluate(text: &str, rel: &str, fold_by_default: bool) -> Verdict {
    let exact: Vec<char> = rel.chars().collect();
    let folded: Vec<char> = rel.to_lowercase().chars().collect();
    // Anything unparseable fails the whole file in Syncthing, so a later
    // `#include` still makes the verdict unknown.
    let mut rules = Vec::new();
    for line in text.lines() {
        match parse_line(line, fold_by_default) {
            Ok(Some(rule)) => rules.push(rule),
            Ok(None) => {}
            Err(()) => return Verdict::Unknown,
        }
    }
    for rule in rules {
        let path = if rule.folds { &folded } else { &exact };
        if rule.globs.iter().any(|g| matches(g, path)) {
            // A negation re-includes the journal on purpose, or through a
            // pattern this check reads differently: either way, don't guess.
            return if rule.negated {
                Verdict::Unknown
            } else {
                Verdict::Ignored
            };
        }
    }
    Verdict::Synced
}

/// The `.stignore` governing `dir`: the nearest one up the tree, stopping at
/// a Syncthing folder root (`.stfolder`) that has none. Returns the root and
/// the file.
fn find_ignore_file(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for ancestor in dir.ancestors() {
        let file = ancestor.join(IGNORE_FILE);
        if file.is_file() {
            return Some((ancestor.to_path_buf(), file));
        }
        if ancestor.join(FOLDER_MARKER).exists() {
            return None;
        }
    }
    None
}

/// The line that ignores this book's journal: by extension when it has a
/// plain one (`*.spendo-journal`), every journal otherwise.
fn suggested_line(book: &Path) -> String {
    match book.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric()) => {
            format!("(?d)*.{ext}-journal")
        }
        _ => "(?d)*-journal".to_string(),
    }
}

/// A warning when `book` sits in a Syncthing folder whose `.stignore` lets
/// its journal sync. Missing files, unreadable ones and patterns this check
/// can't evaluate give none.
pub(crate) fn check_book(book: &Path, fold_by_default: bool) -> Option<JournalIgnoreWarning> {
    // Syncthing sees the real path, not a symlink to it.
    let book = std::fs::canonicalize(book).unwrap_or_else(|_| book.to_path_buf());
    let (root, ignore_file) = find_ignore_file(book.parent()?)?;
    if std::fs::metadata(&ignore_file).ok()?.len() > MAX_IGNORE_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&ignore_file).ok()?;
    let mut rel: Vec<String> = book
        .strip_prefix(&root)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_str().map(str::to_string))
        .collect::<Option<_>>()?;
    let journal = format!("{}-journal", rel.pop()?);
    rel.push(journal);
    match evaluate(&text, &rel.join("/"), fold_by_default) {
        Verdict::Synced => Some(JournalIgnoreWarning {
            ignore_file: ignore_file.to_string_lossy().to_string(),
            line: suggested_line(&book),
        }),
        Verdict::Ignored | Verdict::Unknown => None,
    }
}

/// Syncthing matches case-insensitively by default on macOS and Windows.
const FOLDS_BY_DEFAULT: bool = cfg!(any(target_os = "macos", windows));

/// A warning when Syncthing would sync the open book's journal; `null`
/// without a book, a `.stignore`, or when the journal is ignored.
#[tauri::command]
#[specta::specta]
pub async fn check_journal_ignore(
    state: State<'_, AppState>,
) -> Result<Option<JournalIgnoreWarning>, AppError> {
    let Some(book) = db::lock(&state.db_path).clone() else {
        return Ok(None);
    };
    db::run_io(move || Ok(check_book(&book, FOLDS_BY_DEFAULT))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOURNAL: &str = "Finance/home.spendo-journal";

    fn verdict(text: &str) -> Verdict {
        evaluate(text, JOURNAL, false)
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spendo-stignore-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_suggested_line_and_its_prefixes_ignore_the_journal() {
        for text in [
            "(?d)*.spendo-journal",
            "*.spendo-journal",
            "(?i)(?d)*.SPENDO-JOURNAL",
            "(?d)(?i)*.Spendo-Journal",
            "  (?d)*.spendo-journal  ",
        ] {
            assert_eq!(verdict(text), Verdict::Ignored, "{text}");
        }
    }

    #[test]
    fn without_a_matching_pattern_the_journal_syncs() {
        for text in [
            "",
            "// (?d)*.spendo-journal",
            "(?d)*.spendo-wal\n(?d)*.spendo-shm",
            "*.SPENDO-JOURNAL",
            "/home.spendo-journal",
            "Other/**",
            "*.spendo",
        ] {
            assert_eq!(verdict(text), Verdict::Synced, "{text:?}");
        }
    }

    #[test]
    fn case_folds_by_default_where_syncthing_does() {
        assert_eq!(
            evaluate("*.SPENDO-JOURNAL", JOURNAL, true),
            Verdict::Ignored
        );
        assert_eq!(
            evaluate("*.SPENDO-JOURNAL", JOURNAL, false),
            Verdict::Synced
        );
    }

    #[test]
    fn globs_anchors_and_directories() {
        for text in [
            "home.spendo-journal",
            "/Finance/home.spendo-journal",
            "Finance",
            "/Finance/",
            "Finance/**",
            "**/*-journal",
            "*-journal",
            "home.spendo-journa?",
            "*.spendo-[jw]*",
            "*.spendo-{wal,shm,journal}",
            "*.{spendo,db}-{journal,wal}",
            "*.spendo-[!x]ournal",
            "*.spendo-[a-z]ournal",
            "*.spendo\\-journal",
        ] {
            assert_eq!(verdict(text), Verdict::Ignored, "{text}");
        }
        for text in [
            "/*.spendo-journal",
            "*/home.spendo-journal/x",
            "home.spendo-[!j]ournal",
            "?.spendo-journal",
        ] {
            assert_eq!(verdict(text), Verdict::Synced, "{text}");
        }
    }

    #[test]
    fn first_match_wins_and_negations_are_not_guessed() {
        assert_eq!(verdict("!*.txt\n*.spendo-journal"), Verdict::Ignored);
        assert_eq!(
            verdict("*.spendo-journal\n!*.spendo-journal"),
            Verdict::Ignored
        );
        assert_eq!(
            verdict("!home.spendo-journal\n*.spendo-journal"),
            Verdict::Unknown
        );
        assert_eq!(verdict("!Finance\n*"), Verdict::Unknown);
    }

    #[test]
    fn includes_and_broken_patterns_are_unknown() {
        for text in [
            "#include more-ignores.txt",
            "*.spendo-journal\n#include more.txt",
            "#escape=|",
            "*.spendo-{journal",
            "*.spendo-[journal",
        ] {
            assert_eq!(verdict(text), Verdict::Unknown, "{text}");
        }
    }

    #[test]
    fn suggested_line_matches_the_books_journal() {
        for name in [
            "home.spendo",
            "Home.SPENDO",
            "home",
            "home.v2.db",
            "weird.ext!",
        ] {
            let book = Path::new("/sync").join(name);
            let rel = format!("{name}-journal");
            let line = suggested_line(&book);
            assert_eq!(
                evaluate(&line, &rel, false),
                Verdict::Ignored,
                "{name}: {line}"
            );
        }
        assert_eq!(
            suggested_line(Path::new("/s/home.spendo")),
            "(?d)*.spendo-journal"
        );
    }

    #[test]
    fn checks_the_stignore_at_the_folder_root() {
        let root = tmp_dir("root");
        std::fs::create_dir_all(root.join(".stfolder")).unwrap();
        let dir = root.join("Finance");
        std::fs::create_dir_all(&dir).unwrap();
        let book = dir.join("home.spendo");
        std::fs::write(&book, b"").unwrap();

        // No `.stignore`: nothing to read, no warning.
        assert_eq!(check_book(&book, false), None);

        let ignore = root.join(IGNORE_FILE);
        std::fs::write(&ignore, "(?d)*.spendo-wal\n").unwrap();
        let warning = check_book(&book, false).unwrap();
        assert_eq!(warning.line, "(?d)*.spendo-journal");
        assert_eq!(
            Path::new(&warning.ignore_file),
            std::fs::canonicalize(&ignore).unwrap()
        );

        // Adding the suggested line clears it.
        std::fs::write(&ignore, format!("(?d)*.spendo-wal\n{}\n", warning.line)).unwrap();
        assert_eq!(check_book(&book, false), None);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stops_at_a_folder_root_without_an_ignore_file() {
        let outer = tmp_dir("outer");
        std::fs::write(outer.join(IGNORE_FILE), "*.txt\n").unwrap();
        let root = outer.join("Sync");
        std::fs::create_dir_all(root.join(".stfolder")).unwrap();
        let book = root.join("home.spendo");
        std::fs::write(&book, b"").unwrap();

        // The outer `.stignore` belongs to no folder this book is in.
        assert_eq!(check_book(&book, false), None);

        std::fs::remove_dir_all(&outer).unwrap();
    }

    #[test]
    fn tokenize_collapses_consecutive_wildcards() {
        assert_eq!(tokenize("***", true), Some(vec![Tok::Super]));
        assert_eq!(tokenize("****", true), Some(vec![Tok::Super]));
        assert_eq!(
            tokenize("a***b", true),
            Some(vec![Tok::Lit('a'), Tok::Super, Tok::Lit('b')])
        );
        assert_eq!(
            tokenize("**/**", true),
            Some(vec![Tok::Super, Tok::Lit('/'), Tok::Super])
        );
    }

    #[test]
    fn pathological_wildcard_patterns_and_deep_braces_finish_immediately() {
        // Patterns that caused exponential backtracking in the old recursive matcher.
        let long_path = format!(
            "{}/abcdefabcdefabcdefabcdefabcdef.spendo-journal",
            "dir/".repeat(25)
        );
        for pattern in [
            "**/*a*b*c*d*e*f*x",
            "**/*a*a*a*a*a*a*a*a*a*a*x",
            "***/*a**b**c**d**e**f*x",
            "**/a/**/b/**/c/**/d/**/e/**/f/**/x",
        ] {
            assert_eq!(
                evaluate(pattern, &long_path, false),
                Verdict::Synced,
                "{pattern}"
            );
        }
        // Positive match with many wildcards still succeeds.
        assert_eq!(
            evaluate("**/*a*b*c*d*e*f*.spendo-journal", &long_path, false),
            Verdict::Ignored
        );

        // Deeply nested braces and long sequential brace chains bail out safely
        // as Unknown instead of overflowing the stack.
        let deeply_nested = format!(
            "{}journal{}",
            "{".repeat(MAX_BRACE_DEPTH + 10),
            "}".repeat(MAX_BRACE_DEPTH + 10)
        );
        assert_eq!(verdict(&deeply_nested), Verdict::Unknown);

        let many_groups = "{a}".repeat(MAX_BRACE_DEPTH + 10);
        assert_eq!(verdict(&many_groups), Verdict::Unknown);

        let many_alts = format!("{{{}}}", vec!["a"; MAX_ALTERNATIVES + 5].join(","));
        assert_eq!(verdict(&many_alts), Verdict::Unknown);
    }
}
