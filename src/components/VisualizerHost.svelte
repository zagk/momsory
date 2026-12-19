<script lang="ts">
  import { player } from "../lib/player.svelte";
  import Spectrum from "./Spectrum.svelte";
  import VisualizerCanvas from "./VisualizerCanvas.svelte";
  import VuMeterAnalog from "./VuMeterAnalog.svelte";

  let failed = $state(false);

  // Reset the fallback flag whenever a different visualizer becomes active.
  $effect(() => {
    const id = player.visualizerScript?.id ?? null;
    void id;
    failed = false;
  });
</script>

<div class="viz-host" class:analog={player.vumeter !== null}>
  {#if player.vumeter}
    <VuMeterAnalog />
  {:else if player.visualizerScript && !failed}
    {#key player.visualizerScript.id}
      <VisualizerCanvas
        source={player.visualizerScript.source}
        onfail={() => (failed = true)}
      />
    {/key}
  {:else}
    <Spectrum />
  {/if}
</div>

<style>
  .viz-host {
    width: 200px;
    height: 78px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .viz-host.analog {
    width: auto;
    height: auto;
  }
</style>
