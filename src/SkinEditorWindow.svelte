<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { emitTo } from "@tauri-apps/api/event";
  import { player } from "./lib/player.svelte";
  import SkinEditor from "./components/skin/SkinEditor.svelte";
  import SliderTooltip from "./components/SliderTooltip.svelte";

  let ready = $state(false);
  let error = $state<string | null>(null);
  let closing = false;
  let saved = false;

  onMount(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void (async () => {
      try {
        await player.init();
        if (disposed) return;
        ready = true;
        unlisten = await getCurrentWindow().onCloseRequested(async (event) => {
          if (closing) return;
          event.preventDefault();
          closing = true;
          if (!saved) {
            try {
              await emitTo("main", "skin-editor:palette", null);
            } catch {
              // Main window might already be gone.
            }
          }
          // Drop this listener before destroying the window; close() can be
          // re-entrantly ignored from inside a close-requested handler.
          unlisten?.();
          await getCurrentWindow().destroy().catch(() => {});
        });
      } catch (err) {
        error = err instanceof Error ? err.message : String(err);
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
  });
</script>

{#if ready}
  <SkinEditor standalone onsaved={() => (saved = true)} />
  <SliderTooltip />
{:else if error}
  <div class="editor-boot-error" role="alert">스킨 메이커를 열지 못했습니다: {error}</div>
{:else}
  <div class="editor-boot">스킨 메이커 여는 중…</div>
{/if}

<style>
  :global(html.skin-editor-window),
  :global(html.skin-editor-window body) {
    background: #070a0e;
    overflow: hidden;
  }

  .editor-boot,
  .editor-boot-error {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: #070a0e;
    color: #c6d2e0;
    font-size: 13px;
  }

  .editor-boot-error {
    color: #ffb3b3;
    padding: 24px;
    text-align: center;
  }
</style>
