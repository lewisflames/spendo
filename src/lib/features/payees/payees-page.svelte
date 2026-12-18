<script lang="ts">
  import * as Card from '$lib/components/ui/card';
  import { Switch } from '$lib/components/ui/switch';
  import NamedListPage from '$lib/features/manage/named-list-page.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import SettingSelectRow from '$lib/features/settings/setting-select-row.svelte';
  import { appSettings, saveSettings } from '$lib/stores/settings.svelte';
  import { loadPayees } from '$lib/stores/catalog.svelte';
  import { deletePayee, renamePayee } from '$lib/tauri';
  import { MAX_PAYEE_LEN, normalizePayeeName, payeeListHref, payeeNameError } from './payee-utils';
  import Store from '@lucide/svelte/icons/store';
</script>

<NamedListPage
  meta={PAGE_META.payees}
  noun="payee"
  icon={Store}
  fetch={loadPayees}
  rename={renamePayee}
  remove={deletePayee}
  normalize={normalizePayeeName}
  nameError={payeeNameError}
  maxLength={MAX_PAYEE_LEN}
  listHref={payeeListHref}
  emptyTitle="No payees yet"
  emptyDescription="Add one to any transaction: the shop, the person or the employer."
  deleteHint="Delete. Transactions stay, just without a payee"
>
  {#snippet intro()}
    <Card.Root class="py-4">
      <Card.Content>
        <SettingSelectRow
          label="Fill from the last transaction"
          description="Picking a payee on a new transaction copies the accounts and amounts used last time"
        >
          <Switch
            checked={appSettings.value.fillFromPayee}
            onCheckedChange={(v) => saveSettings({ fillFromPayee: v })}
            aria-label="Fill new transactions from the payee’s last one"
          />
        </SettingSelectRow>
      </Card.Content>
    </Card.Root>
  {/snippet}
</NamedListPage>
