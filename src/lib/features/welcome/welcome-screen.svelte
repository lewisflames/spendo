<script lang="ts">
  import { goto } from '$app/navigation';
  import { resolve } from '$app/paths';
  import { onMount } from 'svelte';
  import { isTauri } from '@tauri-apps/api/core';
  import ChartLine from '@lucide/svelte/icons/chart-line';
  import FileDown from '@lucide/svelte/icons/file-down';
  import FileWarning from '@lucide/svelte/icons/file-exclamation-point';
  import Import from '@lucide/svelte/icons/import';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import {
    createBookViaDialog,
    openBookAt,
    openBookViaDialog
  } from '$lib/features/book/book-actions';
  import { toast } from '$lib/components/ui/sonner';
  import { bookDisplayName } from '$lib/utils/book';
  import { getVersion } from '@tauri-apps/api/app';
  import { useFileDrop } from '$lib/hooks/use-file-drop.svelte';
  import { recentBooks } from '$lib/stores/recent-books.svelte';
  import RecentBooksList from './recent-books-list.svelte';
  import WelcomeActions from './welcome-actions.svelte';
  import { isSpendoBookPath } from './welcome-utils';

  const FEATURES = [
    {
      icon: ChartLine,
      title: 'Spending, cash flow and tax reports',
      detail: 'Monthly totals with month-end FX'
    },
    {
      icon: TrendingUp,
      title: 'Investments',
      detail: 'FIFO or average cost, returns and dividends'
    },
    { icon: Import, title: 'Bring your history', detail: 'Bank CSV statements, mapped once' }
  ];

  const inTauri = isTauri();

  let busy = $state<'new' | 'open' | null>(null);
  let appVersion = $state<string | null>(null);

  const drop = useFileDrop(handleDrop);
  const dropBookPath = $derived(drop.paths.find(isSpendoBookPath) ?? null);

  onMount(() => {
    getVersion()
      .then((v) => {
        appVersion = v;
      })
      .catch(() => {
        // The version is decorative; the footer just omits it on failure.
      });
  });

  /** `book-actions` navigates nothing itself, so welcome lands on the Overview. */
  async function enterApp() {
    await goto(resolve('/'));
  }

  async function handleNew() {
    if (busy) return;
    busy = 'new';
    try {
      if (await createBookViaDialog()) await enterApp();
    } finally {
      busy = null;
    }
  }

  async function handleOpen() {
    if (busy) return;
    busy = 'open';
    try {
      if (await openBookViaDialog()) await enterApp();
    } finally {
      busy = null;
    }
  }

  async function handleOpenPath(path: string) {
    if (busy) return;
    busy = 'open';
    try {
      if (await openBookAt(path)) await enterApp();
    } finally {
      busy = null;
    }
  }

  function handleDrop(paths: string[]) {
    if (busy) return;
    const path = paths.find(isSpendoBookPath);
    if (!path) {
      toast.error('Not a Spendo book');
      return;
    }
    void handleOpenPath(path);
  }

  /** New/Open reachable from the keyboard while book-less. */
  function handleKeydown(e: KeyboardEvent) {
    if (!(e.ctrlKey || e.metaKey) || busy !== null) return;
    const key = e.key.toLowerCase();
    if (key === 'o') {
      e.preventDefault();
      void handleOpen();
    } else if (key === 'n') {
      e.preventDefault();
      void handleNew();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="relative grid flex-1 gap-(--page-gap) @3xl:grid-cols-[5fr_6fr]">
  <aside
    class="relative flex flex-col gap-8 overflow-hidden rounded-xl border border-border bg-card p-6 shadow-xs @3xl:p-10"
  >
    <div aria-hidden="true" class="absolute top-0 right-10 h-7 w-3 rounded-b-sm bg-warning"></div>

    <div class="flex items-center gap-3">
      <img src="/favicon.svg" alt="" class="size-10" />
      <span class="font-display text-2xl font-medium">spendo</span>
    </div>

    <div class="flex flex-col gap-3">
      <h1 class="font-display text-3xl font-medium tracking-tight text-balance @5xl:text-4xl">
        Your money, kept on this machine.
      </h1>
      <p class="max-w-sm text-sm text-pretty text-muted-foreground">
        One portable book file holds every account, budget and holding. Nothing leaves your computer
        unless you export it.
      </p>
    </div>

    <ul class="hidden flex-col gap-4 @3xl:flex">
      {#each FEATURES as feature (feature.title)}
        <li class="flex gap-3">
          <span
            aria-hidden="true"
            class="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md bg-primary/10 text-primary dark:bg-primary/15"
          >
            <feature.icon class="size-4" />
          </span>
          <div class="flex flex-col">
            <span class="text-sm font-medium">{feature.title}</span>
            <span class="text-xs text-muted-foreground">{feature.detail}</span>
          </div>
        </li>
      {/each}
    </ul>

    <footer class="mt-auto border-t border-border/60 pt-4 font-mono text-xs text-muted-foreground">
      Spendo{appVersion ? ` ${appVersion}` : ''} ·
      <a
        class="rounded-sm underline-offset-4 hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
        href={resolve('/about')}>About</a
      >
    </footer>
  </aside>

  <section
    class="@container mx-auto flex w-full max-w-md flex-col justify-center gap-6 py-6 @3xl:py-10"
  >
    <h2 class="font-display text-2xl font-medium tracking-tight">
      {recentBooks.value.length > 0 ? 'Welcome back' : 'Get started'}
    </h2>

    <WelcomeActions {busy} onNew={handleNew} onOpen={handleOpen} />

    {#if recentBooks.value.length > 0}
      <div class="flex flex-col gap-2">
        <h3 class="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
          Recent books
        </h3>
        <RecentBooksList disabled={busy !== null} onOpen={handleOpenPath} />
      </div>
    {/if}

    {#if inTauri}
      <div
        class="flex items-center gap-3 rounded-xl border-2 border-dashed border-border/80 bg-card/60 p-4 text-sm text-muted-foreground"
      >
        <FileDown aria-hidden="true" class="size-5 shrink-0" />
        <div class="flex flex-col">
          <span class="font-medium text-foreground">Drop a book here</span>
          <span class="text-xs">Or anywhere in this window</span>
        </div>
      </div>
    {/if}
  </section>

  {#if drop.dragging}
    <div
      class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-xl border-2 border-dashed border-primary/50 bg-background/80 backdrop-blur-sm"
    >
      <div class="flex flex-col items-center gap-3 text-center">
        {#if dropBookPath}
          <FileDown aria-hidden="true" class="size-7 text-primary" />
          <p class="max-w-xs text-sm font-medium">
            Drop to open {bookDisplayName(dropBookPath)}
          </p>
        {:else}
          <FileWarning aria-hidden="true" class="size-7 text-muted-foreground" />
          <p class="max-w-xs text-sm font-medium">Only Spendo books open here</p>
        {/if}
      </div>
    </div>
  {/if}
</div>
