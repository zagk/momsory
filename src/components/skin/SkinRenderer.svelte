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
  import SkinSpectrum from "./SkinSpectrum.svelte";
  import SkinAnimator from "./SkinAnimator.svelte";

  let { bundle }: { bundle: SkinBundle } = $props();

  /** Vertical padding of the wrapper (kept in sync with the CSS `padding-bottom`). */
  const WRAP_PAD_BOTTOM = 2;

  let wrapEl: HTMLDivElement | undefined = $state();
  /** Measured wrapper client size (content + padding; excludes scrollbars). */
  let wrapWidth = $state(0);
  let wrapHeight = $state(0);

  // Own ResizeObserver (content-box) instead of `bind:clientWidth/Height`:
  // content-box also fires when a scrollbar appears or disappears, which
  // changes clientHeight without changing the border box (Svelte's binding
  // observes border-box and would keep a stale height after a transient bar).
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
   * Responsive skins stretch their root to the available stage box (never
   * below the authored size) and re-flow elements through their anchors:
   * width fills the stage width; height shares the extra stage height with
   * the playlist and grows past the authored height. Non-responsive skins
   * render at their declared size.
   */
  const viewportWidth = $derived.by(() => {
    const authored = bundle.skin.size.width;
    if (bundle.skin.responsive !== true || wrapWidth <= 0) return authored;
    // Shave 1px below the measured box: fractional flex sizes round up in
    // `clientWidth`, and a 0.x px overflow would spawn a scrollbar that in
    // turn shifts the available height.
    return Math.max(authored, Math.floor(wrapWidth) - 1);
  });
  const viewportHeight = $derived.by(() => {
    const authored = bundle.skin.size.height;
    if (bundle.skin.responsive !== true || wrapHeight <= 0) return authored;
    return Math.max(authored, Math.floor(wrapHeight) - WRAP_PAD_BOTTOM - 1);
  });
  /** Elements with rects resolved for the current root size (same array when not stretched). */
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
  {:else if element.type === "CoverArt"}
    <div
      class="sk-cover"
      style={`${rectStyle(element.rect)}border-radius:${element.radius ?? 0}px;`}
    >
      <CoverImage
        path={player.state.currentTrack?.coverPath ?? null}
        alt="커버 아트"
      />
    </div>
  {:else if element.type === "Spectrum"}
    <div class="sk-spectrum-slot" style={rectStyle(element.rect)}>
      <SkinSpectrum
        bars={element.bars ?? 24}
        lowColor={resolveColor(bundle, element.style?.lowColor, "#ff6a00")}
        highColor={resolveColor(bundle, element.style?.highColor, "#ffe6b0")}
        gap={element.style?.gap ?? 2}
      />
    </div>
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
  class:responsive={bundle.skin.responsive === true}
  bind:this={wrapEl}
  style={bundle.skin.responsive === true
    ? `min-height:${bundle.skin.size.height + WRAP_PAD_BOTTOM}px;`
    : undefined}
>
  <div
    class="skin-viewport"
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
    /* Share the stage column with the playlist: the skin grows with the
       window height from its `min-height` (authored height), the playlist
       takes the other half. Basis 0 prevents feedback from the resolved
       viewport height (which follows the measured wrapper height). */
    width: 100%;
    flex: 1 1 0;
  }

  .skin-viewport {
    position: relative;
    flex: none;
    border-radius: 18px;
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
    border: 1px solid rgba(255, 255, 255, 0.08);
    box-shadow: 0 8px 20px rgba(0, 0, 0, 0.35);
    background: #0c1116;
  }

  .sk-spectrum-slot {
    position: absolute;
  }
</style>
