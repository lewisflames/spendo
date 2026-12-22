# Testing

How the Playwright and smoke suites work. The rules that apply most often are summarised in [AGENTS.md](../AGENTS.md); keep both in step.

## Mocked Playwright specs

Playwright specs run against `bun run dev` and stub IPC with `mockBackend(page, { command: result })` from `e2e/fixtures.ts`, typed as `BackendMocks` (from `CommandResults`, checked by `bun run check`, so a changed Rust field breaks the specs at compile time; `accountsResult`/`pnlReport`/`bookSettings` fill the defaults); unmocked commands reject with `unmocked command: <name>`.

## WebKit and Chromium

The specs run in WebKit, the engine Tauri ships on (WKWebView, WebKitGTK): CI's `e2e` job runs `--project=webkit` only. `bun run test:e2e` runs the `webkit` and `chromium` projects; where Playwright's WebKit doesn't start (Arch: it's an Ubuntu build that needs ICU 74, `libxml2.so.2` and flite), run `bun run test:e2e --project=chromium` and let CI cover WebKit (its `playwright-report` artifact has the traces). Fix a WebKit failure in the app; only an engine or Playwright build difference gets `test.skip`/`test.fixme` on `browserName`, with the reason. WebKit is slow to render on CI's runners (a frame can take 300 ms), so it exposes code that assumes focus or layout settles within one frame.

## Smoke suite

Smoke suite (`e2e/smoke/`, `playwright.smoke.config.ts`): a few flows against the real app, both halves real, so a command missing from `specta_builder`, a missing capability or a broken event fails it; the mocked specs can't. `scripts/smoke-setup.ts` installs the pinned `tauri-driver` into `src-tauri/target/smoke-tools` and builds the app with `tauri build --debug --no-bundle --features smoke --config src-tauri/tauri.smoke.conf.json` (bundled frontend, never the dev server); `e2e/smoke/app.ts` launches it through `tauri-driver` and WebKitWebDriver, which must be on the `PATH` (Debian/Ubuntu `webkit2gtk-driver`, Arch `webkitgtk-6.0`). Locally the window opens on the desktop; CI runs it under `xvfb-run`. Never point it at a real book: a debug build shares the installed Spendo's folders and would reopen and migrate the user's book, which the released version then only reads. So the smoke build has its own identifier (`com.spendo.desktop.smoke`), every launch gets fresh `HOME`/`XDG_*_HOME` folders in a temp root and nothing else from the environment, `smoke::require_isolation` quits before anything reads a folder unless they are all inside `SPENDO_SMOKE_DIR`, and after launch the harness checks the app's folders, open book and origin, and stops the run on a mismatch. The only book is built from `migrations/fixtures/v6.sql` per launch (29 transactions once its auto-post schedule caught up). The `smoke` feature (`src-tauri/src/smoke.rs`, a `compile_error!` without debug assertions) also swaps the dialog plugin for one that answers `open` with `SPENDO_SMOKE_PICKED_FILE`, still behind the real `dialog:` permissions; test-only hooks go there and nowhere else. Dead `http(s)_proxy` values keep the price refresh and update check off the network. Wait on conditions (`waitForText`, `expect.poll`; actions retry until the element takes them), never sleep; a failure attaches a screenshot, `spendo.log` and the driver's output (CI artifact `smoke-report`). Real window focus needs a window manager, so the reload flow dispatches `focus`.

## Accessibility

Accessibility (`e2e/accessibility.spec.ts`): axe visits every route and the main dialogs in both themes and fails on `serious` and `critical` violations. A new route fails the spec until it joins `ROUTES` (or `EXCLUDED`, with a reason); a new dialog worth checking joins its page's `views`. Pages answer from `DEMO_PAGES` (`e2e/demo-pages.ts`: the demo book plus the reads no screenshot needs), and a skeleton, an alert, an unmocked command (`unmockedCommands`) or a page whose text was never measured fails too. Fix a violation in the shared component or colour token; what can't be fixed goes in `EXCEPTIONS` as one rule on one selector, with a reason. The pages show the default accent only; one test measures the text on filled buttons in every `[data-accent]` preset of `app.css`. Text needs 4.5:1 on every surface it sits on: aim for 4.6, because engines round `oklch` differently. Warning-toned text uses `text-warning-text` (`--warning` is for icons, fills and charts).

## Window widths

Window widths (`e2e/window-widths.spec.ts`): every page in `ROUTES` (`e2e/routes.ts`, shared with the accessibility spec) renders at the minimum window (900×600) without the page or any table scrolling sideways, Transactions, the account register, Scheduled and Portfolio also fit there with the sidebar kept open; Scheduled, Portfolio and Budgets fit the default 1200×800 window (Portfolio keeping Alloc, Target and Buy) and Scheduled and Portfolio 1280 px, where the expanded sidebar must also show every entry without scrolling. Measure widths with the Geist fonts loaded: a worktree's dev server may need `server.fs.allow` for the main checkout's `node_modules`.

## Layout stability

Layout stability (`e2e/layout-stability.spec.ts`): checks every route in `ROUTES` under staggered IPC delays (`mockBackend(..., { delays })`) for CLS ≤ 0.02 and stable header/main geometry; View Transitions are intentionally absent so page swaps never flash or re-composite.
