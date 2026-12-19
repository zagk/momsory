<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { LAYOUT_PRESETS, canHidePlaylist, presetLabel } from "../lib/layout";

  let { variant = "bar" }: { variant?: "bar" | "overlay" } = $props();

  let layoutBtnEl: HTMLButtonElement | undefined = $state();

  const activePreset = $derived(player.state.layout.preset);
  const activePresetLabel = $derived(presetLabel(activePreset));
  const layoutOpen = $derived(player.layoutMenuRequest !== null);
  /** 기본 / 라이브러리 오른쪽: playlist stacks under the fixed-height player, so hiding it would stretch/shrink the skin. */
  const playlistHideDisabled = $derived(!canHidePlaylist(player.state.layout));

  function openLayoutMenu() {
    if (player.layoutMenuRequest) {
      player.closeLayoutMenu();
      return;
    }
    const rect = layoutBtnEl?.getBoundingClientRect();
    player.requestLayoutMenu(
      rect ? rect.right : window.innerWidth - 48,
      rect ? rect.bottom : 44,
    );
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
    disabled={playlistHideDisabled}
    onclick={() => {
      if (!playlistHideDisabled) void player.setPlaylistHidden(!player.state.playlistHidden);
    }}
    aria-pressed={player.state.playlistHidden}
    aria-label={playlistHideDisabled ? "이 레이아웃에서는 재생목록을 숨길 수 없습니다" : player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
    title={playlistHideDisabled ? "이 레이아웃에서는 재생목록 숨기기 비활성화 (플레이어 높이/스킨 찌그러짐 방지)" : player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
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
    onclick={openLayoutMenu}
    aria-haspopup="dialog"
    aria-expanded={layoutOpen}
    aria-label="화면 레이아웃"
    title={`화면 레이아웃 · 현재: ${LAYOUT_PRESETS.some((preset) => preset.id === activePreset) ? activePresetLabel : "사용자 지정"}`}
  >
    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M3 10h18M10 10v10" />
    </svg>
  </button>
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

  .pt-btn:disabled {
    opacity: 0.32;
    cursor: not-allowed;
    pointer-events: none;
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
</style>
