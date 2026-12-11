import { spawnSync } from 'node:child_process';
import { mkdtemp, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { APP_BINARY, assertSmokeBinary } from './app';
import { expect, test } from './fixtures';

// The guard in `src-tauri/src/smoke.rs` is what keeps a launch away from real
// books, so it gets a test of its own: with one folder outside the run's root,
// the build quits before reading anything. The stray folder is a temporary
// one too, and there is no display, so a broken guard can't reach real data.
for (const [name, strayPath] of [
  ['outside the root', (_root: string, stray: string) => stray],
  // Not `join`, which would resolve the `..` before the app sees it.
  ['leaving the root through ..', (root: string, stray: string) => `${root}/../${basename(stray)}`]
] as const) {
  test(`the smoke build refuses to start with a folder ${name}`, async () => {
    assertSmokeBinary();
    const root = await mkdtemp(join(tmpdir(), 'spendo-smoke-'));
    const stray = await mkdtemp(join(tmpdir(), 'spendo-smoke-stray-'));
    try {
      const run = spawnSync(APP_BINARY, [], {
        env: {
          PATH: process.env.PATH,
          SPENDO_SMOKE_DIR: root,
          HOME: join(root, 'home'),
          XDG_DATA_HOME: strayPath(root, stray),
          XDG_CONFIG_HOME: join(root, 'config'),
          XDG_CACHE_HOME: join(root, 'cache')
        },
        encoding: 'utf8',
        timeout: 10_000
      });
      expect(run.stderr).toContain('XDG_DATA_HOME is not inside SPENDO_SMOKE_DIR');
      expect(run.status).toBe(1);
      expect(await readdir(stray)).toEqual([]);
      expect(await readdir(root)).toEqual([]);
    } finally {
      await rm(root, { recursive: true, force: true });
      await rm(stray, { recursive: true, force: true });
    }
  });
}
