<script lang="ts">
  import { player } from "../../lib/player.svelte";
  import {
    evalNumberBinding,
    rectStyle,
    resolveAsset,
    resolveColor,
    runAction,
  } from "../../lib/skin/runtime";
  import type { SkinBundle, SliderElement } from "../../lib/skin/types";
  import {
    formatControlTooltip,
    showElementTooltip,
    showPointerTooltip,
    sliderTooltip,
  } from "../../lib/slider-tooltip.svelte";

  let { element, bundle }: { element: SliderElement; bundle: SkinBundle } = $props();

  let knobEl: HTMLDivElement | undefined = $state();
  let dragging = $state(false);
  let dragValue = $state(0);
  let dragStartY = 0;
  let dragStartValue = 0;
  let wheelAccum = 0;

  const currentValue = $derived(evalNumberBinding(element.bind));
  const maxValue = $derived(element.maxBind ? evalNumberBinding(element.maxBind) : 1);
  const isSeek = $derived(element.action === "player.seek");
  const inactive = $derived(isSeek && maxValue <= 0);
  const ratio = $derived.by(() => {
    if (maxValue <= 0) return 0;
    const source = dragging && isSeek ? dragValue : currentValue;
    return Math.min(1, Math.max(0, source / maxValue));
  });

  const trackColor = $derived(resolveColor(bundle, element.style?.trackColor, "#2a3644"));
  const fillColor = $derived(resolveColor(bundle, element.style?.fillColor, "#ffa42b"));
  const thumbColor = $derived(resolveColor(bundle, element.style?.thumbColor, "#e9eef5"));
  const trackSrc = $derived(resolveAsset(bundle, element.style?.trackResource));
  const capSrc = $derived(resolveAsset(bundle, element.style?.capResource));

  const ring = $derived.by(() => {
    const size = Math.max(2, Math.min(element.rect[2], element.rect[3]));
    const px = element.style?.trackHeight ?? Math.max(4, size * 0.12);
    return Math.min(18, Math.max(3, (px / size) * 100));
  });
  const arcRadius = $derived(44 - ring / 2);
  const capRadius = $derived(Math.max(4, arcRadius - ring * 1.05));

  function arcPath(radius: number, sweep: number): string {
    const start = (135 * Math.PI) / 180;
    const end = ((135 + 270 * sweep) * Math.PI) / 180;
    const x1 = 50 + radius * Math.cos(start);
    const y1 = 50 + radius * Math.sin(start);
    const x2 = 50 + radius * Math.cos(end);
    const y2 = 50 + radius * Math.sin(end);
    const large = sweep * 270 > 180 ? 1 : 0;
    return `M ${x1.toFixed(2)} ${y1.toFixed(2)} A ${radius.toFixed(2)} ${radius.toFixed(2)} 0 ${large} 1 ${x2.toFixed(2)} ${y2.toFixed(2)}`;
  }

  const trackPath = $derived(arcPath(arcRadius, 1));
  const fillPath = $derived(ratio > 0.001 ? arcPath(arcRadius, ratio) : "");
  const indicator = $derived.by(() => {
    const rad = ((135 + 270 * ratio) * Math.PI) / 180;
    return {
      x1: 50 + Math.cos(rad) * capRadius * 0.25,
      y1: 50 + Math.sin(rad) * capRadius * 0.25,
      x2: 50 + Math.cos(rad) * capRadius * 0.72,
      y2: 50 + Math.sin(rad) * capRadius * 0.72,
    };
  });

  function setValueFromDrag(clientY: number) {
    const range = isSeek ? maxValue : 1;
    const next = Math.min(
      maxValue,
      Math.max(0, dragStartValue - ((clientY - dragStartY) / 140) * range),
    );
    dragValue = next;
    if (!isSeek) runAction(element.action, next);
  }

  function showValueTooltip(value: number, pointer?: { clientX: number; clientY: number }) {
    const text = formatControlTooltip(isSeek, value, maxValue);
    if (pointer) showPointerTooltip(text, pointer.clientX, pointer.clientY);
    else showElementTooltip(knobEl, text);
  }

  function onPointerDown(event: PointerEvent) {
    if (event.button !== 0 || inactive) return;
    event.preventDefault();
    knobEl?.focus();
    try {
      knobEl?.setPointerCapture(event.pointerId);
    } catch {
      // Pointer capture is best-effort.
    }
    dragging = true;
    dragStartY = event.clientY;
    dragStartValue = currentValue;
    dragValue = currentValue;
    showValueTooltip(currentValue, event);
  }

  function onPointerMove(event: PointerEvent) {
    if (!dragging) return;
    setValueFromDrag(event.clientY);
    showValueTooltip(dragValue, event);
  }

  function finishDrag(event?: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    sliderTooltip.hide(220);
    try {
      if (event) knobEl?.releasePointerCapture(event.pointerId);
    } catch {
      // Ignore release errors.
    }
    if (isSeek && Number.isFinite(dragValue)) runAction(element.action, dragValue);
  }

  function onWheel(event: WheelEvent) {
    if (inactive) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 40 : event.deltaMode === 2 ? 800 : 1;
    wheelAccum += event.deltaY * unit;
    const steps = Math.trunc(wheelAccum / 100);
    if (steps === 0) return;
    wheelAccum -= steps * 100;
    const range = isSeek ? maxValue : 1;
    const step = isSeek ? range * 0.02 : 0.01;
    const next = Math.min(maxValue, Math.max(0, currentValue - steps * step));
    if (isSeek) {
      dragValue = next;
      runAction(element.action, next);
    } else {
      runAction(element.action, next);
    }
    showValueTooltip(next);
    sliderTooltip.hide(900);
  }

  function onKeydown(event: KeyboardEvent) {
    if (inactive) return;
    const step = isSeek ? maxValue * 0.02 : 0.05;
    let delta = 0;
    if (event.key === "ArrowRight" || event.key === "ArrowUp") delta = step;
    else if (event.key === "ArrowLeft" || event.key === "ArrowDown") delta = -step;
    else return;
    event.preventDefault();
    const next = Math.min(maxValue, Math.max(0, currentValue + delta));
    runAction(element.action, next);
    showValueTooltip(next);
    sliderTooltip.hide(850);
  }
</script>

<div
  class="sk-knob"
  class:inactive
  bind:this={knobEl}
  data-tauri-drag-region="false"
  style={rectStyle(element.rect)}
  role="slider"
  tabindex="0"
  aria-label={element.id}
  aria-valuemin={0}
  aria-valuemax={Math.max(0, maxValue)}
  aria-valuenow={Math.round(currentValue)}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={finishDrag}
  onpointercancel={finishDrag}
  onblur={() => sliderTooltip.hide(0)}
  onwheel={onWheel}
  onkeydown={onKeydown}
>
  <svg viewBox="0 0 100 100" aria-hidden="true">
    {#if trackSrc}
      <image href={trackSrc} x="0" y="0" width="100" height="100" preserveAspectRatio="xMidYMid meet" />
    {/if}
    <path d={trackPath} fill="none" stroke={trackColor} stroke-width={ring} stroke-linecap="round" />
    {#if fillPath}
      <path d={fillPath} fill="none" stroke={fillColor} stroke-width={ring} stroke-linecap="round" />
    {/if}
    {#if capSrc}
      <defs>
        <clipPath id={`sk-knob-cap-${element.id}`}>
          <circle cx="50" cy="50" r={capRadius} />
        </clipPath>
      </defs>
      <image
        href={capSrc}
        x={50 - capRadius}
        y={50 - capRadius}
        width={capRadius * 2}
        height={capRadius * 2}
        preserveAspectRatio="xMidYMid slice"
        clip-path={`url(#sk-knob-cap-${element.id})`}
      />
      <circle cx="50" cy="50" r={capRadius} fill="none" stroke="rgba(0,0,0,0.42)" stroke-width="2" />
    {:else}
      <circle cx="50" cy="50" r={capRadius} fill={thumbColor} stroke="rgba(0,0,0,0.42)" stroke-width="2" />
      <circle cx="50" cy="50" r={Math.max(1, capRadius - 4)} fill="rgba(255,255,255,0.18)" />
    {/if}
    <line
      x1={indicator.x1}
      y1={indicator.y1}
      x2={indicator.x2}
      y2={indicator.y2}
      stroke={fillColor}
      stroke-width={Math.max(2, ring * 0.42)}
      stroke-linecap="round"
    />
    <circle cx="50" cy="50" r={Math.max(2, ring * 0.32)} fill={fillColor} />
  </svg>
</div>

<style>
  .sk-knob {
    position: absolute;
    display: block;
    cursor: ns-resize;
    touch-action: none;
    outline: none;
    border-radius: 50%;
  }

  .sk-knob svg {
    width: 100%;
    height: 100%;
    display: block;
  }

  .sk-knob.inactive {
    opacity: 0.45;
    cursor: default;
    pointer-events: none;
  }

  .sk-knob:focus-visible {
    box-shadow: 0 0 0 2px rgba(255, 164, 43, 0.5);
  }
</style>
