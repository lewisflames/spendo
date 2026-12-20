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
  import { modKeyLabel } from '$lib/utils/platform';
  import Kbd from '$lib/components/shared/kbd.svelte';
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
  const modKey = modKeyLabel();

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

<div class="relative grid flex-1 bg-card @3xl:grid-cols-12">
  <aside
    class="flex flex-col justify-between gap-8 border-b border-border bg-background p-6 @3xl:col-span-5 @3xl:border-r @3xl:border-b-0 @3xl:p-10"
  >
    <div class="flex flex-col gap-6">
      <div class="flex items-center gap-3">
        <img src="/favicon.svg" alt="" class="size-10 rounded-[10px] shadow-xs" />
        <span class="text-xl font-semibold tracking-tight text-foreground">spendo</span>
      </div>

      <div class="flex flex-col gap-2.5">
        <h1
          class="text-2xl leading-tight font-semibold tracking-tight text-balance text-foreground @5xl:text-3xl"
        >
          Your money, kept on this machine.
        </h1>
        <p class="max-w-sm text-xs leading-relaxed text-pretty text-muted-foreground">
          One portable <span class="font-mono text-foreground/80">.spendo</span> book holds every account,
          budget and holding. Nothing leaves your computer unless you export it.
        </p>
      </div>

      <ul class="hidden flex-col gap-3.5 pt-2 @3xl:flex">
        {#each FEATURES as feature (feature.title)}
          <li class="flex items-start gap-3">
            <span
              class="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-lg border border-border-subtle bg-card text-primary-text shadow-2xs"
            >
              <feature.icon aria-hidden="true" class="size-3.5" />
            </span>
            <div class="flex flex-col gap-0.5">
              <span class="text-[13px] font-medium text-foreground">{feature.title}</span>
              <span class="text-xs text-muted-foreground">{feature.detail}</span>
            </div>
          </li>
        {/each}
      </ul>
    </div>

    <footer class="mt-auto font-mono text-xs text-muted-foreground">
      Spendo{appVersion ? ` ${appVersion}` : ''} ·
      <a
        class="rounded-sm underline-offset-4 hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
        href={resolve('/about')}>About</a
      >
    </footer>
  </aside>

  <section
    class="@container flex flex-col justify-center bg-card p-6 @3xl:col-span-7 @3xl:p-10 @5xl:p-12"
  >
    <div class="mx-auto flex w-full max-w-md flex-col gap-6">
      <h2 class="text-base font-semibold tracking-tight text-foreground">
        {recentBooks.value.length > 0 ? 'Welcome back' : 'Get started'}
      </h2>

      <WelcomeActions {busy} onNew={handleNew} onOpen={handleOpen} />

      {#if recentBooks.value.length > 0}
        <div class="flex flex-col gap-2">
          <h3 class="text-xs font-medium text-muted-foreground">Recent books</h3>
          <RecentBooksList disabled={busy !== null} onOpen={handleOpenPath} />
        </div>
      {/if}

      {#if inTauri}
        <div
          class="flex items-center justify-between gap-3 rounded-xl border border-dashed border-border bg-background/60 px-4 py-3 text-xs text-muted-foreground"
        >
          <span class="flex items-center gap-2.5">
            <FileDown aria-hidden="true" class="size-4 shrink-0" />
            <span>
              Drop a <span class="font-mono text-foreground/80">.spendo</span> book anywhere in this window
            </span>
          </span>
          <Kbd
            class="shrink-0 border-border-subtle bg-muted px-1.5 py-0.5 text-[10px] leading-none"
          >
            {modKey}+O
          </Kbd>
        </div>
      {/if}
    </div>
  </section>

  {#if drop.dragging}
    <div
      class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-xl border-2 border-dashed border-primary/50 bg-background/85 backdrop-blur-sm"
    >
      <div class="flex flex-col items-center gap-3 text-center">
        {#if dropBookPath}
          <FileDown aria-hidden="true" class="size-7 text-primary-text" />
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
