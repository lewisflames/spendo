import type { Update } from '@tauri-apps/plugin-updater';
import { info as writeLogInfo } from '@tauri-apps/plugin-log';
import {
  MAX_WAIT_MS,
  nextCheckAt,
  waitBeforeNextLook,
  type LastCheck
} from '$lib/features/updates/update-schedule';
import { fetchInstallKind, type InstallKind } from '$lib/tauri';
import { errMsg } from '$lib/utils/error';
import { describeError } from '$lib/utils/error-log';

type UpdateStatus = 'idle' | 'checking' | 'up-to-date' | 'available' | 'downloading' | 'error';

export const updates = $state<{
  value: {
    status: UpdateStatus;
    version: string | null;
    notes: string | null;
    progress: number | null;
    error: string | null;
    /** Who installs `version` (`fetch_install_kind`); `null` until a check asked. */
    installKind: InstallKind | null;
  };
}>({
  value: {
    status: 'idle',
    version: null,
    notes: null,
    progress: null,
    error: null,
    installKind: null
  }
});

/** Whether this install can download and apply an update itself. */
export function canSelfUpdate(): boolean {
  return updates.value.installKind === 'selfUpdate';
}

/** Checked but not installed update; it holds a resource until `close()`. */
let pending: Update | null = null;

/** The check in flight. A manual check started meanwhile joins it and turns
 * it loud, so its failure shows on the About card. */
let running: { quiet: boolean; done: Promise<void> } | null = null;

let lastCheck: LastCheck | null = null;
const startedAt = Date.now();

let installKind: Promise<InstallKind> | null = null;

/** Asked once: the install doesn't change while the app runs. A failure (a
 * plain browser has no backend) counts as unbundled, which never installs. */
function loadInstallKind(): Promise<InstallKind> {
  installKind ??= fetchInstallKind().catch((): InstallKind => 'unbundled');
  return installKind;
}

/** Swap in a new result, releasing the previous update's resource. */
async function setPending(update: Update | null): Promise<void> {
  const previous = pending;
  pending = update;
  if (previous && previous !== update) await previous.close().catch(() => {});
}

async function runCheck(run: { quiet: boolean }): Promise<void> {
  try {
    const [update, kind] = await Promise.all([
      import('@tauri-apps/plugin-updater').then((m) => m.check()),
      loadInstallKind()
    ]);
    lastCheck = { at: Date.now(), ok: true };
    updates.value.installKind = kind;
    // A download started from an earlier result keeps its own state.
    if (updates.value.status === 'downloading') {
      await update?.close().catch(() => {});
      return;
    }
    await setPending(update);
    updates.value.version = update?.version ?? null;
    updates.value.notes = update ? (update.body ?? null) : null;
    updates.value.progress = null;
    updates.value.error = null;
    updates.value.status = update ? 'available' : 'up-to-date';
  } catch (e) {
    lastCheck = { at: Date.now(), ok: false };
    if (run.quiet) {
      // Offline is normal: keep whatever an earlier check found.
      writeLogInfo(`background update check failed: ${describeError(e)}`).catch(() => {});
      return;
    }
    await setPending(null);
    updates.value.version = null;
    updates.value.notes = null;
    updates.value.progress = null;
    updates.value.error = errMsg(e, 'We couldn’t check for updates. Please try again.');
    updates.value.status = 'error';
  }
}

/**
 * Ask the update server for a newer release. A manual check (the About card)
 * shows "Checking…" and its failure; a quiet one (`{ quiet: true }`, the
 * background schedule) changes nothing until it has an answer, so an offline
 * check never hides an update found earlier.
 */
export async function checkForUpdates({ quiet = false }: { quiet?: boolean } = {}): Promise<void> {
  if (updates.value.status === 'downloading') return;
  if (!quiet) {
    updates.value.status = 'checking';
    updates.value.error = null;
  }
  if (running) {
    if (!quiet) running.quiet = false;
    return running.done;
  }
  // `runCheck` reads `run.quiet` once answered, so a joining manual check
  // flips the same object.
  const run = { quiet, done: Promise.resolve() };
  running = run;
  run.done = runCheck(run).finally(() => {
    running = null;
  });
  return run.done;
}

/**
 * Check a short while after startup, then once a day (sooner again after a
 * failure), until the returned function stops it. It looks again whenever the
 * window gets focus, so a machine waking from sleep doesn't wait for its
 * timer. Nothing is installed: an update only shows as available.
 */
export function startAutoUpdateChecks(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  const look = async () => {
    clearTimeout(timer);
    if (stopped) return;
    if (Date.now() >= nextCheckAt(startedAt, lastCheck)) await checkForUpdates({ quiet: true });
    if (stopped) return;
    // A download skips the check without recording one: wait, don't spin.
    const wait =
      updates.value.status === 'downloading'
        ? MAX_WAIT_MS
        : waitBeforeNextLook(Date.now(), nextCheckAt(startedAt, lastCheck));
    // A look on focus may have armed one while this one awaited its check.
    clearTimeout(timer);
    timer = setTimeout(() => void look(), wait);
  };
  const onFocus = () => void look();

  void look();
  window.addEventListener('focus', onFocus);
  return () => {
    stopped = true;
    clearTimeout(timer);
    window.removeEventListener('focus', onFocus);
  };
}

export async function installUpdate(): Promise<void> {
  if (!pending || !canSelfUpdate() || updates.value.status === 'downloading') return;
  const update = pending;

  updates.value.status = 'downloading';
  updates.value.progress = 0;
  updates.value.error = null;

  let total: number | null = null;
  let received = 0;

  try {
    await update.downloadAndInstall((event) => {
      if (event.event === 'Started') {
        total = event.data.contentLength ?? null;
        received = 0;
        updates.value.progress = total === null ? null : 0;
      } else if (event.event === 'Progress') {
        received += event.data.chunkLength;
        updates.value.progress = total === null ? null : Math.min(received / total, 1);
      } else {
        updates.value.progress = 1;
      }
    });
    const { relaunch } = await import('@tauri-apps/plugin-process');
    await relaunch();
  } catch (e) {
    updates.value.error = errMsg(e, 'We couldn’t install the update. Please try again.');
    updates.value.status = 'error';
  }
}
