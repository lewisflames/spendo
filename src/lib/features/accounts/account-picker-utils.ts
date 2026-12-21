import type { AccountListNode, AccountNode } from '$lib/tauri';
import { accountTypeLabel } from './account-types';

/** Structural account tree node satisfied by both `AccountNode` and `AccountListNode`. */
export type AccountTreeNode =
  | AccountNode
  | AccountListNode
  | {
      guid: string;
      name: string;
      accountType: string;
      code: string | null;
      description: string | null;
      placeholder: boolean;
      commodity: string | null;
      commodityGuid: string | null;
      children: readonly AccountTreeNode[];
    };

export interface PickerAccount {
  guid: string;
  /** Full display path, e.g. `Expenses › Groceries` (search, sort, tooltips). */
  label: string;
  /** Leaf account name, e.g. `Groceries`. */
  display: string;
  /** Optional note shown under the name; never used as the display label. */
  description: string | null;
  /** Optional account code, shown as a chip next to the name. */
  code: string | null;
  /** Ancestor display path; set only when `display` is shared by several options. */
  parentPath: string | null;
  accountType: string;
  placeholder: boolean;
  commodity: string | null;
  /** Precomputed lowercase search haystack (label, name, description, code, type, commodity). */
  searchText?: string;
  /** Precomputed lowercase `display` for ranking without per-keystroke allocations. */
  displayLower?: string;
  /** Precomputed lowercase `label` for ranking without per-keystroke allocations. */
  labelLower?: string;
}

const LABEL_COLLATOR = new Intl.Collator();

export const PICKER_RENDER_CAP = 80;

export interface FilteredPickerAccounts {
  items: PickerAccount[];
  /** Total matches before applying the render cap. */
  totalMatches: number;
  /** Matches omitted because of the render cap. */
  truncatedCount: number;
}

/** Build the lowercase search string for one account option. */
export function buildPickerSearchText(
  opt: Pick<
    PickerAccount,
    'label' | 'display' | 'description' | 'code' | 'accountType' | 'commodity'
  >
): string {
  return [
    opt.label,
    opt.display,
    opt.description ?? '',
    opt.code ?? '',
    accountTypeLabel(opt.accountType),
    opt.commodity ?? ''
  ]
    .filter(Boolean)
    .join(' ')
    .toLowerCase();
}

/**
 * Filter and rank picker accounts in JS so `<Command.Root shouldFilter={false}>`
 * never detaches and re-appends DOM nodes on each keystroke.
 *
 * Every whitespace-separated token must match the precomputed `searchText`
 * (case-insensitive). Matches rank by exact leaf name, prefix, leaf substring,
 * full path substring, then other metadata, preserving input order on ties.
 * When unfiltered and capped, the currently selected account stays visible.
 */
export function filterPickerAccounts(
  options: readonly PickerAccount[],
  query: string,
  opts?: { selectedGuid?: string; cap?: number }
): FilteredPickerAccounts {
  const cap = opts?.cap ?? PICKER_RENDER_CAP;
  const q = query.trim().toLowerCase();
  if (!q) {
    const totalMatches = options.length;
    if (totalMatches <= cap) {
      return { items: [...options], totalMatches, truncatedCount: 0 };
    }
    const items = options.slice(0, cap);
    if (opts?.selectedGuid && !items.some((o) => o.guid === opts.selectedGuid)) {
      const selected = options.find((o) => o.guid === opts.selectedGuid);
      if (selected) items.splice(0, 0, selected);
      if (items.length > cap) items.length = cap;
    }
    return { items, totalMatches, truncatedCount: totalMatches - items.length };
  }

  const tokens = q.split(/\s+/);
  const hits: { opt: PickerAccount; score: number }[] = [];
  for (const opt of options) {
    const haystack = opt.searchText ?? buildPickerSearchText(opt);
    const matched =
      tokens.length === 1
        ? haystack.includes(q)
        : tokens.every((token) => haystack.includes(token));
    if (!matched) continue;
    const displayLower = opt.displayLower ?? opt.display.toLowerCase();
    const score =
      displayLower === q
        ? 4
        : displayLower.startsWith(q)
          ? 3
          : displayLower.includes(q)
            ? 2
            : (opt.labelLower ?? opt.label.toLowerCase()).includes(q)
              ? 1
              : 0;
    hits.push({ opt, score });
  }
  hits.sort((a, b) => b.score - a.score);
  const totalMatches = hits.length;
  const items = hits.slice(0, cap).map((h) => h.opt);
  return { items, totalMatches, truncatedCount: totalMatches - items.length };
}

/** Null out `parentPath` entries whose `display` is unique among `rows`. */
export function keepDuplicateParentPaths<T extends { display: string; parentPath: string | null }>(
  rows: T[]
): void {
  const counts = new Map<string, number>();
  for (const row of rows) counts.set(row.display, (counts.get(row.display) ?? 0) + 1);
  for (const row of rows) {
    if ((counts.get(row.display) ?? 0) < 2) row.parentPath = null;
  }
}

/** Flatten account trees into picker options with leaf display names. */
export function flattenAccountsForPicker(
  trees: readonly AccountTreeNode[] | null | undefined,
  opts?: { excludeGuids?: Set<string> | string[]; hidePlaceholders?: boolean }
): PickerAccount[] {
  if (!trees) return [];
  const excluded = new Set(opts?.excludeGuids ?? []);
  const hidePlaceholders = opts?.hidePlaceholders ?? false;
  const out: PickerAccount[] = [];
  function walk(nodes: readonly AccountTreeNode[], ancestors: string[]) {
    for (const n of nodes) {
      const display = n.name;
      const path = [...ancestors, display];
      if (!excluded.has(n.guid) && !(hidePlaceholders && n.placeholder)) {
        const label = path.join(' › ');
        const entry: PickerAccount = {
          guid: n.guid,
          label,
          display,
          description: n.description,
          code: n.code,
          parentPath: path.slice(0, -1).join(' › ') || null,
          accountType: n.accountType,
          placeholder: n.placeholder,
          commodity: n.commodity,
          displayLower: display.toLowerCase(),
          labelLower: label.toLowerCase()
        };
        entry.searchText = buildPickerSearchText(entry);
        out.push(entry);
      }
      if (n.children.length > 0) walk(n.children, path);
    }
  }
  walk(trees, []);
  keepDuplicateParentPaths(out);
  out.sort((a, b) => LABEL_COLLATOR.compare(a.label, b.label));
  return out;
}

/** Collect a guid plus all descendant guids (for move-parent exclusion). */
export function subtreeGuids(
  trees: readonly AccountTreeNode[] | null | undefined,
  guid: string
): Set<string> {
  const found = new Set<string>();
  function find(nodes: readonly AccountTreeNode[]): AccountTreeNode | null {
    for (const n of nodes) {
      if (n.guid === guid) return n;
      const hit = find(n.children);
      if (hit) return hit;
    }
    return null;
  }
  const node = trees ? find(trees) : null;
  if (!node) return new Set([guid]);
  function collect(n: AccountTreeNode) {
    found.add(n.guid);
    for (const c of n.children) collect(c);
  }
  collect(node);
  return found;
}
