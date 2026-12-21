<script lang="ts">
  import { bookWritable } from '$lib/features/book/read-only';
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import * as Select from '$lib/components/ui/select';
  import * as Dialog from '$lib/components/ui/dialog';
  import { Switch } from '$lib/components/ui/switch';
  import { bookSettings, saveBookSetting, setBookSettings } from '$lib/stores/book-settings.svelte';
  import { setBookHolder } from '$lib/stores/book-holder.svelte';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import SettingSelectRow from './setting-select-row.svelte';
  import { BOOK_CURRENCIES } from '$lib/utils/currency';
  import { errMsg } from '$lib/utils/error';
  import { toast } from '$lib/components/ui/sonner';
  import { resolve } from '$app/paths';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import Copy from '@lucide/svelte/icons/copy';
  import Check from '@lucide/svelte/icons/check';
  import { dbSession, activeBookPath, setDbSession } from '$lib/stores/db.svelte';
  import { setBaseCurrency } from '$lib/tauri';
  import { copyActiveBookPath } from '$lib/features/book/book-actions';

  let copied = $state(false);
  let savingCurrency = $state(false);
  let currencyDialogOpen = $state(false);
  let pendingCurrency = $state<string | null>(null);
  let savingPresence = $state(false);

  const activePath = $derived(activeBookPath.value);

  function bookHasData(): boolean {
    const summary = dbSession.value?.summary;
    return !!summary && (summary.totalAccounts > 0 || summary.totalTransactions > 0);
  }

  function requestCurrencyChange(v: string | undefined) {
    if (!v || !dbSession.value || v === dbSession.value.summary.currency) return;
    // Revaluing a populated book touches every report, so confirm first.
    // Empty books can switch silently.
    if (bookHasData()) {
      pendingCurrency = v;
      currencyDialogOpen = true;
    } else {
      void handleCurrencyChange(v);
    }
  }

  async function confirmCurrencyChange() {
    if (!pendingCurrency) return;
    const next = pendingCurrency;
    pendingCurrency = null;
    currencyDialogOpen = false;
    await handleCurrencyChange(next);
  }

  async function handleCurrencyChange(v: string) {
    savingCurrency = true;
    try {
      const result = await setBaseCurrency(v);
      setBookSettings(result.settings);
      setBookHolder(result.bookHolder);
      setDbSession(result);
      toast.success(`Base currency set to ${v}`);
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t change the currency'));
    } finally {
      savingCurrency = false;
    }
  }

  async function handlePresence(on: boolean) {
    if (!dbSession.value || savingPresence) return;
    savingPresence = true;
    try {
      await saveBookSetting('devicePresence', on ? 'on' : 'off');
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t save that setting'));
    } finally {
      savingPresence = false;
    }
  }

  async function handleCopyPath() {
    if (await copyActiveBookPath()) {
      copied = true;
      setTimeout(() => (copied = false), 1500);
    }
  }
</script>

<Card.Root>
  <IconCardHeader
    title="Book"
    description="Your book lives in one portable .spendo file. Use the menu at the bottom of the sidebar to open, create, import or export."
  >
    {#snippet icon()}
      <HardDrive aria-hidden="true" class="size-4 text-muted-foreground" />
    {/snippet}
  </IconCardHeader>
  <Card.Content class="flex flex-col gap-4">
    <SettingSelectRow
      label="Base currency"
      description="What everything gets converted to in reports, net worth and portfolio"
    >
      {#if dbSession.value}
        <Select.Root
          type="single"
          value={dbSession.value.summary.currency}
          onValueChange={requestCurrencyChange}
          items={BOOK_CURRENCIES.map((c) => ({ value: c, label: c }))}
          disabled={savingCurrency || !bookWritable()}
        >
          <Select.Trigger class="w-36">
            <Select.Value placeholder="Select currency" />
          </Select.Trigger>
          <Select.Content>
            {#each BOOK_CURRENCIES as c (c)}
              <Select.Item value={c} label={c}>{c}</Select.Item>
            {/each}
          </Select.Content>
        </Select.Root>
      {:else}
        <span class="text-xs text-muted-foreground">
          Nothing open yet. Start from <a href={resolve('/')} class="underline">Welcome</a>.
        </span>
      {/if}
    </SettingSelectRow>
    <SettingSelectRow
      label="One device at a time"
      description="While the book is open here, another device opens it read-only until you close it or it takes over"
    >
      <Switch
        checked={bookSettings.value.devicePresence === 'on'}
        onCheckedChange={(v) => void handlePresence(v)}
        disabled={!bookWritable() || savingPresence}
        aria-label="Open on one device at a time"
      />
    </SettingSelectRow>
    <div class="flex w-full items-center gap-2">
      <code
        class="max-w-full flex-1 truncate rounded bg-muted px-2 py-1 font-mono text-xs text-muted-foreground"
        {@attach tooltip(activePath ?? undefined, { truncated: true })}
      >
        {activePath ?? 'Nothing open right now'}
      </code>
      <Button
        variant="outline"
        size="icon"
        disabled={!activePath}
        onclick={handleCopyPath}
        aria-label="Copy book path"
        {@attach tooltip('Copy book path')}
      >
        {#if copied}
          <Check aria-hidden="true" class="size-4" />
        {:else}
          <Copy aria-hidden="true" class="size-4" />
        {/if}
      </Button>
    </div>
  </Card.Content>
</Card.Root>

<Dialog.Root bind:open={currencyDialogOpen}>
  <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
    <Dialog.Header>
      <Dialog.Title>Change base currency?</Dialog.Title>
      <Dialog.Description>
        This converts net worth, cash flow and portfolio totals to {pendingCurrency ?? ''}. Past
        transactions keep their original amounts; only the report currency changes.
      </Dialog.Description>
    </Dialog.Header>
    <Dialog.Footer>
      <Button
        variant="outline"
        onclick={() => {
          currencyDialogOpen = false;
          pendingCurrency = null;
        }}
        disabled={savingCurrency}
      >
        Cancel
      </Button>
      <Button onclick={confirmCurrencyChange} disabled={savingCurrency || !pendingCurrency}>
        {savingCurrency ? 'Saving…' : `Change to ${pendingCurrency ?? ''}`}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
