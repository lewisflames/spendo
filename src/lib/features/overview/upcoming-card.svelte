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
  <Card.Root>
    <IconCardHeader title="Upcoming">
      {#snippet icon()}
        <CalendarClock aria-hidden="true" class="size-4 text-muted-foreground" />
      {/snippet}
      {#snippet action()}
        <Button
          variant="ghost"
          size="sm"
          class="text-muted-foreground hover:text-foreground"
          href={resolve('/scheduled')}
        >
          All schedules
          <ArrowRight aria-hidden="true" class="size-3.5" />
        </Button>
      {/snippet}
    </IconCardHeader>
    <Card.Content class="text-sm">
      {#if !upcoming}
        <div class="flex flex-col gap-3" aria-hidden="true">
          {#each [0, 1, 2] as row (row)}
            <Skeleton class="h-4 w-full" />
          {/each}
        </div>
      {:else if upcoming.items.length === 0}
        <p class="text-muted-foreground">
          Nothing scheduled. Set up rent, subscriptions or paydays on Scheduled.
        </p>
      {:else}
        <ul class="flex flex-col divide-y divide-border/60">
          {#each upcoming.items as schedule (schedule.guid)}
            {@const status = scheduleStatus(schedule, today)}
            <li class="flex items-center justify-between gap-3 py-2 first:pt-0 last:pb-0">
              <div class="flex min-w-0 flex-col">
                {#if writable}
                  <a
                    href={resolve('/scheduled/[guid]/edit', { guid: schedule.guid })}
                    class="truncate font-medium underline-offset-2 hover:underline focus-visible:underline"
                    >{schedule.name}</a
                  >
                {:else}
                  <span class="truncate font-medium">{schedule.name}</span>
                {/if}
                <span
                  class={cn(
                    'text-xs',
                    status === 'upcoming' ? 'text-muted-foreground' : 'text-warning-text'
                  )}>{dueLabel(schedule)}</span
                >
              </div>
              <div class="flex shrink-0 items-center gap-2">
                <Amount units={schedule.previewAmount} />
                {#if writable && isPostable(schedule.nextDueDate, today)}
                  <Button
                    variant="outline"
                    size="sm"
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
          <p class="mt-3 text-xs text-muted-foreground">
            And {plural(upcoming.more, 'more schedule')}
          </p>
        {/if}
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
