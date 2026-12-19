<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { page } from '$app/state';
  import { resolve } from '$app/paths';

  import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
  import CircleHelp from '@lucide/svelte/icons/circle-question-mark';
  import Database from '@lucide/svelte/icons/database';
  import FileDown from '@lucide/svelte/icons/file-down';
  import FileSpreadsheet from '@lucide/svelte/icons/file-spreadsheet';
  import FolderOpen from '@lucide/svelte/icons/folder-open';
  import FolderSearch from '@lucide/svelte/icons/folder-search';
  import Info from '@lucide/svelte/icons/info';
  import LogOut from '@lucide/svelte/icons/log-out';
  import Plus from '@lucide/svelte/icons/plus';
  import Save from '@lucide/svelte/icons/save';
  import Settings from '@lucide/svelte/icons/settings';
  import Upload from '@lucide/svelte/icons/upload';
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu/index.js';
  import * as Sidebar from '$lib/components/ui/sidebar/index.js';
  import {
    closeActiveBook,
    createBookViaDialog,
    openBookViaDialog,
    revealActiveBook,
    saveBookAsViaDialog
  } from '$lib/features/book/book-actions';
  import {
    exportAccountsCsvViaDialog,
    exportTransactionsCsvViaDialog,
    openCsvImport
  } from '$lib/features/book/import-export-actions';
  import { NAV_GROUPS, navHref, UPDATE_NAV_ITEM } from '$lib/features/nav/nav-items';
  import { activeBookPath, dbSession } from '$lib/stores/db.svelte';
  import { navBadges, updateNavEntry } from '$lib/stores/nav.svelte';
  import { keyboardShortcutsDialog } from '$lib/stores/ui.svelte';
  import { bookDisplayName, bookFolder } from '$lib/utils/book';
  import { plural } from '$lib/utils/format.svelte';
  import { readOnlyReason } from '$lib/features/book/read-only';

  const bookName = $derived(bookDisplayName(activeBookPath.value));
  const bookSubtitle = $derived.by(() => {
    const session = dbSession.value;
    if (!session) return null;
    // Cleared books report "Unknown" until a base currency is set again;
    // drop the code rather than showing it.
    const currency = /^[A-Za-z]{3}$/.test(session.summary.currency)
      ? session.summary.currency
      : null;
    const count = plural(session.summary.totalTransactions, 'transaction');
    return currency ? `${currency} · ${count}` : count;
  });

  // Why writes are off, or null in a writable book.
  const readOnly = $derived(readOnlyReason());
  const updateEntry = $derived(updateNavEntry());

  // Resolve active state and badge counts once per render pass.
  const groups = $derived(
    NAV_GROUPS.map((group) => ({
      label: group.label,
      items: group.items.map((item) => ({
        item,
        href: item.href,
        active: item.match(page.url.pathname),
        badge:
          item.badge === 'reconcile'
            ? navBadges.value.unclearedTransactions
            : item.badge === 'scheduled'
              ? navBadges.value.dueSchedules
              : 0
      }))
    }))
  );
</script>

<Sidebar.Root class="top-(--header-height) h-[calc(100svh-var(--header-height))]!">
  <Sidebar.Content class="group-data-[collapsible=icon]:gap-2">
    <Sidebar.Group class="pt-2 pb-1">
      <Sidebar.Menu>
        <Sidebar.MenuItem>
          <!-- A read-only book keeps the button in place, disabled, with the
               reason as its hint. -->
          <Sidebar.MenuButton
            class="border border-sidebar-primary bg-sidebar-primary text-sidebar-primary-foreground shadow-xs hover:bg-sidebar-primary/90 hover:text-sidebar-primary-foreground active:bg-sidebar-primary/90 active:text-sidebar-primary-foreground aria-disabled:pointer-events-auto aria-disabled:cursor-not-allowed"
            tooltipContent={readOnly ? undefined : 'New transaction'}
          >
            {#snippet child({ props })}
              {#if readOnly}
                <button
                  {...props}
                  type="button"
                  aria-disabled="true"
                  onclick={(e) => e.preventDefault()}
                  {@attach tooltip(readOnly)}
                >
                  <Plus aria-hidden="true" />
                  <span class="group-data-[collapsible=icon]:sr-only">New transaction</span>
                </button>
              {:else}
                <a href={resolve('/transactions/new')} {...props}>
                  <Plus aria-hidden="true" />
                  <span class="group-data-[collapsible=icon]:sr-only">New transaction</span>
                </a>
              {/if}
            {/snippet}
          </Sidebar.MenuButton>
        </Sidebar.MenuItem>
      </Sidebar.Menu>
    </Sidebar.Group>

    {#each groups as group (group.label)}
      <Sidebar.Group>
        <Sidebar.GroupLabel>{group.label}</Sidebar.GroupLabel>
        <Sidebar.GroupContent>
          <Sidebar.Menu>
            {#each group.items as { item, href, active, badge } (item.id)}
              <Sidebar.MenuItem>
                <Sidebar.MenuButton
                  isActive={active}
                  tooltipContent={[
                    item.chord ? `${item.label} · G ${item.chord.toUpperCase()}` : item.label,
                    badge > 0
                      ? `${badge} ${item.badge === 'reconcile' ? 'uncleared' : 'due'}`
                      : null
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                >
                  {#snippet child({ props })}
                    <a href={navHref(href)} {...props} aria-current={active ? 'page' : undefined}>
                      <item.icon aria-hidden="true" />
                      <span class="group-data-[collapsible=icon]:sr-only">{item.label}</span>
                    </a>
                  {/snippet}
                </Sidebar.MenuButton>
                {#if badge > 0}
                  <Sidebar.MenuBadge
                    aria-label={`${badge} ${item.badge === 'reconcile' ? 'uncleared transactions' : 'scheduled transactions due'}`}
                  >
                    {badge}
                  </Sidebar.MenuBadge>
                {/if}
              </Sidebar.MenuItem>
            {/each}
          </Sidebar.Menu>
        </Sidebar.GroupContent>
      </Sidebar.Group>
    {/each}
  </Sidebar.Content>
  <Sidebar.Footer class="border-t border-sidebar-border/70">
    <Sidebar.Menu>
      {#if updateEntry}
        <Sidebar.MenuItem>
          <Sidebar.MenuButton
            size="sm"
            class="text-muted-foreground"
            tooltipContent={`${UPDATE_NAV_ITEM.label} · version ${updateEntry.version}`}
          >
            {#snippet child({ props })}
              <!-- eslint-disable svelte/no-navigation-without-resolve -- resolved, plus the card's hash -->
              <a
                href={`${resolve(UPDATE_NAV_ITEM.href)}${UPDATE_NAV_ITEM.hash}`}
                aria-label={UPDATE_NAV_ITEM.label}
                {...props}
              >
                <UPDATE_NAV_ITEM.icon aria-hidden="true" />
                <span class="group-data-[collapsible=icon]:sr-only">{UPDATE_NAV_ITEM.label}</span>
              </a>
              <!-- eslint-enable svelte/no-navigation-without-resolve -->
            {/snippet}
          </Sidebar.MenuButton>
        </Sidebar.MenuItem>
      {/if}
      <Sidebar.MenuItem>
        <DropdownMenu.Root>
          <DropdownMenu.Trigger>
            {#snippet child({ props })}
              <Sidebar.MenuButton
                {...props}
                size="lg"
                class="data-[state=open]:bg-sidebar-accent data-[state=open]:text-sidebar-accent-foreground"
              >
                <span
                  class="flex size-7 shrink-0 items-center justify-center rounded-md border border-border bg-card text-muted-foreground group-data-[collapsible=icon]:size-auto group-data-[collapsible=icon]:border-0 group-data-[collapsible=icon]:bg-transparent"
                >
                  <Database aria-hidden="true" />
                </span>
                <div
                  class="grid min-w-0 flex-1 text-left leading-tight group-data-[collapsible=icon]:sr-only"
                >
                  <span class="truncate font-medium text-sidebar-foreground">{bookName}</span>
                  {#if bookSubtitle}
                    <span class="truncate text-xs text-muted-foreground">{bookSubtitle}</span>
                  {/if}
                </div>
                <ChevronsUpDown
                  class="ml-auto group-data-[collapsible=icon]:hidden"
                  aria-hidden="true"
                />
              </Sidebar.MenuButton>
            {/snippet}
          </DropdownMenu.Trigger>
          <DropdownMenu.Content class="w-64" align="end" side="right">
            <DropdownMenu.Label>
              <div class="min-w-0">
                <span class="block truncate font-medium">{bookName}</span>
                {#if activeBookPath.value}
                  <span
                    class="block truncate text-xs text-muted-foreground"
                    {@attach tooltip(activeBookPath.value, { truncated: true })}
                  >
                    {bookFolder(activeBookPath.value) ?? activeBookPath.value}
                  </span>
                {/if}
              </div>
            </DropdownMenu.Label>
            <DropdownMenu.Separator />
            <DropdownMenu.Item onclick={() => void openBookViaDialog()}>
              <FolderOpen aria-hidden="true" />
              Open book…
            </DropdownMenu.Item>
            <DropdownMenu.Item onclick={() => void createBookViaDialog()}>
              <Plus aria-hidden="true" />
              New book…
            </DropdownMenu.Item>
            <DropdownMenu.Item onclick={() => void saveBookAsViaDialog()}>
              <Save aria-hidden="true" />
              Save as…
            </DropdownMenu.Item>
            <DropdownMenu.Item onclick={() => void revealActiveBook()}>
              <FolderSearch aria-hidden="true" />
              Show in folder
            </DropdownMenu.Item>
            {#if !readOnly}
              <DropdownMenu.Item onclick={() => openCsvImport()}>
                <Upload aria-hidden="true" />
                Import bank CSV…
              </DropdownMenu.Item>
            {/if}
            <DropdownMenu.Sub>
              <DropdownMenu.SubTrigger>
                <FileDown aria-hidden="true" />
                Export
              </DropdownMenu.SubTrigger>
              <DropdownMenu.SubContent>
                <DropdownMenu.Item onclick={() => void exportTransactionsCsvViaDialog()}>
                  <FileSpreadsheet aria-hidden="true" />
                  Transactions CSV
                </DropdownMenu.Item>
                <DropdownMenu.Item onclick={() => void exportAccountsCsvViaDialog()}>
                  <FileSpreadsheet aria-hidden="true" />
                  Accounts CSV
                </DropdownMenu.Item>
              </DropdownMenu.SubContent>
            </DropdownMenu.Sub>
            <DropdownMenu.Separator />
            <DropdownMenu.Item>
              {#snippet child({ props })}
                <a href={resolve('/settings')} {...props}>
                  <Settings aria-hidden="true" />
                  Settings
                </a>
              {/snippet}
            </DropdownMenu.Item>
            <DropdownMenu.Item onclick={() => (keyboardShortcutsDialog.value = true)}>
              <CircleHelp aria-hidden="true" />
              Keyboard shortcuts
            </DropdownMenu.Item>
            <DropdownMenu.Item>
              {#snippet child({ props })}
                <a href={resolve('/about')} {...props}>
                  <Info aria-hidden="true" />
                  About
                </a>
              {/snippet}
            </DropdownMenu.Item>
            <DropdownMenu.Separator />
            <DropdownMenu.Item variant="destructive" onclick={() => void closeActiveBook()}>
              <LogOut aria-hidden="true" />
              Close book
            </DropdownMenu.Item>
          </DropdownMenu.Content>
        </DropdownMenu.Root>
      </Sidebar.MenuItem>
    </Sidebar.Menu>
  </Sidebar.Footer>
</Sidebar.Root>
