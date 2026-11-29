import { error as writeLogError } from '@tauri-apps/plugin-log';
import { isBackendError } from './error';

/** Most frontend errors one session writes to the log, so a failure repeating
 * on every frame can't fill it. */
export const MAX_LOGGED_ERRORS = 50;

/** One log entry for a thrown value: the message and stack only, never a dump
 * of the value (it could carry amounts, payees or descriptions). */
export function describeError(e: unknown): string {
  if (isBackendError(e)) return `${e.kind}: ${e.message}`;
  if (e instanceof Error) {
    const head = `${e.name}: ${e.message}`;
    const stack = e.stack?.trim();
    if (!stack) return head;
    // V8 stacks start with the head, WebKit's are frames only.
    return stack.startsWith(head) ? stack : `${head}\n${stack}`;
  }
  if (typeof e === 'string') return e;
  return `non-Error value (${e === null ? 'null' : typeof e})`;
}

/** A logger that writes the first `max` errors through `write`, then one
 * notice that it stopped. Write failures are dropped: logging must never
 * raise the next unhandled rejection (a plain browser has no backend). */
export function createErrorLogger(
  write: (entry: string) => Promise<void>,
  max = MAX_LOGGED_ERRORS
): (source: string, e: unknown) => void {
  let count = 0;
  return (source, e) => {
    if (count > max) return;
    count += 1;
    const entry =
      count > max
        ? `more than ${max} frontend errors this session, no longer logging them`
        : `${source}: ${describeError(e)}`;
    Promise.resolve()
      .then(() => write(entry))
      .catch(() => {});
  };
}

/** Writes a frontend failure to the app's log file (`logging.rs`). */
export const logFrontendError = createErrorLogger((entry) => writeLogError(entry));

/** Forward uncaught errors and unhandled rejections to the log file. */
export function installErrorLogging(): void {
  window.addEventListener('error', (event) =>
    logFrontendError('uncaught error', event.error ?? event.message)
  );
  window.addEventListener('unhandledrejection', (event) =>
    logFrontendError('unhandled rejection', event.reason)
  );
}
