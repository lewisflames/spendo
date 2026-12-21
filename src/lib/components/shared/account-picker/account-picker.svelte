<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { mergeProps } from 'bits-ui';
  import * as Popover from '$lib/components/ui/popover';
  import * as Command from '$lib/components/ui/command';
  import { Button } from '$lib/components/ui/button';
  import { Badge } from '$lib/components/ui/badge';
  import Check from '@lucide/svelte/icons/check';
  import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
  import { cn } from '$lib/utils.js';
  import {
    filterPickerAccounts,
    type FilteredPickerAccounts,
    type PickerAccount
  } from '$lib/features/accounts/account-picker-utils';
  import { accountTypeLabel } from '$lib/features/accounts/account-types';

  let {
    value = $bindable(''),
    options = [],
    placeholder = 'Pick an account',
    id,
    label,
    disabled = false,
    invalid = false,
    describedBy = undefined,
    emptyText = 'Nothing matches that search.',
    noneLabel = null,
    onSelect
  }: {
    value?: string;
    options?: PickerAccount[];
    placeholder?: string;
    id?: string;
    /** Accessible name where no `<label for={id}>` names the picker. */
    label?: string;
    disabled?: boolean;
    invalid?: boolean;
    describedBy?: string | undefined;
    emptyText?: string;
    /** When set, offers an item that clears the selection (e.g. "Top level"). */
    noneLabel?: string | null;
    /** Called after a pick, e.g. to move focus to the amount field. */
    onSelect?: (guid: string) => void;
  } = $props();

  const listId = $props.id();

  let open = $state(false);
  let search = $state('');
  let searchInput = $state<HTMLInputElement | null>(null);
  let contentEl = $state<HTMLElement | null>(null);
  let picked = false;
  let openedByType = false;

  const EMPTY_FILTERED: FilteredPickerAccounts = { items: [], totalMatches: 0, truncatedCount: 0 };

  let selected = $derived(options.find((o) => o.guid === value) ?? null);
  let lastFiltered: FilteredPickerAccounts = EMPTY_FILTERED;
  let lastShowNone = false;
  let filtered = $derived.by(() => {
    if (!open) return lastFiltered;
    lastFiltered = filterPickerAccounts(options, search, { selectedGuid: value || undefined });
    return lastFiltered;
  });
  let showNone = $derived.by(() => {
    if (!open) return lastShowNone;
    lastShowNone =
      noneLabel !== null &&
      (!search.trim() || noneLabel.toLowerCase().includes(search.trim().toLowerCase()));
    return lastShowNone;
  });

  $effect(() => {
    if (open) {
      picked = false;
      openedByType = false;
    }
  });

  function handleOpenChange(next: boolean) {
    if (next) {
      if (!openedByType) search = '';
      openedByType = false;
      picked = false;
    }
  }

  function handleOpenChangeComplete(isOpen: boolean) {
    if (!isOpen && !open) {
      search = '';
      lastFiltered = EMPTY_FILTERED;
      lastShowNone = false;
    }
  }

  // Typing on the trigger opens the search with that character, so a
  // keyboard user picks an account without pressing Enter first. Keys typed
  // before focus reaches the search field are appended, not lost.
  function openOnType(e: KeyboardEvent) {
    if (e.key.length !== 1 || e.key === ' ' || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
    if (!open) openedByType = true;
    search = open ? search + e.key : e.key;
    open = true;
  }

  // Focus the search field as the popover mounts. By default it gets focus a
  // rendered frame later, and an Enter pressed before that still reaches the
  // trigger and closes the picker without picking. No scrolling: the popover
  // isn't positioned yet.
  function focusSearch(e: Event) {
    if (!searchInput) return;
    e.preventDefault();
    searchInput.focus({ preventScroll: true });
  }

  function handleCloseAutoFocus(e: Event) {
    if (!picked) return;
    picked = false;
    // Keep focus where `onSelect` moved it (e.g. the amount field) instead of
    // letting Popover's close transition yank it back to the trigger.
    const active = document.activeElement;
    if (active && active !== document.body && !contentEl?.contains(active)) {
      e.preventDefault();
    }
  }

  function select(guid: string) {
    value = guid;
    picked = Boolean(onSelect);
    open = false;
    onSelect?.(guid);
  }
</script>

<Popover.Root
  bind:open
  onOpenChange={handleOpenChange}
  onOpenChangeComplete={handleOpenChangeComplete}
>
  <Popover.Trigger {id} {disabled} aria-invalid={invalid} aria-describedby={describedBy}>
    {#snippet child({ props })}
      <Button
        {...mergeProps(props, { onkeydown: openOnType })}
        type="button"
        variant="outline"
        role="combobox"
        aria-expanded={open}
        aria-label={label}
        {disabled}
        {@attach tooltip(selected?.label)}
        class={cn('w-full justify-between font-normal', !selected && 'text-muted-foreground')}
      >
        <span class="min-w-0 flex-1 truncate text-left">
          {selected ? selected.display : placeholder}
          {#if selected?.parentPath}
            <span class="text-muted-foreground">· {selected.parentPath}</span>
          {/if}
        </span>
        {#if selected}
          <Badge
            variant="outline"
            class="ml-2 hidden shrink-0 text-[10px] leading-none sm:inline-flex"
          >
            {accountTypeLabel(selected.accountType)}
          </Badge>
        {/if}
        <ChevronsUpDown aria-hidden="true" class="ml-2 size-4 shrink-0 opacity-50" />
      </Button>
    {/snippet}
  </Popover.Trigger>
  <Popover.Content
    bind:ref={contentEl}
    class="w-(--bits-popover-anchor-width) p-0"
    align="start"
    onOpenAutoFocus={focusSearch}
    onCloseAutoFocus={handleCloseAutoFocus}
  >
    <Command.Root label="Select an account" shouldFilter={false}>
      <Command.Input
        bind:ref={searchInput}
        bind:value={search}
        placeholder="Search accounts…"
        aria-controls={listId}
      />
      <Command.List id={listId}>
        <Command.Empty>{emptyText}</Command.Empty>
        {#if showNone || filtered.items.length > 0}
          <Command.Group>
            {#if showNone && noneLabel !== null}
              <Command.Item value="__none__" onSelect={() => select('')}>
                <Check
                  aria-hidden="true"
                  class={cn('mr-1 size-4', value === '' ? 'opacity-100' : 'opacity-0')}
                />
                <span class="min-w-0 flex-1 truncate">{noneLabel}</span>
              </Command.Item>
            {/if}
            {#each filtered.items as opt (opt.guid)}
              <Command.Item value={opt.guid} onSelect={() => select(opt.guid)}>
                <Check
                  aria-hidden="true"
                  class={cn('mr-1 size-4', value === opt.guid ? 'opacity-100' : 'opacity-0')}
                />
                <span class="flex min-w-0 flex-1 items-start gap-1">
                  <span class="flex min-w-0 flex-col">
                    <span class="flex min-w-0 items-center gap-1.5">
                      <span class="min-w-0 truncate font-medium" data-slot="account-name">
                        {opt.display}
                      </span>
                      {#if opt.code}
                        <span
                          class="shrink-0 rounded bg-muted px-1 py-0.5 text-[10px] leading-none font-normal text-muted-foreground tabular-nums"
                        >
                          {opt.code}
                        </span>
                      {/if}
                    </span>
                    {#if opt.description && opt.description !== opt.display}
                      <span class="min-w-0 truncate text-xs text-muted-foreground">
                        {opt.description}
                      </span>
                    {/if}
                  </span>
                  {#if opt.parentPath}
                    <span class="min-w-0 truncate pt-0.5 text-xs text-muted-foreground">
                      · {opt.parentPath}
                    </span>
                  {/if}
                </span>
                <Badge variant="outline" class="shrink-0 text-[10px] leading-none">
                  {accountTypeLabel(opt.accountType)}
                </Badge>
              </Command.Item>
            {/each}
          </Command.Group>
        {/if}
      </Command.List>
      {#if filtered.truncatedCount > 0}
        <p class="border-t px-3 py-1.5 text-center text-xs text-muted-foreground">
          Showing {filtered.items.length} of {filtered.totalMatches} — keep typing to narrow
        </p>
      {/if}
    </Command.Root>
  </Popover.Content>
</Popover.Root>
