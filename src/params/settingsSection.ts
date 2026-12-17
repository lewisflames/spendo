import type { ParamMatcher } from '@sveltejs/kit';
import { isSettingsSection } from '$lib/features/settings/settings-sections';

/** `/settings/<section>`: any other segment is a 404. */
export const match = ((param: string) => isSettingsSection(param)) satisfies ParamMatcher;
