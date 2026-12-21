<script lang="ts">
  import { player } from "../lib/player.svelte";
  import type { PluginParamInfo } from "../lib/ipc/types";
  import { showRangeTooltip, sliderTooltip } from "../lib/slider-tooltip.svelte";

  const enabledCount = $derived(player.state.plugins.filter((plugin) => plugin.enabled).length);

  function formatValue(param: PluginParamInfo, value: number): string {
    const step = String(param.step);
    const decimals = step.includes(".") ? (step.split(".")[1]?.length ?? 0) : 0;
    return `${value.toFixed(Math.min(decimals, 3))}${param.unit ?? ""}`;
  }

  function paramFill(param: PluginParamInfo, value: number): string {
    const span = param.max - param.min;
    if (span <= 0) return "0%";
    const ratio = Math.min(1, Math.max(0, (value - param.min) / span));
    return `${ratio * 100}%`;
  }
</script>

<svelte:window
  onkeydown={(event) => {
    if (event.key === "Escape") player.closePluginPanel();
  }}
/>

<div class="plugin-overlay">
  <button
    class="plugin-backdrop"
    aria-label="플러그인 창 닫기"
    onclick={() => player.closePluginPanel()}
  ></button>

  <div class="plugin-card" role="dialog" aria-modal="true" aria-label="플러그인 관리">
    <header class="card-head">
      <div class="card-title">
        <span class="head-badge">WASM · WORKER · ACTION · VU</span>
        <strong>플러그인</strong>
        <span class="count">{enabledCount} / {player.state.plugins.length} 사용 중</span>
      </div>
      <button class="close-btn" onclick={() => player.closePluginPanel()} aria-label="플러그인 창 닫기">✕</button>
    </header>

    <div class="card-body">
      {#if player.state.plugins.length === 0}
        <div class="empty">사용 가능한 플러그인이 없습니다.</div>
      {:else}
        {#each player.state.plugins as plugin (plugin.id)}
          <div class="plugin-row" class:enabled={plugin.enabled}>
            <div class="plugin-main">
              <div class="plugin-info">
                <div class="plugin-line">
                  <span class="plugin-name">{plugin.name}</span>
                  <span class="badge">v{plugin.version}</span>
                  {#if plugin.builtIn}
                    <span class="badge builtin">내장</span>
                  {:else}
                    <span class="badge user">사용자</span>
                  {/if}
                  <span class="badge kind">{plugin.kind === "visualizer" ? "VIS" : plugin.kind === "action" ? "ACTION" : plugin.kind === "vumeter" ? "VU" : "DSP"}</span>
                </div>
                <div class="plugin-desc">{plugin.description ?? "설명이 없습니다."}</div>
                <div class="plugin-meta">
                  <code>{plugin.id}</code>
                  {#if plugin.author}<span>by {plugin.author}</span>{/if}
                </div>
              </div>

              <button
                class="toggle"
                class:on={plugin.enabled}
                role="switch"
                aria-checked={plugin.enabled}
                aria-label={`${plugin.name} ${plugin.enabled ? "끄기" : "켜기"}`}
                title={plugin.kind === "visualizer"
                  ? plugin.enabled
                    ? "기본 스펙트럼으로 되돌리기"
                    : "이 시각화 사용"
                  : plugin.kind === "vumeter"
                    ? plugin.enabled
                      ? "기본 스펙트럼으로 되돌리기"
                      : "아날로그 VU 미터 표시 (표시된 미터 우클릭: 스킨 변경)"
                    : plugin.kind === "action"
                    ? plugin.enabled
                      ? "우클릭 메뉴에서 이 작업 숨기기"
                      : "우클릭 메뉴에 이 작업 추가"
                    : plugin.enabled
                      ? "끄기"
                      : "켜기"}
                onclick={() => player.setPluginEnabled(plugin.id, !plugin.enabled)}
              >
                <span class="knob"></span>
              </button>
            </div>

            {#if plugin.params.length > 0}
              <div class="param-list">
                {#each plugin.params as param (param.id)}
                  <label class="param-row">
                    <span class="param-name" title={param.name}>{param.name}</span>
                    <input
                      class="param-slider"
                      type="range"
                      min={param.min}
                      max={param.max}
                      step={param.step}
                      value={param.value}
                      style={`--fill:${paramFill(param, param.value)};`}
                      oninput={(event) => {
                        const input = event.currentTarget as HTMLInputElement;
                        const value = Number(input.value);
                        player.setPluginParam(plugin.id, param.id, value);
                        showRangeTooltip(input, formatValue(param, value));
                      }}
                      onchange={() => sliderTooltip.hide(220)}
                      aria-label={`${plugin.name} ${param.name}`}
                    />
                    <span class="param-value">{formatValue(param, param.value)}</span>
                  </label>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      {/if}
    </div>

    <footer class="card-foot">
      <div>
        사용자 플러그인:
        <code>%APPDATA%\com.momsory.desktop\plugins\&lt;id&gt;\plugin.json</code> +
        <code>.wasm</code>(DSP) · <code>.js</code>(시각화) · <code>action</code>(우클릭 작업) ·
        <code>vumeter/*.zip</code>(아날로그 VU 스킨)
      </div>
      <div>
        DSP: wasmtime 샌드박스(가져오기 없음 · 연료 제한 · 실패 시 자동 우회) / 시각화: Web Worker(문서·Tauri
        API 접근 불가, Canvas 명령만 반환) / ACTION: 선언형 우클릭 메뉴 + 내장 기능(앨범 커버 찾기 등) /
        VU: AIMP 아날로그 VU 스킨(<code>plugins\vumeter</code>의 zip·폴더, 압축 해제 없이 읽기, 미터 우클릭으로 스킨 변경)
      </div>
    </footer>
  </div>
</div>

<style>
  .plugin-overlay {
    position: fixed;
    inset: 0;
    z-index: 150;
    display: grid;
    place-items: center;
    padding: 20px;
  }

  .plugin-backdrop {
    position: absolute;
    inset: 0;
    background: rgba(4, 7, 10, 0.72);
    backdrop-filter: blur(4px);
    border: none;
    padding: 0;
    cursor: default;
  }

  .plugin-card {
    position: relative;
    z-index: 1;
    width: min(680px, 100%);
    max-height: 84vh;
    display: flex;
    flex-direction: column;
    background: #0e141b;
    border: 1px solid #253241;
    border-radius: 16px;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.6);
    overflow: hidden;
  }

  .card-head {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px;
    border-bottom: 1px solid var(--border-soft);
    background: #0b1016;
  }

  .card-title {
    display: flex;
    align-items: center;
    gap: 9px;
    min-width: 0;
  }

  .card-title strong {
    font-size: 15px;
  }

  .head-badge {
    flex: none;
    font-family: var(--mono);
    font-size: 8.5px;
    font-weight: 700;
    letter-spacing: 0.1em;
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-radius: 5px;
    padding: 3px 6px;
  }

  .count {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--dim);
    white-space: nowrap;
  }

  .close-btn {
    width: 28px;
    height: 28px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 8px;
    background: #121922;
    border: 1px solid #202b37;
    color: #9fb0c4;
    font-size: 11px;
  }

  .close-btn:hover {
    color: #fff;
    background: #1a2431;
  }

  .card-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .empty {
    padding: 30px 10px;
    text-align: center;
    color: var(--dim);
    font-size: 12.5px;
  }

  .plugin-row {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 11px 12px;
    border-radius: 11px;
    background: #101821;
    border: 1px solid #1c2733;
    transition: border-color 0.15s, background 0.15s;
  }

  .plugin-row.enabled {
    border-color: rgba(255, 164, 43, 0.42);
    background: linear-gradient(90deg, rgba(255, 164, 43, 0.07), #101821 55%);
  }

  .plugin-main {
    display: flex;
    align-items: center;
    gap: 14px;
  }

  .plugin-info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .plugin-line {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }

  .plugin-name {
    font-size: 13px;
    font-weight: 700;
    color: #e6edf5;
  }

  .badge {
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 600;
    color: #9fb0c4;
    background: #1a2430;
    border: 1px solid #283545;
    border-radius: 4px;
    padding: 1px 5px;
  }

  .badge.builtin {
    color: #ffc46b;
    border-color: rgba(255, 164, 43, 0.3);
    background: rgba(255, 164, 43, 0.08);
  }

  .badge.user {
    color: #93b7ff;
    border-color: rgba(110, 155, 255, 0.3);
    background: rgba(110, 155, 255, 0.08);
  }

  .badge.kind {
    color: #b6a4ff;
    border-color: rgba(160, 140, 255, 0.3);
    background: rgba(160, 140, 255, 0.08);
  }

  .plugin-desc {
    font-size: 12px;
    color: #a9b8c9;
    line-height: 1.5;
  }

  .plugin-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 10.5px;
    color: var(--dim);
  }

  .plugin-meta code {
    font-family: var(--mono);
    font-size: 10px;
    color: #7f90a4;
  }

  .toggle {
    flex: none;
    position: relative;
    width: 42px;
    height: 24px;
    border-radius: 999px;
    background: #1b2531;
    border: 1px solid #2a3745;
    transition: background 0.15s, border-color 0.15s;
  }

  .toggle .knob {
    position: absolute;
    top: 3px;
    left: 3px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: #8595a8;
    transition: transform 0.15s, background 0.15s;
  }

  .toggle:hover {
    border-color: #3a4b5e;
  }

  .toggle.on {
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-color: transparent;
  }

  .toggle.on .knob {
    transform: translateX(18px);
    background: #fff;
  }

  .param-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    border-radius: 8px;
    background: rgba(6, 10, 14, 0.55);
    border: 1px solid #1a232e;
  }

  .param-row {
    display: grid;
    grid-template-columns: 96px minmax(0, 1fr) 62px;
    align-items: center;
    gap: 10px;
  }

  .param-name {
    font-size: 11px;
    color: #9fb0c4;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .param-slider {
    width: 100%;
  }

  .param-value {
    font-family: var(--mono);
    font-size: 10.5px;
    color: #d5e0ec;
    text-align: right;
    white-space: nowrap;
  }

  .card-foot {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 10px 16px 12px;
    border-top: 1px solid var(--border-soft);
    background: #0b1016;
    color: var(--dim);
    font-size: 10.5px;
    line-height: 1.55;
  }

  .card-foot code {
    font-family: var(--mono);
    font-size: 10px;
    color: #8d9eb1;
  }
</style>
