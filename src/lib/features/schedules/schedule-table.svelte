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
  import OverflowMenu, { type OverflowAction } from '$lib/components/shared/overflow-menu.svelte';
  import { openSchedule } from '$lib/utils/navigation';
  import CalendarCheck from '@lucide/svelte/icons/calendar-check';
  import SkipForward from '@lucide/svelte/icons/skip-forward';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Pause from '@lucide/svelte/icons/pause';
  import Play from '@lucide/svelte/icons/play';
  import type { Schedule } from '$lib/tauri';
  import { formatCurrency, formatDate, parseLocalDate, plural } from '$lib/utils/format.svelte';
  import { fromUnits } from '$lib/utils/units';
  import { STATUS_VARIANT } from '$lib/utils/status';
  import {
    frequencyLabel,
    isPostable,
    occurrenceLabel,
    SCHEDULE_STATUS_BADGE,
    scheduleStatus,
    type ScheduleStatus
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

  /** Skip, pause or resume, and edit: everything but Post, which stays in the row. */
  function rowActions(schedule: Schedule, status: ScheduleStatus): OverflowAction[] {
    const actions: OverflowAction[] = [];
    if (schedule.nextDueDate && schedule.active) {
      actions.push({
        label: 'Skip next occurrence',
        icon: SkipForward,
        onSelect: () => onSkip(schedule),
        disabled: busy
      });
    }
    if (status !== 'completed') {
      actions.push({
        label: schedule.active ? 'Pause' : 'Resume',
        icon: schedule.active ? Pause : Play,
        onSelect: () => onToggleActive(schedule),
        disabled: busy
      });
    }
    actions.push({
      label: 'Edit',
      icon: Pencil,
      href: resolve('/scheduled/[guid]/edit', { guid: schedule.guid })
    });
    return actions;
  }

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
    <Table.Row>
      <Table.Head class="hidden text-muted-foreground @2xl:table-cell">Status</Table.Head>
      <Table.Head class="w-full max-w-0 min-w-28 text-muted-foreground">Name</Table.Head>
      <Table.Head class="hidden text-muted-foreground @4xl:table-cell">Repeats</Table.Head>
      <Table.Head class="text-muted-foreground">Next due</Table.Head>
      <Table.Head class="text-right text-muted-foreground">Amount</Table.Head>
      <Table.Head class="hidden text-muted-foreground @4xl:table-cell">Posted</Table.Head>
      {#if writable}
        <Table.Head class="w-px text-right"><span class="sr-only">Actions</span></Table.Head>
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
        <Table.Cell class="hidden whitespace-nowrap @2xl:table-cell">
          <Badge variant={STATUS_VARIANT[badge.tone]}>{badge.label}</Badge>
        </Table.Cell>
        <Table.Cell class="max-w-0">
          <!-- The narrowest column drops Status: its badge moves here. -->
          <Badge variant={STATUS_VARIANT[badge.tone]} class="mb-1 @2xl:hidden">{badge.label}</Badge>
          {#if writable}
            <a
              href={resolve('/scheduled/[guid]/edit', { guid: schedule.guid })}
              class="block truncate font-medium focus-visible:outline-2 focus-visible:outline-ring"
              {@attach tooltip(schedule.name, { truncated: true })}
            >
              {schedule.name}
            </a>
          {:else}
            <span
              class="block truncate font-medium"
              {@attach tooltip(schedule.name, { truncated: true })}
            >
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
        <Table.Cell class="hidden whitespace-nowrap @4xl:table-cell">
          {frequencyLabel(schedule.frequency, schedule.intervalMult)}
          {#if schedule.autoPost}
            <span class="block text-xs text-muted-foreground">Posts automatically</span>
          {/if}
        </Table.Cell>
        <Table.Cell class="whitespace-nowrap">
          {#if schedule.nextDueDate}
            <span class="font-mono text-xs tabular-nums">{formatDate(schedule.nextDueDate)}</span>
            {#if status === 'overdue'}
              <span class="block text-xs text-destructive tabular-nums">
                {overdueLabel(schedule.nextDueDate)}
              </span>
            {/if}
          {:else}
            <EmptyValue />
          {/if}
          <!-- Narrow windows drop the Repeats column: its text moves here. -->
          <span class="block text-xs whitespace-normal text-muted-foreground @4xl:hidden">
            {frequencyLabel(schedule.frequency, schedule.intervalMult)}{schedule.autoPost
              ? ' · posts automatically'
              : ''}
          </span>
        </Table.Cell>
        <Table.Cell class="text-right font-medium whitespace-nowrap tabular-nums">
          {formatCurrency(fromUnits(schedule.previewAmount), currency)}
        </Table.Cell>
        <Table.Cell
          class="hidden text-xs whitespace-nowrap text-muted-foreground tabular-nums @4xl:table-cell"
        >
          {occurrenceLabel(schedule)}
        </Table.Cell>
        {#if writable}
          <!-- Post stays in sight when due; the rest waits in the row's menu. -->
          <Table.Cell class="py-1.5 text-right">
            <div class="flex items-center justify-end gap-1">
              {#if schedule.nextDueDate && schedule.active && isPostable(schedule.nextDueDate, today)}
                <Button
                  variant="outline"
                  size="xs"
                  class="bg-card"
                  onclick={() => onPost(schedule)}
                  disabled={busy}
                  aria-label={`Post ${schedule.name}`}
                  {@attach tooltip('Post this occurrence to the ledger')}
                >
                  <CalendarCheck aria-hidden="true" class="size-3.5" />
                  Post
                </Button>
              {/if}
              <OverflowMenu
                variant="ghost"
                label={`Actions for ${schedule.name}`}
                actions={rowActions(schedule, status)}
              />
            </div>
          </Table.Cell>
        {/if}
      </NavRow>
    {/each}
  </Table.Body>
</TableShell>
