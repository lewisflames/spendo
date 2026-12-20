<script lang="ts">
  import { resolve } from '$app/paths';
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Card from '$lib/components/ui/card';
  import * as Table from '$lib/components/ui/table';
  import { Button } from '$lib/components/ui/button';
  import Amount from '$lib/components/shared/amount.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Plus from '@lucide/svelte/icons/plus';
  import Settings2 from '@lucide/svelte/icons/settings-2';
  import X from '@lucide/svelte/icons/x';
  import type { ReconcileCandidate } from '$lib/tauri';
  import { formatDate, formatSignedCurrency, plural } from '$lib/utils/format.svelte';
  import type { StatementLine, StatementMatch } from './statement-match';

  let {
    filename,
    match,
    unreadable,
    currency,
    checked,
    onCreate,
    onChangeColumns,
    onClose
  }: {
    filename: string;
    match: StatementMatch<ReconcileCandidate>;
    /** Statement rows without a readable date or amount. */
    unreadable: number;
    currency: string;
    checked: Pick<Set<string>, 'has'>;
    onCreate: (line: StatementLine) => void;
    onChangeColumns: () => void;
    onClose: () => void;
  } = $props();

  const fmt = (n: number) => formatSignedCurrency(n, currency);

  let matchedOpen = $state(false);
  let unticked = $derived(match.matched.filter((m) => !checked.has(m.candidate.splitGuid)).length);

  let notes = $derived(
    [
      match.earlier.length > 0 &&
        `${plural(match.earlier.length, 'row')} on or before the last reconciled date didn’t match; they were most likely reconciled before.`,
      match.later.length > 0 &&
        `${plural(match.later.length, 'row')} after the statement date ${match.later.length === 1 ? 'is' : 'are'} left for the next statement.`,
      unreadable > 0 &&
        `${plural(unreadable, 'row')} had no readable date or amount. Check the columns if that’s unexpected.`
    ].filter((n): n is string => !!n)
  );
</script>

{#snippet descriptionCell(text: string | null)}
  <Table.Cell class="max-w-md truncate" {@attach tooltip(text ?? '', { truncated: true })}>
    {#if text}{text}{:else}<EmptyValue />{/if}
  </Table.Cell>
{/snippet}

<Card.Root role="region" aria-labelledby="statement-match-title">
  <Card.Header>
    <Card.Title id="statement-match-title">Statement match</Card.Title>
    <Card.Description>
      {filename} · {plural(match.matched.length, 'match')} ticked{#if unticked > 0}
        ({unticked} unticked since){/if} · {match.missing.length} not in the book · {match.bookOnly
        .length} not on the statement. Nothing is saved until you finish.
    </Card.Description>
    <div data-slot="card-action" class="col-start-2 row-span-2 row-start-1 flex gap-1 self-start">
      <Button variant="ghost" size="sm" onclick={onChangeColumns}>
        <Settings2 aria-hidden="true" class="size-4" />
        Columns
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Close the statement"
        {@attach tooltip('Close the statement (ticks stay)')}
        onclick={onClose}
      >
        <X aria-hidden="true" class="size-4" />
      </Button>
    </div>
  </Card.Header>
  <Card.Content class="flex flex-col gap-6">
    <section aria-labelledby="statement-missing" class="flex flex-col gap-2">
      <h3 id="statement-missing" class="text-sm font-medium">
        On the statement, not in the book ({match.missing.length})
      </h3>
      {#if match.missing.length === 0}
        <p class="text-sm text-muted-foreground">Every statement row is in the book.</p>
      {:else}
        <TableShell>
          <Table.Body>
            {#each match.missing as line (line.key)}
              <Table.Row>
                <Table.Cell
                  class="w-28 font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
                >
                  {formatDate(line.postDate)}
                </Table.Cell>
                {@render descriptionCell(line.description)}
                <Table.Cell class="text-right">
                  <Amount units={line.amount} format={fmt} />
                </Table.Cell>
                <Table.Cell class="w-24 text-right">
                  <Button
                    variant="outline"
                    size="sm"
                    aria-label="Create {line.description || formatDate(line.postDate)}"
                    onclick={() => onCreate(line)}
                  >
                    <Plus aria-hidden="true" class="size-3.5" />
                    Create
                  </Button>
                </Table.Cell>
              </Table.Row>
            {/each}
          </Table.Body>
        </TableShell>
      {/if}
    </section>

    <section aria-labelledby="statement-book-only" class="flex flex-col gap-2">
      <h3 id="statement-book-only" class="text-sm font-medium">
        In the book, not on the statement ({match.bookOnly.length})
      </h3>
      {#if match.bookOnly.length === 0}
        <p class="text-sm text-muted-foreground">Every candidate is on the statement.</p>
      {:else}
        <TableShell>
          <Table.Body>
            {#each match.bookOnly as row (row.splitGuid)}
              <Table.Row>
                <Table.Cell
                  class="w-28 font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
                >
                  {formatDate(row.postDate)}
                </Table.Cell>
                <Table.Cell class="max-w-md">
                  <a
                    href={resolve('/transactions/[guid]', { guid: row.txGuid })}
                    class="block truncate focus-visible:outline-2 focus-visible:outline-ring"
                    {@attach tooltip('Open transaction', { truncated: true })}
                  >
                    {#if row.description}{row.description}{:else}<EmptyValue />{/if}
                  </a>
                </Table.Cell>
                <Table.Cell class="text-right">
                  <Amount units={row.amount} format={fmt} />
                </Table.Cell>
              </Table.Row>
            {/each}
          </Table.Body>
        </TableShell>
      {/if}
    </section>

    {#if match.matched.length > 0}
      <details bind:open={matchedOpen} class="group flex flex-col gap-2">
        <summary
          class="flex cursor-pointer list-none items-center gap-1 text-sm font-medium [&::-webkit-details-marker]:hidden"
        >
          <ChevronRight
            aria-hidden="true"
            class="size-4 text-muted-foreground transition-transform group-open:rotate-90"
          />
          Matched and ticked ({match.matched.length})
        </summary>
        {#if matchedOpen}
          <div class="mt-2">
            <TableShell>
              <Table.Header>
                <Table.Row>
                  <Table.Head class="text-muted-foreground">Date</Table.Head>
                  <Table.Head class="text-muted-foreground">Statement</Table.Head>
                  <Table.Head class="text-muted-foreground">In the book</Table.Head>
                  <Table.Head class="text-right text-muted-foreground">Amount</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {#each match.matched as pair (pair.candidate.splitGuid)}
                  <Table.Row>
                    <Table.Cell
                      class="w-28 font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums"
                    >
                      {formatDate(pair.line.postDate)}
                    </Table.Cell>
                    {@render descriptionCell(pair.line.description)}
                    {@render descriptionCell(pair.candidate.description)}
                    <Table.Cell class="text-right">
                      <Amount units={pair.line.amount} format={fmt} />
                    </Table.Cell>
                  </Table.Row>
                {/each}
              </Table.Body>
            </TableShell>
          </div>
        {/if}
      </details>
    {/if}

    {#each notes as note (note)}
      <p class="text-sm text-muted-foreground">{note}</p>
    {/each}
  </Card.Content>
</Card.Root>
