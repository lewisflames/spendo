<script lang="ts">
  import * as Command from '$lib/components/ui/command';
  import Check from '@lucide/svelte/icons/check';
  import { cn } from '$lib/utils.js';

  const RENDER_CAP = 80;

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

  let indexed = $derived(
    options.map((opt) => ({
      opt,
      labelLower: opt.label.toLowerCase(),
      haystack: [opt.label, ...(opt.keywords ?? [])].join(' ').toLowerCase()
    }))
  );

  let filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) {
      const total = options.length;
      if (total <= RENDER_CAP) return { items: options, total, truncated: 0 };
      const items = options.slice(0, RENDER_CAP);
      if (selected && !items.some((o) => o.value === selected)) {
        const current = options.find((o) => o.value === selected);
        if (current) {
          items.unshift(current);
          items.length = RENDER_CAP;
        }
      }
      return { items, total, truncated: total - items.length };
    }
    const tokens = q.split(/\s+/);
    const hits: { opt: (typeof options)[number]; score: number }[] = [];
    for (const entry of indexed) {
      const matched =
        tokens.length === 1
          ? entry.haystack.includes(q)
          : tokens.every((token) => entry.haystack.includes(token));
      if (!matched) continue;
      const score =
        entry.labelLower === q
          ? 3
          : entry.labelLower.startsWith(q)
            ? 2
            : entry.labelLower.includes(q)
              ? 1
              : 0;
      hits.push({ opt: entry.opt, score });
    }
    hits.sort((a, b) => b.score - a.score);
    const items = hits.slice(0, RENDER_CAP).map((h) => h.opt);
    return { items, total: hits.length, truncated: hits.length - items.length };
  });

  // The Filter menu swaps this list in place of its kind buttons, which takes
  // focus away with them: put it back in the search field.
  $effect(() => {
    input?.focus({ preventScroll: true });
  });
</script>

<!-- A searchable single-pick list for a filter's picker (see ToolbarFilter). -->
<Command.Root {label} shouldFilter={false} class="max-h-80">
  <Command.Input
    bind:ref={input}
    bind:value={query}
    {placeholder}
    aria-label={label}
    aria-controls={listId}
  />
  <Command.List id={listId}>
    <Command.Empty>{emptyText}</Command.Empty>
    {#if filtered.items.length > 0}
      <Command.Group>
        {#each filtered.items as opt (opt.value)}
          <Command.Item value={opt.value} onSelect={() => onSelect(opt.value)}>
            <Check
              aria-hidden="true"
              class={cn('size-4', selected === opt.value ? 'opacity-100' : 'opacity-0')}
            />
            <span class="min-w-0 flex-1 truncate">{opt.label}</span>
          </Command.Item>
        {/each}
      </Command.Group>
    {/if}
  </Command.List>
  {#if filtered.truncated > 0}
    <p class="border-t border-border-subtle px-3 py-1.5 text-center text-xs text-muted-foreground">
      Showing {filtered.items.length} of {filtered.total} — keep typing to narrow
    </p>
  {/if}
</Command.Root>
