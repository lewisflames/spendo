import { describe, expect, it, vi } from 'vitest';
import { createErrorLogger, describeError } from './error-log';

describe('describeError', () => {
  it('keeps the kind and message of backend errors', () => {
    expect(describeError({ kind: 'io', message: 'disk full' })).toBe('io: disk full');
  });

  it('puts the message in front of a frames-only stack', () => {
    const e = new TypeError('x is undefined');
    e.stack = 'render@app.js:1:2';
    expect(describeError(e)).toBe('TypeError: x is undefined\nrender@app.js:1:2');
  });

  it('keeps a stack that already starts with the message', () => {
    const e = new Error('boom');
    e.stack = 'Error: boom\n    at f (app.js:1:2)';
    expect(describeError(e)).toBe('Error: boom\n    at f (app.js:1:2)');
  });

  it('never dumps other values', () => {
    expect(describeError('plain')).toBe('plain');
    expect(describeError({ payee: 'Grocer', amount: 12 })).toBe('non-Error value (object)');
    expect(describeError(null)).toBe('non-Error value (null)');
  });
});

describe('createErrorLogger', () => {
  it('stops after the cap with one notice', async () => {
    const write = vi.fn<(entry: string) => Promise<void>>(() => Promise.resolve());
    const log = createErrorLogger(write, 2);
    for (let i = 0; i < 5; i++) log('uncaught error', `e${i}`);
    await vi.waitFor(() => expect(write).toHaveBeenCalledTimes(3));
    await Promise.resolve();
    expect(write.mock.calls.map(([entry]) => entry)).toEqual([
      'uncaught error: e0',
      'uncaught error: e1',
      'more than 2 frontend errors this session, no longer logging them'
    ]);
  });

  // Vitest fails the run on an unhandled rejection, so reaching the end is the check.
  it('swallows write failures', async () => {
    const write = vi.fn((): Promise<void> => {
      throw new Error('no backend');
    });
    const log = createErrorLogger(write);
    expect(() => log('page error', new Error('x'))).not.toThrow();
    await vi.waitFor(() => expect(write).toHaveBeenCalledOnce());
    await new Promise((r) => setTimeout(r, 0));
  });
});
