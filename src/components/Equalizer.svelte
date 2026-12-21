<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { EQ_FREQ_LABELS, EQ_PRESETS } from "../lib/eq-presets";
  import { showRangeTooltip, sliderTooltip } from "../lib/slider-tooltip.svelte";

  let selectedPreset = $state("custom");

  function formatGain(gain: number): string {
    const rounded = Math.round(gain * 10) / 10;
    const base = Number.isInteger(rounded) ? `${rounded}` : rounded.toFixed(1);
    return rounded > 0 ? `+${base}` : base;
  }

  function onPresetChange(event: Event) {
    const id = (event.currentTarget as HTMLSelectElement).value;
    selectedPreset = id;
    const preset = EQ_PRESETS.find((item) => item.id === id);
    if (preset) player.applyEqPreset(preset.gains);
  }

  function onBandInput(index: number, event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const value = Number(input.value);
    selectedPreset = "custom";
    player.setEqBand(index, value);
    showRangeTooltip(input, `${formatGain(value)} dB`);
  }

  function resetEq() {
    selectedPreset = "flat";
    player.applyEqPreset(EQ_PRESETS[0].gains);
  }
</script>

<section class="eq-panel" class:off={!player.state.eqEnabled}>
  <header class="eq-head">
    <div class="eq-title">
      <span class="eq-mark" aria-hidden="true">EQ</span>
      이퀄라이저
      <span class="eq-sub">10밴드 · ±12dB</span>
    </div>
    <div class="eq-actions">
      <select value={selectedPreset} onchange={onPresetChange} aria-label="EQ 프리셋">
        <option value="custom">사용자 지정</option>
        {#each EQ_PRESETS as preset (preset.id)}
          <option value={preset.id}>{preset.label}</option>
        {/each}
      </select>
      <button class="reset-btn" onclick={resetEq} title="모든 밴드를 0dB로">초기화</button>
      <button
        class="power-btn"
        class:on={player.state.eqEnabled}
        onclick={() => player.setEqEnabled(!player.state.eqEnabled)}
        aria-pressed={player.state.eqEnabled}
        title={player.state.eqEnabled ? "EQ 끄기" : "EQ 켜기"}
      >
        {player.state.eqEnabled ? "ON" : "OFF"}
      </button>
    </div>
  </header>

  <div class="bands">
    {#each EQ_FREQ_LABELS as label, index (label)}
      {@const gain = player.state.eqGains[index] ?? 0}
      <div class="band">
        <span class="gain" class:boost={gain > 0.25} class:cut={gain < -0.25}>
          {formatGain(gain)}
        </span>
        <div class="slider-wrap">
          <input
            type="range"
            min="-12"
            max="12"
            step="0.5"
            value={gain}
            oninput={(event) => onBandInput(index, event)}
            onchange={() => sliderTooltip.hide(220)}
            aria-label={`${label}Hz 밴드`}
            style={`--fill:${((gain + 12) / 24) * 100}%`}
          />
        </div>
        <span class="freq">{label}</span>
      </div>
    {/each}
  </div>
</section>

<style>
  .eq-panel {
    flex: none;
    padding: 11px 16px 10px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .eq-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 8px;
  }

  .eq-title {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12.5px;
    font-weight: 700;
    white-space: nowrap;
  }

  .eq-mark {
    font-family: var(--mono);
    font-size: 9.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-radius: 5px;
    padding: 2px 5px;
  }

  .eq-sub {
    font-family: var(--mono);
    font-size: 9.5px;
    font-weight: 500;
    color: var(--dim);
  }

  .eq-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  select {
    height: 26px;
    padding: 0 7px;
    border-radius: 7px;
    background: #0d1217;
    border: 1px solid #202b37;
    color: #c6d2e0;
    font-size: 11.5px;
    outline: none;
    cursor: pointer;
  }

  select:focus-visible {
    border-color: rgba(255, 164, 43, 0.55);
  }

  option {
    background: #0f151c;
    color: #e6edf5;
  }

  .reset-btn,
  .power-btn {
    height: 26px;
    padding: 0 9px;
    border-radius: 7px;
    font-size: 11px;
    font-weight: 600;
    border: 1px solid #202b37;
    background: #121922;
    color: #8fa0b3;
    transition: background 0.12s, color 0.12s, border-color 0.12s;
  }

  .reset-btn:hover {
    color: #fff;
    background: #1a2431;
  }

  .power-btn {
    width: 44px;
    font-family: var(--mono);
    letter-spacing: 0.04em;
  }

  .power-btn.on {
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-color: transparent;
  }

  .bands {
    display: flex;
    justify-content: space-between;
    gap: 4px;
    transition: opacity 0.15s;
  }

  .eq-panel.off .bands {
    opacity: 0.5;
  }

  .band {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
  }

  .gain {
    font-family: var(--mono);
    font-size: 9.5px;
    color: var(--dim);
    line-height: 1.2;
  }

  .gain.boost {
    color: #ffc46b;
  }

  .gain.cut {
    color: #7fb5ff;
  }

  .slider-wrap {
    width: 28px;
    height: 82px;
    display: grid;
    place-items: center;
  }

  .band input[type="range"] {
    width: 82px;
    height: 18px;
    transform: rotate(-90deg);
  }

  .freq {
    font-family: var(--mono);
    font-size: 9px;
    color: var(--muted);
    letter-spacing: 0.01em;
  }

  @media (max-width: 980px) {
    .eq-panel {
      padding: 10px 12px 8px;
    }

    .eq-sub {
      display: none;
    }
  }
</style>
