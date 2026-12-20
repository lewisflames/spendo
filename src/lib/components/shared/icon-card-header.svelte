<script lang="ts">
  import * as Card from '$lib/components/ui/card';
  import { cn } from '$lib/utils';
  import type { Snippet } from 'svelte';

  let {
    icon,
    title,
    description,
    action,
    class: className = undefined
  }: {
    icon: Snippet;
    title: string;
    description?: string;
    action?: Snippet;
    class?: string;
  } = $props();
</script>

<Card.Header class={cn('border-b border-border-subtle pb-3', className)}>
  <div class="flex items-center gap-2">
    {@render icon()}
    <Card.Title class="text-sm font-semibold tracking-tight">{title}</Card.Title>
  </div>
  {#if action}
    <div
      data-slot="card-action"
      class={cn(
        'col-start-2 row-span-2 row-start-1 justify-self-end',
        description ? 'self-start' : 'self-center'
      )}
    >
      {@render action()}
    </div>
  {/if}
  {#if description}
    <Card.Description class="text-xs">{description}</Card.Description>
  {/if}
</Card.Header>
