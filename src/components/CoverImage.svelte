<script lang="ts">
  import {
    getCachedCover,
    loadCover,
    releaseCover,
    retainCover,
  } from "../lib/covers";
  import { player } from "../lib/player.svelte";

  let {
    path = null,
    alt = "",
    dragRegion = false,
    placeholder = "note",
    spin = false,
    frameRadius = undefined,
  }: {
    path?: string | null;
    alt?: string;
    dragRegion?: boolean;
    placeholder?: "note" | "vinyl";
    spin?: boolean;
    /** When set, a loaded cover image gets its own rounded frame (vinyl-placeholder skins). */
    frameRadius?: number;
  } = $props();
  let url = $state<string | null>(null);
  let host: HTMLDivElement | undefined = $state();
  let visible = $state(false);

  // Only load/keep artwork while the cover is near the viewport so long
  // library grids do not keep every album bitmap decoded at once.
  $effect(() => {
    if (!host) return;
    if (typeof IntersectionObserver === "undefined") {
      visible = true;
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries[entries.length - 1];
        if (entry) visible = entry.isIntersecting;
      },
      { rootMargin: "250px" },
    );
    observer.observe(host);
    return () => observer.disconnect();
  });

  $effect(() => {
    // Re-run after the cover-finder plugin rewrites an existing cover file.
    void player.coverRevision;
    const current = visible ? path : null;
    let cancelled = false;
    if (current) retainCover(current);
    const cached = current ? getCachedCover(current) : null;
    url = cached ?? null;
    if (current && cached === undefined) {
      void loadCover(current).then((result) => {
        if (!cancelled) url = result;
      });
    }
    return () => {
      cancelled = true;
      if (current) releaseCover(current);
    };
  });

  const vinyl = $derived(url === null && placeholder === "vinyl");
</script>

<div
  bind:this={host}
  class="cover"
  class:has-image={url !== null}
  class:vinyl
  class:framed={frameRadius !== undefined}
  style={url !== null && frameRadius !== undefined ? `border-radius:${frameRadius}px;` : undefined}
  role={url ? undefined : "img"}
  aria-label={url ? undefined : alt}
  data-tauri-drag-region={dragRegion ? "true" : undefined}
>
  {#if url}
    <img
      src={url}
      {alt}
      draggable="false"
      decoding="async"
      data-tauri-drag-region={dragRegion ? "true" : undefined}
    />
  {:else if vinyl}
    <div class="vinyl" class:spinning={spin} aria-hidden="true" data-tauri-drag-region={dragRegion ? "true" : undefined}>
      <div class="vinyl-label" data-tauri-drag-region={dragRegion ? "true" : undefined}>M</div>
    </div>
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

  .cover.vinyl {
    overflow: visible;
    border-radius: 50%;
    background: transparent;
  }

  /* A real cover in a vinyl-placeholder skin keeps the framed rounded card look. */
  .cover.framed {
    overflow: hidden;
    border: 1px solid #2e3a48;
    background: #0c1116;
    box-shadow: 0 8px 20px rgba(0, 0, 0, 0.35);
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

  /* Matches the Modern Now Playing vinyl placeholder. */
  .vinyl {
    width: 100%;
    height: 100%;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: repeating-radial-gradient(circle at 50% 50%, #171d24 0 2px, #0d1115 2px 5px);
    border: 1px solid #2a3440;
    box-shadow:
      inset 0 0 0 6px rgba(0, 0, 0, 0.3),
      0 10px 28px rgba(0, 0, 0, 0.45);
    animation: cover-spin 9s linear infinite;
    animation-play-state: paused;
  }

  .vinyl.spinning {
    animation-play-state: running;
  }

  .vinyl-label {
    width: 36%;
    height: 36%;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-family: var(--mono, "Cascadia Mono", Consolas, monospace);
    font-weight: 800;
    font-size: 15px;
    box-shadow: 0 0 0 3px #0d1116;
  }

  @keyframes cover-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .vinyl {
      animation: none;
    }
  }
</style>
