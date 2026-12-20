<script lang="ts">
  import { tooltip } from '$lib/attachments/tooltip';
  import { page } from '$app/state';
  import { resolve } from '$app/paths';

  import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
  import CircleHelp from '@lucide/svelte/icons/circle-question-mark';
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
  import { cn } from '$lib/utils';
  import { bookDisplayName, bookFolder } from '$lib/utils/book';
  import { plural } from '$lib/utils/format.svelte';
  import { readOnlyReason } from '$lib/features/book/read-only';

  const sidebar = Sidebar.useSidebar();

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

  const settingsActive = $derived(
    page.url.pathname === '/settings' || page.url.pathname.startsWith('/settings/')
  );
  const aboutActive = $derived(page.url.pathname === '/about');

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
  <Sidebar.Header>
    <div
      class="flex items-center gap-1.5 group-data-[collapsible=icon]:flex-col group-data-[collapsible=icon]:items-center group-data-[collapsible=icon]:gap-1"
    >
      <DropdownMenu.Root>
        <DropdownMenu.Trigger>
          {#snippet child({ props })}
            <button
              {...props}
              type="button"
              class="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-1.5 py-1 text-left transition-colors outline-none group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:flex-none group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:p-0 hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring data-[state=open]:bg-sidebar-accent data-[state=open]:text-sidebar-accent-foreground"
              {@attach tooltip(
                sidebar.collapsed
                  ? bookSubtitle
                    ? `${bookName} · ${bookSubtitle}`
                    : bookName
                  : undefined
              )}
            >
              <img src="/favicon.svg" alt="" class="size-6 shrink-0 rounded-[6px] shadow-2xs" />
              <div class="min-w-0 flex-1 group-data-[collapsible=icon]:sr-only">
                <div class="flex items-center gap-1">
                  <span class="truncate text-xs leading-4 font-semibold text-sidebar-foreground">
                    {bookName}
                  </span>
                  <ChevronsUpDown
                    class="size-3 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                </div>
                {#if bookSubtitle}
                  <div class="truncate text-[11px] leading-3.5 text-muted-foreground tabular-nums">
                    {bookSubtitle}
                  </div>
                {/if}
              </div>
            </button>
          {/snippet}
        </DropdownMenu.Trigger>
        <DropdownMenu.Content
          class="w-64"
          align="start"
          side={sidebar.collapsed ? 'right' : 'bottom'}
          sideOffset={6}
        >
          <DropdownMenu.Label>
            <div class="min-w-0">
              <span class="block truncate font-medium">{bookName}</span>
              {#if activeBookPath.value}
                <span
                  class="block truncate font-mono text-xs font-normal text-muted-foreground"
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
          <DropdownMenu.Item variant="destructive" onclick={() => void closeActiveBook()}>
            <LogOut aria-hidden="true" />
            Close book
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Root>

      <!-- A read-only book keeps the compose button in place, disabled, with the
           reason as its hint. -->
      {#if readOnly}
        <button
          type="button"
          aria-disabled="true"
          onclick={(e) => e.preventDefault()}
          class="flex size-7 shrink-0 cursor-not-allowed items-center justify-center rounded-lg border border-border bg-card text-foreground opacity-50 shadow-2xs transition-colors outline-none group-data-[collapsible=icon]:size-8 focus-visible:ring-2 focus-visible:ring-sidebar-ring"
          {@attach tooltip(readOnly)}
        >
          <Plus aria-hidden="true" class="size-3.5" />
          <span class="sr-only">New transaction</span>
        </button>
      {:else}
        <a
          href={resolve('/transactions/new')}
          class="flex size-7 shrink-0 items-center justify-center rounded-lg border border-border bg-card text-foreground shadow-2xs transition-colors outline-none group-data-[collapsible=icon]:size-8 hover:bg-muted focus-visible:ring-2 focus-visible:ring-sidebar-ring"
          {@attach tooltip('New transaction')}
        >
          <Plus aria-hidden="true" class="size-3.5" />
          <span class="sr-only">New transaction</span>
        </a>
      {/if}
    </div>
  </Sidebar.Header>

  <Sidebar.Content class="gap-1.5 py-0.5 group-data-[collapsible=icon]:gap-1.5">
    {#each groups as group (group.label)}
      <Sidebar.Group>
        <Sidebar.GroupLabel>{group.label}</Sidebar.GroupLabel>
        <Sidebar.GroupContent>
          <Sidebar.Menu>
            {#each group.items as { item, href, active, badge } (item.id)}
              <Sidebar.MenuItem>
                <Sidebar.MenuButton
                  isActive={active}
                  class={badge > 0 ? 'pr-9' : undefined}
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

  <Sidebar.Footer>
    {#if updateEntry}
      <!-- eslint-disable svelte/no-navigation-without-resolve -- resolved, plus the card's hash -->
      <a
        href={`${resolve(UPDATE_NAV_ITEM.href)}${UPDATE_NAV_ITEM.hash}`}
        aria-label={UPDATE_NAV_ITEM.label}
        class="flex w-full items-center gap-2 rounded-md bg-primary-soft px-2 py-(--nav-py,0.3125rem) text-xs leading-4 font-medium text-primary-text transition-colors outline-none group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:p-0 hover:bg-primary-soft/80 focus-visible:ring-2 focus-visible:ring-sidebar-ring"
        {@attach tooltip(`${UPDATE_NAV_ITEM.label} · version ${updateEntry.version}`)}
      >
        <UPDATE_NAV_ITEM.icon aria-hidden="true" class="size-3.5 shrink-0" />
        <span class="truncate group-data-[collapsible=icon]:sr-only">
          {UPDATE_NAV_ITEM.label}
        </span>
      </a>
      <!-- eslint-enable svelte/no-navigation-without-resolve -->
    {/if}
    <div
      class="flex items-center gap-1 group-data-[collapsible=icon]:flex-col group-data-[collapsible=icon]:items-center"
    >
      <a
        href={resolve('/settings')}
        aria-current={settingsActive ? 'page' : undefined}
        class={cn(
          'flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-(--nav-py,0.3125rem) text-xs leading-4 transition-colors outline-none group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:flex-none group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:p-0 focus-visible:ring-2 focus-visible:ring-sidebar-ring',
          settingsActive
            ? 'bg-primary-soft font-medium text-primary-text'
            : 'text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
        )}
        {@attach tooltip(sidebar.collapsed ? 'Settings' : undefined)}
      >
        <Settings aria-hidden="true" class="size-3.5 shrink-0" />
        <span class="truncate group-data-[collapsible=icon]:sr-only">Settings</span>
      </a>
      <button
        type="button"
        aria-label="Keyboard shortcuts"
        onclick={() => (keyboardShortcutsDialog.value = true)}
        class="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors outline-none group-data-[collapsible=icon]:size-8 hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
        {@attach tooltip('Keyboard shortcuts · ?')}
      >
        <CircleHelp aria-hidden="true" class="size-3.5" />
      </button>
      <a
        href={resolve('/about')}
        aria-label="About"
        aria-current={aboutActive ? 'page' : undefined}
        class={cn(
          'flex size-7 shrink-0 items-center justify-center rounded-md transition-colors outline-none group-data-[collapsible=icon]:size-8 focus-visible:ring-2 focus-visible:ring-sidebar-ring',
          aboutActive
            ? 'bg-primary-soft text-primary-text'
            : 'text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground'
        )}
        {@attach tooltip('About')}
      >
        <Info aria-hidden="true" class="size-3.5" />
      </a>
    </div>
  </Sidebar.Footer>
</Sidebar.Root>
