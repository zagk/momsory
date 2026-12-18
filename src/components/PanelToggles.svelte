<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { LAYOUT_PRESETS, presetLabel, type LayoutPresetInfo } from "../lib/layout";

  let { variant = "bar" }: { variant?: "bar" | "overlay" } = $props();

  type PopoverElement = HTMLDivElement & {
    showPopover?: () => void;
    hidePopover?: () => void;
  };

  let layoutOpen = $state(false);
  let layoutBtnEl: HTMLButtonElement | undefined = $state();
  let menuEl: PopoverElement | undefined = $state();
  let menuStyle = $state("");

  const activePreset = $derived(player.state.layout.preset);
  const activePresetLabel = $derived(presetLabel(activePreset));
  const isCustom = $derived(!LAYOUT_PRESETS.some((preset) => preset.id === activePreset));

  const MENU_WIDTH = 268;

  function positionMenu() {
    if (!layoutBtnEl) return;
    const rect = layoutBtnEl.getBoundingClientRect();
    const width = menuEl?.offsetWidth || MENU_WIDTH;
    const height = menuEl?.offsetHeight || 300;
    const left = Math.max(8, Math.min(window.innerWidth - width - 8, rect.right - width));
    const top = Math.max(8, Math.min(window.innerHeight - height - 8, rect.bottom + 6));
    menuStyle = `left:${Math.round(left)}px; top:${Math.round(top)}px;`;
  }

  function syncLayoutOpen(event: Event) {
    layoutOpen = (event.currentTarget as HTMLElement).matches(":popover-open");
    if (layoutOpen) positionMenu();
  }

  function toggleLayoutMenu() {
    const el = menuEl;
    if (!el?.showPopover || !el.hidePopover) return;
    if (el.matches(":popover-open")) {
      el.hidePopover();
      return;
    }
    positionMenu();
    el.showPopover();
    layoutOpen = true;
    positionMenu();
  }

  function closeLayoutMenu() {
    if (menuEl?.matches(":popover-open")) menuEl.hidePopover?.();
    layoutOpen = false;
  }

  function choosePreset(preset: LayoutPresetInfo) {
    void player.applyLayoutPreset(preset.id);
    closeLayoutMenu();
  }

  function resetLayout() {
    void player.resetLayout();
    closeLayoutMenu();
  }
</script>

<div
  class="panel-toggles"
  class:overlay={variant === "overlay"}
  data-tauri-drag-region="true"
  role="group"
  aria-label="패널 표시 전환"
>
  <button
    type="button"
    class="pt-btn"
    class:off={player.state.libraryHidden}
    onclick={() => void player.setLibraryHidden(!player.state.libraryHidden)}
    aria-pressed={player.state.libraryHidden}
    aria-label={player.state.libraryHidden ? "라이브러리 보이기" : "라이브러리 숨기기"}
    title={player.state.libraryHidden ? "라이브러리 보이기" : "라이브러리 숨기기"}
  >
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M9 4v16M5.6 8.5h1M5.6 12h1M5.6 15.5h1" />
    </svg>
  </button>
  <button
    type="button"
    class="pt-btn"
    class:off={player.state.playlistHidden}
    onclick={() => void player.setPlaylistHidden(!player.state.playlistHidden)}
    aria-pressed={player.state.playlistHidden}
    aria-label={player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
    title={player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
  >
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M7 9h10M7 12.5h10M7 16h6" />
    </svg>
  </button>
  <button
    type="button"
    class="pt-btn layout-btn"
    class:open={layoutOpen}
    bind:this={layoutBtnEl}
    onclick={toggleLayoutMenu}
    aria-haspopup="dialog"
    aria-expanded={layoutOpen}
    aria-label="화면 레이아웃"
    title={`화면 레이아웃 · 현재: ${activePresetLabel}`}
  >
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M3 10h18M10 10v10" />
    </svg>
  </button>

  <div
    class="layout-menu"
    popover="auto"
    bind:this={menuEl}
    data-tauri-drag-region="false"
    role="dialog"
    aria-label="화면 레이아웃"
    tabindex="-1"
    style={menuStyle}
    ontoggle={syncLayoutOpen}
    onkeydown={(event) => {
      if (event.key === "Escape") closeLayoutMenu();
    }}
  >
    <div class="layout-menu-head">
      <span class="layout-menu-title">화면 레이아웃</span>
      <span class="layout-menu-current" class:custom={isCustom}>{activePresetLabel}</span>
    </div>
    <div class="layout-presets" role="group" aria-label="레이아웃 프리셋">
      {#each LAYOUT_PRESETS as preset (preset.id)}
        <button
          type="button"
          class="layout-preset"
          class:active={activePreset === preset.id}
          aria-pressed={activePreset === preset.id}
          data-preset={preset.id}
          onclick={() => choosePreset(preset)}
          title={preset.desc}
        >
          <span class="layout-preset-icon" aria-hidden="true">
            <svg width="28" height="20" viewBox="0 0 28 20" fill="none" stroke="currentColor" stroke-width="1.5">
              {#if preset.id === "player-top"}
                <rect x="1" y="1" width="26" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
                <rect x="1" y="11" width="8" height="8" rx="1.5" />
                <rect x="11" y="11" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
              {:else if preset.id === "player-top-library-right"}
                <rect x="1" y="1" width="26" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
                <rect x="1" y="11" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
                <rect x="19" y="11" width="8" height="8" rx="1.5" />
              {:else if preset.id === "player-bottom"}
                <rect x="1" y="1" width="8" height="8" rx="1.5" />
                <rect x="11" y="1" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
                <rect x="1" y="11" width="26" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
              {:else if preset.id === "player-bottom-library-right"}
                <rect x="1" y="1" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
                <rect x="19" y="1" width="8" height="8" rx="1.5" />
                <rect x="1" y="11" width="26" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
              {:else if preset.id === "library-right"}
                <rect x="1" y="1" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
                <rect x="1" y="11" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
                <rect x="19" y="1" width="8" height="18" rx="1.5" />
              {:else}
                <rect x="1" y="1" width="8" height="18" rx="1.5" />
                <rect x="11" y="1" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.22" />
                <rect x="11" y="11" width="16" height="8" rx="1.5" fill="currentColor" fill-opacity="0.12" />
              {/if}
            </svg>
          </span>
          <span class="layout-preset-text">
            <span class="layout-preset-name">{preset.label}</span>
            <span class="layout-preset-desc">{preset.desc}</span>
          </span>
        </button>
      {/each}
    </div>
    <div class="layout-menu-foot">
      <button
        type="button"
        class="layout-reset"
        onclick={resetLayout}
        title="배치·크기·패널 표시를 기본값으로 되돌립니다"
      >기본값으로 초기화</button>
      <span class="layout-menu-hint">스플리터를 끌어 크기 조절 · 두 번 클릭하면 초기화</span>
    </div>
  </div>
</div>

<style>
  .panel-toggles {
    position: relative;
    display: flex;
    align-items: center;
    gap: 1px;
    flex: none;
  }

  .pt-btn {
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #7c8da2;
    transition: background 0.12s, color 0.12s, box-shadow 0.12s;
  }

  .pt-btn:hover {
    background: #1a2430;
    color: #fff;
  }

  .pt-btn.off {
    color: var(--accent);
    background: rgba(255, 164, 43, 0.13);
    box-shadow: inset 0 0 0 1px rgba(255, 164, 43, 0.35);
  }

  .pt-btn.layout-btn.open {
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    box-shadow: 0 4px 12px rgba(255, 122, 24, 0.3);
  }

  .panel-toggles.overlay {
    gap: 2px;
    padding: 3px;
    border-radius: 999px;
    background: rgba(10, 14, 19, 0.78);
    border: 1px solid rgba(255, 255, 255, 0.1);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.4);
    backdrop-filter: blur(8px);
  }

  .panel-toggles.overlay .pt-btn {
    width: 24px;
    height: 22px;
    border-radius: 999px;
    color: #a8b9cc;
  }

  .panel-toggles.overlay .pt-btn:hover {
    background: rgba(255, 164, 43, 0.16);
    color: #ffd08a;
  }

  .panel-toggles.overlay .pt-btn.layout-btn.open {
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
  }

  .layout-menu {
    position: fixed;
    inset: auto;
    margin: 0;
    width: 268px;
    max-width: calc(100vw - 16px);
    height: auto;
    padding: 10px;
    border: 1px solid #2a3644;
    border-radius: 12px;
    background: #121922;
    color: var(--text);
    box-shadow: 0 16px 40px rgba(0, 0, 0, 0.55);
    overflow: visible;
    font-size: 12px;
  }

  .layout-menu:not(:popover-open) {
    display: none;
  }

  .layout-menu-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 2px 4px 8px;
  }

  .layout-menu-title {
    font-size: 12.5px;
    font-weight: 700;
    color: #e9eef5;
  }

  .layout-menu-current {
    flex: none;
    padding: 2px 7px;
    border-radius: 999px;
    background: rgba(255, 164, 43, 0.14);
    border: 1px solid rgba(255, 164, 43, 0.35);
    color: #ffd08a;
    font-size: 10px;
    font-weight: 700;
  }

  .layout-menu-current.custom {
    background: #1a2430;
    border-color: #2a394a;
    color: #b6c3d3;
  }

  .layout-presets {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .layout-preset {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 7px 8px;
    border-radius: 9px;
    border: 1px solid #202b37;
    background: #0d1217;
    text-align: left;
    transition: background 0.12s, border-color 0.12s, box-shadow 0.12s;
  }

  .layout-preset:hover {
    background: #141d27;
    border-color: #34465a;
  }

  .layout-preset.active {
    background: rgba(255, 164, 43, 0.09);
    border-color: rgba(255, 164, 43, 0.55);
    box-shadow: inset 0 0 0 1px rgba(255, 164, 43, 0.15);
  }

  .layout-preset-icon {
    flex: none;
    display: grid;
    place-items: center;
    color: #7c8da2;
  }

  .layout-preset.active .layout-preset-icon {
    color: var(--accent);
  }

  .layout-preset-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .layout-preset-name {
    font-size: 12px;
    font-weight: 700;
    color: #e9eef5;
  }

  .layout-preset-desc {
    font-size: 10px;
    line-height: 1.35;
    color: #8b9bb0;
    white-space: normal;
  }

  .layout-menu-foot {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 9px;
    padding-top: 9px;
    border-top: 1px solid #1e2936;
  }

  .layout-reset {
    align-self: flex-start;
    height: 26px;
    padding: 0 10px;
    border-radius: 7px;
    background: #18222d;
    border: 1px solid #2a394a;
    color: #c6d2e0;
    font-size: 11px;
    font-weight: 600;
    transition: background 0.12s, border-color 0.12s, color 0.12s;
  }

  .layout-reset:hover {
    background: #1f2c3a;
    border-color: rgba(255, 164, 43, 0.45);
    color: #ffd08a;
  }

  .layout-menu-hint {
    font-size: 10px;
    line-height: 1.4;
    color: #7c8da2;
    white-space: normal;
  }
</style>
