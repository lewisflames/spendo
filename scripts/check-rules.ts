// AGENTS.md rules that neither clippy nor ESLint can express, checked by
// `bun run lint`:
//
//   bun scripts/check-rules.ts
//
// The Rust rules read SQL inside string literals (comments are skipped), so a
// doc comment may name what they forbid. A deliberate exception takes
//
//   // lint-allow(<rule>): <reason>
//
// on the line where the string literal starts, or on the line above it. An
// allow without a reason, or one that no longer matches anything, fails too.

import { readdirSync, readFileSync } from 'node:fs';
import { basename, join, relative } from 'node:path';

export type Problem = { file: string; line: number; rule: string; message: string };

type Literal = { line: number; text: string };
type Comment = { line: number; text: string };

/** String literals and comments of a Rust file, plus its code with comments blanked. */
export function lexRust(source: string): {
  literals: Literal[];
  comments: Comment[];
  code: string;
} {
  const literals: Literal[] = [];
  const comments: Comment[] = [];
  const code = source.split('');
  let line = 1;
  let i = 0;
  const blank = (from: number, to: number) => {
    for (let k = from; k < to; k++) if (code[k] !== '\n') code[k] = ' ';
  };
  const advance = (to: number) => {
    for (; i < to; i++) if (source[i] === '\n') line++;
  };
  const isIdent = (ch: string | undefined) => ch !== undefined && /[A-Za-z0-9_]/.test(ch);
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === '/' && next === '/') {
      const end = source.indexOf('\n', i);
      const stop = end === -1 ? source.length : end;
      comments.push({ line, text: source.slice(i, stop) });
      blank(i, stop);
      i = stop;
    } else if (ch === '/' && next === '*') {
      // Rust block comments nest.
      const start = i;
      const startLine = line;
      let depth = 0;
      let k = i;
      while (k < source.length) {
        if (source.startsWith('/*', k)) {
          depth++;
          k += 2;
        } else if (source.startsWith('*/', k)) {
          depth--;
          k += 2;
          if (depth === 0) break;
        } else k++;
      }
      comments.push({ line: startLine, text: source.slice(start, k) });
      blank(start, k);
      advance(k);
    } else if (ch === '"' || ((ch === 'r' || ch === 'b') && !isIdent(source[i - 1]))) {
      // "…", b"…", r"…", r#"…"#, br#"…"#
      let k = i;
      if (source[k] === 'b') k++;
      const raw = source[k] === 'r';
      if (raw) k++;
      let hashes = 0;
      while (raw && source[k] === '#') {
        hashes++;
        k++;
      }
      if (source[k] !== '"') {
        // An identifier, or a byte char literal (b'x') handled next round.
        i++;
        continue;
      }
      const startLine = line;
      const open = k + 1;
      let close: number;
      if (raw) {
        close = source.indexOf('"' + '#'.repeat(hashes), open);
        if (close === -1) close = source.length;
      } else {
        close = open;
        while (close < source.length && source[close] !== '"')
          close += source[close] === '\\' ? 2 : 1;
      }
      literals.push({ line: startLine, text: source.slice(open, close) });
      advance(Math.min(close + 1 + hashes, source.length));
    } else if (ch === "'") {
      // A char literal ('"', '\'', '\u{1F600}') or a lifetime ('a).
      if (next === '\\') {
        const end = source.indexOf("'", i + 3);
        advance(end === -1 ? source.length : end + 1);
      } else {
        const width = next !== undefined && /[\uD800-\uDBFF]/.test(next) ? 2 : 1;
        advance(source[i + 1 + width] === "'" ? i + 2 + width : i + 1);
      }
    } else {
      advance(i + 1);
    }
  }
  return { literals, comments, code: code.join('') };
}

type RustRule = {
  id: string;
  message: string;
  /** Repo-relative paths (or directory prefixes ending in `/`) the rule doesn't apply to. */
  exempt: string[];
  /** Offsets of violations inside one string literal. */
  matches: (text: string) => number[];
};

const offsets = (text: string, pattern: RegExp) => {
  const flags = pattern.flags.includes('g') ? pattern.flags : pattern.flags + 'g';
  return [...text.matchAll(new RegExp(pattern.source, flags))].map((m) => m.index);
};

const isExempt = (rel: string, patterns: string[]) =>
  patterns.some((ex) => (ex.endsWith('/') ? rel.startsWith(ex) : rel === ex));

export const RUST_RULES: RustRule[] = [
  {
    id: 'visibility-predicate',
    message:
      'hand-written visibility window: use utils::VISIBLE_TX_FILTER, WhereBuilder::visible() or VISIBLE_NOW_EXPR',
    exempt: ['src-tauri/src/utils.rs'],
    matches: (text) => [
      ...offsets(text, /\b(?:date|datetime|julianday)\(\s*'now'[^)]*'\+1 days?'/i),
      ...offsets(text, /\bpost_date\s*<=?\s*(?:date|datetime)\(\s*'now'/i)
    ]
  },
  {
    id: 'prices-table',
    message:
      'security prices are read through prices::DAY_PRICES, never FROM prices (exchange rates live in fx.rs)',
    exempt: [
      'src-tauri/src/prices.rs',
      'src-tauri/src/prices/',
      'src-tauri/src/manual_prices.rs',
      'src-tauri/src/fx.rs',
      'src-tauri/src/migrations.rs'
    ],
    matches: (text) =>
      offsets(text, /\b(?:FROM|JOIN)\s+prices\b/i).filter(
        (at) => !/\bDELETE\s+$/i.test(text.slice(Math.max(0, at - 16), at))
      )
  },
  {
    id: 'manual-transaction',
    message: 'use db::with_tx_err instead of BEGIN/COMMIT/ROLLBACK/SAVEPOINT statements',
    exempt: ['src-tauri/src/db.rs'],
    matches: (text) =>
      // At the start of a SQL statement only: a trigger's BEGIN … END follows its ON clause,
      // and requiring valid SQLite transaction syntax keeps English messages like "commit runs" clean.
      offsets(
        text,
        /(?<=^\s*|;\s*)(?:BEGIN(?:\s+(?:DEFERRED|IMMEDIATE|EXCLUSIVE))?(?:\s+TRANSACTION)?|COMMIT(?:\s+TRANSACTION)?|ROLLBACK(?:\s+TRANSACTION)?(?:\s+TO(?:\s+SAVEPOINT)?\s+\S+)?|(?:SAVEPOINT|RELEASE(?:\s+SAVEPOINT)?)\s+[A-Za-z0-9_"`[\]]+)(?=\s*(?:;|$))/i
      )
  },
  {
    id: 'no-wal',
    message:
      'books run in rollback-journal mode (db::use_rollback_journal); never switch one to WAL',
    exempt: [],
    matches: (text) => offsets(text, /\bjournal_mode\s*=\s*'?WAL\b/i)
  },
  {
    id: 'recursive-union-all',
    message:
      'recursive CTEs use UNION, not UNION ALL, so a parent_guid cycle terminates (allow one that cannot cycle)',
    exempt: [],
    matches: (text) => (/\bWITH\s+RECURSIVE\b/i.test(text) ? offsets(text, /\bUNION\s+ALL\b/i) : [])
  }
];

/** Test-only hooks (the `smoke` feature) live in smoke.rs; lib.rs wires them up. */
const SMOKE_FEATURE = /\bfeature\s*=\s*"smoke"/;
const SMOKE_FILES = ['src-tauri/src/lib.rs', 'src-tauri/src/smoke.rs'];

const ALLOW = /lint-allow\(([a-z-]+)\)(?::\s*(.*))?/;

export function checkRust(file: string, source: string): Problem[] {
  const { literals, comments, code } = lexRust(source);
  const rel = file.replace(/\\/g, '/');
  const problems: Problem[] = [];
  const allows = comments.flatMap((c) => {
    const m = ALLOW.exec(c.text);
    return m ? [{ line: c.line, rule: m[1], reason: m[2]?.trim() ?? '', used: false }] : [];
  });
  const report = (line: number, rule: string, message: string) =>
    problems.push({ file, line, rule, message });

  for (const rule of RUST_RULES) {
    if (isExempt(rel, rule.exempt)) continue;
    for (const literal of literals) {
      const hits = rule.matches(literal.text);
      if (hits.length === 0) continue;
      const allow = allows.find(
        (a) => a.rule === rule.id && (a.line === literal.line || a.line === literal.line - 1)
      );
      if (allow) {
        allow.used = true;
        continue;
      }
      const lines = hits.map(
        (at) => literal.line + (literal.text.slice(0, at).match(/\n/g)?.length ?? 0)
      );
      for (const line of new Set(lines)) report(line, rule.id, rule.message);
    }
  }

  if (!isExempt(rel, SMOKE_FILES)) {
    code.split('\n').forEach((text, index) => {
      if (SMOKE_FEATURE.test(text)) {
        report(index + 1, 'smoke-hooks', 'test-only hooks go in src-tauri/src/smoke.rs');
      }
    });
  }

  const known = new Set(RUST_RULES.map((r) => r.id));
  for (const allow of allows) {
    if (!known.has(allow.rule)) report(allow.line, 'lint-allow', `unknown rule ${allow.rule}`);
    else if (!allow.reason) report(allow.line, 'lint-allow', 'an allow needs a reason');
    else if (!allow.used) report(allow.line, 'lint-allow', `nothing here breaks ${allow.rule}`);
  }
  return problems.sort((a, b) => a.line - b.line);
}

/** Routes hold only route files, and no server ones: every page needs the Rust backend. */
const ROUTE_FILE = /^\+(?:page|layout|error)(?:@[^.]*)?\.(?:svelte|ts)$/;

export function checkRouteFile(file: string): Problem[] {
  const name = basename(file);
  if (ROUTE_FILE.test(name)) return [];
  return [
    {
      file,
      line: 1,
      rule: 'route-files',
      message: /\.server\.|^\+server\./.test(name)
        ? 'no server routes: backend calls go through $lib/tauri.ts'
        : 'routes contain only route files; put components and helpers under $lib/features/'
    }
  ];
}

function filesUnder(dir: string): string[] {
  return readdirSync(dir, { recursive: true, withFileTypes: true, encoding: 'utf8' })
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

export function checkRepo(root: string): Problem[] {
  const rust = filesUnder(join(root, 'src-tauri/src')).filter((f) => f.endsWith('.rs'));
  const routes = filesUnder(join(root, 'src/routes'));
  return [
    ...rust.flatMap((f) => checkRust(relative(root, f), readFileSync(f, 'utf8'))),
    ...routes.flatMap((f) => checkRouteFile(relative(root, f)))
  ];
}

if (import.meta.main) {
  const problems = checkRepo(join(import.meta.dirname, '..'));
  for (const p of problems) console.error(`${p.file}:${p.line}  ${p.rule}  ${p.message}`);
  if (problems.length > 0) {
    console.error(`\n${problems.length} AGENTS.md rule violation(s); see scripts/check-rules.ts`);
    process.exit(1);
  }
  console.log('AGENTS.md rule checks passed');
}
