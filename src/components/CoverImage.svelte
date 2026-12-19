<script lang="ts">
  import { getCachedCover, loadCover } from "../lib/covers";
  import { player } from "../lib/player.svelte";

  let {
    path = null,
    alt = "",
    dragRegion = false,
  }: { path?: string | null; alt?: string; dragRegion?: boolean } = $props();
  let url = $state<string | null>(null);

  $effect(() => {
    // Re-run after the cover-finder plugin rewrites an existing cover file.
    void player.coverRevision;
    const current = path;
    let cancelled = false;
    const cached = current ? getCachedCover(current) : null;
    url = cached ?? null;
    if (current && cached === undefined) {
      void loadCover(current).then((result) => {
        if (!cancelled) url = result;
      });
    }
    return () => {
      cancelled = true;
    };
  });
</script>

<div
  class="cover"
  class:has-image={url !== null}
  role={url ? undefined : "img"}
  aria-label={url ? undefined : alt}
  data-tauri-drag-region={dragRegion ? "true" : undefined}
>
  {#if url}
    <img
      src={url}
      {alt}
      draggable="false"
      data-tauri-drag-region={dragRegion ? "true" : undefined}
    />
  {:else}
    <div class="fallback" aria-hidden="true" data-tauri-drag-region={dragRegion ? "true" : undefined}>
      <svg
        width="32"
        height="32"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path d="M9 18V5l10-2v13" />
        <circle cx="6" cy="18" r="3" />
        <circle cx="16" cy="16" r="3" />
      </svg>
    </div>
  {/if}
</div>

<style>
  .cover {
    width: 100%;
    height: 100%;
    overflow: hidden;
    display: grid;
    place-items: center;
    background:
      radial-gradient(120% 90% at 18% 12%, rgba(255, 164, 43, 0.16), transparent 55%),
      linear-gradient(145deg, #223041, #16202b 55%, #1a1410);
    color: #6a7d92;
  }

  .cover img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .fallback {
    display: grid;
    place-items: center;
    opacity: 0.85;
  }
</style>
