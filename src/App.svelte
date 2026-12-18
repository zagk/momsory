<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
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
  import PanelToggles from "./components/PanelToggles.svelte";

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

  /** Bottom-right corner resize grip: native SouthEast resize loop. */
  function startCornerResize(event: PointerEvent) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    void getCurrentWindow()
      .startResizeDragging("SouthEast")
      .catch(() => {});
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
  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.min(100, Math.round((progress.scanned / progress.total) * 100));
  });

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
    {#if player.skin}
      <div class="stage-toggles">
        <PanelToggles variant="overlay" />
      </div>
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

  {#if player.state.scanning && player.state.queue.length > 0}
    {@const progress = player.state.scanProgress}
    <div class="scan-banner" role="status" aria-live="polite" data-tauri-drag-region="true">
      <span class="scan-banner-label">
        {scanPercent !== null ? `음악을 불러오는 중… ${scanPercent}%` : "음악을 불러오는 중…"}
      </span>
      <span class="scan-bar" class:determinate={scanPercent !== null}>
        <i style={scanPercent !== null ? `width:${scanPercent}%` : undefined}></i>
      </span>
      {#if progress && progress.total > 0}
        <span class="scan-banner-count">{progress.scanned} / {progress.total}곡</span>
      {/if}
      <button
        type="button"
        class="scan-banner-cancel"
        onclick={() => void player.cancelScan()}
        title="스캔을 멈추고 지금까지 읽은 곡만 유지합니다"
      >스캔 취소</button>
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

  <button
    type="button"
    class="window-resize-grip"
    onpointerdown={startCornerResize}
    aria-label="창 크기 조절 (오른쪽 아래)"
    title="드래그하여 창 크기 조절"
  >
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
      <path d="M11 3 3 11M11 6.5 6.5 11M11 10 10 11" />
    </svg>
  </button>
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
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
    min-height: 0;
  }

  .stage-toggles {
    position: absolute;
    top: 5px;
    right: 5px;
    z-index: 40;
  }

  .scan-banner {
    position: fixed;
    top: 10px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 96;
    display: flex;
    align-items: center;
    gap: 9px;
    max-width: min(560px, calc(100vw - 40px));
    padding: 6px 8px 6px 12px;
    border-radius: 999px;
    background: rgba(10, 14, 19, 0.92);
    border: 1px solid rgba(255, 255, 255, 0.1);
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.45);
    backdrop-filter: blur(10px);
    color: #d7e2ef;
    font-size: 11px;
  }

  .scan-banner-label {
    flex: none;
    font-weight: 600;
    white-space: nowrap;
  }

  .scan-banner .scan-bar {
    width: 110px;
    height: 5px;
    border-radius: 999px;
    overflow: hidden;
    background: #1a2633;
    position: relative;
  }

  .scan-banner .scan-bar > i {
    position: absolute;
    inset: 0 auto 0 0;
    width: 34%;
    border-radius: 999px;
    background: linear-gradient(90deg, var(--accent), var(--accent-2));
    animation: scan-banner-slide 1.2s ease-in-out infinite;
  }

  .scan-banner .scan-bar.determinate > i {
    animation: none;
  }

  @keyframes scan-banner-slide {
    0% {
      transform: translateX(-110%);
    }
    100% {
      transform: translateX(310%);
    }
  }

  .scan-banner-count {
    flex: none;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #93a4b8;
    white-space: nowrap;
  }

  .scan-banner-cancel {
    flex: none;
    height: 22px;
    padding: 0 9px;
    border-radius: 999px;
    background: #1a2430;
    border: 1px solid #2a394a;
    color: #ffd08a;
    font-size: 10px;
    font-weight: 600;
  }

  .scan-banner-cancel:hover {
    border-color: rgba(255, 164, 43, 0.55);
    background: #202c3a;
  }

  .window-resize-grip {
    position: fixed;
    right: 0;
    bottom: 0;
    width: 22px;
    height: 22px;
    z-index: 130;
    display: grid;
    place-items: end;
    padding: 0 4px 4px 0;
    color: #73859a;
    opacity: 0.6;
    cursor: nwse-resize;
    touch-action: none;
    transition: opacity 0.12s, color 0.12s;
  }

  .window-resize-grip:hover {
    opacity: 1;
    color: #ffd08a;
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
