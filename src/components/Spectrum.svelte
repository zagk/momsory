<script lang="ts">
  import { onMount } from "svelte";
  import { player } from "../lib/player.svelte";
  import { api } from "../lib/ipc/api";
  import { SPECTRUM_BANDS } from "../lib/ipc/types";

  let canvas: HTMLCanvasElement | undefined = $state();
  const display: number[] = new Array(SPECTRUM_BANDS).fill(0);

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

      const playing = player.state.status === "playing";
      const bands = player.spectrum;
      const count = SPECTRUM_BANDS;
      const gap = 3 * dpr;
      const barWidth = (width - gap * (count - 1)) / count;
      const floorHeight = 2 * dpr;
      const maxHeight = height - 2 * dpr;

      // One full-height gradient: short bars stay orange, tall bars reach gold.
      const gradient = ctx.createLinearGradient(0, height, 0, 0);
      gradient.addColorStop(0, "#ff5e00");
      gradient.addColorStop(0.5, "#ffa42b");
      gradient.addColorStop(1, "#ffe6b0");
      ctx.fillStyle = gradient;

      const radius = Math.min(barWidth / 2, 2.5 * dpr);
      for (let i = 0; i < count; i++) {
        const target = playing ? (bands[i] ?? 0) : 0;
        const current = display[i];
        // Fast attack, slower release; decays to the floor when paused/stopped.
        const factor = target > current ? 0.55 : playing ? 0.1 : 0.08;
        display[i] = current + (target - current) * factor;

        const value = Math.pow(Math.min(1, Math.max(0, display[i])), 0.85);
        const barHeight = Math.max(floorHeight, value * maxHeight);
        const x = i * (barWidth + gap);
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

<div class="spectrum" aria-hidden="true">
  <canvas bind:this={canvas}></canvas>
</div>

<style>
  .spectrum {
    width: 200px;
    height: 78px;
  }

  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
