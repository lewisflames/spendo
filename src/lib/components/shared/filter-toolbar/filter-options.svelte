<script lang="ts">
  import * as Command from '$lib/components/ui/command';
  import { Check } from '@lucide/svelte';
  import { cn } from '$lib/utils.js';

  let {
    options,
    selected = '',
    onSelect,
    label,
    placeholder = 'Search…',
    emptyText = 'Nothing matches that search.'
  }: {
    /** Values to pick from, in display order. */
    options: { value: string; label: string; keywords?: string[] }[];
    /** The current value; '' = none. */
    selected?: string;
    onSelect: (value: string) => void;
    /** Accessible name of the list and its search field, e.g. "Search tags". */
    label: string;
    placeholder?: string;
    emptyText?: string;
  } = $props();

  const listId = $props.id();
  let input = $state<HTMLInputElement | null>(null);
  let query = $state('');

  // The Filter menu swaps this list in place of its kind buttons, which takes
  // focus away with them: put it back in the search field.
  $effect(() => {
    input?.focus({ preventScroll: true });
  });
</script>

<!-- A searchable single-pick list for a filter's picker (see ToolbarFilter). -->
<Command.Root {label} class="max-h-80">
  <Command.Input
    bind:ref={input}
    bind:value={query}
    {placeholder}
    aria-label={label}
    aria-controls={listId}
  />
  <Command.List id={listId}>
    <Command.Empty>{emptyText}</Command.Empty>
    <Command.Group>
      {#each options as opt (opt.value)}
        <Command.Item
          value={opt.value}
          keywords={[opt.label, ...(opt.keywords ?? [])]}
          onSelect={() => onSelect(opt.value)}
        >
          <Check
            aria-hidden="true"
            class={cn('size-4', selected === opt.value ? 'opacity-100' : 'opacity-0')}
          />
          <span class="min-w-0 flex-1 truncate">{opt.label}</span>
        </Command.Item>
      {/each}
    </Command.Group>
  </Command.List>
</Command.Root>
