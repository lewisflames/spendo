import { describe, expect, it, vi } from 'vitest';
import {
  createUnsavedGuardController,
  type UnsavedGuardHost,
  type UnsavedGuardOptions
} from './use-unsaved-guard.svelte';

function makeGuard(options: Partial<UnsavedGuardOptions> = {}) {
  const state = { open: false, closeRequested: false, suppressed: false };
  let waived = false;
  const navigate = vi.fn(async () => {});
  const destroyWindow = vi.fn(async () => {});
  const host: UnsavedGuardHost = {
    state,
    isWaived: () => waived,
    currentRoute: () => ({ id: '/reconcile/[guid]', pathname: '/reconcile/bank' }),
    navigate,
    destroyWindow
  };
  const controller = createUnsavedGuardController(
    {
      mode: 'save-or-discard',
      dirty: () => true,
      allowSamePathname: true,
      onSave: async () => true,
      ...options
    },
    host
  );
  return {
    state,
    controller,
    navigate,
    destroyWindow,
    setWaived(v: boolean) {
      waived = v;
    }
  };
}

describe('createUnsavedGuardController', () => {
  it('resets closeRequested on stay() and beforeNavigate so later navigation never destroys window', async () => {
    const { state, controller, navigate, destroyWindow } = makeGuard();

    // 1. OS window close requested while dirty.
    const preventDefault = vi.fn();
    controller.handleCloseRequested(preventDefault);
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(state.open).toBe(true);
    expect(state.closeRequested).toBe(true);

    // 2. Dismissing via Esc / Stay clears closeRequested.
    controller.stay();
    expect(state.open).toBe(false);
    expect(state.closeRequested).toBe(false);

    // 3. Even if closeRequested were somehow stale, beforeNavigate clears it.
    state.closeRequested = true;
    const cancel = vi.fn();
    controller.handleBeforeNavigate({
      to: { route: { id: '/transactions' }, url: new URL('http://localhost/transactions') },
      type: 'link',
      willUnload: false,
      cancel
    });
    expect(cancel).toHaveBeenCalledOnce();
    expect(state.open).toBe(true);
    expect(state.closeRequested).toBe(false);

    // 4. Leaving navigates instead of destroying the window.
    await controller.leave();
    expect(destroyWindow).not.toHaveBeenCalled();
    expect(navigate).toHaveBeenCalledWith('http://localhost/transactions');
  });

  it('destroys window when confirming a close request in discard mode', async () => {
    const { state, controller, destroyWindow, navigate } = makeGuard({ mode: 'discard' });

    controller.handleCloseRequested(vi.fn());
    expect(state.open).toBe(true);
    expect(state.closeRequested).toBe(true);

    await controller.leave();
    expect(destroyWindow).toHaveBeenCalledOnce();
    expect(navigate).not.toHaveBeenCalled();
  });

  it('handles save-or-discard book switches via confirmLeave + saveAndLeave', async () => {
    const onSave = vi.fn(async () => true);
    const { state, controller, destroyWindow, navigate } = makeGuard({ onSave });

    const pending = controller.confirmLeave();
    expect(state.open).toBe(true);
    expect(state.closeRequested).toBe(false);

    await controller.saveAndLeave();
    expect(onSave).toHaveBeenCalledOnce();
    expect(await pending).toBe(true);
    expect(destroyWindow).not.toHaveBeenCalled();
    expect(navigate).not.toHaveBeenCalled();
  });

  it('keeps prompt open when onSave returns false', async () => {
    const onSave = vi.fn(async () => false);
    const { state, controller, navigate } = makeGuard({ onSave });

    const cancel = vi.fn();
    controller.handleBeforeNavigate({
      to: { route: { id: '/accounts' }, url: new URL('http://localhost/accounts') },
      type: 'link',
      willUnload: false,
      cancel
    });
    expect(state.open).toBe(true);

    await controller.saveAndLeave();
    expect(state.open).toBe(true);
    expect(navigate).not.toHaveBeenCalled();
  });

  it('allows navigation when disabled (embedded form) while confirmLeave still prompts', async () => {
    const { state, controller } = makeGuard({ mode: 'discard', enabled: () => false });

    const cancel = vi.fn();
    controller.handleBeforeNavigate({
      to: { route: { id: '/accounts' }, url: new URL('http://localhost/accounts') },
      type: 'link',
      willUnload: false,
      cancel
    });
    expect(cancel).not.toHaveBeenCalled();
    expect(state.open).toBe(false);

    const decision = controller.confirmLeave();
    expect(state.open).toBe(true);
    controller.resolve(false);
    expect(await decision).toBe(false);
    expect(state.open).toBe(false);
  });

  it('allows same-pathname query updates only when allowSamePathname is true', () => {
    const allowed = makeGuard({ allowSamePathname: true });
    const cancel1 = vi.fn();
    allowed.controller.handleBeforeNavigate({
      to: {
        route: { id: '/reconcile/[guid]' },
        url: new URL('http://localhost/reconcile/bank?q=rent')
      },
      type: 'goto',
      willUnload: false,
      cancel: cancel1
    });
    expect(cancel1).not.toHaveBeenCalled();

    const blocked = makeGuard({ allowSamePathname: false });
    const cancel2 = vi.fn();
    blocked.controller.handleBeforeNavigate({
      to: {
        route: { id: '/reconcile/[guid]' },
        url: new URL('http://localhost/reconcile/bank?duplicate=other')
      },
      type: 'goto',
      willUnload: false,
      cancel: cancel2
    });
    expect(cancel2).toHaveBeenCalledOnce();
    expect(blocked.state.open).toBe(true);
  });

  it('respects bypass() and waived state', () => {
    const { controller, setWaived } = makeGuard();
    setWaived(true);
    const cancel1 = vi.fn();
    controller.handleBeforeNavigate({
      to: { route: { id: '/' }, url: new URL('http://localhost/') },
      type: 'goto',
      willUnload: false,
      cancel: cancel1
    });
    expect(cancel1).not.toHaveBeenCalled();

    setWaived(false);
    controller.bypass();
    const cancel2 = vi.fn();
    controller.handleBeforeNavigate({
      to: { route: { id: '/' }, url: new URL('http://localhost/') },
      type: 'goto',
      willUnload: false,
      cancel: cancel2
    });
    expect(cancel2).not.toHaveBeenCalled();
  });
});
