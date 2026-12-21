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

let settingsValue = $state.raw<BookSettings>({ ...DEFAULT_BOOK_SETTINGS });
export const bookSettings: { value: BookSettings } = {
  get value() {
    return settingsValue;
  },
  set value(v) {
    settingsValue = v;
  }
};

let loaded = $state(false);
let inflight: Promise<BookSettings> | null = null;
/** Bumped on every settings load, save, or reset so stale responses from a previous book are dropped. */
let requestSeq = 0;

/** Whether `bookSettings.value` holds a loaded snapshot for the current book. */
export const bookSettingsLoaded = {
  get value(): boolean {
    return loaded;
  }
};

/** Fetch the active book’s settings (placeholder returns defaults). */
export function loadBookSettings(force = false): Promise<BookSettings> {
  if (inflight && !force) return inflight;
  if (!force && loaded) return Promise.resolve(bookSettings.value);
  const seq = ++requestSeq;
  const p = getBookSettings()
    .then((settings) => {
      if (seq !== requestSeq) return bookSettings.value;
      bookSettings.value = settings;
      loaded = true;
      return settings;
    })
    .catch((e) => {
      if (seq === requestSeq) loaded = false;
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
  const seq = ++requestSeq;
  const updated = await setBookSetting(FIELD_TO_KEY[field], String(value));
  if (seq === requestSeq) {
    bookSettings.value = updated;
    loaded = true;
  }
  return updated;
}

/** Adopt a backend settings snapshot (from `bootstrap_session` or `OpenedBook`) without an IPC. */
export function setBookSettings(settings: BookSettings | null): void {
  requestSeq += 1;
  inflight = null;
  if (settings) {
    bookSettings.value = settings;
    loaded = true;
  } else {
    bookSettings.value = { ...DEFAULT_BOOK_SETTINGS };
    loaded = false;
  }
}

/** Return to defaults when book-less or after Clear (empty book stays open). */
export function resetBookSettings() {
  setBookSettings(null);
}
