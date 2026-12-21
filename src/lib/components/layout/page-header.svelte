<script lang="ts" module>
  /** One ancestor link above the page title; the title itself is the current page. */
  export interface Breadcrumb {
    label: string;
    href?: string;
  }

  /** Context key providing the layout's pinned header host element above
   * `#main-content` so every route's PageHeader (and PageHeaderSkeleton) sits
   * flush at the top of the inset sheet, even inside narrowed `page-form` views. */
  export const PAGE_HEADER_HOST_KEY = Symbol.for('spendo-page-header-host');
</script>

<script lang="ts">
  import { getContext, type Snippet } from 'svelte';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import { tooltip } from '$lib/attachments/tooltip';
  import { cn } from '$lib/utils';

  let {
    title,
    description,
    breadcrumbs = [],
    children
  }: {
    title: string;
    description?: string | Snippet;
    breadcrumbs?: Breadcrumb[];
    children?: Snippet;
  } = $props();

  const getHost = getContext<(() => HTMLElement | null) | undefined>(PAGE_HEADER_HOST_KEY);
  let headerEl = $state<HTMLDivElement | null>(null);

  $effect.pre(() => {
    const host = getHost?.();
    const el = headerEl;
    if (!host || !el) return;
    host.appendChild(el);
    return () => {
      el.remove();
    };
  });
</script>

<div
  bind:this={headerEl}
  data-slot="page-header"
  class={cn(
    !getHost &&
      'sticky top-0 z-20 shrink-0 border-b border-border bg-card/95 backdrop-blur-xs print:static print:border-b-0 print:bg-transparent print:backdrop-blur-none'
  )}
>
  <div
    class="@container mx-auto flex min-h-12 w-full max-w-7xl flex-wrap items-center justify-between gap-x-4 gap-y-1.5 px-(--page-padding) py-2"
  >
    <div class="flex min-w-0 flex-1 flex-col gap-0.5 @2xl:flex-row @2xl:items-center @2xl:gap-2.5">
      <div
        class={cn(
          'flex min-w-0 items-center gap-1.5',
          description !== undefined && '@2xl:max-w-[65%] @2xl:shrink-0'
        )}
      >
        {#if breadcrumbs.length > 0}
          <nav aria-label="Breadcrumb" class="flex min-w-0 shrink items-center">
            <ol class="flex min-w-0 items-center gap-1 text-[13px] text-muted-foreground">
              {#each breadcrumbs as crumb, i (i)}
                <li class="flex min-w-0 items-center gap-1">
                  {#if crumb.href}
                    <!-- eslint-disable svelte/no-navigation-without-resolve -- callers pass resolved hrefs -->
                    <a
                      href={crumb.href}
                      class="max-w-36 truncate rounded-sm transition-colors hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                      >{crumb.label}</a
                    >
                    <!-- eslint-enable svelte/no-navigation-without-resolve -->
                  {:else}
                    <span class="max-w-36 truncate">{crumb.label}</span>
                  {/if}
                  <ChevronRight
                    aria-hidden="true"
                    class="size-3.5 shrink-0 text-muted-foreground/70"
                  />
                </li>
              {/each}
            </ol>
          </nav>
        {/if}
        <h1
          class="min-w-0 truncate text-[15px] leading-snug font-semibold tracking-tight text-foreground"
          {@attach tooltip(title, { truncated: true })}
        >
          {title}
        </h1>
      </div>

      {#if description !== undefined}
        <span aria-hidden="true" class="hidden h-3.5 w-px shrink-0 bg-border @2xl:block"></span>
        {#if typeof description === 'function'}
          <!-- min-h-4 reserves the text-xs line height so an empty description
               (e.g. before data loads) doesn't collapse and shift the page. -->
          <p class="min-h-4 min-w-0 flex-1 truncate text-xs leading-4 text-muted-foreground">
            {@render description()}
          </p>
        {:else}
          <p
            class="min-h-4 min-w-0 flex-1 truncate text-xs leading-4 text-muted-foreground"
            {@attach tooltip(description, { truncated: true })}
          >
            {description}
          </p>
        {/if}
      {/if}
    </div>

    {#if children}
      <div class="ml-auto flex shrink-0 flex-wrap items-center gap-2">
        {@render children()}
      </div>
    {/if}
  </div>
</div>
