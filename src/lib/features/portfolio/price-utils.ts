import { toast } from '$lib/components/ui/sonner';
import { parseLocalDate, plural } from '$lib/utils/format.svelte';
import type { PriceOrigin, PricesResult } from '$lib/tauri';

/** A cached price older than this many days is flagged stale in the UI. */
export const STALE_PRICE_DAYS = 7;

/** Whole calendar days since `priceDate` (`YYYY-MM-DD` or full timestamp). */
export function priceStaleDays(priceDate: string): number {
  const then = parseLocalDate(priceDate.slice(0, 10));
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  return Math.floor((startOfToday.getTime() - then.getTime()) / 86_400_000);
}

const PRICE_SOURCE_LABELS: Record<PriceOrigin, string> = {
  yahoo: 'Yahoo Finance',
  ecb: 'ECB',
  manual: 'Manual'
};

/**
 * Where a stored price came from, or null when unknown (fetched before Spendo
 * recorded sources, or by an older version).
 */
export function priceSourceLabel(source: PriceOrigin | null): string | null {
  return source === null ? null : (PRICE_SOURCE_LABELS[source] ?? null);
}

/** Most decimals a manual price keeps, mirrored from `manual_prices.rs`. */
export const MAX_PRICE_DECIMALS = 8;

/**
 * Why `text` can’t be saved as a manual price, or '' when it can: a positive
 * decimal with a point (or a comma) and at most `MAX_PRICE_DECIMALS`
 * decimals, no thousands separators. Mirrors `manual_prices::parse_price`.
 */
export function manualPriceError(text: string): string {
  const t = text.trim();
  if (!t) return 'Enter a price';
  const normalized = t.includes('.') ? t : t.replace(',', '.');
  const match = /^(\d*)(?:\.(\d*))?$/.exec(normalized);
  if (!match || (!match[1] && !match[2])) return 'Enter the price as a number, like 12.34';
  const decimals = (match[2] ?? '').replace(/0+$/, '');
  if (decimals.length > MAX_PRICE_DECIMALS) return `Use at most ${MAX_PRICE_DECIMALS} decimals`;
  if (!/[1-9]/.test(normalized)) return 'A price must be more than zero';
  return '';
}

/** Display label of a holding: full name when known, else the ticker mnemonic. */
export function holdingLabel(h: { fullName: string | null; mnemonic: string }): string {
  return h.fullName ?? h.mnemonic;
}

/** Day change in percent, or null without a usable previous price. */
export function dayChangePct(h: { price: number | null; prevPrice: number | null }): number | null {
  if (h.price === null || h.prevPrice === null || h.prevPrice === 0) return null;
  return ((h.price - h.prevPrice) / h.prevPrice) * 100;
}

/** 52-week high/low over the trailing year of price history (or all of it). */
export function range52w(
  history: { date: string; price: number }[] | null | undefined
): { high: number; low: number } | null {
  if (!history || history.length === 0) return null;
  const cutoff = Date.now() - 365 * 24 * 60 * 60 * 1000;
  const window = history.filter((e) => parseLocalDate(e.date).getTime() >= cutoff);
  const source = window.length > 0 ? window : history;
  const prices = source.map((e) => e.price);
  return { high: Math.max(...prices), low: Math.min(...prices) };
}

/**
 * Success/warning toasts for a price refresh; silent when nothing happened.
 * `fixHint` points at the Portfolio symbol overrides (for import flows).
 * Accepts the full `PricesResult` (extra `fetchedAt` ignored).
 */
export function toastPriceResult(
  result: Pick<PricesResult, 'prices' | 'errors'> | null | undefined,
  opts: { fixHint?: boolean } = {}
): void {
  if (!result) return;
  const errorCount = result.errors.length;
  if (errorCount > 0) {
    toast.warning(
      `Prices refreshed with ${plural(errorCount, 'error')}${opts.fixHint ? '. Open Portfolio to fix symbols.' : ''}`
    );
  } else if (result.prices.length > 0) {
    toast.success(opts.fixHint ? 'Prices refreshed' : 'Prices are up to date');
  }
}
