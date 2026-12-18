import { beforeNavigate, goto } from '$app/navigation';
import { page } from '$app/state';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { untrack } from 'svelte';
import { unsavedChanges } from '$lib/stores/unsaved-changes.svelte';

export interface UnsavedGuardOptions {
  /** `'discard'` for forms that only discard; `'save-or-discard'` for reconcile. */
  mode: 'discard' | 'save-or-discard';
  /** Whether the screen currently has unsaved changes. */
  dirty: () => boolean;
  /** Whether a save/delete/finish is in flight (blocks new prompts). */
  busy?: () => boolean;
  /**
   * Whether page-level guards (`beforeNavigate`, `unsavedChanges`,
   * `onCloseRequested`, `beforeunload`) are active. Pass `() => !embedded` for
   * forms that can also render inside a modal dialog so they never hijack the host page.
   */
  enabled?: () => boolean;
  /**
   * Allow same-pathname query refinements (e.g. search or date URL params on
   * reconcile) without prompting. Defaults to `false`.
   */
  allowSamePathname?: boolean;
  /** Fallback destination if a canceled navigation had no target URL. */
  fallbackHref?: string;
  /** Required in `'save-or-discard'` mode: saves changes and returns true on success. */
  onSave?: () => Promise<boolean>;
}

export interface UnsavedGuard {
  /** Dialog open state (writable for `bind:open`). */
  open: boolean;
  /** True when the window close button asked, not an in-app navigation or book switch. */
  readonly closeRequested: boolean;
  /** Ask before leaving (for Cancel buttons, embedded dialog Esc, or book switches). */
  confirmLeave(): Promise<boolean>;
  /** Dismiss the prompt and keep editing (resets `closeRequested` and pending state). */
  stay(): void;
  /** Drop unsaved changes and finish the pending close/navigation/promise. */
  leave(): Promise<void>;
  /** Save via `onSave`, then proceed only if saving succeeded. */
  saveAndLeave(): Promise<void>;
  /** Convenience handler for `<DiscardChangesDialog onResolve={guard.resolve} />`. */
  resolve(shouldLeave: boolean): void;
  /** Bypass the guard for an intentional navigation right after saving/deleting/cancelling. */
  bypass(): void;
}

export interface UnsavedGuardStateBox {
  open: boolean;
  closeRequested: boolean;
  suppressed: boolean;
}

export interface UnsavedGuardNavigation {
  to: { route: { id: string | null }; url: { pathname: string; href: string } } | null;
  type: string;
  willUnload: boolean;
  cancel(): void;
}

export interface UnsavedGuardHost {
  state: UnsavedGuardStateBox;
  isWaived: () => boolean;
  currentRoute: () => { id: string | null; pathname: string };
  navigate: (href: string) => Promise<void>;
  destroyWindow: () => Promise<void>;
}

/**
 * Pure state machine behind {@link useUnsavedGuard}, separated so every
 * transition (including the window-close → Esc → navigate regression) can be
 * unit-tested directly under Node.
 */
export function createUnsavedGuardController(
  {
    mode,
    dirty,
    busy,
    enabled = () => true,
    allowSamePathname = false,
    fallbackHref,
    onSave
  }: UnsavedGuardOptions,
  host: UnsavedGuardHost
) {
  let pendingUrl: string | null = null;
  let pendingResolve: ((leave: boolean) => void) | null = null;
  let pendingPromise: Promise<boolean> | null = null;

  function cancelPendingPromise() {
    const resolve = pendingResolve;
    pendingResolve = null;
    pendingPromise = null;
    resolve?.(false);
  }

  function confirmLeave(): Promise<boolean> {
    if (!dirty()) return Promise.resolve(true);
    if (host.state.open) {
      return pendingPromise ?? Promise.resolve(false);
    }
    host.state.closeRequested = false;
    pendingUrl = null;
    host.state.open = true;
    pendingPromise = new Promise<boolean>((resolve) => {
      pendingResolve = resolve;
    });
    return pendingPromise;
  }

  function stay() {
    host.state.open = false;
    host.state.closeRequested = false;
    pendingUrl = null;
    cancelPendingPromise();
  }

  async function completeLeave(
    wasClose: boolean,
    targetUrl: string | null,
    resolve: ((leave: boolean) => void) | null
  ) {
    if (resolve) {
      resolve(true);
      return;
    }
    host.state.suppressed = true;
    if (wasClose) {
      await host.destroyWindow();
      return;
    }
    const destination = targetUrl ?? fallbackHref;
    if (!destination) {
      host.state.suppressed = false;
      return;
    }
    await host.navigate(destination).finally(() => {
      host.state.suppressed = false;
    });
  }

  async function leave() {
    const wasClose = host.state.closeRequested;
    const targetUrl = pendingUrl;
    const resolve = pendingResolve;
    host.state.open = false;
    host.state.closeRequested = false;
    pendingUrl = null;
    pendingResolve = null;
    pendingPromise = null;
    await completeLeave(wasClose, targetUrl, resolve);
  }

  async function saveAndLeave() {
    if (mode !== 'save-or-discard' || !onSave || busy?.()) return;
    const wasClose = host.state.closeRequested;
    const targetUrl = pendingUrl;
    const ok = await onSave();
    if (!ok) return;
    const resolve = pendingResolve;
    host.state.open = false;
    host.state.closeRequested = false;
    pendingUrl = null;
    pendingResolve = null;
    pendingPromise = null;
    await completeLeave(wasClose, targetUrl, resolve);
  }

  function resolve(shouldLeave: boolean) {
    if (shouldLeave) void leave();
    else stay();
  }

  function bypass() {
    host.state.suppressed = true;
  }

  function handleCloseRequested(preventDefault: () => void) {
    preventDefault();
    cancelPendingPromise();
    pendingUrl = null;
    host.state.closeRequested = true;
    host.state.open = true;
  }

  function handleBeforeNavigate(nav: UnsavedGuardNavigation) {
    if (!enabled() || host.state.suppressed || host.isWaived() || busy?.() || !dirty()) return;
    const to = nav.to;
    if (allowSamePathname && to) {
      const current = host.currentRoute();
      if (to.route.id === current.id && to.url.pathname === current.pathname) return;
    }
    if (nav.type === 'leave' || nav.willUnload) {
      // Window closes go through onCloseRequested; external unloads use beforeunload.
      nav.cancel();
      return;
    }
    if (!to) return;
    cancelPendingPromise();
    // Explicitly clear closeRequested so a prior dismissed close can never
    // destroy the window on a subsequent navigation.
    host.state.closeRequested = false;
    pendingUrl = to.url.href;
    host.state.open = true;
    nav.cancel();
  }

  return {
    confirmLeave,
    stay,
    leave,
    saveAndLeave,
    resolve,
    bypass,
    handleCloseRequested,
    handleBeforeNavigate
  };
}

/**
 * Unified unsaved-changes guard wiring `beforeNavigate`, the `unsavedChanges`
 * book-switch store, Tauri's `onCloseRequested`, and browser `beforeunload`.
 */
export function useUnsavedGuard(options: UnsavedGuardOptions): UnsavedGuard {
  const { dirty, enabled = () => true } = options;

  let open = $state(false);
  let closeRequested = $state(false);
  let suppressed = $state(false);

  const controller = createUnsavedGuardController(options, {
    state: {
      get open() {
        return open;
      },
      set open(v) {
        open = v;
      },
      get closeRequested() {
        return closeRequested;
      },
      set closeRequested(v) {
        closeRequested = v;
      },
      get suppressed() {
        return suppressed;
      },
      set suppressed(v) {
        suppressed = v;
      }
    },
    isWaived: () => unsavedChanges.value.waived,
    currentRoute: () => ({ id: page.route.id, pathname: page.url.pathname }),
    navigate: async (href) => {
      // `href` is an already-resolved destination from beforeNavigate or fallbackHref.
      // eslint-disable-next-line svelte/no-navigation-without-resolve
      await goto(href);
    },
    destroyWindow: async () => {
      if (isTauri()) await getCurrentWindow().destroy();
    }
  });

  // Register with the shared book-switch guard while page-level guards are active.
  $effect(() => {
    const active = enabled();
    if (!active) {
      untrack(() => {
        if (unsavedChanges.value.confirmLeave === controller.confirmLeave) {
          unsavedChanges.value.dirty = false;
          unsavedChanges.value.waived = false;
          unsavedChanges.value.confirmLeave = null;
        }
      });
      return;
    }
    unsavedChanges.value.dirty = suppressed ? false : dirty();
    unsavedChanges.value.waived = false;
    unsavedChanges.value.confirmLeave = controller.confirmLeave;
    return () => {
      if (unsavedChanges.value.confirmLeave === controller.confirmLeave) {
        unsavedChanges.value.dirty = false;
        unsavedChanges.value.waived = false;
        unsavedChanges.value.confirmLeave = null;
      }
    };
  });

  // Closing the window with unsaved changes must prompt. SvelteKit's
  // `willUnload` has no native confirmation, so hook Tauri's close-requested
  // event (and `beforeunload` for the browser dev shell).
  $effect(() => {
    if (!enabled() || !dirty() || suppressed) return;
    if (typeof window === 'undefined') return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    // Guard the Tauri-only call: getCurrentWindow() throws synchronously on a
    // plain-browser host, and a throwing effect corrupts Svelte's effect tree.
    if (isTauri()) {
      void getCurrentWindow()
        .onCloseRequested((event) => {
          controller.handleCloseRequested(() => event.preventDefault());
        })
        .then((fn) => {
          if (disposed) fn();
          else unlisten = fn;
        })
        .catch(() => {
          // Registration failed; the beforeunload listener below still prompts.
        });
    }
    const beforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', beforeUnload);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('beforeunload', beforeUnload);
    };
  });

  beforeNavigate((nav) => {
    controller.handleBeforeNavigate(nav);
  });

  return {
    get open() {
      return open;
    },
    set open(value: boolean) {
      open = value;
    },
    get closeRequested() {
      return closeRequested;
    },
    confirmLeave: controller.confirmLeave,
    stay: controller.stay,
    leave: controller.leave,
    saveAndLeave: controller.saveAndLeave,
    resolve: controller.resolve,
    bypass: controller.bypass
  };
}
