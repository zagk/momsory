<script lang="ts">
  import { onMount } from "svelte";
  import { player } from "../../lib/player.svelte";
  import { api } from "../../lib/ipc/api";
  import { SPECTRUM_BANDS } from "../../lib/ipc/types";

  let {
    bars = 24,
    lowColor = "#ff6a00",
    highColor = "#ffe6b0",
    gap = 2,
  }: { bars?: number; lowColor?: string; highColor?: string; gap?: number } = $props();

  let canvas: HTMLCanvasElement | undefined = $state();
  const display: number[] = new Array(64).fill(0);

  onMount(() => {
    let raf = 0;
    let disposed = false;

    const draw = () => {
      if (disposed) return;
      raf = requestAnimationFrame(draw);

      const element = canvas;
      if (!element) return;
      const rect = element.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) return;

      const dpr = window.devicePixelRatio || 1;
      const width = Math.max(2, Math.floor(rect.width * dpr));
      const height = Math.max(2, Math.floor(rect.height * dpr));
      if (element.width !== width || element.height !== height) {
        element.width = width;
        element.height = height;
      }

      const ctx = element.getContext("2d");
      if (!ctx) return;
      ctx.clearRect(0, 0, width, height);

      const count = Math.min(64, Math.max(8, Math.round(bars)));
      const playing = player.state.status === "playing";
      const bands = player.spectrum;
      const gapPx = Math.max(0, gap) * dpr;
      const barWidth = (width - gapPx * (count - 1)) / count;
      if (barWidth <= 0) return;

      const maxHeight = height - 2 * dpr;
      const floorHeight = 2 * dpr;
      const gradient = ctx.createLinearGradient(0, height, 0, 0);
      gradient.addColorStop(0, lowColor);
      gradient.addColorStop(1, highColor);
      ctx.fillStyle = gradient;
      const radius = Math.min(barWidth / 2, 2 * dpr);

      for (let i = 0; i < count; i++) {
        const bandIndex = Math.min(
          SPECTRUM_BANDS - 1,
          Math.floor((i * SPECTRUM_BANDS) / count),
        );
        const target = playing ? (bands[bandIndex] ?? 0) : 0;
        const current = display[i];
        const factor = target > current ? 0.55 : playing ? 0.12 : 0.08;
        display[i] = current + (target - current) * factor;

        const value = Math.pow(Math.min(1, Math.max(0, display[i])), 0.85);
        const barHeight = Math.max(floorHeight, value * maxHeight);
        const x = i * (barWidth + gapPx);
        const y = height - barHeight;
        ctx.beginPath();
        ctx.roundRect(x, y, barWidth, barHeight, [radius, radius, 0, 0]);
        ctx.fill();
      }
    };

    void api.setSpectrumActive(true).catch(() => {});
    raf = requestAnimationFrame(draw);

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      void api.setSpectrumActive(false).catch(() => {});
    };
  });
</script>

<div class="skin-spectrum" aria-hidden="true">
  <canvas bind:this={canvas}></canvas>
</div>

<style>
  .skin-spectrum {
    width: 100%;
    height: 100%;
  }

  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
