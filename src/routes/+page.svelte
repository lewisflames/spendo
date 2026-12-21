<script lang="ts">
  import { browser } from '$app/environment';
  import { dbBootstrapping, dbSession } from '$lib/stores/db.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import PageSkeleton from '$lib/components/shared/page-skeleton.svelte';

  const LAST_BOOK_OPEN_KEY = 'spendo-last-book-open';

  function readLastBookOpenHint(): boolean {
    if (!browser) return false;
    try {
      return localStorage.getItem(LAST_BOOK_OPEN_KEY) === '1';
    } catch {
      return false;
    }
  }

  const initialBookHint = readLastBookOpenHint();

  type OverviewModule = typeof import('$lib/features/overview/overview.svelte');
  type WelcomeModule = typeof import('$lib/features/welcome/welcome-screen.svelte');

  // Preload whichever branch the last-session hint predicts in parallel with
  // startup IPC, without pulling the other branch (or Overview's charts on welcome).
  let overviewPromise: Promise<OverviewModule> | null = initialBookHint
    ? import('$lib/features/overview/overview.svelte')
    : null;
  let welcomePromise: Promise<WelcomeModule> | null = !initialBookHint
    ? import('$lib/features/welcome/welcome-screen.svelte')
    : null;

  function loadOverview(): Promise<OverviewModule> {
    return (overviewPromise ??= import('$lib/features/overview/overview.svelte'));
  }

  function loadWelcome(): Promise<WelcomeModule> {
    return (welcomePromise ??= import('$lib/features/welcome/welcome-screen.svelte'));
  }

  // `/` is home: the Overview with a book open, the welcome screen without one.
</script>

<svelte:head>
  <title>{dbSession.value ? PAGE_META.overview.title : 'Welcome'} · Spendo</title>
  {#if !dbSession.value}
    <meta
      name="description"
      content="Spendo keeps your finances on this machine. Open or create a book to get started."
    />
  {/if}
</svelte:head>

{#if dbSession.value}
  {#await loadOverview()}
    <PageSkeleton variant="overview" />
  {:then { default: Overview }}
    <Overview />
  {/await}
{:else if dbBootstrapping.value}
  <PageSkeleton variant={initialBookHint ? 'overview' : 'welcome'} />
{:else}
  {#await loadWelcome()}
    <PageSkeleton variant="welcome" />
  {:then { default: WelcomeScreen }}
    <WelcomeScreen />
  {/await}
{/if}
