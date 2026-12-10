<script lang="ts">
  import * as Dialog from '$lib/components/ui/dialog';
  import SaveFooter from '$lib/components/shared/save-footer.svelte';
  import { DatePicker } from '$lib/components/shared/date-picker';
  import { Input } from '$lib/components/ui/input';
  import { useDialogReset } from '$lib/hooks/use-dialog-reset.svelte';
  import { deleteManualPrice, saveManualPrice } from '$lib/tauri';
  import type { PriceHistoryEntry } from '$lib/tauri';
  import { errMsg } from '$lib/utils/error';
  import { todayStr } from '$lib/utils/date-utils.svelte';
  import { formatDate } from '$lib/utils/format.svelte';
  import { manualPriceError, priceSourceLabel } from './price-utils';

  let {
    open = $bindable(false),
    commodityGuid,
    mnemonic,
    currency,
    entry = null,
    priceHistory,
    onSaved,
    onDeleted
  }: {
    open: boolean;
    commodityGuid: string;
    mnemonic: string;
    /** Quote currency of the holding’s prices (a new one is saved in it). */
    currency: string;
    /** The manual price to edit; null adds one. */
    entry?: PriceHistoryEntry | null;
    /** The holding’s prices, to say when a fetched one is overridden. */
    priceHistory: PriceHistoryEntry[];
    onSaved?: (saved: PriceHistoryEntry) => void;
    onDeleted?: () => void;
  } = $props();

  let date = $state('');
  let price = $state('');
  let saving = $state(false);
  let deleting = $state(false);
  let confirmDelete = $state(false);
  let showErrors = $state(false);
  let formError = $state('');

  let editing = $derived(entry !== null);
  let today = $derived(todayStr());

  useDialogReset(() => open, sync);

  function sync() {
    date = entry?.date ?? todayStr();
    price = entry ? String(entry.price) : '';
    saving = false;
    deleting = false;
    confirmDelete = false;
    showErrors = false;
    formError = '';
  }

  let dateError = $derived(
    !date ? 'Pick a date' : date > today ? 'A price can’t be dated after today' : ''
  );
  let priceError = $derived(manualPriceError(price));

  /** The fetched price this one would stand in for, on the picked day. */
  let fetchedThatDay = $derived(
    priceHistory.find((p) => p.date === date && p.source !== 'manual') ?? null
  );
  /** Another manual price already on the picked day. */
  let manualThatDay = $derived(
    priceHistory.find((p) => p.date === date && p.source === 'manual' && p.guid !== entry?.guid) ??
      null
  );

  async function handleSave() {
    if (saving || deleting) return;
    if (dateError || priceError) {
      showErrors = true;
      return;
    }
    saving = true;
    formError = '';
    try {
      const saved = await saveManualPrice({
        commodityGuid,
        guid: entry?.guid ?? null,
        date,
        price: price.trim()
      });
      open = false;
      onSaved?.(saved);
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t save this price');
    } finally {
      saving = false;
    }
  }

  async function handleDelete() {
    if (!entry) return;
    if (!confirmDelete) {
      confirmDelete = true;
      return;
    }
    deleting = true;
    formError = '';
    try {
      await deleteManualPrice(entry.guid);
      open = false;
      onDeleted?.();
    } catch (e: unknown) {
      formError = errMsg(e, 'We couldn’t delete this price');
    } finally {
      deleting = false;
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-md">
    <Dialog.Header>
      <Dialog.Title>{editing ? 'Edit price' : 'Add price'}</Dialog.Title>
      <Dialog.Description>
        The price of one {mnemonic} on a day. It counts from that day until a newer price.
      </Dialog.Description>
    </Dialog.Header>

    <div class="flex flex-col gap-4 py-4">
      <div class="flex flex-col gap-2">
        <label for="manual-price-date" class="text-sm font-medium">Date</label>
        <DatePicker
          id="manual-price-date"
          bind:value={date}
          max={today}
          invalid={showErrors && !!dateError}
          describedBy={showErrors && dateError ? 'manual-price-date-error' : undefined}
        />
        {#if showErrors && dateError}
          <p id="manual-price-date-error" role="alert" class="text-xs text-destructive">
            {dateError}
          </p>
        {/if}
      </div>

      <div class="flex flex-col gap-2">
        <label for="manual-price" class="text-sm font-medium">Price</label>
        <div class="relative">
          <Input
            id="manual-price"
            bind:value={price}
            inputmode="decimal"
            autocomplete="off"
            placeholder="0.00"
            class="pr-16 tabular-nums"
            aria-invalid={showErrors && !!priceError}
            aria-describedby={showErrors && priceError ? 'manual-price-error' : undefined}
            autofocus
          />
          <span
            class="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-xs text-muted-foreground uppercase"
            >{entry?.currency ?? currency}</span
          >
        </div>
        {#if showErrors && priceError}
          <p id="manual-price-error" role="alert" class="text-xs text-destructive">
            {priceError}
          </p>
        {/if}
      </div>

      {#if manualThatDay}
        <p role="alert" class="text-sm text-destructive">
          There’s already a manual price on {formatDate(date)}. Edit that one instead.
        </p>
      {:else if fetchedThatDay}
        {@const label = priceSourceLabel(fetchedThatDay.source)}
        <p class="text-sm text-muted-foreground">
          {label ? `${label} has a price for this day too.` : 'This day already has a price.'} Yours counts
          instead.
        </p>
      {/if}
      {#if confirmDelete}
        <p
          role="alert"
          class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive"
        >
          This deletes your price for {formatDate(entry?.date ?? date)}. Hit delete again if you’re
          sure.
        </p>
      {/if}
      {#if formError}
        <p role="alert" class="text-sm text-destructive">{formError}</p>
      {/if}
    </div>

    <SaveFooter
      mode={editing ? 'edit' : 'create'}
      {saving}
      {deleting}
      {confirmDelete}
      saveLabel={editing ? 'Save' : 'Add price'}
      saveDisabled={saving || deleting || !!manualThatDay}
      onDelete={handleDelete}
      onSave={handleSave}
      onCancel={() => {
        open = false;
      }}
    />
  </Dialog.Content>
</Dialog.Root>
