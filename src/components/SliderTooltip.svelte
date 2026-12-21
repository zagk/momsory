<script lang="ts">
  import { sliderTooltip } from "../lib/slider-tooltip.svelte";
</script>

{#if sliderTooltip.visible}
  <div
    class="num-tooltip"
    class:above={sliderTooltip.placement === "above"}
    class:below={sliderTooltip.placement === "below"}
    class:left={sliderTooltip.placement === "left"}
    class:right={sliderTooltip.placement === "right"}
    role="tooltip"
    aria-hidden="true"
    style={`left:${sliderTooltip.x}px;top:${sliderTooltip.y}px;`}
  >{sliderTooltip.text}</div>
{/if}

<style>
  .num-tooltip {
    position: fixed;
    z-index: 9999;
    pointer-events: none;
    padding: 5px 11px;
    border-radius: 9px;
    background: rgba(9, 14, 20, 0.97);
    border: 1px solid rgba(255, 164, 43, 0.65);
    color: #fff6e6;
    font-family: var(--mono, "Cascadia Mono", Consolas, monospace);
    font-size: 20px;
    font-weight: 800;
    line-height: 1.05;
    letter-spacing: -0.01em;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    box-shadow:
      0 10px 26px rgba(0, 0, 0, 0.55),
      0 0 0 1px rgba(0, 0, 0, 0.4);
  }

  .num-tooltip.above {
    transform: translate(-50%, -100%);
  }

  .num-tooltip.below {
    transform: translate(-50%, 0);
  }

  .num-tooltip.left {
    transform: translate(-100%, -50%);
  }

  .num-tooltip.right {
    transform: translate(0, -50%);
  }
</style>
