<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import CalendarClock from '@lucide/svelte/icons/calendar-clock';
  import * as Card from '$lib/components/ui/card';
  import { Button } from '$lib/components/ui/button';
  import { Skeleton } from '$lib/components/ui/skeleton';
  import { toast } from '$lib/components/ui/sonner';
  import Amount from '$lib/components/shared/amount.svelte';
  import ErrorCard from '$lib/components/shared/error-card.svelte';
  import IconCardHeader from '$lib/components/shared/icon-card-header.svelte';
  import {
    isPostable,
    scheduleStatus,
    upcomingSchedules
  } from '$lib/features/schedules/schedule-utils';
  import { bookWritable } from '$lib/features/book/read-only';
  import { useAsyncData } from '$lib/hooks/use-async-data.svelte';
  import { dbSession } from '$lib/stores/db.svelte';
  import { fetchSchedules, postScheduleOccurrence, type Schedule } from '$lib/tauri';
  import { cn } from '$lib/utils';
  import { tooltip } from '$lib/attachments/tooltip';
  import { errMsg } from '$lib/utils/error';
  import { formatDate, plural } from '$lib/utils/format.svelte';

  /** Rows shown at most, unless more than that are already due. */
  const ROWS = 5;

  let { today }: { today: string } = $props();

  const res = useAsyncData({
    enabled: () => !!dbSession.value,
    cacheKey: () => 'schedules',
    fetch: fetchSchedules,
    label: 'We couldn’t load your schedules'
  });

  // Posting and editing are writes: a read-only book lists the schedules
  // without them, like the Scheduled page.
  let writable = $derived(bookWritable());
  let upcoming = $derived(res.data ? upcomingSchedules(res.data, today, ROWS) : null);
  let busyGuid = $state<string | null>(null);

  function dueLabel(schedule: Schedule & { nextDueDate: string }): string {
    const status = scheduleStatus(schedule, today);
    if (status === 'due') return 'Due today';
    const date = formatDate(schedule.nextDueDate);
    return status === 'overdue' ? `Overdue since ${date}` : date;
  }

  // The write refreshes every card on the page (`book-mutations.ts`).
  async function post(schedule: Schedule) {
    if (busyGuid) return;
    busyGuid = schedule.guid;
    try {
      await postScheduleOccurrence(schedule.guid);
      toast.success(`Posted “${schedule.name}”`);
    } catch (e: unknown) {
      toast.error(errMsg(e, 'We couldn’t post that occurrence'));
    } finally {
      busyGuid = null;
    }
  }
</script>

{#if res.error && !res.data}
  <ErrorCard message={res.error} onRetry={() => res.reload()} />
{:else}
  <Card.Root class="flex h-full flex-col gap-0 py-0">
    <IconCardHeader title="Upcoming" class="py-3">
      {#snippet icon()}
        <CalendarClock aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <a
          href={resolve('/scheduled')}
          class="inline-flex items-center gap-1 text-xs font-medium text-primary-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        >
          All schedules
          <ArrowRight aria-hidden="true" class="size-3" />
        </a>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="flex-1 p-0 text-sm">
      {#if !upcoming}
        <div class="min-h-40 divide-y divide-border-subtle" aria-hidden="true">
          {#each [0, 1, 2] as row (row)}
            <div class="flex items-center justify-between gap-3 px-4 py-2.5">
              <div class="flex flex-col gap-1">
                <Skeleton class="h-4 w-28" />
                <Skeleton class="h-3.5 w-36" />
              </div>
              <Skeleton class="h-4 w-20" />
            </div>
          {/each}
        </div>
      {:else if upcoming.items.length === 0}
        <p class="p-4 text-muted-foreground">
          Nothing scheduled. Set up rent, subscriptions or paydays on Scheduled.
        </p>
      {:else}
        <ul class="divide-y divide-border-subtle">
          {#each upcoming.items as schedule (schedule.guid)}
            {@const status = scheduleStatus(schedule, today)}
            <li
              class="flex items-center justify-between gap-3 px-4 py-2.5 transition-colors hover:bg-muted/40"
            >
              <div class="flex min-w-0 flex-col">
                {#if writable}
                  <a
                    href={resolve('/scheduled/[guid]/edit', { guid: schedule.guid })}
                    class="truncate text-[13px] font-medium underline-offset-2 hover:underline focus-visible:underline"
                    >{schedule.name}</a
                  >
                {:else}
                  <span class="truncate text-[13px] font-medium">{schedule.name}</span>
                {/if}
                <span
                  class={cn(
                    'text-xs',
                    status === 'upcoming' ? 'text-muted-foreground' : 'text-warning-text'
                  )}>{dueLabel(schedule)}</span
                >
              </div>
              <div class="flex shrink-0 items-center gap-2.5">
                <Amount units={schedule.previewAmount} />
                {#if writable && isPostable(schedule.nextDueDate, today)}
                  <Button
                    variant="outline"
                    size="xs"
                    class="bg-card"
                    disabled={busyGuid !== null}
                    aria-label={`Post ${schedule.name}`}
                    onclick={() => post(schedule)}
                    {@attach tooltip('Post this occurrence to the ledger')}
                  >
                    Post
                  </Button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
        {#if upcoming.more > 0}
          <p class="border-t border-border-subtle px-4 py-2 text-xs text-muted-foreground">
            And {plural(upcoming.more, 'more schedule')}
          </p>
        {/if}
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
