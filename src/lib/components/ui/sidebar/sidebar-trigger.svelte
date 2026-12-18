<script lang="ts">
  import PanelLeftClose from '@lucide/svelte/icons/panel-left-close';
  import PanelLeftOpen from '@lucide/svelte/icons/panel-left-open';
  import { cn } from '$lib/utils.js';
  import { tooltip } from '$lib/attachments/tooltip';
  import { Button } from '$lib/components/ui/button';
  import { useSidebar } from './context.svelte.js';

  let { class: className }: { class?: string } = $props();

  const sidebar = useSidebar();

  const label = $derived(sidebar.collapsed ? 'Expand sidebar' : 'Collapse sidebar');
</script>

<Button
  data-slot="sidebar-trigger"
  data-sidebar="trigger"
  variant="ghost"
  size="icon-sm"
  class={cn('shrink-0', className)}
  onclick={() => sidebar.toggle()}
  aria-label={label}
  {@attach tooltip(label)}
>
  {#if sidebar.collapsed}
    <PanelLeftOpen class="size-4" />
  {:else}
    <PanelLeftClose class="size-4" />
  {/if}
</Button>
