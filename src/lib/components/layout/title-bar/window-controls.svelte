<script lang="ts">
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { isTauri } from '@tauri-apps/api/core';
  import { isMacPlatform } from '$lib/utils/platform';
  import Minus from '@lucide/svelte/icons/minus';
  import Square from '@lucide/svelte/icons/square';
  import Copy from '@lucide/svelte/icons/copy';
  import X from '@lucide/svelte/icons/x';

  // Synchronous runtime check (prerender-safe). getCurrentWindow() never
  // throws, so try/catch can’t tell plain-browser dev apart from Tauri —
  // without this gate every IPC below fails in the browser with console spam.
  const inTauri = isTauri();
  const isMac = isMacPlatform();

  let maximized = $state(false);

  $effect(() => {
    if (!inTauri || isMac) return;

    const win = getCurrentWindow();
    let unlisten: (() => void) | undefined;
    let disposed = false;

    win
      .isMaximized()
      .then((m) => {
        maximized = m;
      })
      .catch(() => {});
    win
      .onResized(() => {
        win
          .isMaximized()
          .then((m) => {
            maximized = m;
          })
          .catch(() => {});
      })
      .then((fn) => {
        // The effect may already have been torn down before the promise
        // resolved; clean up immediately instead of leaking the listener.
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  function minimize() {
    void getCurrentWindow().minimize();
  }

  function toggleMaximize() {
    void getCurrentWindow().toggleMaximize();
  }

  function closeWindow() {
    void getCurrentWindow().close();
  }
</script>

{#if inTauri && !isMac}
  <div class="flex h-full items-stretch text-muted-foreground">
    <button
      onclick={minimize}
      class="group flex h-full w-9 items-center justify-center"
      aria-label="Minimize"
      type="button"
    >
      <span
        class="flex size-6 items-center justify-center rounded-full transition-colors group-hover:bg-accent group-hover:text-foreground group-active:bg-muted"
      >
        <Minus class="size-3.5" />
      </span>
    </button>
    <button
      onclick={toggleMaximize}
      class="group flex h-full w-9 items-center justify-center"
      aria-label={maximized ? 'Restore' : 'Maximize'}
      type="button"
    >
      <span
        class="flex size-6 items-center justify-center rounded-full transition-colors group-hover:bg-accent group-hover:text-foreground group-active:bg-muted"
      >
        {#if maximized}
          <Copy class="size-3" />
        {:else}
          <Square class="size-3" />
        {/if}
      </span>
    </button>
    <button
      onclick={closeWindow}
      class="group flex h-full w-9 items-center justify-center"
      aria-label="Close"
      type="button"
    >
      <span
        class="flex size-6 items-center justify-center rounded-full transition-colors group-hover:bg-destructive group-hover:text-white group-active:bg-destructive/90"
      >
        <X class="size-3.5" />
      </span>
    </button>
  </div>
{/if}
