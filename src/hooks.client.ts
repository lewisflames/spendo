import type { ClientInit, HandleClientError } from '@sveltejs/kit';
import { installErrorLogging, logFrontendError } from '$lib/utils/error-log';

export const init: ClientInit = () => {
  installErrorLogging();
};

/** Errors SvelteKit catches while loading or rendering a page (they show
 * `+error.svelte` and never reach the window handlers). Returning nothing
 * keeps SvelteKit's default error message. */
export const handleError: HandleClientError = ({ error, status }) => {
  if (status !== 404) logFrontendError('page error', error);
};
