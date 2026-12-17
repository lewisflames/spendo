<script lang="ts">
  import { bookWritable } from '$lib/features/book/read-only';
  import { tooltip } from '$lib/attachments/tooltip';
  import * as Table from '$lib/components/ui/table';
  import { Badge } from '$lib/components/ui/badge';
  import { Button } from '$lib/components/ui/button';
  import { resolve } from '$app/paths';
  import TableShell from '$lib/components/shared/table-shell.svelte';
  import EmptyValue from '$lib/components/shared/empty-value.svelte';
  import NavRow from '$lib/components/shared/nav-row.svelte';
  import { openSchedule } from '$lib/utils/navigation';
  import { CalendarCheck, SkipForward, Pencil, Pause, Play } from '@lucide/svelte';
  import type { Schedule } from '$lib/tauri';
  import { formatCurrency, formatDate, parseLocalDate, plural } from '$lib/utils/format.svelte';
  import { fromUnits } from '$lib/utils/units';
  import { STATUS_VARIANT } from '$lib/utils/status';
  import {
    frequencyLabel,
    isPostable,
    occurrenceLabel,
    SCHEDULE_STATUS_BADGE,
    scheduleStatus
  } from './schedule-utils';

  let {
    schedules,
    currency,
    today,
    busy = false,
    onPost,
    onSkip,
    onToggleActive
  }: {
    schedules: Schedule[];
    currency: string;
    /** YYYY-MM-DD for due comparisons. */
    today: string;
    busy?: boolean;
    onPost: (schedule: Schedule) => void;
    onSkip: (schedule: Schedule) => void;
    onToggleActive: (schedule: Schedule) => void;
  } = $props();

  // Posting, skipping, pausing and editing all write: a read-only book shows
  // the schedules without them.
  let writable = $derived(bookWritable());

  /** Days past due; only called for overdue schedules, so always at least 1. */
  function overdueLabel(nextDueDate: string): string {
    const days = Math.round(
      (parseLocalDate(today).getTime() - parseLocalDate(nextDueDate).getTime()) / 86_400_000
    );
    return `Overdue by ${plural(Math.max(days, 1), 'day')}`;
  }
</script>

<TableShell>
  <Table.Header>
    <Table.Row class="bg-muted/75">
      <Table.Head class="text-muted-foreground">Status</Table.Head>
      <Table.Head class="text-muted-foreground">Name</Table.Head>
      <Table.Head class="text-muted-foreground">Repeats</Table.Head>
      <Table.Head class="text-muted-foreground">Next due</Table.Head>
      <Table.Head class="text-right text-muted-foreground">Amount</Table.Head>
      <Table.Head class="text-muted-foreground">Posted</Table.Head>
      {#if writable}
        <Table.Head class="w-56 text-right text-muted-foreground">Action</Table.Head>
      {/if}
    </Table.Row>
  </Table.Header>
  <Table.Body>
    {#each schedules as schedule (schedule.guid)}
      {@const status = scheduleStatus(schedule, today)}
      {@const badge = SCHEDULE_STATUS_BADGE[status]}
      <NavRow
        onNavigate={writable ? () => openSchedule(schedule.guid) : null}
        class={writable ? undefined : ''}
      >
        <Table.Cell class="py-2.5 whitespace-nowrap">
          <Badge variant={STATUS_VARIANT[badge.tone]}>{badge.label}</Badge>
        </Table.Cell>
        <Table.Cell class="max-w-48 truncate py-2.5">
          {#if writable}
            <a
              href={resolve('/scheduled/[guid]/edit', { guid: schedule.guid })}
              class="font-medium focus-visible:outline-2 focus-visible:outline-ring"
              {@attach tooltip(schedule.name)}
            >
              {schedule.name}
            </a>
          {:else}
            <span class="font-medium" {@attach tooltip(schedule.name, { truncated: true })}>
              {schedule.name}
            </span>
          {/if}
          {#if schedule.description && schedule.description !== schedule.name}
            <span
              class="block truncate text-xs text-muted-foreground"
              {@attach tooltip(schedule.description, { truncated: true })}
              >{schedule.description}</span
            >
          {/if}
        </Table.Cell>
        <Table.Cell class="py-2.5 whitespace-nowrap">
          {frequencyLabel(schedule.frequency, schedule.intervalMult)}
          {#if schedule.autoPost}
            <span class="block text-xs text-muted-foreground">Posts automatically</span>
          {/if}
        </Table.Cell>
        <Table.Cell class="py-2.5 whitespace-nowrap">
          {#if schedule.nextDueDate}
            <span class="tabular-nums">{formatDate(schedule.nextDueDate)}</span>
            {#if status === 'overdue'}
              <span class="block text-xs text-destructive tabular-nums">
                {overdueLabel(schedule.nextDueDate)}
              </span>
            {/if}
          {:else}
            <EmptyValue />
          {/if}
        </Table.Cell>
        <Table.Cell class="py-2.5 text-right font-medium whitespace-nowrap tabular-nums">
          {formatCurrency(fromUnits(schedule.previewAmount), currency)}
        </Table.Cell>
        <Table.Cell class="py-2.5 whitespace-nowrap tabular-nums">
          {occurrenceLabel(schedule)}
        </Table.Cell>
        {#if writable}
          <Table.Cell class="py-2.5 text-right">
            <div class="flex items-center justify-end gap-1">
              {#if schedule.nextDueDate && schedule.active}
                {#if isPostable(schedule.nextDueDate, today)}
                  <Button
                    variant="outline"
                    size="sm"
                    onclick={() => onPost(schedule)}
                    disabled={busy}
                    {@attach tooltip('Post this occurrence to the ledger')}
                  >
                    <CalendarCheck aria-hidden="true" class="size-3.5" />
                    Post
                  </Button>
                {/if}
                <Button
                  variant="ghost"
                  size="sm"
                  onclick={() => onSkip(schedule)}
                  disabled={busy}
                  {@attach tooltip('Skip this occurrence without posting')}
                >
                  <SkipForward aria-hidden="true" class="size-3.5" />
                  Skip
                </Button>
              {/if}
              {#if status !== 'completed'}
                <Button
                  variant="ghost"
                  size="sm"
                  onclick={() => onToggleActive(schedule)}
                  disabled={busy}
                  {@attach tooltip(schedule.active ? 'Pause reminders' : 'Resume reminders')}
                >
                  {#if schedule.active}
                    <Pause aria-hidden="true" class="size-3.5" />
                    Pause
                  {:else}
                    <Play aria-hidden="true" class="size-3.5" />
                    Resume
                  {/if}
                </Button>
              {/if}
              <Button
                variant="ghost"
                size="sm"
                href={resolve('/scheduled/[guid]/edit', { guid: schedule.guid })}
                {@attach tooltip('Edit schedule')}
              >
                <Pencil aria-hidden="true" class="size-3.5" />
                Edit
              </Button>
            </div>
          </Table.Cell>
        {/if}
      </NavRow>
    {/each}
  </Table.Body>
</TableShell>
