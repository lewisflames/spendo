/**
 * Launches the real app for the smoke suite, each time in a new temporary
 * folder, and drives it over WebDriver.
 *
 * A debug build normally shares the installed Spendo's folders, and startup
 * reopens (and migrates) the book it remembers there. Three things keep the
 * user's books out of reach:
 * - the smoke build (`scripts/smoke-setup.ts`) has its own identifier,
 *   `com.spendo.desktop.smoke`, so it never finds the installed app's data;
 * - every launch gets fresh `HOME` and `XDG_*_HOME` folders under its temp
 *   root, and the build quits before anything reads a folder unless they are
 *   all inside `SPENDO_SMOKE_DIR` (`src-tauri/src/smoke.rs`);
 * - after launch, before any test step, the app's folders, its open book and
 *   the page's origin are checked again; a mismatch kills the app and stops
 *   every later launch of this run.
 * The only book the app sees is built here from a frozen fixture.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import { createWriteStream, existsSync, readFileSync } from 'node:fs';
import { copyFile, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, type TestInfo } from '@playwright/test';
import { KEYS, Session, WebDriverError, waitForDriver, type ElementRef } from './webdriver';

const REPO = resolve(import.meta.dirname, '../..');
export const APP_BINARY = join(REPO, 'src-tauri/target/debug/spendo');
export const TAURI_DRIVER = join(REPO, 'src-tauri/target/smoke-tools/bin/tauri-driver');
export const IDENTIFIER = 'com.spendo.desktop.smoke';
/** Written when a launch wasn't isolated; every later launch of the run
 * refuses. Playwright empties the suite's output folder when a run starts. */
export const ISOLATION_BROKEN = join(REPO, 'test-results/smoke/isolation-broken');

const FIXTURE_SQL = join(REPO, 'src-tauri/src/migrations/fixtures/v6.sql');
const FIXTURE_VERSION = 6;
const SPENDO_APP_ID = 0x5350_4e44;
/** Transactions in the fixture book once open: 20, plus 9 auto-posted. */
export const BOOK_TRANSACTIONS = 29;
/** Nothing listens here: the price refresh and the update check fail at once. */
const DEAD_PROXY = 'http://127.0.0.1:9';
/** `BaseDirectory` values of `@tauri-apps/api/path`. */
const APP_DIRS = { AppConfig: 13, AppData: 14, AppLocalData: 15, AppCache: 16, AppLog: 17 };

/** How long an action waits for its element to appear and take it. */
const ACT_TIMEOUT_MS = 15_000;
/** WebDriver errors that mean "not yet": the element is covered, gone or busy. */
const RETRIED_ERRORS = new Set([
  'element not interactable',
  'element click intercepted',
  'stale element reference',
  'no such element'
]);

/** How to find one element: a script, run in the page, returning it or null. */
export interface Locator {
  description: string;
  script: string;
  args: unknown[];
}

export interface LaunchOptions {
  /** How the fixture book opens: remembered from the last session (the
   * default, as on every normal start) or named on the command line. */
  start?: 'remembered' | 'argument';
  /** A file the smoke build's "open" dialog picks: a copy of it in the temp
   * root, so the app sees nothing outside. */
  pickedFile?: string;
}

/** Refuse a binary that isn't the smoke build: a plain debug build (from
 * `tauri:dev` or `cargo build`) at the same path uses the real folders. */
export function assertSmokeBinary(): void {
  if (!existsSync(APP_BINARY)) {
    throw new Error(`No app at ${APP_BINARY}: run \`bun run test:smoke\`, which builds it`);
  }
  const binary = readFileSync(APP_BINARY);
  if (!binary.includes(IDENTIFIER) || !binary.includes('SPENDO_SMOKE_DIR')) {
    throw new Error(
      `${APP_BINARY} is not the smoke build (it would use the real app's data): ` +
        'run `bun run test:smoke`, which rebuilds it'
    );
  }
}

/** Build the fixture book: the frozen version 6 household, which the app
 * migrates on open like any older book. */
function writeFixtureBook(path: string): void {
  const db = new DatabaseSync(path);
  try {
    db.exec(readFileSync(FIXTURE_SQL, 'utf8'));
    db.exec(`PRAGMA user_version = ${FIXTURE_VERSION}; PRAGMA application_id = ${SPENDO_APP_ID};`);
  } finally {
    db.close();
  }
}

function freePort(): Promise<number> {
  return new Promise((done, fail) => {
    const server = createServer();
    server.once('error', fail);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      server.close(() => done(typeof address === 'object' && address ? address.port : 0));
    });
  });
}

function onPath(command: string): boolean {
  return (process.env.PATH ?? '').split(':').some((dir) => dir && existsSync(join(dir, command)));
}

/** A clean environment: the display, plus folders that all sit in `root`.
 * Nothing else is inherited, so no real `XDG_*` folder slips through. */
function isolatedEnv(root: string, pickedFile?: string): NodeJS.ProcessEnv {
  const passed = ['PATH', 'LANG', 'TZ', 'DISPLAY', 'WAYLAND_DISPLAY', 'XDG_RUNTIME_DIR'];
  const env: NodeJS.ProcessEnv = {};
  for (const key of passed) if (process.env[key]) env[key] = process.env[key];
  // X needs its cookie, which defaults to `~/.Xauthority` of the real home.
  const xauthority = process.env.XAUTHORITY ?? join(process.env.HOME ?? '', '.Xauthority');
  if (env.DISPLAY && existsSync(xauthority)) env.XAUTHORITY = xauthority;
  Object.assign(env, {
    SPENDO_SMOKE_DIR: root,
    HOME: join(root, 'home'),
    XDG_DATA_HOME: join(root, 'data'),
    XDG_CONFIG_HOME: join(root, 'config'),
    XDG_CACHE_HOME: join(root, 'cache'),
    XDG_STATE_HOME: join(root, 'state'),
    // No screen reader bus in a test run.
    NO_AT_BRIDGE: '1'
  });
  for (const key of ['http_proxy', 'https_proxy', 'all_proxy']) {
    env[key] = DEAD_PROXY;
    env[key.toUpperCase()] = DEAD_PROXY;
  }
  // WebKitWebDriver reaches the app on loopback.
  env.no_proxy = env.NO_PROXY = '127.0.0.1,localhost';
  if (pickedFile) env.SPENDO_SMOKE_PICKED_FILE = pickedFile;
  return env;
}

export class App {
  private constructor(
    readonly root: string,
    /** The fixture book's copy the app has open. */
    readonly book: string,
    private readonly driver: ChildProcess,
    private readonly driverLog: string,
    readonly session: Session
  ) {}

  /** The app's own folder for this identifier (data, logs, backups). */
  get dataDir(): string {
    return join(this.root, 'data', IDENTIFIER);
  }

  static async launch(options: LaunchOptions = {}): Promise<App> {
    if (existsSync(ISOLATION_BROKEN)) {
      throw new Error(`An earlier launch wasn't isolated (${ISOLATION_BROKEN}); not launching`);
    }
    assertSmokeBinary();
    const root = await mkdtemp(join(tmpdir(), 'spendo-smoke-'));
    for (const dir of ['home', 'data', 'config', 'cache', 'state', 'books', 'files']) {
      await mkdir(join(root, dir));
    }
    let picked: string | undefined;
    if (options.pickedFile) {
      picked = join(root, 'files', basename(options.pickedFile));
      await copyFile(options.pickedFile, picked);
    }
    const book = join(root, 'books', 'household.spendo');
    writeFixtureBook(book);
    const args: string[] = [];
    if (options.start === 'argument') {
      args.push(book);
    } else {
      await mkdir(join(root, 'data', IDENTIFIER), { recursive: true });
      await writeFile(
        join(root, 'data', IDENTIFIER, 'last_book.json'),
        JSON.stringify({ path: book })
      );
    }

    const [port, nativePort] = [await freePort(), await freePort()];
    const driverArgs = [TAURI_DRIVER, `--port=${port}`, `--native-port=${nativePort}`];
    // A private session bus, so nothing reaches the desktop's services.
    const command = onPath('dbus-run-session')
      ? ['dbus-run-session', '--', ...driverArgs]
      : driverArgs;
    const driverLog = join(root, 'driver.log');
    const log = createWriteStream(driverLog);
    const driver = spawn(command[0], command.slice(1), {
      env: isolatedEnv(root, picked),
      cwd: root,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe']
    });
    driver.stdout?.pipe(log);
    driver.stderr?.pipe(log);

    let session: Session;
    try {
      const base = `http://127.0.0.1:${port}`;
      await waitForDriver(base, 15_000);
      session = await Session.create(base, {
        'tauri:options': { application: APP_BINARY, args }
      });
    } catch (e) {
      killGroup(driver);
      const output = await readFile(driverLog, 'utf8').catch(() => '');
      await rm(root, { recursive: true, force: true });
      throw new Error(`The app didn't start: ${e}\n${output}`, { cause: e });
    }
    const app = new App(root, book, driver, driverLog, session);
    try {
      await app.verifyIsolation();
    } catch (e) {
      await mkdir(dirname(ISOLATION_BROKEN), { recursive: true });
      await writeFile(ISOLATION_BROKEN, String(e));
      await app.close();
      throw e;
    }
    return app;
  }

  /** The second check, now that the app runs: its page comes from the
   * bundled frontend (not a dev server), and every folder it resolves and
   * the book it has open are inside this launch's temp root. */
  private async verifyIsolation(): Promise<void> {
    const url = await this.session.url();
    if (!url.startsWith('tauri://localhost')) {
      throw new Error(`The app loaded ${url}, not its bundled frontend`);
    }
    for (const [name, directory] of Object.entries(APP_DIRS)) {
      const dir = await this.invoke<string>('plugin:path|resolve_directory', { directory });
      if (!dir.startsWith(`${this.root}/`) || !dir.includes(`/${IDENTIFIER}`)) {
        throw new Error(`The app's ${name} folder is ${dir}, outside ${this.root}`);
      }
    }
    const active = await this.invoke<{ path: string | null }>('fetch_active_book');
    if (active.path !== null && active.path !== this.book) {
      throw new Error(`The app has ${active.path} open, not the fixture copy`);
    }
  }

  /** Call a command the way the frontend does, through the app's IPC. */
  async invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
    const result = await this.session.executeAsync<{ ok: T } | { err: unknown }>(
      `const done = arguments[arguments.length - 1];
       window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1])
         .then((ok) => done({ ok }), (err) => done({ err }));`,
      cmd,
      args
    );
    if ('err' in result) throw new Error(`${cmd} failed: ${JSON.stringify(result.err)}`);
    return result.ok;
  }

  /** Wait until the fixture book is open and caught up: on open, the app
   * posts the nine rent occurrences its auto-post schedule has due. */
  async waitForBook(): Promise<void> {
    await this.waitForText(`EUR · ${BOOK_TRANSACTIONS} transactions`);
  }

  /** The page's visible text (the main column plus the chrome around it). */
  text(): Promise<string> {
    return this.session.execute('return document.body.innerText;');
  }

  /** Wait until the page shows `text`. */
  async waitForText(text: string | RegExp, timeout = 15_000): Promise<void> {
    await expect
      .poll(() => this.text(), { timeout, message: `waiting for ${text}` })
      .toMatch(typeof text === 'string' ? new RegExp(escapeRegExp(text)) : text);
  }

  /** Find what `locator` describes (null while it isn't on the page). */
  private find(locator: Locator): Promise<ElementRef | null> {
    return this.session.execute<ElementRef | null>(locator.script, ...locator.args);
  }

  /** Run `act` on the element until it takes it: the element may not be
   * rendered yet, may be covered for a moment (a view transition, a closing
   * popover), or may be replaced by a re-render between finding and acting. */
  private async act(locator: Locator, act: (el: ElementRef) => Promise<void>): Promise<void> {
    const deadline = Date.now() + ACT_TIMEOUT_MS;
    let last: unknown = 'not on the page';
    for (;;) {
      const el = await this.find(locator);
      if (el) {
        try {
          return await act(el);
        } catch (e) {
          if (!(e instanceof WebDriverError) || !RETRIED_ERRORS.has(e.error)) throw e;
          last = e.message;
        }
      }
      if (Date.now() > deadline) throw new Error(`${locator.description}: ${last}`);
      await new Promise((r) => setTimeout(r, 100));
    }
  }

  /** A visible button or link whose text or `aria-label` is `name`. */
  button(name: string): Locator {
    return {
      description: `the ${name} button`,
      script: `const all = document.querySelectorAll('button, a, [role="button"], [role="menuitem"]');
        return [...all].find((el) => el.checkVisibility() &&
          (el.textContent.trim() === arguments[0] || el.getAttribute('aria-label') === arguments[0])) ?? null;`,
      args: [name]
    };
  }

  /** The visible form control a `<label>` starting with this text names. */
  field(label: string): Locator {
    return {
      description: `the ${label} field`,
      script: `const found = [...document.querySelectorAll('label')].find((l) =>
          l.checkVisibility() && l.textContent.trim().startsWith(arguments[0]));
        return found ? (found.control ?? document.getElementById(found.htmlFor)) : null;`,
      args: [label]
    };
  }

  /** The first visible element matching a CSS selector. */
  element(selector: string): Locator {
    return {
      description: selector,
      script: `return [...document.querySelectorAll(arguments[0])]
          .find((el) => el.checkVisibility()) ?? null;`,
      args: [selector]
    };
  }

  /** The text of what `locator` finds, or null while it isn't there. */
  textOf(locator: Locator): Promise<string | null> {
    return this.session.execute(
      `const el = (function () { ${locator.script} }).apply(null, arguments);
       return el ? el.textContent.trim() : null;`,
      ...locator.args
    );
  }

  /** An attribute of the first visible element matching `selector`. */
  attribute(selector: string, name: string): Promise<string | null> {
    return this.session.execute(
      `const el = [...document.querySelectorAll(arguments[0])].find((el) => el.checkVisibility());
       return el ? el.getAttribute(arguments[1]) : null;`,
      selector,
      name
    );
  }

  /** Choose `account` in the account picker a `<label>` with this text names. */
  async pickAccount(label: string, account: string): Promise<void> {
    const search = this.element('input[placeholder="Search accounts…"]');
    await this.click(this.field(label));
    await this.fill(search, account);
    // Enter picks the highlighted option. A click could land while the
    // popover is still being placed, which CI's slow WebKit showed.
    await expect
      .poll(
        () =>
          this.session.execute(
            // Options are titled with the account's path, `Income › Salary`.
            `const el = document.querySelector('[role="option"][aria-selected="true"]');
             return el?.checkVisibility() ? el.title.split(' › ').at(-1) : null;`
          ),
        { message: `waiting for ${account} to be the highlighted option` }
      )
      .toBe(account);
    await this.type(search, KEYS.enter);
    await expect
      .poll(() => this.textOf(this.field(label)), {
        message: `waiting for the ${label} picker to show ${account}`
      })
      // The trigger adds the account's type: `Bank  BANK`.
      .toMatch(new RegExp(`^${escapeRegExp(account)}(\\s|$)`));
  }

  click(locator: Locator): Promise<void> {
    return this.act(locator, (el) => this.session.click(el));
  }

  /** Replace the field's text with `text`. */
  fill(locator: Locator, text: string): Promise<void> {
    return this.act(locator, async (el) => {
      await this.session.clear(el);
      await this.session.type(el, text);
    });
  }

  /** Type into the field after what it holds (`KEYS` has special keys). */
  type(locator: Locator, text: string): Promise<void> {
    return this.act(locator, (el) => this.session.type(el, text));
  }

  /** Navigate inside the app (client-side, as a link click would). */
  async goto(path: string): Promise<void> {
    await this.session.execute(
      `const a = document.createElement('a'); a.href = arguments[0];
       document.body.append(a); a.click(); a.remove();`,
      path
    );
    await expect.poll(() => this.session.url()).toContain(path);
  }

  /** Replace the book file the way a sync tool does: write a copy next to it,
   * then rename it over the original. */
  async replaceBookWith(source: string): Promise<void> {
    const partial = join(dirname(this.book), '.household.spendo.partial');
    await copyFile(source, partial);
    await rename(partial, this.book);
  }

  /** Save what helps debug a failure: a screenshot, the app's log and the
   * driver's output (which includes the app's stderr). */
  async saveArtifacts(testInfo: TestInfo): Promise<void> {
    // Files, not inline bodies, so CI's artifact upload picks them up.
    try {
      const path = testInfo.outputPath('screenshot.png');
      await writeFile(path, await this.session.screenshot());
      await testInfo.attach('screenshot', { path, contentType: 'image/png' });
    } catch (e) {
      await testInfo.attach('screenshot-error', { body: String(e), contentType: 'text/plain' });
    }
    const logs = [
      ['spendo.log', join(this.dataDir, 'logs', 'spendo.log')],
      ['driver.log', this.driverLog]
    ];
    for (const [name, path] of logs) {
      if (existsSync(path)) await testInfo.attach(name, { path, contentType: 'text/plain' });
    }
  }

  async close(): Promise<void> {
    await this.session.delete().catch(() => {});
    await stopGroup(this.driver);
    await rm(this.root, { recursive: true, force: true });
  }
}

function killGroup(child: ChildProcess, signal: NodeJS.Signals = 'SIGTERM'): void {
  try {
    if (child.pid) process.kill(-child.pid, signal);
  } catch {
    // already gone
  }
}

/** Stop the driver, the native driver and the app (one process group). */
async function stopGroup(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((done) => child.once('exit', () => done()));
  killGroup(child);
  const timer = setTimeout(() => killGroup(child, 'SIGKILL'), 5_000);
  await exited;
  clearTimeout(timer);
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}
