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
    showPointerTooltip,
    showThumbTooltip,
    sliderTooltip,
  } from "../../lib/slider-tooltip.svelte";

  let { element, bundle }: { element: SliderElement; bundle: SkinBundle } = $props();

  let barEl: HTMLDivElement | undefined = $state();
  let dragging = $state(false);
  let dragValue = $state(0);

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
  const thumbColor = $derived(resolveColor(bundle, element.style?.thumbColor, "#ffffff"));
  const trackHeight = $derived(element.style?.trackHeight ?? Math.min(6, element.rect[3]));
  const thumbSize = $derived(element.style?.thumbSize ?? 0);
  const trackSrc = $derived(resolveAsset(bundle, element.style?.trackResource));
  const fillSrc = $derived(resolveAsset(bundle, element.style?.fillResource));
  const thumbSrc = $derived(resolveAsset(bundle, element.style?.thumbResource));
  const imageThumbSize = $derived(
    element.style?.thumbSize && element.style.thumbSize > 0
      ? element.style.thumbSize
      : element.rect[3],
  );

  function valueAt(event: PointerEvent): number {
    const el = barEl;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    const position = Math.min(1, Math.max(0, (event.clientX - rect.left) / Math.max(1, rect.width)));
    return position * maxValue;
  }

  function apply(event: PointerEvent) {
    if (inactive) return currentValue;
    const value = valueAt(event);
    if (isSeek) {
      dragValue = value;
    } else {
      // Volume updates are debounced in the store, so live updates are cheap.
      runAction(element.action, value);
    }
    return value;
  }

  function showValueTooltip(value: number, pointer?: { clientX: number; clientY: number }) {
    const text = formatControlTooltip(isSeek, value, maxValue);
    if (pointer) {
      showPointerTooltip(text, pointer.clientX, pointer.clientY);
      return;
    }
    if (barEl) {
      const ratioNow = maxValue > 0 ? value / maxValue : 0;
      showThumbTooltip(barEl.getBoundingClientRect(), ratioNow, text);
    }
  }

  function onPointerDown(event: PointerEvent) {
    if (inactive) return;
    event.preventDefault();
    barEl?.focus();
    try {
      barEl?.setPointerCapture(event.pointerId);
    } catch {
      // Pointer capture is best-effort.
    }
    dragging = true;
    showValueTooltip(apply(event), event);
  }

  function onPointerMove(event: PointerEvent) {
    if (!dragging) return;
    showValueTooltip(apply(event), event);
  }

  function finishDrag(event?: PointerEvent) {
    if (!dragging) return;
    dragging = false;
    sliderTooltip.hide(220);
    try {
      if (event) barEl?.releasePointerCapture(event.pointerId);
    } catch {
      // Ignore release errors.
    }
    // Seeking re-opens the decoder, so commit once on release instead of every move.
    if (isSeek) runAction(element.action, dragValue);
  }

  let wheelAccum = 0;

  function onKeydown(event: KeyboardEvent) {
    if (inactive) return;
    const step = isSeek ? Math.max(1000, maxValue * 0.02) : 0.05;
    let delta = 0;
    if (event.key === "ArrowRight" || event.key === "ArrowUp") delta = step;
    else if (event.key === "ArrowLeft" || event.key === "ArrowDown") delta = -step;
    else return;
    event.preventDefault();
    const next = Math.min(maxValue, Math.max(0, currentValue + delta));
    if (isSeek) void player.seek(next);
    else runAction(element.action, next);
    showValueTooltip(next);
    sliderTooltip.hide(850);
  }

  // Mouse wheel over a volume slider: one notch (100 delta) = 1% volume.
  // Seek bars intentionally ignore the wheel.
  function onWheel(event: WheelEvent) {
    if (isSeek || inactive) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 40 : event.deltaMode === 2 ? 800 : 1;
    wheelAccum += event.deltaY * unit;
    const steps = Math.trunc(wheelAccum / 100);
    if (steps === 0) return;
    wheelAccum -= steps * 100;
    const next = Math.min(
      1,
      Math.max(0, Math.round((currentValue - steps * 0.01) * 100) / 100),
    );
    if (Math.abs(next - currentValue) > 1e-6) {
      runAction(element.action, next);
      showValueTooltip(next);
      sliderTooltip.hide(900);
    }
  }
</script>

<div
  class="sk-slider"
  class:inactive
  bind:this={barEl}
  data-tauri-drag-region="false"
  style={`${rectStyle(element.rect)}opacity:${inactive ? 0.45 : 1};`}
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
  onkeydown={onKeydown}
  onwheel={onWheel}
>
  {#if trackSrc}
    <img class="art" src={trackSrc} alt="" draggable="false" />
  {:else}
    <div class="track" style={`height:${trackHeight}px;background:${trackColor};`}>
      {#if fillSrc}
        <img
          class="art fill-art"
          src={fillSrc}
          alt=""
          draggable="false"
          style={`clip-path:inset(0 ${(1 - ratio) * 100}% 0 0);`}
        />
      {:else}
        <div class="fill" style={`width:${ratio * 100}%;background:${fillColor};`}></div>
      {/if}
    </div>
  {/if}
  {#if trackSrc && fillSrc}
    <img
      class="art fill-art"
      src={fillSrc}
      alt=""
      draggable="false"
      style={`clip-path:inset(0 ${(1 - ratio) * 100}% 0 0);`}
    />
  {/if}
  {#if thumbSrc}
    <img
      class="thumb-image"
      src={thumbSrc}
      alt=""
      draggable="false"
      style={`left:${ratio * 100}%;width:${imageThumbSize}px;height:${imageThumbSize}px;`}
    />
  {:else if thumbSize > 0}
    <span
      class="thumb"
      style={`left:${ratio * 100}%;width:${thumbSize}px;height:${thumbSize}px;background:${thumbColor};`}
    ></span>
  {/if}
</div>

<style>
  .sk-slider {
    position: absolute;
    display: flex;
    align-items: center;
    cursor: pointer;
    touch-action: none;
    outline: none;
    border-radius: 999px;
  }

  .sk-slider:focus-visible {
    box-shadow: 0 0 0 2px rgba(255, 164, 43, 0.45);
  }

  .sk-slider.inactive {
    cursor: default;
    pointer-events: none;
  }

  .track {
    position: relative;
    width: 100%;
    border-radius: 999px;
  }

  .fill {
    height: 100%;
    border-radius: 999px;
    pointer-events: none;
  }

  .art {
    position: absolute;
    left: 0;
    top: 0;
    width: 100%;
    height: 100%;
    object-fit: fill;
    pointer-events: none;
    -webkit-user-drag: none;
    display: block;
  }

  .fill-art {
    pointer-events: none;
  }

  .thumb-image {
    position: absolute;
    top: 50%;
    transform: translate(-50%, -50%);
    object-fit: contain;
    pointer-events: none;
    -webkit-user-drag: none;
    display: block;
    filter: drop-shadow(0 2px 3px rgba(0, 0, 0, 0.4));
  }

  .thumb {
    position: absolute;
    top: 50%;
    transform: translate(-50%, -50%);
    border-radius: 50%;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.5);
    pointer-events: none;
  }
</style>
