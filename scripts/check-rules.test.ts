import { describe, expect, it } from 'vitest';
import { checkRouteFile, checkRust, lexRust } from './check-rules';

const rules = (file: string, source: string) =>
  checkRust(file, source).map((p) => `${p.line} ${p.rule}`);

describe('lexRust', () => {
  it('finds plain, escaped, raw and byte string literals', () => {
    const { literals } = lexRust(
      'let a = "x \\" y";\nlet b = r#"has "quotes""#;\nlet c = br"raw";\nlet d = b"bytes";'
    );
    expect(literals.map((l) => l.text)).toEqual(['x \\" y', 'has "quotes"', 'raw', 'bytes']);
  });

  it('skips char literals and lifetimes', () => {
    const { literals } = lexRust(
      "fn f<'a>(s: &'a str) -> char { if s == \"q\" { '\"' } else { '\\'' } }"
    );
    expect(literals.map((l) => l.text)).toEqual(['q']);
  });

  it('keeps comments out of literals and counts lines through them', () => {
    const { literals, comments } = lexRust(
      '// "not a literal"\n/* outer /* nested */ "still a comment" */\nlet a = "x";'
    );
    expect(literals).toEqual([{ line: 3, text: 'x' }]);
    expect(comments.map((c) => c.line)).toEqual([1, 2]);
  });
});

describe('checkRust', () => {
  it('reports a hand-written visibility window outside utils.rs', () => {
    const sql = `let q = "SELECT 1\n WHERE t.post_date < date('now', 'localtime', '+1 day')";`;
    expect(rules('src-tauri/src/accounts.rs', sql)).toEqual(['2 visibility-predicate']);
    expect(rules('src-tauri/src/utils.rs', sql)).toEqual([]);
    expect(rules('src-tauri/src/a.rs', `"t.post_date <= date('now')"`)).toEqual([
      '1 visibility-predicate'
    ]);
    // Mixed-case SQL is caught too.
    expect(
      rules('src-tauri/src/accounts.rs', `"WHERE t.POST_DATE < DATE('NOW', 'localtime', '+1 day')"`)
    ).toEqual(['1 visibility-predicate']);
    expect(rules('src-tauri/src/a.rs', `"t.post_date <= Date('now')"`)).toEqual([
      '1 visibility-predicate'
    ]);
    // Exemptions match repo-relative paths, not basenames in nested modules.
    expect(rules('src-tauri/src/sub/utils.rs', sql)).toEqual(['2 visibility-predicate']);
    // A schedule's due date isn't the visibility window.
    expect(rules('src-tauri/src/nav.rs', `"next_due <= date('now', 'localtime')"`)).toEqual([]);
  });

  it('reports reads of the prices table outside the price modules', () => {
    expect(rules('src-tauri/src/home.rs', '"SELECT value_num FROM prices p"')).toEqual([
      '1 prices-table'
    ]);
    expect(rules('src-tauri/src/home.rs', '"select value_num from prices p"')).toEqual([
      '1 prices-table'
    ]);
    expect(rules('src-tauri/src/home.rs', '"SELECT 1 FROM x join Prices p ON 1"')).toEqual([
      '1 prices-table'
    ]);
    expect(rules('src-tauri/src/home.rs', `"DELETE FROM prices WHERE guid = 'p1'"`)).toEqual([]);
    expect(rules('src-tauri/src/home.rs', `"delete from prices where guid = 'p1'"`)).toEqual([]);
    expect(rules('src-tauri/src/home.rs', '"SELECT 1 FROM {DAY_PRICES} p"')).toEqual([]);
    expect(rules('src-tauri/src/fx.rs', '"SELECT 1 FROM prices"')).toEqual([]);
    expect(rules('src-tauri/src/prices/cache.rs', '"SELECT 1 FROM prices"')).toEqual([]);
    expect(rules('src-tauri/src/sub/prices.rs', '"SELECT 1 FROM prices"')).toEqual([
      '1 prices-table'
    ]);
  });

  it('reports manual transaction statements outside db.rs', () => {
    expect(
      rules('src-tauri/src/a.rs', 'conn.execute_batch("BEGIN; INSERT INTO t VALUES (1);")')
    ).toEqual(['1 manual-transaction']);
    expect(rules('src-tauri/src/a.rs', 'conn.execute_batch("begin immediate;")')).toEqual([
      '1 manual-transaction'
    ]);
    expect(
      rules('src-tauri/src/a.rs', 'conn.execute_batch("UPDATE t SET x = 1;\n commit")')
    ).toEqual(['2 manual-transaction']);
    expect(rules('src-tauri/src/a.rs', 'conn.execute_batch("savepoint s1; release s1")')).toEqual([
      '1 manual-transaction'
    ]);
    expect(rules('src-tauri/src/a.rs', 'x.expect("commit runs")')).toEqual([]);
    expect(rules('src-tauri/src/db.rs', 'conn.execute_batch("ROLLBACK")')).toEqual([]);
    expect(rules('src-tauri/src/sub/db.rs', 'conn.execute_batch("ROLLBACK")')).toEqual([
      '1 manual-transaction'
    ]);
    const trigger = '"CREATE TRIGGER t AFTER DELETE ON a\nBEGIN\n DELETE FROM b;\nEND;"';
    expect(rules('src-tauri/src/a.rs', trigger)).toEqual([]);
  });

  it('reports a switch to WAL', () => {
    expect(rules('src-tauri/src/a.rs', 'c.execute_batch("PRAGMA journal_mode = WAL;")')).toEqual([
      '1 no-wal'
    ]);
    expect(rules('src-tauri/src/a.rs', 'c.execute_batch("PRAGMA journal_mode = DELETE;")')).toEqual(
      []
    );
    expect(rules('src-tauri/src/a.rs', 'path.with_extension("spendo-wal")')).toEqual([]);
  });

  it('reports UNION ALL in a recursive CTE only', () => {
    const cte = '"WITH RECURSIVE sub AS (SELECT 1 UNION ALL SELECT 2) SELECT 1"';
    expect(rules('src-tauri/src/a.rs', cte)).toEqual(['1 recursive-union-all']);
    expect(rules('src-tauri/src/a.rs', cte.toLowerCase())).toEqual(['1 recursive-union-all']);
    expect(rules('src-tauri/src/a.rs', cte.replace('UNION ALL', 'UNION'))).toEqual([]);
    expect(rules('src-tauri/src/a.rs', '"SELECT 1 UNION ALL SELECT 2"')).toEqual([]);
  });

  it('keeps the smoke feature in lib.rs and smoke.rs', () => {
    const hook = '#[cfg(feature = "smoke")]\nfn hook() {}';
    expect(rules('src-tauri/src/books.rs', hook)).toEqual(['1 smoke-hooks']);
    expect(rules('src-tauri/src/sub/smoke.rs', hook)).toEqual(['1 smoke-hooks']);
    expect(rules('src-tauri/src/smoke.rs', hook)).toEqual([]);
    expect(rules('src-tauri/src/books.rs', '// cfg(feature = "smoke") lives in smoke.rs')).toEqual(
      []
    );
  });

  it('takes an allow with a reason on the literal line or the line above', () => {
    const above = '// lint-allow(prices-table): existence only\nlet q = "SELECT 1 FROM prices";';
    expect(rules('src-tauri/src/a.rs', above)).toEqual([]);
    const same = 'q("SELECT 1 FROM prices"); // lint-allow(prices-table): existence only';
    expect(rules('src-tauri/src/a.rs', same)).toEqual([]);
    const farAbove =
      '// lint-allow(prices-table): existence only\n\nlet q = "SELECT 1 FROM prices";';
    expect(rules('src-tauri/src/a.rs', farAbove)).toEqual(['1 lint-allow', '3 prices-table']);
  });

  it('refuses allows without a reason, for unknown rules or with nothing to allow', () => {
    expect(
      rules('src-tauri/src/a.rs', '// lint-allow(prices-table)\n"SELECT 1 FROM prices"')
    ).toEqual(['1 lint-allow']);
    expect(rules('src-tauri/src/a.rs', '// lint-allow(no-such-rule): because\n"x"')).toEqual([
      '1 lint-allow'
    ]);
    expect(rules('src-tauri/src/a.rs', '// lint-allow(prices-table): stale\n"SELECT 1"')).toEqual([
      '1 lint-allow'
    ]);
  });
});

describe('checkRouteFile', () => {
  it('takes route files only, and no server ones', () => {
    expect(checkRouteFile('src/routes/accounts/[guid]/+page.svelte')).toEqual([]);
    expect(checkRouteFile('src/routes/+layout.ts')).toEqual([]);
    expect(checkRouteFile('src/routes/+error.svelte')).toEqual([]);
    expect(checkRouteFile('src/routes/api/+server.ts').map((p) => p.rule)).toEqual(['route-files']);
    expect(checkRouteFile('src/routes/+page.server.ts').map((p) => p.rule)).toEqual([
      'route-files'
    ]);
    expect(checkRouteFile('src/routes/accounts/helpers.ts').map((p) => p.rule)).toEqual([
      'route-files'
    ]);
  });
});
