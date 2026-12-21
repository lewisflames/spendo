<script lang="ts">
  import { browser } from '$app/environment';
  import { goto, afterNavigate } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import { setContext, untrack, type Snippet } from 'svelte';
  import { isTauri } from '@tauri-apps/api/core';
  import { MediaQuery } from 'svelte/reactivity';
  import geistLatinUrl from '@fontsource-variable/geist/files/geist-latin-wght-normal.woff2?url';
  import geistMonoLatinUrl from '@fontsource-variable/geist-mono/files/geist-mono-latin-wght-normal.woff2?url';
  import * as Sidebar from '$lib/components/ui/sidebar/index.js';
  import { AppSidebar } from '$lib/components/layout/app-sidebar';
  import { appSettings, applyAccent, applyDensity, toggleTheme } from '$lib/stores/settings.svelte';
  import { goBack, goForward, initNavHistory } from '$lib/stores/nav-history.svelte';
  import {
    dbSession,
    dbBootstrapping,
    bootstrapAppSession,
    activeBookPath,
    bookRevision,
    dataRevision
  } from '$lib/stores/db.svelte';
  import { NAV_CHORD_TARGETS } from '$lib/features/nav/nav-items';
  import { consumeNavSeeded, refreshNav } from '$lib/stores/nav.svelte';
  import { toggleSidebar } from '$lib/stores/sidebar.svelte';
  import { startAutoUpdateChecks } from '$lib/stores/updates.svelte';
  import { autoPostForBook, skipAutoPostForBook } from '$lib/features/schedules/auto-post';
  import {
    listenForOpenRequests,
    openBookAt,
    reloadBookIfChanged
  } from '$lib/features/book/book-actions';
  import { listenForBookMutations } from '$lib/features/book/book-mutations';
  import { undoLastChange } from '$lib/features/undo/undo-actions';
  import { onBookChanged } from '$lib/tauri';
  import { TitleBar } from '$lib/components/layout/title-bar';
  import { PAGE_HEADER_HOST_KEY } from '$lib/components/layout/page-header.svelte';
  import { today as sharedToday } from '$lib/utils/date-strings.svelte';
  import LayoutNotices, { type LayoutNotice } from '$lib/components/layout/layout-notices.svelte';
  import ReadOnlyBanner from '$lib/components/layout/read-only-banner.svelte';
  import BookHolderBanner from '$lib/components/layout/book-holder-banner.svelte';
  import { bookHolder, refreshBookHolder, setBookHolder } from '$lib/stores/book-holder.svelte';
  import SyncConflictBanner from '$lib/components/layout/sync-conflict-banner.svelte';
  import {
    dismissedSyncConflicts,
    refreshSyncConflicts,
    syncConflicts
  } from '$lib/stores/sync-conflicts.svelte';
  import { visibleConflicts } from '$lib/features/sync-conflicts/sync-conflict-utils';
  import JournalIgnoreBanner from '$lib/components/layout/journal-ignore-banner.svelte';
  import {
    dismissJournalWarning,
    dismissedJournalWarning,
    journalIgnoreWarning,
    refreshJournalIgnore
  } from '$lib/stores/journal-ignore.svelte';
  import { cn } from '$lib/utils';
  import { Sonner, toast } from '$lib/components/ui/sonner';
  import { accountDialog } from '$lib/features/accounts/account-dialog-state.svelte';
  import {
    keyboardShortcutsDialog as shortcutsDialog,
    commandPalette
  } from '$lib/stores/ui.svelte';
  import '../app.css';

  const LAST_BOOK_OPEN_KEY = 'spendo-last-book-open';
  const FOCUS_RELOAD_COOLDOWN_MS = 5_000;
  const FOCUS_NOTICE_COOLDOWN_MS = 20_000;

  function readLastBookOpenHint(): boolean {
    if (!browser) return false;
    try {
      return localStorage.getItem(LAST_BOOK_OPEN_KEY) === '1';
    } catch {
      return false;
    }
  }

  const initialBookHint = readLastBookOpenHint();

  let { children } = $props();

  let pageHeaderHost = $state<HTMLDivElement | null>(null);
  setContext(PAGE_HEADER_HOST_KEY, () => pageHeaderHost);

  initNavHistory();

  // The inset main is the app’s only scroll container (the window can’t
  // scroll), so reset it on every navigation — detail and form pages should
  // open at the top even when the previous list was scrolled.
  afterNavigate(() => {
    document.getElementById('main-content')?.scrollTo({ top: 0 });
  });

  const prefersDark = new MediaQuery('(prefers-color-scheme: dark)');

  // Cold boot in one IPC (`bootstrap_session`): adopts session summary, active
  // book path, settings, nav badges, presence holder, and desktop title bar
  // atomically. Any due auto-post schedules run before the session is published
  // so Overview never fetches twice on launch. A launch-requested book opens
  // right after bootstrap settles.
  $effect(() => {
    const desktop = isTauri();
    void bootstrapAppSession({
      isDesktop: desktop,
      onBeforeAdopt: async (result) => {
        const path = result.summary ? result.activeBookPath : null;
        if (!path || result.summary?.readOnly) {
          skipAutoPostForBook(null);
          return false;
        }
        if ((result.navBadges?.dueSchedules ?? 0) === 0) {
          skipAutoPostForBook(path);
          return false;
        }
        return (await autoPostForBook(path)) > 0;
      }
    })
      .then(({ pendingBookOpen }) => {
        if (desktop && pendingBookOpen && pendingBookOpen !== activeBookPath.value) {
          void openBookAt(pendingBookOpen);
        }
      })
      .catch(() => {});
  });

  // Launching Spendo again hands over to this window (single instance), with
  // the book it was given, if any.
  $effect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    listenForOpenRequests()
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  // Look for a new release a short while after startup, then once a day,
  // unless turned off on the About page; an update only shows in the sidebar.
  $effect(() => {
    if (!isTauri() || !appSettings.value.autoUpdateCheck) return;
    return startAutoUpdateChecks();
  });

  // Every write refreshes what's mounted, whichever command made it.
  $effect(() => {
    if (!isTauri()) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    listenForBookMutations()
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  // Another device may have replaced the book file (synced folder): check on
  // focus, and reload whenever a command was refused because of it.
  onBookChanged(() => void reloadBookIfChanged());

  // Sync conflict copies next to the book: looked up per opened (or reloaded)
  // book and again on focus, when another device's sync may have added one.
  let conflictBookPath = $derived(dbSession.value ? activeBookPath.value : null);
  $effect(() => {
    const path = conflictBookPath;
    void bookRevision.value;
    untrack(() => {
      void refreshSyncConflicts(path);
      void refreshJournalIgnore(path);
    });
  });
  let shownConflicts = $derived(
    conflictBookPath ? visibleConflicts(syncConflicts.value, dismissedSyncConflicts.value) : []
  );
  // Same triggers for the `.stignore` check: fixing the file clears the
  // warning on the next focus.
  let shownJournalWarning = $derived(
    conflictBookPath && dismissedJournalWarning.value !== conflictBookPath
      ? journalIgnoreWarning.value
      : null
  );

  // Presence holder arrives with `bootstrap_session` and every `OpenedBook`;
  // clear any stale holder if the session becomes writable or closes.
  $effect(() => {
    if (!dbSession.value?.summary.readOnly && bookHolder.value !== null) {
      setBookHolder(null);
    }
  });

  // One notice area above every page, most severe first: a read-only book
  // limits everything, a conflict copy may hold missing changes, the journal
  // warning only guards future syncs.
  let notices = $derived.by(() => {
    const list: LayoutNotice[] = [];
    if (dbSession.value?.summary.readOnly) list.push({ id: 'read-only', render: readOnlyNotice });
    if (shownConflicts.length > 0 && page.url.pathname !== '/sync-conflict') {
      list.push({ id: 'sync-conflict', render: conflictNotice });
    }
    if (shownJournalWarning) list.push({ id: 'journal-ignore', render: journalNotice });
    return list;
  });

  let lastFocusReloadAt = 0;
  let lastFocusNoticeAt = 0;

  async function onWindowFocus() {
    const now = Date.now();
    if (now - lastFocusReloadAt >= FOCUS_RELOAD_COOLDOWN_MS) {
      lastFocusReloadAt = now;
      const reloaded = await reloadBookIfChanged();
      // A reload already bumped `dbSession` and `bookRevision`, whose effects
      // refresh the book holder, sync conflicts, and `.stignore` warning.
      if (reloaded) {
        lastFocusNoticeAt = Date.now();
        return;
      }
    }
    if (now - lastFocusNoticeAt >= FOCUS_NOTICE_COOLDOWN_MS) {
      lastFocusNoticeAt = now;
      void refreshBookHolder(!!dbSession.value?.summary.readOnly);
      void refreshSyncConflicts(conflictBookPath);
      void refreshJournalIgnore(conflictBookPath);
    }
  }

  // Persist whether a book is open so returning launches paint the sidebar
  // shell immediately without waiting for `fetch_home_data`.
  $effect(() => {
    if (dbBootstrapping.value) return;
    try {
      localStorage.setItem(LAST_BOOK_OPEN_KEY, dbSession.value ? '1' : '0');
    } catch {
      // storage unavailable
    }
  });

  // Chrome is always mounted now; only the sidebar and the title bar's search
  // depend on having a book (or expecting one from the previous session).
  // While book-less (welcome) the inset panel keeps its frame through the
  // explicit classes below, because Sidebar.Inset’s peer-driven styles
  // (rounded corners, gutter) need a rendered Sidebar.Root to match.
  let showSidebar = $derived(!!dbSession.value || (dbBootstrapping.value && initialBookHint));
  let isWelcome = $derived(!showSidebar && page.url.pathname === '/');
  let reserveHeaderBar = $derived(!isWelcome && !page.error && showSidebar);
  // Boolean derived so replacing `dbSession.value` during a post-write session
  // refresh doesn't trigger a second `refreshNav()` alongside `dataRevision`.
  let hasSession = $derived(!!dbSession.value);

  // Keep the sidebar badges current: they refresh when a book opens, after
  // every swap or write, and when the local date rolls over at midnight.
  // Cold boot adopts `navBadges` from `bootstrap_session` and skips this first run.
  $effect(() => {
    if (!hasSession) return;
    void bookRevision.value;
    void dataRevision.value;
    void sharedToday.value;
    untrack(() => {
      if (consumeNavSeeded()) return;
      void refreshNav();
    });
  });

  // Auto-post schedules catch up once per opened writable book.
  $effect(() => {
    const path = dbSession.value && !dbSession.value.summary.readOnly ? activeBookPath.value : null;
    untrack(() => void autoPostForBook(path));
  });

  // Strict onboarding: any route other than the welcome page redirects home
  // while empty. `/about` stays reachable so the welcome footer’s link works.
  // The welcome screen lives on `/`, so this never loops. Waits for the
  // bootstrap specifically (not refresh loading) so a home revalidation
  // never triggers a redirect.
  const booklessRoutes = new Set(['/', '/about']);
  $effect(() => {
    if (!dbBootstrapping.value && !dbSession.value && !booklessRoutes.has(page.url.pathname)) {
      void goto(resolve('/'), { replaceState: true });
    }
  });

  // Effective theme ('system' resolves live via prefersDark) + document lang.
  let resolvedTheme = $derived(
    appSettings.value.theme === 'system'
      ? prefersDark.current
        ? 'dark'
        : 'light'
      : appSettings.value.theme
  );

  $effect(() => {
    document.documentElement.classList.toggle('dark', resolvedTheme === 'dark');
    document.documentElement.style.colorScheme = resolvedTheme;
    document.documentElement.lang = appSettings.value.locale;
    applyAccent(appSettings.value.accent, appSettings.value.customPrimary);
    applyDensity(appSettings.value.density);
  });

  // `g`-prefix navigation chord: `g` arms the chord for a moment, the next
  // unmodified key resolves it (e.g. `g t` → Transactions).
  let pendingChord: ReturnType<typeof setTimeout> | null = null;

  function hasOpenModal(): boolean {
    return document.querySelector('[role="dialog"], [role="alertdialog"]') !== null;
  }

  function clearPendingChord() {
    if (pendingChord !== null) {
      clearTimeout(pendingChord);
      pendingChord = null;
    }
  }

  function handleKeydown(e: KeyboardEvent) {
    // The palette must open from anywhere — including inside inputs — unless a
    // modal dialog is on top of the page.
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      if (hasOpenModal()) return;
      e.preventDefault();
      // No book, no search bar to open (the welcome screen has its actions).
      if (dbSession.value) commandPalette.value = !commandPalette.value;
      return;
    }
    // Typing in a field, a key a control already handled (an account picker
    // opening its search on a letter), or an open modal dialog blocks global
    // shortcuts so keys never fire behind the modal.
    if (
      e.defaultPrevented ||
      hasOpenModal() ||
      (e.target instanceof HTMLElement && e.target.closest('input, textarea, [contenteditable]'))
    ) {
      clearPendingChord();
      return;
    }
    if (pendingChord !== null) {
      clearPendingChord();
      if (dbSession.value && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const target = NAV_CHORD_TARGETS[e.key.toLowerCase() as keyof typeof NAV_CHORD_TARGETS];
        if (target) {
          e.preventDefault();
          void goto(resolve(target));
          return;
        }
      }
    } else if (
      dbSession.value &&
      e.key.toLowerCase() === 'g' &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey
    ) {
      e.preventDefault();
      pendingChord = setTimeout(() => (pendingChord = null), 800);
      return;
    }
    if (e.key === '?') {
      e.preventDefault();
      shortcutsDialog.value = !shortcutsDialog.value;
      return;
    }
    if (e.altKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      e.preventDefault();
      if (e.key === 'ArrowLeft') goBack();
      else goForward();
      return;
    }
    if (!(e.ctrlKey || e.metaKey)) return;
    // Undo the newest recorded change. Text fields keep their own undo (the
    // input guard above), and a read-only or book-less window has none.
    if (e.key.toLowerCase() === 'z' && !e.shiftKey && !e.altKey) {
      e.preventDefault();
      if (dbSession.value && !dbSession.value.summary.readOnly) void undoLastChange();
      return;
    }
    if (e.key.toLowerCase() === 't' && e.shiftKey) {
      e.preventDefault();
      toggleTheme();
      return;
    }
    if (e.key.toLowerCase() === 'b') {
      e.preventDefault();
      toggleSidebar();
    }
  }
</script>

{#snippet readOnlyNotice(extra?: Snippet)}
  {#if bookHolder.value}
    <BookHolderBanner holder={bookHolder.value} {extra} />
  {:else}
    <ReadOnlyBanner minWriterVersion={dbSession.value?.summary.minWriterVersion ?? null} {extra} />
  {/if}
{/snippet}

{#snippet conflictNotice(extra?: Snippet)}
  <SyncConflictBanner copies={shownConflicts} {extra} />
{/snippet}

{#snippet journalNotice(extra?: Snippet)}
  {#if shownJournalWarning && conflictBookPath}
    {@const bookPath = conflictBookPath}
    <JournalIgnoreBanner
      warning={shownJournalWarning}
      ondismiss={() => dismissJournalWarning(bookPath)}
      {extra}
    />
  {/if}
{/snippet}

<svelte:head>
  <link rel="preload" as="font" type="font/woff2" href={geistLatinUrl} crossorigin="anonymous" />
  <link
    rel="preload"
    as="font"
    type="font/woff2"
    href={geistMonoLatinUrl}
    crossorigin="anonymous"
  />
</svelte:head>

<svelte:document onkeydown={handleKeydown} />

<svelte:window onfocus={onWindowFocus} />

<div class="[--header-height:calc(--spacing(10))]">
  <Sidebar.Provider class={cn('flex flex-col', !showSidebar && 'bg-sidebar')}>
    <TitleBar showSidebarTrigger={showSidebar} showSearch={showSidebar} />
    <div class="flex min-h-0 flex-1 overflow-hidden">
      {#if showSidebar}
        <AppSidebar />
      {/if}
      <Sidebar.Inset
        class={cn(
          'min-w-0',
          !showSidebar &&
            'mx-2 mb-2 rounded-xl border border-border shadow-[0_1px_2px_oklch(0.18_0.02_260/0.06),0_6px_20px_oklch(0.18_0.02_260/0.04)] dark:shadow-[inset_0_1px_0_oklch(1_0_0/0.06),0_10px_28px_oklch(0_0_0/0.42)]'
        )}
      >
        <div
          bind:this={pageHeaderHost}
          class={cn(
            'z-20 shrink-0 border-b border-border bg-card/95 backdrop-blur-xs print:static print:border-b-0 print:bg-transparent print:backdrop-blur-none',
            reserveHeaderBar ? 'min-h-[calc(3rem+1px)]' : 'empty:hidden'
          )}
        ></div>
        <main id="main-content" class="flex flex-1 flex-col overflow-auto">
          <!-- `@container`: page grids respond to the content width, not the
               window, so the sidebar never leaves them cramped. -->
          <div class={cn('flex flex-1 flex-col', !isWelcome && 'p-(--page-padding)')}>
            <div
              class={cn(
                '@container mx-auto flex w-full flex-1 flex-col',
                !isWelcome && 'max-w-7xl'
              )}
            >
              <LayoutNotices {notices} />
              {@render children()}
            </div>
          </div>
        </main>
      </Sidebar.Inset>
    </div>
  </Sidebar.Provider>
</div>

<Sonner theme={resolvedTheme} />

{#if shortcutsDialog.value}
  {#await import('$lib/components/layout/keyboard-shortcuts-dialog.svelte') then { default: KeyboardShortcutsDialog }}
    <KeyboardShortcutsDialog />
  {/await}
{/if}

{#if accountDialog.value}
  {#await import('$lib/features/accounts/account-dialog.svelte') then { default: AccountDialog }}
    <AccountDialog
      bind:open={accountDialog.value}
      mode="create"
      onSaved={() => toast.success('Account created')}
      onError={(msg) => toast.error(msg)}
    />
  {/await}
{/if}
