<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../lib/ipc/api";
  import { SPECTRUM_BANDS } from "../lib/ipc/types";
  import { player } from "../lib/player.svelte";

  let { source, onfail }: { source: string; onfail: () => void } = $props();
  let canvas: HTMLCanvasElement | undefined = $state();

  // Appended after the plugin source; runs inside the same Worker script.
  const BOOTSTRAP = `
self.onmessage = function (event) {
  var message = event.data;
  if (!message || message.type !== "frame") return;
  try {
    var commands = typeof onFrame === "function" ? onFrame(message.data) : [];
    if (!Array.isArray(commands)) commands = [];
    self.postMessage({ type: "frame", commands: commands });
  } catch (error) {
    self.postMessage({ type: "error", message: String((error && error.message) || error) });
  }
};
`;

  function num(value: unknown, fallback = 0): number {
    return typeof value === "number" && Number.isFinite(value) ? value : fallback;
  }

  function color(value: unknown, fallback = "#ffffff"): string {
    return typeof value === "string" ? value : fallback;
  }

  function executeCommands(ctx: CanvasRenderingContext2D, commands: unknown) {
    if (!Array.isArray(commands)) return;
    const limit = Math.min(commands.length, 512);
    for (let index = 0; index < limit; index++) {
      const command = commands[index];
      if (!Array.isArray(command) || command.length === 0) continue;
      const op = command[0];

      if (op === "rect" || op === "vgradient") {
        const x = num(command[1]);
        const y = num(command[2]);
        const width = num(command[3]);
        const height = num(command[4]);
        if (width <= 0 || height <= 0) continue;
        const radiusRaw = num(command[op === "rect" ? 6 : 7], 0);
        const radius = Math.max(0, Math.min(radiusRaw, Math.min(width, height) / 2));
        ctx.beginPath();
        if (radius > 0) ctx.roundRect(x, y, width, height, radius);
        else ctx.rect(x, y, width, height);
        if (op === "rect") {
          ctx.fillStyle = color(command[5]);
        } else {
          const gradient = ctx.createLinearGradient(0, y, 0, y + height);
          gradient.addColorStop(0, color(command[5]));
          gradient.addColorStop(1, color(command[6], "#000000"));
          ctx.fillStyle = gradient;
        }
        ctx.fill();
      } else if (op === "circle") {
        ctx.beginPath();
        ctx.arc(num(command[1]), num(command[2]), Math.max(0, num(command[3])), 0, Math.PI * 2);
        ctx.fillStyle = color(command[4]);
        ctx.fill();
      } else if (op === "ring") {
        ctx.beginPath();
        ctx.arc(num(command[1]), num(command[2]), Math.max(0, num(command[3])), 0, Math.PI * 2);
        ctx.strokeStyle = color(command[4]);
        ctx.lineWidth = Math.max(0.1, num(command[5], 1));
        ctx.stroke();
      } else if (op === "line") {
        ctx.beginPath();
        ctx.moveTo(num(command[1]), num(command[2]));
        ctx.lineTo(num(command[3]), num(command[4]));
        ctx.strokeStyle = color(command[5]);
        ctx.lineWidth = Math.max(0.1, num(command[6], 1));
        ctx.stroke();
      } else if (op === "polyline") {
        const points = command[1];
        if (!Array.isArray(points) || points.length < 4) continue;
        ctx.beginPath();
        for (let point = 0; point + 1 < points.length && point < 128; point += 2) {
          const x = num(points[point]);
          const y = num(points[point + 1]);
          if (point === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        }
        ctx.strokeStyle = color(command[2]);
        ctx.lineWidth = Math.max(0.1, num(command[3], 1));
        ctx.stroke();
      } else if (op === "text") {
        ctx.font = color(command[4], "12px sans-serif");
        ctx.fillStyle = color(command[5]);
        const align = command[6];
        ctx.textAlign = align === "center" || align === "right" ? align : "left";
        // eslint-disable-next-line no-control-regex
        const text = typeof command[1] === "string" ? command[1].replace(/[\u0000-\u001f]/g, " ").slice(0, 200) : "";
        ctx.fillText(text, num(command[2]), num(command[3]));
      }
    }
  }

  onMount(() => {
    let worker: Worker | null = null;
    let raf = 0;
    let disposed = false;
    let failed = false;
    let inFlight = false;
    let frameSentAt = 0;
    let lastSent = 0;
    let objectUrl = "";

    const fail = (reason: string) => {
      if (failed) return;
      failed = true;
      console.error("[visualizer]", reason);
      onfail();
    };

    try {
      const blob = new Blob([source, "\n;\n", BOOTSTRAP], { type: "text/javascript" });
      objectUrl = URL.createObjectURL(blob);
      worker = new Worker(objectUrl);
    } catch (error) {
      fail(error instanceof Error ? error.message : String(error));
      return;
    }

    worker.onerror = (event) => {
      fail(event.message || "visualizer worker error");
    };

    worker.onmessage = (event: MessageEvent) => {
      const message = event.data;
      if (!message || typeof message !== "object") return;
      if (message.type === "error") {
        console.error("[visualizer]", message.message);
        return;
      }
      if (message.type !== "frame") return;
      inFlight = false;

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
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, rect.width, rect.height);
      executeCommands(ctx, message.commands);
    };

    const tick = () => {
      if (disposed || failed) return;
      raf = requestAnimationFrame(tick);
      const element = canvas;
      if (!element || !worker) return;
      const now = performance.now();
      if (inFlight) {
        if (now - frameSentAt > 800) {
          fail("visualizer worker timeout");
        }
        return;
      }
      if (now - lastSent < 30) return;

      const rect = element.getBoundingClientRect();
      const bars = player.spectrum;
      const data = {
        bars: Array.from({ length: SPECTRUM_BANDS }, (_, index) => bars[index] ?? 0),
        width: rect.width || 200,
        height: rect.height || 78,
        dpr: window.devicePixelRatio || 1,
        playing: player.state.status === "playing",
        time: now / 1000,
      };
      inFlight = true;
      frameSentAt = now;
      lastSent = now;
      worker.postMessage({ type: "frame", data });
    };

    void api.setSpectrumActive(true).catch(() => {});
    raf = requestAnimationFrame(tick);

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      worker?.terminate();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
      void api.setSpectrumActive(false).catch(() => {});
    };
  });
</script>

<div class="viz-canvas">
  <canvas bind:this={canvas} aria-hidden="true"></canvas>
</div>

<style>
  .viz-canvas {
    width: 100%;
    height: 100%;
  }

  canvas {
    width: 100%;
    height: 100%;
    display: block;
  }
</style>
