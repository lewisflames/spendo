/**
 * The few W3C WebDriver commands the smoke suite needs, sent to `tauri-driver`
 * (which forwards them to WebKitWebDriver). Small enough not to need a client
 * library.
 */

/** Key of a web element reference in WebDriver JSON. */
const ELEMENT_KEY = 'element-6066-11e4-a52e-4f735466cecf';

export const KEYS = { enter: '\uE007', escape: '\uE00C' } as const;

export type ElementRef = { [ELEMENT_KEY]: string };

export class WebDriverError extends Error {
  constructor(
    readonly error: string,
    message: string
  ) {
    super(`${error}: ${message}`);
  }
}

async function request<T>(method: string, url: string, body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method,
    headers: body === undefined ? undefined : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body)
  });
  const json = (await res.json().catch(() => ({}))) as {
    value?: T & { error?: string; message?: string };
  };
  const value = json.value;
  if (!res.ok || (value && typeof value === 'object' && 'error' in value && value.error)) {
    throw new WebDriverError(value?.error ?? `HTTP ${res.status}`, value?.message ?? '');
  }
  return value as T;
}

/** Wait until the driver at `base` answers `/status`. */
export async function waitForDriver(base: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      await request('GET', `${base}/status`);
      return;
    } catch (e) {
      if (Date.now() > deadline) throw new Error(`tauri-driver never answered: ${e}`, { cause: e });
      await new Promise((r) => setTimeout(r, 100));
    }
  }
}

export class Session {
  private constructor(
    private readonly base: string,
    readonly id: string
  ) {}

  static async create(base: string, capabilities: Record<string, unknown>): Promise<Session> {
    const value = await request<{ sessionId: string }>('POST', `${base}/session`, {
      capabilities: { alwaysMatch: capabilities }
    });
    return new Session(base, value.sessionId);
  }

  private send<T>(method: string, path: string, body?: unknown): Promise<T> {
    return request<T>(method, `${this.base}/session/${this.id}${path}`, body);
  }

  url(): Promise<string> {
    return this.send('GET', '/url');
  }

  /** Run `script` (a function body) in the page; DOM elements come back as refs. */
  execute<T>(script: string, ...args: unknown[]): Promise<T> {
    return this.send('POST', '/execute/sync', { script, args });
  }

  /** Like `execute`, but the script calls its last argument with the result. */
  executeAsync<T>(script: string, ...args: unknown[]): Promise<T> {
    return this.send('POST', '/execute/async', { script, args });
  }

  click(el: ElementRef): Promise<void> {
    return this.send('POST', `/element/${el[ELEMENT_KEY]}/click`, {});
  }

  clear(el: ElementRef): Promise<void> {
    return this.send('POST', `/element/${el[ELEMENT_KEY]}/clear`, {});
  }

  /** Type into the element, focusing it first; `KEYS` holds special keys. */
  type(el: ElementRef, text: string): Promise<void> {
    return this.send('POST', `/element/${el[ELEMENT_KEY]}/value`, { text });
  }

  async screenshot(): Promise<Buffer> {
    return Buffer.from(await this.send<string>('GET', '/screenshot'), 'base64');
  }

  async delete(): Promise<void> {
    await this.send('DELETE', '');
  }
}
