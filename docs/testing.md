# Testing

How the test suites, the lint checks and CI work. The rules that apply most often are summarised in [AGENTS.md](../AGENTS.md); keep both in step.

- [Mocked Playwright specs](#mocked-playwright-specs)
- [WebKit and Chromium](#webkit-and-chromium)
- [Accessibility](#accessibility)
- [Window widths](#window-widths)
- [Layout stability](#layout-stability)
- [Smoke suite](#smoke-suite)
- [Screenshots](#screenshots)
- [Rule checks](#rule-checks)
- [CI](#ci)

## Mocked Playwright specs

Playwright specs run against `bun run dev` and stub IPC with `mockBackend(page, { command: result })` from `e2e/fixtures.ts`. Mocks are typed as `BackendMocks` (from `CommandResults`, checked by `bun run check`), so a changed Rust field breaks the specs at compile time; `accountsResult`/`pnlReport`/`bookSettings` fill the defaults. Unmocked commands reject with `unmocked command: <name>`.

## WebKit and Chromium

The specs run in WebKit, the engine Tauri ships on (WKWebView, WebKitGTK): CI's `e2e` job runs `--project=webkit` only. `bun run test:e2e` runs the `webkit` and `chromium` projects.

Where Playwright's WebKit doesn't start (Arch: it's an Ubuntu build that needs ICU 74, `libxml2.so.2` and flite), run `bun run test:e2e --project=chromium` and let CI cover WebKit; its `playwright-report-<shard>` artifacts have the traces.

Fix a WebKit failure in the app; only an engine or Playwright build difference gets `test.skip`/`test.fixme` on `browserName`, with the reason. WebKit is slow to render on CI's runners (a frame can take 300 ms), so it exposes code that assumes focus or layout settles within one frame.

## Accessibility

In `e2e/accessibility.spec.ts`, axe visits every route and the main dialogs in both themes and fails on `serious` and `critical` violations.

- A new route fails the spec until it joins `ROUTES` (or `EXCLUDED`, with a reason); a new dialog worth checking joins its page's `views`.
- Pages answer from `DEMO_PAGES` (`e2e/demo-pages.ts`: the demo book plus the reads no screenshot needs). A skeleton, an alert, an unmocked command (`unmockedCommands`) or a page whose text was never measured fails too.
- Fix a violation in the shared component or colour token; what can't be fixed goes in `EXCEPTIONS` as one rule on one selector, with a reason.
- The pages show the default accent only; one test measures the text on filled buttons in every `[data-accent]` preset of `app.css`.
- Text needs 4.5:1 on every surface it sits on: aim for 4.6, because engines round `oklch` differently. Warning-toned text uses `text-warning-text` (`--warning` is for icons, fills and charts).

## Window widths

`e2e/window-widths.spec.ts` checks that nothing scrolls sideways, neither the page nor any table. Pages come from `ROUTES` (`e2e/routes.ts`, shared with the accessibility spec).

| Window                     | What must fit                                                                          |
| -------------------------- | -------------------------------------------------------------------------------------- |
| 900×600 (minimum)          | Every page in `ROUTES`                                                                 |
| 900×600, sidebar kept open | Transactions, the account register, Scheduled and Portfolio                            |
| 1200×800 (default)         | Scheduled, Portfolio (keeping Alloc, Target and Buy) and Budgets                       |
| 1280 px                    | Scheduled and Portfolio; the expanded sidebar also shows every entry without scrolling |

Measure widths with the Geist fonts loaded: a worktree's dev server may need `server.fs.allow` for the main checkout's `node_modules`.

## Layout stability

`e2e/layout-stability.spec.ts` checks every route in `ROUTES` under staggered IPC delays (`mockBackend(..., { delays })`) for CLS ≤ 0.02 and stable header/main geometry. View Transitions are intentionally absent so page swaps never flash or re-composite.

## Smoke suite

Code: `e2e/smoke/`, `playwright.smoke.config.ts`, `scripts/smoke-setup.ts`, `src-tauri/src/smoke.rs`.

A few flows against the real app, both halves real, so a command missing from `specta_builder`, a missing capability or a broken event fails it; the mocked specs can't.

**Building and launching.** `scripts/smoke-setup.ts` installs the pinned `tauri-driver` into `src-tauri/target/smoke-tools` and builds the app with `tauri build --debug --no-bundle --features smoke --config src-tauri/tauri.smoke.conf.json` (bundled frontend, never the dev server). `e2e/smoke/app.ts` launches it through `tauri-driver` and WebKitWebDriver, which must be on the `PATH` (Debian/Ubuntu `webkit2gtk-driver`, Arch `webkitgtk-6.0`). Locally the window opens on the desktop; CI runs it under `xvfb-run`.

**Isolation.** Never point it at a real book: a debug build shares the installed Spendo's folders and would reopen and migrate the user's book, which the released version then only reads. So:

- the smoke build has its own identifier (`com.spendo.desktop.smoke`);
- every launch gets fresh `HOME`/`XDG_*_HOME` folders in a temp root and nothing else from the environment;
- `smoke::require_isolation` quits before anything reads a folder unless they are all inside `SPENDO_SMOKE_DIR`;
- after launch the harness checks the app's folders, open book and origin, and stops the run on a mismatch;
- the only book is built from `migrations/fixtures/v6.sql` per launch (29 transactions once its auto-post schedule caught up);
- dead `http(s)_proxy` values keep the price refresh and update check off the network.

**Test-only hooks** go in `smoke.rs` and nowhere else. The `smoke` feature (a `compile_error!` without debug assertions) also swaps the dialog plugin for one that answers `open` with `SPENDO_SMOKE_PICKED_FILE`, still behind the real `dialog:` permissions.

**Writing one.** Wait on conditions (`waitForText`, `expect.poll`; actions retry until the element takes them), never sleep. Real window focus needs a window manager, so the reload flow dispatches `focus`. A failure attaches a screenshot, `spendo.log` and the driver's output (CI artifact `smoke-report`).

## Screenshots

The README and the landing page show `docs/screenshots/<page>-<light|dark>.png` (site alias `$screenshots`), rendered by `bun run screenshots` (`playwright.screenshots.config.ts`, `e2e/screenshots/*.shots.ts`, so `test:e2e` skips them). Regenerate them before each release ([releasing.md](releasing.md)), not after every UI change.

They mock IPC with the demo book in `e2e/screenshots/demo-book.ts`: one invented household whose pages derive from the same monthly series, so totals agree across screens. The browser clock is frozen at its `TODAY`.

`DEMO_BOOK` covers every command except the `OffScreen` ones no screenshotted page calls, so a new command fails `bun run check` until it gets a demo answer or joins `OffScreen`. The run also fails on any `unmocked command` text.

## Rule checks

Tools check the mechanical rules in AGENTS.md, tests included, so breaking one fails CI. A new mechanical rule gets a check when a tool can tell it without false positives.

**Clippy** (`src-tauri/Cargo.toml` `[lints.clippy]`, `src-tauri/clippy.toml`):

- warns on `unwrap_used` (allowed in tests via `allow-unwrap-in-tests`), `allow_attributes`, `allow_attributes_without_reason`, `todo` and `unimplemented`;
- refuses `std::sync::Mutex::lock` (use `db::lock`), rusqlite's transaction and savepoint constructors (use `db::with_tx_err`) and the print/`dbg!` macros (use `log`).

**ESLint** (`eslint.config.js`, `eslint-rules/`):

- enforces `@typescript-eslint/no-floating-promises` and `@typescript-eslint/await-thenable` (typed across `src/**/*.ts` and `*.svelte*`);
- bans `@lucide/svelte` and `@lucide/svelte/icons` barrel imports;
- keeps `invoke` and `$lib/bindings` behind `$lib/tauri.ts`, and `refreshSession` inside `book-mutations.ts`;
- keeps native `title` hints out (`eslint-rules/no-native-title.js`), a `title` passed on by a `ui/` component or `write-button` included.

**`scripts/check-rules.ts`** (part of `bun run lint`, tests next to it) matches SQL in Rust string literals case-insensitively, with repo-relative path exemptions. It refuses:

- a hand-written visibility window;
- `FROM`/`JOIN prices` outside the price modules (`prices/`, `manual_prices.rs`, `fx.rs`, `migrations.rs`);
- `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` outside `db.rs`;
- a switch to WAL;
- `UNION ALL` in a recursive CTE;
- the `smoke` feature outside `lib.rs`/`smoke.rs`;
- anything but route files in `src/routes`.

**`bun run check`** also runs `tsc -p e2e` and `tsc -p scripts`.

## CI

`.github/workflows/checks.yml` is called by `ci.yml` on pushes to `main` and pull requests, and by `release.yml` before publishing; a failing check blocks the release.

| Job          | Runs                                                                                                                                         |
| ------------ | -------------------------------------------------------------------------------------------------------------------------------------------- |
| `frontend`   | `bun run check`, `bun run lint`, `bun run test`, `bun run build`                                                                             |
| `rust`       | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --all-targets --features smoke -- -D warnings`, `cargo test` |
| `rust-macos` | Clippy and `cargo test` on macOS, plus `cargo check` for `x86_64-apple-darwin`, the other half of the universal build                        |
| `e2e`        | `bun run test:e2e --project=webkit`, split over three `e2e-shard` jobs; `e2e` itself only passes when all three did                          |
| `smoke`      | The smoke suite, under `xvfb-run`                                                                                                            |

- `rust-macos` runs only on releases (`release.yml` passes `macos: true`); pull requests and `main` skip it because macOS runners queue for minutes.
- A push to `main` whose files match a pull request run that passed (same git tree) skips `frontend` and `e2e`. `rust` and `smoke` still run, because pull requests can only restore Rust caches saved on `main`. To run everything, start `ci` by hand (**Run workflow**). Releases always run every check.
- The ruleset on `main` requires `checks / frontend`, `checks / rust`, `checks / rust-macos`, `checks / e2e` and `checks / smoke` by name, so those jobs keep their ids and get no matrix or `name`.
- Bun is pinned (`1.4.5`) in `checks.yml`, `release.yml` and `pages.yml`: bump all three together.
