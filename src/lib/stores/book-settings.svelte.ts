import { getBookSettings, setBookSetting, type BookSettings } from '$lib/tauri';

type BookSettingField = keyof BookSettings;

/** Backend snake_case keys for `set_book_setting`. */
const FIELD_TO_KEY: Record<BookSettingField, string> = {
  fiscalYearStartMonth: 'fiscal_year_start_month',
  defaultPnlPeriod: 'default_pnl_period',
  priceAutoRefresh: 'price_auto_refresh',
  exportCsvDelimiter: 'export_csv_delimiter',
  exportDateFormat: 'export_date_format',
  autoBackup: 'auto_backup',
  transitAccount: 'transit_account',
  costBasisMethod: 'cost_basis_method',
  taxDeductibleTag: 'tax_deductible_tag',
  devicePresence: 'device_presence'
};

const DEFAULT_BOOK_SETTINGS: BookSettings = {
  fiscalYearStartMonth: 1,
  defaultPnlPeriod: 'last_12_months',
  priceAutoRefresh: 'off',
  exportCsvDelimiter: ',',
  exportDateFormat: 'iso',
  autoBackup: 'daily',
  transitAccount: '',
  costBasisMethod: 'fifo',
  taxDeductibleTag: '',
  devicePresence: 'on'
};

export const bookSettings = $state<{ value: BookSettings }>({
  value: { ...DEFAULT_BOOK_SETTINGS }
});

let loaded = false;
let inflight: Promise<BookSettings> | null = null;

/** Fetch the active book’s settings (placeholder returns defaults). */
export function loadBookSettings(force = false): Promise<BookSettings> {
  if (inflight && !force) return inflight;
  if (!force && loaded) return Promise.resolve(bookSettings.value);
  const p = getBookSettings()
    .then((settings) => {
      bookSettings.value = settings;
      loaded = true;
      return settings;
    })
    .catch((e) => {
      loaded = false;
      throw e;
    });
  const q = p.finally(() => {
    if (inflight === q) inflight = null;
  });
  inflight = q;
  return q;
}

/** Persist one field and replace the store with the backend snapshot. */
export async function saveBookSetting<K extends BookSettingField>(
  field: K,
  value: BookSettings[K]
): Promise<BookSettings> {
  const updated = await setBookSetting(FIELD_TO_KEY[field], String(value));
  bookSettings.value = updated;
  loaded = true;
  return updated;
}

/** Return to defaults when book-less or after Clear (empty book stays open). */
export function resetBookSettings() {
  bookSettings.value = { ...DEFAULT_BOOK_SETTINGS };
  loaded = false;
}
