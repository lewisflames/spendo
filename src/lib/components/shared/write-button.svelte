<script lang="ts">
  import { Button, type ButtonProps } from '$lib/components/ui/button';
  import { tooltip } from '$lib/attachments/tooltip';
  import { readOnlyReason } from '$lib/features/book/read-only';
  import { cn } from '$lib/utils';

  // A button that only leads to a write: in a read-only book it stays on
  // screen but does nothing, with a tooltip saying why. `aria-disabled`
  // rather than `disabled`, so it still takes hover and focus for the hint.
  let { class: className, children, ...rest }: ButtonProps = $props();

  let reason = $derived(readOnlyReason());
</script>

{#if reason}
  <Button
    {...rest}
    href={undefined}
    aria-disabled="true"
    class={cn('cursor-not-allowed opacity-50 active:not-aria-[haspopup]:translate-y-0', className)}
    onclick={(e: MouseEvent) => e.preventDefault()}
    {@attach tooltip(reason)}
  >
    {@render children?.()}
  </Button>
{:else}
  <Button {...rest} class={className}>
    {@render children?.()}
  </Button>
{/if}
