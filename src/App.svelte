<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { player } from "./lib/player.svelte";
  import { api } from "./lib/ipc/api";
  import Sidebar from "./components/Sidebar.svelte";
  import NowPlaying from "./components/NowPlaying.svelte";
  import Equalizer from "./components/Equalizer.svelte";
  import Transport from "./components/Transport.svelte";
  import Playlist from "./components/Playlist.svelte";
  import SkinRenderer from "./components/skin/SkinRenderer.svelte";
  import SkinEditor from "./components/skin/SkinEditor.svelte";
  import PluginPanel from "./components/PluginPanel.svelte";
  import UpdateDialog from "./components/UpdateDialog.svelte";
  import OptionsPanel from "./components/OptionsPanel.svelte";
  import TrackColorMenu from "./components/TrackColorMenu.svelte";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";

  onMount(() => {
    void player.init();
  });

  // Local high-resolution clock for interpolating the playback position between
  // the position anchors Rust sends (~10 Hz).
  $effect(() => {
    let raf = 0;
    const tick = () => {
      player.now = performance.now();
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });

  function isTypingTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    const tag = target.tagName;
    return (
      tag === "INPUT" ||
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      target.isContentEditable
    );
  }

  // ---- Resizable library pane (drag the right edge of the sidebar) ----
  const MIN_LIB_WIDTH = 220;
  const MAX_LIB_WIDTH = 560;
  const DEFAULT_LIB_WIDTH = 310;
  let resizing = $state(false);
  /** Width shown while dragging; null = use the persisted state width. */
  let dragWidth = $state<number | null>(null);
  let resizeStop: (() => void) | null = null;
  const sidebarWidth = $derived(dragWidth ?? player.state.libraryWidth);

  function startResize(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    resizeStop?.();
    const startX = event.clientX;
    const startWidth = sidebarWidth;
    dragWidth = startWidth;
    resizing = true;
    const onMove = (ev: PointerEvent) => {
      const next = Math.min(
        MAX_LIB_WIDTH,
        Math.max(MIN_LIB_WIDTH, Math.round(startWidth + ev.clientX - startX)),
      );
      dragWidth = next;
    };
    const finish = (save: boolean) => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      resizeStop = null;
      const finalWidth = dragWidth;
      dragWidth = null;
      resizing = false;
      if (save && finalWidth !== null && finalWidth !== startWidth) {
        void player.setLibraryWidth(finalWidth);
      }
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    resizeStop = () => finish(false);
  }

  function resetLibraryWidth() {
    void player.setLibraryWidth(DEFAULT_LIB_WIDTH);
  }

  onDestroy(() => resizeStop?.());

  function handleKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "q") {
      event.preventDefault();
      void api.quitApp();
      return;
    }
    if (event.code === "Space" && !event.repeat && !isTypingTarget(event.target)) {
      event.preventDefault();
      void player.togglePlay();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div
  class="app"
  class:resizing={resizing}
  data-skin={player.state.activeSkin}
  data-chrome={player.skin?.skin.chrome ?? "default"}
  style={`grid-template-columns:${player.state.libraryHidden
    ? "minmax(0, 1fr)"
    : `${sidebarWidth}px minmax(0, 1fr)`};`}
>
  {#if !player.state.libraryHidden}
    <div class="sidebar-col">
      <Sidebar />
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div
        class="lib-resizer"
        class:dragging={resizing}
        role="separator"
        aria-orientation="vertical"
        aria-label="라이브러리 창 너비 조절"
        aria-valuemin={MIN_LIB_WIDTH}
        aria-valuemax={MAX_LIB_WIDTH}
        aria-valuenow={Math.round(sidebarWidth)}
        title="드래그하여 라이브러리 창 너비 조절 · 더블클릭으로 초기화 (220~560px)"
        onpointerdown={startResize}
        ondblclick={resetLibraryWidth}
      ></div>
    </div>
  {/if}
  <main class="stage">
    {#if player.skin}
      <SkinRenderer bundle={player.skin} />
    {:else}
      <NowPlaying />
    {/if}
    {#if player.eqOpen}
      <Equalizer />
    {/if}
    {#if !player.skin}
      <Transport />
    {/if}
    {#if !player.state.playlistHidden}
      <Playlist />
    {/if}
  </main>

  {#if player.dragActive}
    <div class="drop-overlay" aria-hidden="true">
      <div class="drop-box">
        <div class="drop-icon">＋</div>
        <div class="drop-title">여기에 폴더를 놓아 재생목록에 추가</div>
        <div class="drop-sub">
          폴더를 재귀적으로 스캔하고, 폴더 안의 커버 이미지(cover/folder/front 등)를 자동으로 인식합니다
        </div>
      </div>
    </div>
  {/if}

  {#if player.notice}
    <div class="notice" role="status">{player.notice}</div>
  {/if}

  {#if player.editorOpen}
    <SkinEditor />
  {/if}

  {#if player.pluginPanelOpen}
    <PluginPanel />
  {/if}

  {#if player.optionsOpen}
    <OptionsPanel />
  {/if}

  {#if player.updaterOpen}
    <UpdateDialog />
  {/if}

  <TrackColorMenu />
  <ConfirmDialog />

  <div class="panel-dock" role="group" aria-label="패널 표시 전환">
    <button
      type="button"
      class="dock-btn"
      class:off={player.state.libraryHidden}
      onclick={() => void player.setLibraryHidden(!player.state.libraryHidden)}
      aria-pressed={player.state.libraryHidden}
      aria-label={player.state.libraryHidden ? "라이브러리 보이기" : "라이브러리 숨기기"}
      title={player.state.libraryHidden ? "라이브러리 보이기" : "라이브러리 숨기기"}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="2.5" />
        <path d="M9 4v16M5.6 8.5h1M5.6 12h1M5.6 15.5h1" />
      </svg>
    </button>
    <span class="dock-sep" aria-hidden="true"></span>
    <button
      type="button"
      class="dock-btn"
      class:off={player.state.playlistHidden}
      onclick={() => void player.setPlaylistHidden(!player.state.playlistHidden)}
      aria-pressed={player.state.playlistHidden}
      aria-label={player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
      title={player.state.playlistHidden ? "재생목록 보이기" : "재생목록 숨기기"}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="2.5" />
        <path d="M7 9h10M7 12.5h10M7 16h6" />
      </svg>
    </button>
  </div>
</div>

<style>
  .app {
    display: grid;
    grid-template-columns: 310px minmax(0, 1fr);
    gap: 14px;
    height: 100vh;
    padding: 14px;
  }

  .app.resizing {
    cursor: col-resize;
  }

  .app.resizing * {
    cursor: col-resize !important;
  }

  .sidebar-col {
    position: relative;
    display: flex;
    min-width: 0;
    min-height: 0;
  }

  .lib-resizer {
    position: absolute;
    top: 0;
    bottom: 0;
    right: -10px;
    width: 12px;
    z-index: 25;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: col-resize;
    touch-action: none;
  }

  .lib-resizer::after {
    content: "";
    width: 3px;
    height: 46px;
    border-radius: 999px;
    background: #273341;
    transition: background 0.12s, height 0.12s, box-shadow 0.12s;
  }

  .lib-resizer:hover::after,
  .lib-resizer.dragging::after {
    background: var(--accent);
    height: 64px;
    box-shadow: 0 0 10px rgba(255, 164, 43, 0.55);
  }

  .stage {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
    min-height: 0;
  }

  .drop-overlay {
    position: fixed;
    inset: 10px;
    z-index: 100;
    display: grid;
    place-items: center;
    border-radius: 18px;
    border: 2px dashed rgba(255, 164, 43, 0.8);
    background: rgba(8, 11, 15, 0.78);
    backdrop-filter: blur(5px);
    pointer-events: none;
  }

  .drop-box {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 30px 40px;
    text-align: center;
  }

  .panel-dock {
    position: fixed;
    left: 50%;
    bottom: 8px;
    transform: translateX(-50%);
    z-index: 80;
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 4px;
    border-radius: 999px;
    background: rgba(10, 14, 19, 0.84);
    border: 1px solid rgba(255, 255, 255, 0.09);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
    backdrop-filter: blur(10px);
  }

  .dock-btn {
    width: 30px;
    height: 28px;
    display: grid;
    place-items: center;
    border-radius: 999px;
    color: #8ea0b5;
    transition: color 0.12s, background 0.12s, box-shadow 0.12s;
  }

  .dock-btn:hover {
    color: #ffd08a;
    background: rgba(255, 164, 43, 0.12);
  }

  .dock-btn.off {
    color: var(--accent);
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px rgba(255, 164, 43, 0.35);
  }

  .dock-sep {
    width: 1px;
    height: 16px;
    background: rgba(255, 255, 255, 0.1);
  }

  .drop-icon {
    width: 54px;
    height: 54px;
    display: grid;
    place-items: center;
    border-radius: 16px;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-size: 28px;
    font-weight: 700;
    box-shadow: 0 12px 30px rgba(255, 122, 24, 0.35);
  }

  .drop-title {
    font-size: 19px;
    font-weight: 700;
    color: #ffe2b8;
  }

  .drop-sub {
    font-size: 12.5px;
    color: #9fb0c4;
  }

  .notice {
    position: fixed;
    left: 50%;
    bottom: 22px;
    transform: translateX(-50%);
    z-index: 60;
    padding: 9px 16px;
    border-radius: 10px;
    background: rgba(18, 44, 31, 0.96);
    border: 1px solid rgba(86, 217, 139, 0.45);
    color: #b9f3d0;
    font-size: 12.5px;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.5);
    pointer-events: none;
    white-space: nowrap;
    max-width: 80vw;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  @media (max-width: 940px) {
    .app {
      gap: 10px;
      padding: 10px;
    }

    .stage {
      gap: 10px;
    }
  }
</style>
