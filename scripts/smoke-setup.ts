// Prepare `bun run test:smoke` (Linux): install the pinned tauri-driver into
// the worktree and build the app the suite drives.
//
// The build is a debug one with the bundled frontend (`tauri build --debug
// --no-bundle`, never the dev server) and the `smoke` feature, under its own
// identifier (`src-tauri/tauri.smoke.conf.json`); `e2e/smoke/app.ts` refuses
// any other binary.

import { $ } from 'bun';

const TAURI_DRIVER_VERSION = '2.2.0';
const TOOLS = 'src-tauri/target/smoke-tools';

if (process.platform !== 'linux') fail('the smoke suite runs on Linux only (tauri-driver)');

const installed = await Bun.file(`${TOOLS}/.crates2.json`)
  .json()
  .catch(() => ({ installs: {} }));
const wanted = `tauri-driver ${TAURI_DRIVER_VERSION} `;
if (!Object.keys(installed.installs ?? {}).some((key) => key.startsWith(wanted))) {
  console.log(`Installing tauri-driver ${TAURI_DRIVER_VERSION} into ${TOOLS}`);
  await $`cargo install tauri-driver --version ${TAURI_DRIVER_VERSION} --locked --root ${TOOLS}`;
}

if (!Bun.which('WebKitWebDriver')) {
  fail(
    'WebKitWebDriver is not on the PATH. Install it with your system packages ' +
      '(Debian/Ubuntu: webkit2gtk-driver; Arch: webkitgtk-6.0)'
  );
}

await $`bun run tauri build --debug --no-bundle --features smoke --config src-tauri/tauri.smoke.conf.json`;

function fail(message: string): never {
  console.error(message);
  process.exit(1);
}
