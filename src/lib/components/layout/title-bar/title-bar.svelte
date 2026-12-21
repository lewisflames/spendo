<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import { Button } from '$lib/components/ui/button';
  import { SidebarTrigger } from '$lib/components/ui/sidebar/index.js';
  import { goBack, goForward, navHistory } from '$lib/stores/nav-history.svelte';
  import { useWindowDrag } from '$lib/hooks/use-window-drag.svelte';
  import { getCachedTitleBarCurrent, titleBar } from '$lib/stores/title-bar.svelte';
  import CommandPalette from './command-palette.svelte';
  import WindowControls from './window-controls.svelte';

  let {
    showSidebarTrigger = true,
    showSearch = true
  }: {
    showSidebarTrigger?: boolean;
    /** The palette searches the open book, so the welcome screen has no bar. */
    showSearch?: boolean;
  } = $props();

  const {
    inTauri,
    isMac,
    onMouseDown: onHeaderMouseDown,
    onDoubleClick: onHeaderDoubleClick
  } = useWindowDrag();

  // Spendo's own bar drags the window and draws its controls; with the
  // desktop's decorations (Linux's default) it's only a toolbar. macOS keeps
  // its Overlay title bar, and a plain browser renders as before. Until
  // the shell answers, neither drag nor controls show.
  type Mode = 'custom' | 'toolbar' | 'pending';
  const mode: Mode = $derived(
    !inTauri || isMac
      ? 'custom'
      : titleBar.value === null
        ? 'pending'
        : titleBar.value.current === 'custom'
          ? 'custom'
          : 'toolbar'
  );
  const cachedCurrent = getCachedTitleBarCurrent();
  const custom = $derived(mode === 'custom');
  const reserveControlsSpace = $derived(
    mode === 'pending' && inTauri && !isMac && cachedCurrent === 'custom'
  );

  const canGoBack = $derived(navHistory.value.index > 0);
  const canGoForward = $derived(navHistory.value.index < navHistory.value.stack.length - 1);
</script>

<!-- Handlers implement Tauri window dragging/maximize, not document interaction. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<header
  class="flex h-10 shrink-0 items-center select-none"
  data-title-bar={mode}
  data-tauri-drag-region={custom ? 'true' : undefined}
  ondblclick={custom ? onHeaderDoubleClick : undefined}
  onmousedown={custom ? onHeaderMouseDown : undefined}
>
  {#if inTauri && isMac}
    <div class="w-17.5 shrink-0"></div>
  {/if}

  <div class="flex h-full shrink-0 items-center gap-1 pl-2.5">
    {#if showSidebarTrigger}
      <SidebarTrigger class="text-muted-foreground hover:text-foreground" />
    {/if}
    <div class="flex items-center gap-0.5">
      <Button
        variant="ghost"
        size="icon-sm"
        class="text-muted-foreground hover:text-foreground disabled:opacity-35"
        aria-label="Go back"
        {@attach tooltip('Go back')}
        disabled={!canGoBack}
        onclick={goBack}
      >
        <ArrowLeft class="size-3.5" />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        class="text-muted-foreground hover:text-foreground disabled:opacity-35"
        aria-label="Go forward"
        {@attach tooltip('Go forward')}
        disabled={!canGoForward}
        onclick={goForward}
      >
        <ArrowRight class="size-3.5" />
      </Button>
    </div>
  </div>

  <!-- Kept without the search so the window controls and drag region stay put. -->
  <div class="flex h-full min-w-0 flex-1 items-center justify-center px-3">
    {#if showSearch}
      <CommandPalette />
    {/if}
  </div>

  {#if custom && !isMac}
    <WindowControls />
  {:else if reserveControlsSpace}
    <div class="h-full w-27 shrink-0" aria-hidden="true"></div>
  {/if}
</header>
