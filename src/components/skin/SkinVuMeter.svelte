<script lang="ts">
  import { onMount } from "svelte";
  import { player } from "../../lib/player.svelte";
  import { api } from "../../lib/ipc/api";
  import { rectStyle, resolveColor } from "../../lib/skin/runtime";
  import type { SkinBundle, VuMeterElement } from "../../lib/skin/types";

  let { element, bundle }: { element: VuMeterElement; bundle: SkinBundle } = $props();

  let canvas: HTMLCanvasElement | undefined = $state();

  const segments = $derived(Math.min(32, Math.max(4, Math.round(element.segments ?? 12))));
  const channelCount = $derived(element.channels === "mono" ? 1 : 2);
  const horizontal = $derived(element.orientation !== "vertical");
  const lowColor = $derived(resolveColor(bundle, element.style?.lowColor, "#56d98b"));
  const midColor = $derived(resolveColor(bundle, element.style?.midColor, "#ffd166"));
  const highColor = $derived(resolveColor(bundle, element.style?.highColor, "#ff5c5c"));
  const offColor = $derived(
    resolveColor(bundle, element.style?.offColor, "rgba(255,255,255,0.10)"),
  );
  const peakColor = $derived(resolveColor(bundle, element.style?.peakColor, highColor));
  const gap = $derived(Math.max(0, element.style?.gap ?? 2));
  const peakHold = $derived(element.style?.peakHold ?? true);

  onMount(() => {
    let raf = 0;
    let disposed = false;
    let lastTime = performance.now();
    const shown = [0, 0];
    const peak = [0, 0];
    const peakUntil = [0, 0];
    const peakHoldMs = 650;

    const computeTargets = (): [number, number] => {
      if (player.state.status !== "playing") return [0, 0];
      const levels = player.levels;
      const sanitize = (value: number) => {
        if (!Number.isFinite(value)) return 0;
        return Math.min(1, Math.max(0, value));
      };
      if (channelCount === 1) {
        const mono = (sanitize(levels[0]) + sanitize(levels[1])) * 0.5;
        return [mono, mono];
      }
      return [sanitize(levels[0]), sanitize(levels[1])];
    };

    const draw = (now: number) => {
      if (disposed) return;
      raf = requestAnimationFrame(draw);
      const el = canvas;
      if (!el) return;
      const rect = el.getBoundingClientRect();
      if (rect.width < 2 || rect.height < 2) return;
      const dpr = window.devicePixelRatio || 1;
      const width = Math.max(2, Math.floor(rect.width * dpr));
      const height = Math.max(2, Math.floor(rect.height * dpr));
      if (el.width !== width || el.height !== height) {
        el.width = width;
        el.height = height;
      }
      const ctx = el.getContext("2d");
      if (!ctx) return;
      ctx.clearRect(0, 0, width, height);

      const dt = Math.min(0.1, Math.max(0.001, (now - lastTime) / 1000));
      lastTime = now;
      const targets = computeTargets();
      const playing = player.state.status === "playing";
      for (let ch = 0; ch < channelCount; ch++) {
        const target = targets[ch];
        const current = shown[ch];
        // Fast attack, slower VU-style release.
        if (target > current) shown[ch] = current + (target - current) * Math.min(1, dt * 28);
        else shown[ch] = current + (target - current) * Math.min(1, dt * (playing ? 7 : 12));
        if (shown[ch] < 0.002) shown[ch] = 0;
        if (peakHold && playing) {
          if (shown[ch] >= peak[ch]) {
            peak[ch] = shown[ch];
            peakUntil[ch] = now + peakHoldMs;
          } else if (now > peakUntil[ch]) {
            peak[ch] = Math.max(shown[ch], peak[ch] - dt * 0.55);
          }
        } else {
          peak[ch] = shown[ch];
          peakUntil[ch] = now;
        }
      }

      const gapPx = gap * dpr;
      const lowCut = Math.ceil(segments * 0.6);
      const highCut = Math.ceil(segments * 0.85);
      const colorFor = (index: number) => (index < lowCut ? lowColor : index < highCut ? midColor : highColor);
      const roundRadius = (a: number, b: number) => Math.min(a, b) * 0.24;

      ctx.save();
      if (horizontal) {
        const rowH = (height - gapPx * (channelCount - 1)) / channelCount;
        const segW = (width - gapPx * (segments - 1)) / segments;
        if (rowH <= 0 || segW <= 0) {
          ctx.restore();
          return;
        }
        const radius = Math.min(roundRadius(segW, rowH), 2.5 * dpr);
        for (let ch = 0; ch < channelCount; ch++) {
          const lit = Math.min(segments, Math.round(shown[ch] * segments));
          const peakIndex = Math.min(
            segments - 1,
            Math.max(0, Math.ceil(peak[ch] * segments) - 1),
          );
          const y = ch * (rowH + gapPx);
          for (let i = 0; i < segments; i++) {
            const x = i * (segW + gapPx);
            ctx.beginPath();
            ctx.roundRect(x, y, segW, rowH, radius);
            if (i < lit) ctx.fillStyle = colorFor(i);
            else if (peakHold && playing && peak[ch] > 0.01 && i === peakIndex) ctx.fillStyle = peakColor;
            else ctx.fillStyle = offColor;
            ctx.fill();
          }
        }
      } else {
        const colW = (width - gapPx * (channelCount - 1)) / channelCount;
        const segH = (height - gapPx * (segments - 1)) / segments;
        if (colW <= 0 || segH <= 0) {
          ctx.restore();
          return;
        }
        const radius = Math.min(roundRadius(colW, segH), 2.5 * dpr);
        for (let ch = 0; ch < channelCount; ch++) {
          const lit = Math.min(segments, Math.round(shown[ch] * segments));
          const peakIndex = Math.min(
            segments - 1,
            Math.max(0, Math.ceil(peak[ch] * segments) - 1),
          );
          const x = ch * (colW + gapPx);
          for (let i = 0; i < segments; i++) {
            const y = (segments - 1 - i) * (segH + gapPx);
            ctx.beginPath();
            ctx.roundRect(x, y, colW, segH, radius);
            if (i < lit) ctx.fillStyle = colorFor(i);
            else if (peakHold && playing && peak[ch] > 0.01 && i === peakIndex) ctx.fillStyle = peakColor;
            else ctx.fillStyle = offColor;
            ctx.fill();
          }
        }
      }
      ctx.restore();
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

<div class="sk-vumeter" style={rectStyle(element.rect)} aria-hidden="true">
  <canvas bind:this={canvas}></canvas>
</div>

<style>
  .sk-vumeter {
    position: absolute;
  }

  .sk-vumeter canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
