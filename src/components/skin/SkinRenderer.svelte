<script lang="ts">
  import { player } from "../../lib/player.svelte";
  import {
    evalTextBinding,
    rectStyle,
    resolveColor,
    resolveFont,
  } from "../../lib/skin/runtime";
  import { resolvedElements } from "../../lib/skin/tree";
  import type {
    ContainerElement,
    SkinBundle,
    SkinElement,
    TextElement,
  } from "../../lib/skin/types";
  import CoverImage from "../CoverImage.svelte";
  import SkinImage from "./SkinImage.svelte";
  import SkinButton from "./SkinButton.svelte";
  import SkinSlider from "./SkinSlider.svelte";
  import SkinKnob from "./SkinKnob.svelte";
  import SkinSpectrum from "./SkinSpectrum.svelte";
  import SkinVuMeter from "./SkinVuMeter.svelte";
  import SkinAnimator from "./SkinAnimator.svelte";
  import VuMeterAnalog from "../VuMeterAnalog.svelte";
  import VisualizerCanvas from "../VisualizerCanvas.svelte";

  let { bundle }: { bundle: SkinBundle } = $props();
  let jsVisualizerFailed = $state(false);
  $effect(() => {
    void (player.visualizerScript?.id ?? null);
    jsVisualizerFailed = false;
  });

  /** Vertical padding of the wrapper (kept in sync with the CSS `padding-bottom`). */
  const WRAP_PAD_BOTTOM = 2;

  let wrapEl: HTMLDivElement | undefined = $state();
  /** Measured wrapper size (content + padding; excludes scrollbars). */
  let wrapWidth = $state(0);
  let wrapHeight = $state(0);

  // Own ResizeObserver (content-box) instead of `bind:clientWidth`: content-box
  // also fires when a scrollbar appears or disappears, which changes the usable
  // width without changing the border box.
  $effect(() => {
    const el = wrapEl;
    if (!el) return;
    const measure = () => {
      wrapWidth = el.clientWidth;
      wrapHeight = el.clientHeight;
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el, { box: "content-box" });
    return () => observer.disconnect();
  });

  /**
   * Responsive skins stretch to the available player stage: width to the
   * dock width, and height when the user drags the player/playlist splitter
   * taller than the authored height. Top/bottom anchors keep transport
   * controls pinned to the bottom instead of leaving a transparent gap.
   */
  const responsive = $derived(bundle.skin.responsive !== false);
  const viewportWidth = $derived.by(() => {
    const authored = bundle.skin.size.width;
    if (!responsive || wrapWidth <= 0) return authored;
    // Shave 1px below the measured box: fractional flex sizes round up in
    // `clientWidth`, and a 0.x px overflow would spawn a scrollbar.
    return Math.max(authored, Math.floor(wrapWidth) - 1);
  });
  const viewportHeight = $derived.by(() => {
    const authored = bundle.skin.size.height;
    if (!responsive || wrapHeight <= 0) return authored;
    return Math.max(authored, Math.floor(wrapHeight - WRAP_PAD_BOTTOM));
  });
  /** Elements with rects resolved for the current root width (same array when not stretched). */
  const layoutElements = $derived.by(() =>
    resolvedElements(
      bundle.skin.elements,
      bundle.skin.size.width,
      bundle.skin.size.height,
      viewportWidth,
      viewportHeight,
    ),
  );

  function textStyle(element: TextElement, current: SkinBundle): string {
    const style = element.style;
    const align = style?.align ?? "left";
    const parts = [
      rectStyle(element.rect),
      "display:block",
      `line-height:${element.rect[3]}px`,
      `text-align:${align}`,
      `font:${resolveFont(current, style?.font) ?? "500 13px 'Segoe UI', sans-serif"}`,
      `color:${resolveColor(current, style?.color, "#e9eef5")}`,
      "white-space:nowrap",
      "overflow:hidden",
      "text-overflow:ellipsis",
      "pointer-events:none",
    ];
    if (style?.fontSize !== undefined) parts.push(`font-size:${style.fontSize}px`);
    if (style?.letterSpacing) parts.push(`letter-spacing:${style.letterSpacing}`);
    if (style?.uppercase) parts.push("text-transform:uppercase");
    if (style?.opacity !== undefined) parts.push(`opacity:${style.opacity}`);
    return parts.join(";");
  }

  function textContent(element: TextElement): string {
    const bound = element.bind ? evalTextBinding(element.bind) : "";
    if (bound.length > 0) return bound;
    return element.fallback ?? element.text ?? "";
  }

  function containerStyle(element: ContainerElement): string {
    const clip = element.clip ?? true;
    const radius = element.radius ?? 0;
    const parts = [rectStyle(element.rect), `overflow:${clip ? "hidden" : "visible"}`];
    if (clip && radius > 0) parts.push(`border-radius:${radius}px`);
    return parts.join(";");
  }

  function containsType(elements: SkinElement[], type: SkinElement["type"]): boolean {
    return elements.some(
      (element) =>
        element.type === type ||
        (element.type === "Container" && containsType(element.children, type)),
    );
  }

  /** Analog VU plugin replaces Spectrum slots (or VuMeter slots in skins without Spectrum). */
  const analogActive = $derived(player.vumeter !== null);
  const hasSpectrumSlot = $derived(containsType(layoutElements, "Spectrum"));
</script>

{#snippet elementView(element: SkinElement)}
  {#if element.type === "Image"}
    <SkinImage {element} {bundle} />
  {:else if element.type === "Text"}
    <div class="sk-text" style={textStyle(element, bundle)}>{textContent(element)}</div>
  {:else if element.type === "Button"}
    <SkinButton {element} {bundle} />
  {:else if element.type === "Slider" || element.type === "SeekBar"}
    <SkinSlider {element} {bundle} />
  {:else if element.type === "Knob"}
    <SkinKnob {element} {bundle} />
  {:else if element.type === "CoverArt"}
    <div
      class="sk-cover"
      class:vinyl={element.placeholder === "vinyl"}
      style={`${rectStyle(element.rect)}border-radius:${element.radius ?? 0}px;`}
    >
      <CoverImage
        path={player.state.currentTrack?.coverPath ?? null}
        alt="커버 아트"
        placeholder={element.placeholder ?? "note"}
        spin={player.state.status === "playing"}
        frameRadius={element.placeholder === "vinyl" ? (element.radius ?? 0) : undefined}
      />
    </div>
  {:else if element.type === "Spectrum"}
    {#if analogActive}
      <div class="sk-analog-slot" style={rectStyle(element.rect)}>
        <VuMeterAnalog slot />
      </div>
    {:else if player.visualizerScript && !jsVisualizerFailed}
      <div class="sk-spectrum-slot" style={rectStyle(element.rect)}>
        {#key player.visualizerScript.id}
          <VisualizerCanvas
            source={player.visualizerScript.source}
            onfail={() => (jsVisualizerFailed = true)}
          />
        {/key}
      </div>
    {:else}
      <div class="sk-spectrum-slot" style={rectStyle(element.rect)}>
        <SkinSpectrum
          bars={element.bars ?? 24}
          lowColor={resolveColor(bundle, element.style?.lowColor, "#ff6a00")}
          highColor={resolveColor(bundle, element.style?.highColor, "#ffe6b0")}
          gap={element.style?.gap ?? 2}
        />
      </div>
    {/if}
  {:else if element.type === "VuMeter"}
    {#if analogActive && !hasSpectrumSlot}
      <div class="sk-analog-slot" style={rectStyle(element.rect)}>
        <VuMeterAnalog slot />
      </div>
    {:else}
      <SkinVuMeter {element} {bundle} />
    {/if}
  {:else if element.type === "Animator"}
    <SkinAnimator {element} {bundle} />
  {:else if element.type === "Container"}
    <div class="sk-container" style={containerStyle(element)}>
      {#each element.children as child (child.id)}
        {@render elementView(child)}
      {/each}
    </div>
  {/if}
{/snippet}

<div
  class="skin-wrap"
  class:responsive={responsive}
  bind:this={wrapEl}
  style={responsive ? `min-height:${bundle.skin.size.height + WRAP_PAD_BOTTOM}px;` : undefined}
>
  <div
    class="skin-viewport"
    data-tauri-drag-region="true"
    style={`width:${viewportWidth}px;height:${viewportHeight}px;`}
  >
    {#each layoutElements as element (element.id)}
      {@render elementView(element)}
    {/each}
  </div>
</div>

<style>
  .skin-wrap {
    flex: none;
    display: flex;
    /* Horizontal scrolling when the window is narrower than the authored
       size; vertical is clipped so a fractional flex height can never spawn
       a vertical scrollbar (which would in turn force a horizontal one). */
    overflow-x: auto;
    overflow-y: hidden;
    padding-bottom: 2px;
  }

  .skin-wrap.responsive {
    /* Fill the player dock height (flex-basis 0 + height 0 break the
       min-content feedback loop with the measured viewport height, so the
       player/playlist splitter can shrink back up as well as grow down).
       The inline min-height still keeps the authored skin height floor. */
    width: 100%;
    flex: 1 1 0;
    height: 0;
  }

  .skin-viewport {
    position: relative;
    flex: none;
    /* Match the app's --radius (14px); the Modern template card uses the same corner radius. */
    border-radius: 14px;
    overflow: hidden;
    box-shadow: 0 14px 34px rgba(0, 0, 0, 0.35);
    font-family: "Segoe UI", "Malgun Gothic", sans-serif;
    user-select: none;
  }

  .sk-container {
    position: absolute;
  }

  .sk-text {
    position: absolute;
  }

  .sk-cover {
    position: absolute;
    overflow: hidden;
    border: 1px solid #2e3a48;
    box-shadow: 0 8px 20px rgba(0, 0, 0, 0.35);
    background: #0c1116;
  }

  /* Only the vinyl placeholder (no cover image) drops the framed card box;
     a real cover image keeps the Modern-style rounded border + shadow. */
  .sk-cover.vinyl {
    overflow: visible;
    border: 0;
    border-radius: 0 !important;
    background: transparent;
    box-shadow: none;
  }

  .sk-spectrum-slot {
    position: absolute;
  }

  .sk-analog-slot {
    position: absolute;
    overflow: hidden;
    border-radius: 4px;
  }
</style>
