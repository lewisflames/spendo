/**
 * One title and description per page, shared by the page header, the
 * book-less `BookGate` header, breadcrumbs, the sidebar and the palette so
 * they can never drift. Descriptions are plain and carry no trailing period.
 */
export const PAGE_META = {
  overview: { title: 'Overview', description: 'Your finances at a glance' },
  transactions: { title: 'Transactions', description: 'Everything recorded in this book' },
  accounts: { title: 'Accounts', description: 'Your account tree and balances' },
  reconcile: { title: 'Reconcile', description: 'Match your accounts to bank statements' },
  scheduled: { title: 'Scheduled', description: 'Recurring transactions' },
  budgets: { title: 'Budgets', description: 'Planned spending by year, leftovers roll over' },
  pnl: { title: 'Cash flow', description: 'Money in and out for a period, and how much you kept' },
  spending: { title: 'Spending', description: 'Where your money goes, by category' },
  balanceSheet: { title: 'Balance sheet', description: 'What you own and owe on any date' },
  tax: { title: 'Tax summary', description: 'Income, withholding and gains for one tax year' },
  portfolio: { title: 'Portfolio', description: 'Investment holdings and performance' },
  realizedGains: { title: 'Realized gains', description: 'Sales and dividends by year' },
  payees: { title: 'Payees', description: 'Who your transactions were with' },
  tags: { title: 'Tags', description: 'Labels on your transactions' },
  importRules: { title: 'Import rules', description: 'Where imported rows go, by description' },
  settings: { title: 'Settings', description: 'App and book preferences' },
  about: { title: 'About Spendo', description: 'Version and updates' },
  importCsv: { title: 'Import CSV', description: 'Map columns, preview, then import' },
  syncConflict: {
    title: 'Conflicting copy',
    description: 'Transactions that differ between this book and a sync conflict copy'
  }
} as const satisfies Record<string, { title: string; description: string }>;

export type PageId = keyof typeof PAGE_META;
