<script lang="ts">
  import { Button } from '$lib/components/ui/button';
  import * as Dialog from '$lib/components/ui/dialog';
  import { plural } from '$lib/utils/format.svelte';

  let {
    open = $bindable(),
    count,
    saving,
    onConfirm
  }: {
    open: boolean;
    /** Cleared or reconciled splits this save removes or changes. */
    count: number;
    saving: boolean;
    onConfirm: () => void;
  } = $props();
</script>

<Dialog.Root bind:open>
  <Dialog.Content class="max-h-[90vh] overflow-y-auto sm:max-w-lg">
    <Dialog.Header>
      <Dialog.Title>Save and unreconcile?</Dialog.Title>
      <Dialog.Description>
        Saving changes or removes {plural(count, 'cleared or reconciled split')}. Changed splits go
        back to New, so they drop out of the account’s starting balance for its next reconciliation
        and show up again as candidates. The other splits keep their state.
      </Dialog.Description>
    </Dialog.Header>
    <Dialog.Footer>
      <Button variant="outline" onclick={() => (open = false)} disabled={saving}>Cancel</Button>
      <Button
        onclick={() => {
          open = false;
          onConfirm();
        }}
        disabled={saving}
      >
        {saving ? 'Saving…' : 'Save anyway'}
      </Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
