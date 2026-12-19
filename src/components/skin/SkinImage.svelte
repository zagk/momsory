<script lang="ts">
  import { rectStyle, resolveAsset, resolveColor } from "../../lib/skin/runtime";
  import { evalBooleanBinding } from "../../lib/skin/runtime";
  import { player } from "../../lib/player.svelte";
  import type { ImageElement, SkinBundle } from "../../lib/skin/types";

  let { element, bundle }: { element: ImageElement; bundle: SkinBundle } = $props();

  const visible = $derived(element.visibleWhen ? evalBooleanBinding(element.visibleWhen) : true);

  const src = $derived(element.resource ? resolveAsset(bundle, element.resource) : undefined);
  const opacity = $derived(element.opacity ?? 1);
  const radius = $derived(element.radius ?? 0);
  const opacityStyle = $derived(`opacity:${opacity};`);
  /** Flat-fill color token; playing/paused overrides apply when no resource is set. */
  const fillToken = $derived.by(() => {
    const status = player.state.status;
    if (status === "playing" && element.colorPlaying) return element.colorPlaying;
    if (status === "paused" && element.colorPaused) return element.colorPaused;
    return element.color;
  });

  const sliceStyle = $derived.by(() => {
    if (!element.inset || !src) return "";
    const [left, top, right, bottom] = element.inset;
    return [
      "box-sizing:border-box",
      "position:absolute",
      "inset:0",
      "border-style:solid",
      "border-color:transparent",
      `border-width:${top}px ${right}px ${bottom}px ${left}px`,
      `border-image-source:url("${src}")`,
      `border-image-slice:${top} ${right} ${bottom} ${left} fill`,
      `border-image-width:${top}px ${right}px ${bottom}px ${left}px`,
      "border-image-repeat:stretch",
    ].join(";");
  });
</script>

{#if visible}
{#if element.resource && src && element.inset}
  <div
    class="sk-image"
    style={`${rectStyle(element.rect)}${opacityStyle}${radius > 0 ? `border-radius:${radius}px;` : ""}`}
  >
    <div class="nine" style={sliceStyle}></div>
  </div>
{:else if element.resource && src}
  <div
    class="sk-image"
    style={`${rectStyle(element.rect)}${opacityStyle}${radius > 0 ? `border-radius:${radius}px;overflow:hidden;` : ""}`}
  >
    <img src={src} alt="" draggable="false" />
  </div>
{:else if fillToken}
  <div
    class="sk-image"
    style={`${rectStyle(element.rect)}${opacityStyle}border-radius:${radius}px;overflow:hidden;`}
  >
    <div class="fill" style={`background:${resolveColor(bundle, fillToken)};`}></div>
  </div>
{/if}
{/if}

<style>
  .sk-image {
    position: absolute;
  }

  .sk-image img {
    width: 100%;
    height: 100%;
    display: block;
    object-fit: fill;
    pointer-events: none;
    -webkit-user-drag: none;
  }

  .sk-image .fill {
    width: 100%;
    height: 100%;
  }
</style>
