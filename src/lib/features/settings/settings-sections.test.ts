import { describe, expect, it } from 'vitest';
import {
  DEFAULT_SETTINGS_SECTION,
  isSettingsSection,
  SETTINGS_SECTIONS
} from './settings-sections';

describe('isSettingsSection', () => {
  it('knows every section in the rail', () => {
    for (const section of SETTINGS_SECTIONS) expect(isSettingsSection(section.id)).toBe(true);
  });

  it('refuses anything else, the old in-page anchors included', () => {
    expect(isSettingsSection('payees')).toBe(false);
    expect(isSettingsSection('import-rules')).toBe(false);
    expect(isSettingsSection('')).toBe(false);
  });

  it('opens Appearance by default', () => {
    expect(DEFAULT_SETTINGS_SECTION).toBe(SETTINGS_SECTIONS[0].id);
  });
});
