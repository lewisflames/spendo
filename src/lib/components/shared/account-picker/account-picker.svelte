<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { mergeProps } from 'bits-ui';
  import * as Popover from '$lib/components/ui/popover';
  import * as Command from '$lib/components/ui/command';
  import { Button } from '$lib/components/ui/button';
  import { Badge } from '$lib/components/ui/badge';
  import { Check, ChevronsUpDown } from '@lucide/svelte';
  import { cn } from '$lib/utils.js';
  import type { PickerAccount } from '$lib/features/accounts/account-picker-utils';
  import AccountLabel from '$lib/features/accounts/account-label.svelte';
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

  let selected = $derived(options.find((o) => o.guid === value) ?? null);

  // Fresh query on every open so a previous search never leaks through.
  $effect(() => {
    if (!open) search = '';
  });

  // Typing on the trigger opens the search with that character, so a
  // keyboard user picks an account without pressing Enter first. Keys typed
  // before focus reaches the search field are appended, not lost.
  function openOnType(e: KeyboardEvent) {
    if (e.key.length !== 1 || e.key === ' ' || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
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

  function select(guid: string) {
    value = guid;
    open = false;
    onSelect?.(guid);
  }
</script>

<Popover.Root bind:open>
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
    class="w-(--bits-popover-anchor-width) p-0"
    align="start"
    onOpenAutoFocus={focusSearch}
  >
    <Command.Root label="Select an account">
      <Command.Input
        bind:ref={searchInput}
        bind:value={search}
        placeholder="Search accounts…"
        aria-controls={listId}
      />
      <Command.List id={listId}>
        <Command.Empty>{emptyText}</Command.Empty>
        <Command.Group>
          {#if noneLabel !== null}
            <Command.Item value="__none__" keywords={[noneLabel]} onSelect={() => select('')}>
              <Check
                aria-hidden="true"
                class={cn('mr-1 size-4', value === '' ? 'opacity-100' : 'opacity-0')}
              />
              <span class="min-w-0 flex-1 truncate">{noneLabel}</span>
            </Command.Item>
          {/if}
          {#each options as opt (opt.guid)}
            <Command.Item
              value={opt.guid}
              keywords={[
                opt.label,
                opt.display,
                opt.description ?? '',
                opt.code ?? '',
                accountTypeLabel(opt.accountType),
                opt.commodity ?? ''
              ]}
              onSelect={() => select(opt.guid)}
            >
              <Check
                aria-hidden="true"
                class={cn('mr-1 size-4', value === opt.guid ? 'opacity-100' : 'opacity-0')}
              />
              <span class="flex min-w-0 flex-1 items-start gap-1">
                <AccountLabel
                  name={opt.display}
                  nameHint={opt.label}
                  description={opt.description}
                  code={opt.code}
                />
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
      </Command.List>
    </Command.Root>
  </Popover.Content>
</Popover.Root>
