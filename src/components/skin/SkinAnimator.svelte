<script lang="ts">
  import { evalBooleanBinding, rectStyle, resolveAsset } from "../../lib/skin/runtime";
  import type { AnimatorElement, SkinBundle } from "../../lib/skin/types";

  let { element, bundle }: { element: AnimatorElement; bundle: SkinBundle } = $props();

  const frameCount = $derived(Math.min(64, Math.max(2, Math.round(element.frames))));
  const fps = $derived(
    Math.min(60, Math.max(1, element.fps && Number.isFinite(element.fps) ? element.fps : 12)),
  );
  const shouldLoop = $derived(element.loop ?? true);
  const running = $derived(element.playWhen ? evalBooleanBinding(element.playWhen) : true);
  const src = $derived(resolveAsset(bundle, element.resource));

  let frame = $state(0);

  $effect(() => {
    const active = running;
    const count = frameCount;
    const rate = fps;
    const loop = shouldLoop;
    if (!active) {
      frame = 0;
      return;
    }
    let raf = 0;
    const start = performance.now();
    const tick = (now: number) => {
      const elapsed = (now - start) / 1000;
      const raw = Math.floor(elapsed * rate);
      if (loop) {
        frame = raw % count;
      } else {
        frame = Math.min(count - 1, raw);
        if (frame >= count - 1) return; // stop on the last frame
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });
</script>

{#if src}
  <div class="sk-animator" style={rectStyle(element.rect)}>
    <img
      src={src}
      alt=""
      draggable="false"
      style={`width:${frameCount * 100}%;transform:translateX(-${(frame * 100) / frameCount}%);`}
    />
  </div>
{/if}

<style>
  .sk-animator {
    position: absolute;
    overflow: hidden;
  }

  .sk-animator img {
    height: 100%;
    max-width: none;
    display: block;
    pointer-events: none;
    -webkit-user-drag: none;
  }
</style>
