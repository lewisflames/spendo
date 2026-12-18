import { resolve } from '$app/paths';
import type { Pathname, ResolvedPathname } from '$app/types';
import type { Component } from 'svelte';
import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
import BadgePercent from '@lucide/svelte/icons/badge-percent';
import Briefcase from '@lucide/svelte/icons/briefcase';
import ChartColumnStacked from '@lucide/svelte/icons/chart-column-stacked';
import CalendarClock from '@lucide/svelte/icons/calendar-clock';
import CircleArrowUp from '@lucide/svelte/icons/circle-arrow-up';
import HandCoins from '@lucide/svelte/icons/hand-coins';
import Landmark from '@lucide/svelte/icons/landmark';
import LayoutDashboard from '@lucide/svelte/icons/layout-dashboard';
import ListFilter from '@lucide/svelte/icons/list-filter';
import PiggyBank from '@lucide/svelte/icons/piggy-bank';
import Receipt from '@lucide/svelte/icons/receipt';
import Scale from '@lucide/svelte/icons/scale';
import ScrollText from '@lucide/svelte/icons/scroll-text';
import Store from '@lucide/svelte/icons/store';
import Tags from '@lucide/svelte/icons/tags';
import { PAGE_META } from './page-meta';

export type NavBadgeKey = 'reconcile' | 'scheduled';

/** `g`-chord targets for the app’s primary pages. */
export const NAV_CHORD_TARGETS = {
  h: '/',
  t: '/transactions',
  c: '/accounts',
  r: '/reconcile',
  a: '/reports/balance-sheet',
  s: '/scheduled',
  b: '/budgets',
  p: '/reports/pnl',
  x: '/reports/tax',
  e: '/reports/spending',
  i: '/portfolio'
} as const;

export type NavChordKey = keyof typeof NAV_CHORD_TARGETS;

export interface NavItem {
  id: string;
  label: string;
  icon: Component;
  /** Palette / global search keywords. */
  keywords: string[];
  href: Pathname;
  /** `g`-chord key, shown in collapsed tooltips and the shortcuts help. */
  chord?: NavChordKey;
  match: (pathname: string) => boolean;
  badge?: NavBadgeKey;
}

export interface NavGroup {
  label: string;
  items: NavItem[];
}

/**
 * `resolve()` for a nav entry. Its arguments are typed per route, and once the
 * app has more than 25 pathnames TypeScript can no longer match a `Pathname`
 * union against them, so this names one member: every `Pathname` takes no params.
 */
export function navHref(href: Pathname): ResolvedPathname {
  return resolve(href as '/');
}

export const NAV_GROUPS: NavGroup[] = [
  {
    label: 'Ledger',
    items: [
      {
        id: 'overview',
        label: PAGE_META.overview.title,
        icon: LayoutDashboard,
        keywords: ['overview', 'home', 'dashboard', 'summary', 'net worth'],
        href: '/',
        chord: 'h',
        match: (pathname) => pathname === '/'
      },
      {
        id: 'transactions',
        label: PAGE_META.transactions.title,
        icon: ArrowLeftRight,
        keywords: ['transactions', 'ledger', 'journal'],
        href: '/transactions',
        chord: 't',
        match: (pathname) =>
          pathname === '/transactions' ||
          pathname.startsWith('/transactions/') ||
          pathname.startsWith('/import/')
      },
      {
        id: 'accounts',
        label: PAGE_META.accounts.title,
        icon: Landmark,
        keywords: ['accounts', 'assets', 'liabilities', 'equity', 'income', 'expenses', 'bank'],
        href: '/accounts',
        chord: 'c',
        match: (pathname) => pathname === '/accounts' || pathname.startsWith('/accounts/')
      },
      {
        id: 'reconcile',
        label: PAGE_META.reconcile.title,
        icon: Scale,
        keywords: ['reconcile', 'reconciliation', 'bank statement', 'cleared'],
        href: '/reconcile',
        chord: 'r',
        badge: 'reconcile',
        match: (pathname) => pathname === '/reconcile' || pathname.startsWith('/reconcile/')
      }
    ]
  },
  {
    label: 'Planning',
    items: [
      {
        id: 'scheduled',
        label: PAGE_META.scheduled.title,
        icon: CalendarClock,
        keywords: ['scheduled', 'recurring', 'bills', 'subscriptions'],
        href: '/scheduled',
        chord: 's',
        badge: 'scheduled',
        match: (pathname) => pathname === '/scheduled' || pathname.startsWith('/scheduled/')
      },
      {
        id: 'budgets',
        label: PAGE_META.budgets.title,
        icon: PiggyBank,
        keywords: ['budgets', 'budgeting', 'plan'],
        href: '/budgets',
        chord: 'b',
        match: (pathname) => pathname === '/budgets' || pathname.startsWith('/budgets/')
      }
    ]
  },
  {
    label: 'Reports',
    items: [
      {
        id: 'pnl',
        label: PAGE_META.pnl.title,
        icon: Receipt,
        keywords: [
          'cash flow',
          'profit',
          'loss',
          'pnl',
          'income',
          'expenses',
          'savings rate',
          'report'
        ],
        href: '/reports/pnl',
        chord: 'p',
        match: (pathname) => pathname === '/reports/pnl'
      },
      {
        id: 'spending',
        label: PAGE_META.spending.title,
        icon: ChartColumnStacked,
        keywords: ['spending', 'expenses', 'categories', 'where money goes', 'report'],
        href: '/reports/spending',
        chord: 'e',
        match: (pathname) => pathname === '/reports/spending'
      },
      {
        id: 'balance-sheet',
        label: PAGE_META.balanceSheet.title,
        icon: ScrollText,
        keywords: ['balance sheet', 'accounts', 'assets', 'liabilities', 'equity', 'net worth'],
        href: '/reports/balance-sheet',
        chord: 'a',
        match: (pathname) => pathname === '/reports/balance-sheet'
      },
      {
        id: 'tax',
        label: PAGE_META.tax.title,
        icon: BadgePercent,
        keywords: ['tax', 'taxes', 'income tax', 'withholding', 'return', 'irpf', 'report'],
        href: '/reports/tax',
        chord: 'x',
        match: (pathname) => pathname === '/reports/tax'
      }
    ]
  },
  {
    label: 'Investments',
    items: [
      {
        id: 'portfolio',
        label: PAGE_META.portfolio.title,
        icon: Briefcase,
        keywords: ['portfolio', 'investments', 'holdings', 'stocks'],
        href: '/portfolio',
        chord: 'i',
        match: (pathname) =>
          pathname === '/portfolio' ||
          (pathname.startsWith('/portfolio/') && pathname !== '/portfolio/gains')
      },
      {
        id: 'realized-gains',
        label: PAGE_META.realizedGains.title,
        icon: HandCoins,
        keywords: ['realized', 'gains', 'capital gains', 'sales', 'dividends', 'tax'],
        href: '/portfolio/gains',
        match: (pathname) => pathname === '/portfolio/gains'
      }
    ]
  },
  {
    label: 'Manage',
    items: [
      {
        id: 'payees',
        label: PAGE_META.payees.title,
        icon: Store,
        keywords: ['payees', 'merchants', 'shops', 'rename', 'merge'],
        href: '/payees',
        match: (pathname) => pathname === '/payees'
      },
      {
        id: 'tags',
        label: PAGE_META.tags.title,
        icon: Tags,
        keywords: ['tags', 'labels', 'rename', 'merge'],
        href: '/tags',
        match: (pathname) => pathname === '/tags'
      },
      {
        id: 'import-rules',
        label: PAGE_META.importRules.title,
        icon: ListFilter,
        keywords: ['import rules', 'rules', 'csv', 'categorize', 'auto category'],
        href: '/import-rules',
        match: (pathname) => pathname === '/import-rules'
      }
    ]
  }
];

/** Sidebar footer entry while a newer release is available (`updateNavEntry`
 * in `$lib/stores/nav.svelte.ts`): it opens the About page's Updates card. */
export const UPDATE_NAV_ITEM = {
  id: 'update-available',
  label: 'Update available',
  icon: CircleArrowUp,
  href: '/about',
  hash: '#updates'
} as const satisfies { id: string; label: string; icon: Component; href: Pathname; hash: string };
