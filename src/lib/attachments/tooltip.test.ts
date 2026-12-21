import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { tooltip } from './tooltip';

type ListenerRecord = {
  type: string;
  fn: EventListener;
  options?: boolean | AddEventListenerOptions;
};

class FakeTarget {
  listeners: ListenerRecord[] = [];

  addEventListener(type: string, fn: EventListener, options?: boolean | AddEventListenerOptions) {
    this.listeners.push({ type, fn, options });
  }

  removeEventListener(
    type: string,
    fn: EventListener,
    options?: boolean | AddEventListenerOptions
  ) {
    const capture = typeof options === 'boolean' ? options : Boolean(options?.capture);
    this.listeners = this.listeners.filter((l) => {
      const lCapture = typeof l.options === 'boolean' ? l.options : Boolean(l.options?.capture);
      return !(l.type === type && l.fn === fn && lCapture === capture);
    });
  }

  dispatch(type: string, event: Record<string, unknown> = {}) {
    for (const l of [...this.listeners]) {
      if (l.type === type) l.fn({ type, ...event } as unknown as Event);
    }
  }

  count(type: string): number {
    return this.listeners.filter((l) => l.type === type).length;
  }
}

class FakeElement extends FakeTarget {
  tagName: string;
  id = '';
  className = '';
  textContent = '';
  style: Record<string, string> = {};
  parentElement: FakeElement | null = null;
  children: FakeElement[] = [];
  isConnected = true;
  scrollWidth = 100;
  clientWidth = 100;
  focusVisible = false;
  rect: DOMRect = {
    top: 100,
    bottom: 130,
    left: 200,
    right: 280,
    width: 80,
    height: 30,
    x: 200,
    y: 100,
    toJSON: () => ({})
  };
  private attrs = new Map<string, string>();

  constructor(tagName = 'div') {
    super();
    this.tagName = tagName.toUpperCase();
  }

  append(...nodes: FakeElement[]) {
    for (const n of nodes) {
      n.parentElement = this;
      n.isConnected = this.isConnected;
      this.children.push(n);
    }
  }

  remove() {
    if (!this.parentElement) return;
    this.parentElement.children = this.parentElement.children.filter((c) => c !== this);
    this.parentElement = null;
    this.isConnected = false;
  }

  setAttribute(name: string, value: string) {
    this.attrs.set(name, value);
    if (name === 'id') this.id = value;
  }

  getAttribute(name: string): string | null {
    return this.attrs.get(name) ?? null;
  }

  hasAttribute(name: string): boolean {
    return this.attrs.has(name);
  }

  removeAttribute(name: string) {
    this.attrs.delete(name);
  }

  closest(selector: string): FakeElement | null {
    if (selector === '[data-tooltip]' && this.hasAttribute('data-tooltip')) return this;
    return this.parentElement?.closest(selector) ?? null;
  }

  matches(selector: string): boolean {
    if (selector === ':focus-visible') return this.focusVisible;
    return false;
  }

  getBoundingClientRect(): DOMRect {
    return this.rect;
  }
}

class FakeDocument extends FakeTarget {
  body = new FakeElement('body');

  createElement(tag: string): FakeElement {
    const el = new FakeElement(tag);
    el.rect = {
      top: 0,
      bottom: 24,
      left: 0,
      right: 120,
      width: 120,
      height: 24,
      x: 0,
      y: 0,
      toJSON: () => ({})
    };
    return el;
  }

  tooltips(): FakeElement[] {
    return this.body.children.filter((el) => el.getAttribute('role') === 'tooltip');
  }
}

class FakeWindow extends FakeTarget {
  innerWidth = 1000;
}

describe('tooltip attachment (delegated controller)', () => {
  let doc: FakeDocument;
  let win: FakeWindow;
  const cleanups: (() => void)[] = [];

  function attach(
    el: FakeElement,
    text: string | null | undefined,
    opts?: { truncated?: boolean }
  ) {
    const fn = tooltip(text, opts)(el as unknown as HTMLElement);
    if (typeof fn === 'function') cleanups.push(fn);
    return fn;
  }

  beforeEach(() => {
    vi.useFakeTimers();
    doc = new FakeDocument();
    win = new FakeWindow();
    vi.stubGlobal('document', doc);
    vi.stubGlobal('window', win);
  });

  afterEach(() => {
    while (cleanups.length > 0) cleanups.pop()?.();
    vi.runAllTimers();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('registers zero per-node listeners and zero window listeners while idle', () => {
    const nodes = Array.from({ length: 50 }, () => {
      const el = new FakeElement('button');
      doc.body.append(el);
      attach(el, 'Hint');
      return el;
    });

    for (const el of nodes) {
      expect(el.listeners).toHaveLength(0);
      expect(el.hasAttribute('data-tooltip')).toBe(true);
    }
    expect(win.listeners).toHaveLength(0);
    expect(doc.count('pointerover')).toBe(1);
    expect(doc.count('pointerout')).toBe(1);
    expect(doc.count('focusin')).toBe(1);
    expect(doc.count('focusout')).toBe(1);
    expect(doc.count('pointerdown')).toBe(0);
  });

  it('does nothing for null or empty text', () => {
    const el = new FakeElement('button');
    doc.body.append(el);
    expect(attach(el, null)).toBeUndefined();
    expect(attach(el, '')).toBeUndefined();
    expect(el.hasAttribute('data-tooltip')).toBe(false);
    expect(doc.listeners).toHaveLength(0);
    expect(win.listeners).toHaveLength(0);
  });

  it('shows after 400ms, attaches active window listeners only while pending/visible, and detaches on hide', () => {
    const el = new FakeElement('button');
    doc.body.append(el);
    attach(el, 'Delete');

    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    expect(doc.tooltips()).toHaveLength(0);
    expect(win.count('scroll')).toBe(1);
    expect(win.listeners.find((l) => l.type === 'scroll')?.options).toEqual({
      capture: true,
      passive: true
    });
    expect(win.count('keydown')).toBe(1);
    expect(win.count('blur')).toBe(1);
    expect(doc.count('pointerdown')).toBe(1);

    vi.advanceTimersByTime(399);
    expect(doc.tooltips()).toHaveLength(0);

    vi.advanceTimersByTime(1);
    expect(doc.tooltips()).toHaveLength(1);
    expect(doc.tooltips()[0].textContent).toBe('Delete');
    expect(el.getAttribute('aria-describedby')).toBe(doc.tooltips()[0].id);

    win.dispatch('scroll');
    expect(doc.tooltips()).toHaveLength(0);
    expect(el.getAttribute('aria-describedby')).toBeNull();
    expect(win.listeners).toHaveLength(0);
    expect(doc.count('pointerdown')).toBe(0);
  });

  it('preserves existing aria-describedby tokens when showing and hiding', () => {
    const el = new FakeElement('button');
    el.setAttribute('aria-describedby', 'tx-account-error extra-hint');
    doc.body.append(el);
    attach(el, 'Checking account');

    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);

    const tip = doc.tooltips()[0];
    expect(tip).toBeDefined();
    expect(el.getAttribute('aria-describedby')).toBe(`tx-account-error extra-hint ${tip.id}`);

    doc.dispatch('pointerout', { target: el, relatedTarget: doc.body });
    expect(doc.tooltips()).toHaveLength(0);
    expect(el.getAttribute('aria-describedby')).toBe('tx-account-error extra-hint');
  });

  it('respects truncated: true and detaches active listeners when text fits', () => {
    const el = new FakeElement('span');
    el.scrollWidth = 100;
    el.clientWidth = 100;
    doc.body.append(el);
    attach(el, 'Short', { truncated: true });

    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(0);
    expect(win.listeners).toHaveLength(0);

    el.scrollWidth = 150;
    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);
    expect(doc.tooltips()[0].textContent).toBe('Short');
  });

  it('opens on focusin only when :focus-visible matches, and hides on focusout, Escape, blur, and pointerdown', () => {
    const el = new FakeElement('button');
    doc.body.append(el);
    attach(el, 'Keyboard hint');

    el.focusVisible = false;
    doc.dispatch('focusin', { target: el });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(0);

    el.focusVisible = true;
    doc.dispatch('focusin', { target: el });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);

    win.dispatch('keydown', { key: 'Escape' });
    expect(doc.tooltips()).toHaveLength(0);
    expect(win.listeners).toHaveLength(0);

    // Reopen and close via blur
    doc.dispatch('focusin', { target: el });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);
    win.dispatch('blur');
    expect(doc.tooltips()).toHaveLength(0);
    expect(win.listeners).toHaveLength(0);

    // Reopen and close via focusout
    doc.dispatch('focusin', { target: el });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);
    doc.dispatch('focusout', { target: el, relatedTarget: doc.body });
    expect(doc.tooltips()).toHaveLength(0);

    // Reopen and close via pointerdown
    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);
    doc.dispatch('pointerdown', { target: el });
    expect(doc.tooltips()).toHaveLength(0);
  });

  it('ignores pointer movement between non-tooltip children of the same target', () => {
    const btn = new FakeElement('button');
    const icon = new FakeElement('svg');
    btn.append(icon);
    doc.body.append(btn);
    attach(btn, 'Save');

    doc.dispatch('pointerover', { target: btn, relatedTarget: doc.body });
    vi.advanceTimersByTime(200);
    // Moving from button to child svg must not hide or restart the timer.
    doc.dispatch('pointerout', { target: btn, relatedTarget: icon });
    doc.dispatch('pointerover', { target: icon, relatedTarget: btn });
    vi.advanceTimersByTime(200);
    expect(doc.tooltips()).toHaveLength(1);

    // After Escape, moving inside the same button must not reopen until leaving.
    win.dispatch('keydown', { key: 'Escape' });
    expect(doc.tooltips()).toHaveLength(0);
    doc.dispatch('pointerover', { target: btn, relatedTarget: icon });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(0);
  });

  it('positions above by default, flips below near the top edge, and clamps horizontally', () => {
    const el = new FakeElement('button');
    doc.body.append(el);
    attach(el, 'Positioned');

    // Centered above: anchor top=100, box height=24, gap=6 -> top=70;
    // centered left = 200 + 80/2 - 120/2 = 180
    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()[0].style.top).toBe('70px');
    expect(doc.tooltips()[0].style.left).toBe('180px');
    doc.dispatch('pointerout', { target: el, relatedTarget: doc.body });

    // Near top-left corner: flips below (bottom 25 + 6 = 31) and clamps left to 8
    el.rect = { ...el.rect, top: 5, bottom: 25, left: 0, right: 20, width: 20, height: 20 };
    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()[0].style.top).toBe('31px');
    expect(doc.tooltips()[0].style.left).toBe('8px');
    doc.dispatch('pointerout', { target: el, relatedTarget: doc.body });

    // Near right edge: clamps left to innerWidth(1000) - box.width(120) - 8 = 872
    el.rect = { ...el.rect, top: 100, bottom: 130, left: 960, right: 1000, width: 40, height: 30 };
    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()[0].style.left).toBe('872px');
  });

  it('cleans up marker attribute and hides an open tooltip when unmounted', () => {
    const el = new FakeElement('button');
    el.setAttribute('aria-describedby', 'err-1');
    doc.body.append(el);
    const cleanup = attach(el, 'Remove');

    doc.dispatch('pointerover', { target: el, relatedTarget: doc.body });
    vi.advanceTimersByTime(400);
    expect(doc.tooltips()).toHaveLength(1);

    cleanup?.();
    expect(el.hasAttribute('data-tooltip')).toBe(false);
    expect(el.getAttribute('aria-describedby')).toBe('err-1');
    expect(doc.tooltips()).toHaveLength(0);
    expect(win.listeners).toHaveLength(0);
  });

  it('short-circuits pointerout and focusout without DOM traversal when no tooltip is active', () => {
    const el = new FakeElement('button');
    doc.body.append(el);
    attach(el, 'Hint');

    const closestSpy = vi.spyOn(el, 'closest');
    doc.dispatch('pointerout', { target: el, relatedTarget: doc.body });
    doc.dispatch('focusout', { target: el, relatedTarget: doc.body });
    expect(closestSpy).not.toHaveBeenCalled();
  });
});
