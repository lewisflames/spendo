import type { Attachment } from 'svelte/attachments';

interface TooltipOptions {
  /** Only show when the element’s text is cut off (truncated cells and labels). */
  truncated?: boolean;
}

interface TooltipEntry {
  text: string;
  truncated: boolean;
}

const SHOW_DELAY_MS = 400;
const GAP_PX = 6;
const EDGE_PX = 8;
const TOOLTIP_ID = 'spendo-tooltip';
const TOOLTIP_CLASS =
  'pointer-events-none fixed z-50 max-w-xs rounded-md bg-foreground px-3 py-1.5 text-xs text-background shadow-sm animate-in fade-in-0 zoom-in-95';
const SCROLL_OPTS: AddEventListenerOptions = { capture: true, passive: true };

const entries = new WeakMap<HTMLElement, TooltipEntry>();

let delegatedDoc: Document | null = null;
let activeNode: HTMLElement | null = null;
let tip: HTMLDivElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let activeListenersAttached = false;

function findTooltipTarget(target: EventTarget | null): HTMLElement | null {
  if (!target) return null;
  const el: Element | null =
    typeof (target as Element).closest === 'function'
      ? (target as Element)
      : ((target as Node).parentElement ?? null);
  const hit = el?.closest<HTMLElement>('[data-tooltip]') ?? null;
  return hit && entries.has(hit) ? hit : null;
}

function addDescribedBy(node: HTMLElement, id: string) {
  const existing = node.getAttribute('aria-describedby');
  const tokens = existing ? existing.split(/\s+/).filter(Boolean) : [];
  if (!tokens.includes(id)) {
    tokens.push(id);
    node.setAttribute('aria-describedby', tokens.join(' '));
  }
}

function removeDescribedBy(node: HTMLElement, id: string) {
  const existing = node.getAttribute('aria-describedby');
  if (!existing) return;
  const tokens = existing.split(/\s+/).filter((t) => t && t !== id);
  if (tokens.length > 0) {
    node.setAttribute('aria-describedby', tokens.join(' '));
  } else {
    node.removeAttribute('aria-describedby');
  }
}

function place(anchor: DOMRect, el: HTMLDivElement) {
  const box = el.getBoundingClientRect();
  let top = anchor.top - box.height - GAP_PX;
  if (top < EDGE_PX) top = anchor.bottom + GAP_PX;
  const centered = anchor.left + anchor.width / 2 - box.width / 2;
  const left = Math.min(Math.max(EDGE_PX, centered), window.innerWidth - box.width - EDGE_PX);
  el.style.top = `${top}px`;
  el.style.left = `${left}px`;
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') hide();
}

function attachActiveListeners() {
  if (activeListenersAttached) return;
  activeListenersAttached = true;
  window.addEventListener('scroll', hide, SCROLL_OPTS);
  window.addEventListener('keydown', onKeydown);
  window.addEventListener('blur', hide);
  document.addEventListener('pointerdown', hide, true);
}

function detachActiveListeners() {
  if (!activeListenersAttached) return;
  activeListenersAttached = false;
  window.removeEventListener('scroll', hide, SCROLL_OPTS);
  window.removeEventListener('keydown', onKeydown);
  window.removeEventListener('blur', hide);
  document.removeEventListener('pointerdown', hide, true);
}

function hide() {
  clearTimeout(timer);
  timer = undefined;
  if (tip) {
    tip.remove();
    tip = null;
  }
  if (activeNode) {
    removeDescribedBy(activeNode, TOOLTIP_ID);
    activeNode = null;
  }
  detachActiveListeners();
}

function open(node: HTMLElement) {
  if (tip || activeNode !== node || !node.isConnected) {
    hide();
    return;
  }
  const entry = entries.get(node);
  if (!entry || (entry.truncated && node.scrollWidth <= node.clientWidth)) {
    hide();
    return;
  }
  const anchor = node.getBoundingClientRect();
  tip = document.createElement('div');
  tip.id = TOOLTIP_ID;
  tip.setAttribute('role', 'tooltip');
  tip.textContent = entry.text;
  tip.className = TOOLTIP_CLASS;
  document.body.append(tip);
  place(anchor, tip);
  addDescribedBy(node, TOOLTIP_ID);
}

function schedule(node: HTMLElement) {
  hide();
  activeNode = node;
  attachActiveListeners();
  timer = setTimeout(() => {
    timer = undefined;
    open(node);
  }, SHOW_DELAY_MS);
}

function onPointerOver(e: PointerEvent) {
  const next = findTooltipTarget(e.target);
  if (!next || next === activeNode) return;
  if (findTooltipTarget(e.relatedTarget) === next) return;
  schedule(next);
}

function onPointerOut(e: PointerEvent) {
  if (!activeNode) return;
  const leaving = findTooltipTarget(e.target);
  if (!leaving || leaving !== activeNode) return;
  if (findTooltipTarget(e.relatedTarget) === leaving) return;
  hide();
}

function onFocusIn(e: FocusEvent) {
  const target = findTooltipTarget(e.target);
  if (!target || target === activeNode) return;
  if (target.matches(':focus-visible')) schedule(target);
}

function onFocusOut(e: FocusEvent) {
  if (!activeNode) return;
  const leaving = findTooltipTarget(e.target);
  if (!leaving || leaving !== activeNode) return;
  if (findTooltipTarget(e.relatedTarget) === leaving) return;
  hide();
}

function ensureDelegatedListeners() {
  if (delegatedDoc === document) return;
  hide();
  delegatedDoc = document;
  document.addEventListener('pointerover', onPointerOver);
  document.addEventListener('pointerout', onPointerOut);
  document.addEventListener('focusin', onFocusIn);
  document.addEventListener('focusout', onFocusOut);
}

/**
 * Themed hover/focus tooltip, replacing native `title` hints (slow, unstyled,
 * ignore dark mode). Usage: `<Button {@attach tooltip('Delete')}>`. A null or
 * empty text renders nothing, so conditional hints need no wrapper.
 */
export function tooltip(
  text: string | null | undefined,
  { truncated = false }: TooltipOptions = {}
): Attachment<HTMLElement> {
  return (node) => {
    if (!text) return;
    ensureDelegatedListeners();
    const entry: TooltipEntry = { text, truncated };
    entries.set(node, entry);
    node.setAttribute('data-tooltip', '');

    return () => {
      if (entries.get(node) === entry) {
        entries.delete(node);
        node.removeAttribute('data-tooltip');
      }
      if (activeNode === node) hide();
    };
  };
}
