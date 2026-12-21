<script lang="ts">
  import type { Snippet } from 'svelte';
  import { resolve } from '$app/paths';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import PageHeader from '$lib/components/layout/page-header.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import { SETTINGS_SECTIONS, type SettingsSectionId } from './settings-sections';
  import { loadBookSettings } from '$lib/stores/book-settings.svelte';
  import { errMsg } from '$lib/utils/error';
  import { cn } from '$lib/utils';

  let { section, children }: { section: SettingsSectionId; children: Snippet } = $props();

  const meta = PAGE_META.settings;
  const current = $derived(SETTINGS_SECTIONS.find((s) => s.id === section) ?? SETTINGS_SECTIONS[0]);

  let bookSettingsError = $state<string | null>(null);

  $effect(() => {
    loadBookSettings().catch((e: unknown) => {
      bookSettingsError = errMsg(e, 'We couldn’t load your book settings');
    });
  });

  /** Reload book settings after a switch/save and clear a stale error card. */
  async function refreshBookSettings() {
    bookSettingsError = null;
    try {
      await loadBookSettings(true);
    } catch (e: unknown) {
      bookSettingsError = errMsg(e, 'We couldn’t load your book settings');
    }
  }
</script>

<svelte:head>
  <title>{current.label} · {meta.title} · Spendo</title>
  <meta name="description" content={meta.description} />
</svelte:head>

<div class="page-stack">
  <PageHeader title={meta.title} description={meta.description} />

  {#if bookSettingsError}
    <ErrorCard message={bookSettingsError} onRetry={() => void refreshBookSettings()} />
  {/if}

  <div class="flex flex-col gap-(--page-gap) @3xl:flex-row @3xl:items-start">
    <nav
      aria-label="Settings sections"
      class="shrink-0 @3xl:sticky @3xl:top-(--page-padding) @3xl:w-48"
    >
      <ul class="flex flex-wrap gap-0.5 @3xl:flex-col">
        {#each SETTINGS_SECTIONS as item (item.id)}
          {@const active = item.id === section}
          {@const danger = item.id === 'danger-zone'}
          <li>
            <a
              href={item.id === 'appearance'
                ? resolve('/settings')
                : resolve('/settings/[section=settingsSection]', { section: item.id })}
              aria-current={active ? 'page' : undefined}
              class={cn(
                'flex items-center gap-2 rounded-md px-2.5 py-(--nav-py,0.3125rem) text-[13px] leading-5 transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                danger
                  ? active
                    ? 'bg-destructive/10 font-medium text-destructive'
                    : 'text-destructive hover:bg-destructive/10'
                  : active
                    ? 'bg-primary-soft font-medium text-primary-text'
                    : 'text-muted-foreground hover:bg-accent hover:text-foreground'
              )}
            >
              <item.icon
                aria-hidden="true"
                class={cn('size-4 shrink-0', active && !danger && 'text-primary-text')}
              />
              {item.label}
            </a>
          </li>
        {/each}
      </ul>
    </nav>

    <div class="flex min-w-0 flex-1 flex-col gap-(--page-gap)">
      {@render children()}
    </div>
  </div>
</div>
