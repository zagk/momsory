<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { LogicalSize } from "@tauri-apps/api/dpi";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { player } from "./lib/player.svelte";
  import { api } from "./lib/ipc/api";
  import {
    paletteCssVars,
    resolveChromeTheme,
    type ChromePreviewState,
  } from "./lib/chrome";
  import type { LayoutConfig, LayoutNode, PanelId } from "./lib/layout";
  import {
    FALLBACK_SHAPE,
    analyzeAlphaMask,
    maskPayload,
    shapeGripPosition,
    shapeVisualStyle,
    windowShapePayload,
    type MaskGeometry,
    type WindowShapePayload,
  } from "./lib/skin/shape";
  import type { SkinShape } from "./lib/skin/types";
  import {
    MIN_PLAYLIST_WIDTH,
    MIN_STAGE_WIDTH,
    MIN_WINDOW_HEIGHT,
    MIN_WINDOW_WIDTH,
    requiredWindowWidthForPanel,
  } from "./lib/layout";
  import Sidebar from "./components/Sidebar.svelte";
  import NowPlaying from "./components/NowPlaying.svelte";
  import Equalizer from "./components/Equalizer.svelte";
  import Transport from "./components/Transport.svelte";
  import Playlist from "./components/Playlist.svelte";
  import DockLayout from "./components/DockLayout.svelte";
  import SkinRenderer from "./components/skin/SkinRenderer.svelte";
  import SkinEditor from "./components/skin/SkinEditor.svelte";
  import PluginPanel from "./components/PluginPanel.svelte";
  import UpdateDialog from "./components/UpdateDialog.svelte";
  import OptionsPanel from "./components/OptionsPanel.svelte";
  import TrackColorMenu from "./components/TrackColorMenu.svelte";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";
  import PanelToggles from "./components/PanelToggles.svelte";
  import LayoutMenu from "./components/LayoutMenu.svelte";
  import type { SkinElement } from "./lib/skin/types";

  const NATIVE_STAGE_ACTIONS = [
    "ui.toggleLibrary",
    "ui.togglePlaylist",
    "ui.openLayout",
  ] as const;

  function collectNativeStageActions(elements: SkinElement[], found: Set<string>) {
    for (const element of elements) {
      if (element.type === "Button" && element.action.startsWith("ui.")) {
        found.add(element.action);
      } else if (element.type === "Container") {
        collectNativeStageActions(element.children, found);
      }
    }
  }

  function hasNativeStageControls(elements: SkinElement[]): boolean {
    const found = new Set<string>();
    collectNativeStageActions(elements, found);
    return NATIVE_STAGE_ACTIONS.every((action) => found.has(action));
  }

  const nativeStageControls = $derived(
    player.skin ? hasNativeStageControls(player.skin.skin.elements) : false,
  );

  // Live draft palette from the standalone Skin Maker window; cleared when
  // that window closes or saves.
  let chromePreview = $state<ChromePreviewState | null>(null);

  // ---- Whole-window skin shape (native region + CSS mask + shape-aware grip) ----
  let viewport = $state({ w: 0, h: 0 });
  let effectiveShape = $state<SkinShape | null>(null);
  let shapeMask = $state<MaskGeometry | null>(null);
  let shapeSeq = 0;

  async function applyNativeShape(payload: WindowShapePayload | null) {
    try {
      await api.setWindowShape(payload);
    } catch {
      // Plain browser preview (no Tauri IPC) or window closing.
    }
  }

  $effect(() => {
    const bundle = player.skin;
    const declared = bundle?.skin.shape ?? null;
    const seq = ++shapeSeq;
    let cancelled = false;
    void (async () => {
      if (!declared) {
        effectiveShape = null;
        shapeMask = null;
        await applyNativeShape(null);
        return;
      }
      if (declared.type === "mask") {
        effectiveShape = declared;
        shapeMask = null;
        try {
          if (!bundle) throw new Error("스킨 번들이 없습니다.");
          const geometry = await analyzeAlphaMask(bundle, declared.resource);
          if (cancelled || seq !== shapeSeq) return;
          shapeMask = geometry;
          await applyNativeShape(maskPayload(geometry));
        } catch {
          if (cancelled || seq !== shapeSeq) return;
          effectiveShape = FALLBACK_SHAPE;
          shapeMask = null;
          await applyNativeShape(windowShapePayload(FALLBACK_SHAPE));
        }
        return;
      }
      effectiveShape = declared;
      shapeMask = null;
      const payload = windowShapePayload(declared);
      if (payload) await applyNativeShape(payload);
    })();
    return () => {
      cancelled = true;
    };
  });

  const grip = $derived(
    effectiveShape && viewport.w > 0 && viewport.h > 0
      ? shapeGripPosition(effectiveShape, viewport.w, viewport.h, shapeMask)
      : null,
  );
  const gripStyle = $derived(
    grip
      ? `left:${(grip.x - 11).toFixed(1)}px;top:${(grip.y - 11).toFixed(1)}px;right:auto;bottom:auto;`
      : "",
  );

  onMount(() => {
    void player.init();
    const updateViewport = () => {
      viewport = { w: window.innerWidth, h: window.innerHeight };
    };
    updateViewport();
    window.addEventListener("resize", updateViewport);
    const unlisteners: UnlistenFn[] = [];
    let disposed = false;
    const register = <T,>(event: string, handler: (payload: T) => void) => {
      void listen<T>(event, (message) => handler(message.payload))
        .then((fn) => {
          if (disposed) fn();
          else unlisteners.push(fn);
        })
        .catch(() => {});
    };
    register<ChromePreviewState | null>("skin-editor:palette", (payload) => {
      chromePreview = payload ?? null;
    });
    register<{ id: string; name: string }>("skin-editor:saved", (saved) => {
      void (async () => {
        try {
          await player.setSkin(saved.id);
          if (saved.name) player.showNotice(`스킨 저장 완료: ${saved.name} (${saved.id})`);
        } finally {
          chromePreview = null;
        }
      })();
    });
    return () => {
      disposed = true;
      window.removeEventListener("resize", updateViewport);
      for (const unlisten of unlisteners) unlisten();
    };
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

  /** Commits a splitter drag / double-click reset into the versioned layout. */
  function changeLayout(root: LayoutNode, preset: string) {
    void player.setLayout({ ...player.state.layout, root, preset });
  }

  /**
   * Minimum window width that keeps the playlist at least 560px wide and the
   * player stage unclipped (560px floor or the active skin's authored width,
   * e.g. Modern template / saved Modern Copy 768px). Fixed row siblings such as the 310px library and dock
   * spacing for the current layout are added. Default layout: Modern and
   * 560px skins need 900px, 768px Modern Copy needs 1120px; player-top presets need 900px
   * so the playlist stays 560px beside the library.
   */
  function minimumWindowWidth(layout: LayoutConfig): number {
    const playerMinWidth = Math.max(
      MIN_STAGE_WIDTH,
      player.skin?.skin.size.width ?? 0,
    );
    return Math.max(
      MIN_WINDOW_WIDTH,
      requiredWindowWidthForPanel(layout, "player", playerMinWidth),
      requiredWindowWidthForPanel(layout, "playlist", MIN_PLAYLIST_WIDTH),
    );
  }
  const windowMinWidth = $derived(minimumWindowWidth(player.state.layout));
  let appliedMinWidth = 0;
  let pendingMinWidth = 0;
  let syncingMinSize = false;
  let pendingGrowWidth = 0;
  let growingWindow = false;

  /**
   * Grows the window while a splitter drag previews a wider library so the
   * playlist/player column (and active skin) never shrinks below its minimum
   * mid-drag. Only grows, never shrinks; the released layout updates min size.
   */
  function growWindowForPreview(targetWidth: number) {
    if (targetWidth <= window.innerWidth) return;
    pendingGrowWidth = Math.max(pendingGrowWidth, targetWidth);
    if (growingWindow) return;
    growingWindow = true;
    void (async () => {
      try {
        while (pendingGrowWidth > window.innerWidth) {
          const target = pendingGrowWidth;
          const height = Math.max(MIN_WINDOW_HEIGHT, Math.round(window.innerHeight));
          await getCurrentWindow().setSize(new LogicalSize(target, height));
          if (pendingGrowWidth === target) pendingGrowWidth = 0;
        }
      } catch {
        // Window API unavailable (plain browser preview) or window is closing.
      } finally {
        growingWindow = false;
      }
    })();
  }

  function previewLayout(root: LayoutNode) {
    const target = minimumWindowWidth({ ...player.state.layout, root });
    growWindowForPreview(target);
  }

  async function syncWindowMinWidth() {
    if (syncingMinSize) return;
    syncingMinSize = true;
    try {
      while (pendingMinWidth !== appliedMinWidth) {
        const target = pendingMinWidth;
        const win = getCurrentWindow();
        await win.setMinSize(new LogicalSize(target, MIN_WINDOW_HEIGHT));
        appliedMinWidth = target;
        if (window.innerWidth < target) {
          await win.setSize(
            new LogicalSize(
              target,
              Math.max(MIN_WINDOW_HEIGHT, Math.round(window.innerHeight)),
            ),
          );
        }
      }
    } catch {
      // Window API unavailable (plain browser preview) or window is closing.
    } finally {
      syncingMinSize = false;
    }
  }

  $effect(() => {
    const target = windowMinWidth;
    if (target === pendingMinWidth) return;
    pendingMinWidth = target;
    void syncWindowMinWidth();
  });

  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.min(100, Math.round((progress.scanned / progress.total) * 100));
  });

  /** App chrome theme: saved skin (preset / derived / custom), overridden live by the Skin Maker draft. */
  const savedChromeTheme = $derived(resolveChromeTheme(player.skin?.skin ?? null));
  const chromeTheme = $derived.by(() => {
    if (!chromePreview) return savedChromeTheme;
    const palette = chromePreview.palette;
    return {
      mode: chromePreview.mode,
      palette,
      style: palette ? paletteCssVars(palette) : "",
    };
  });
  const shapeStyle = $derived(
    effectiveShape ? shapeVisualStyle(effectiveShape, player.skin) : "",
  );
  const appStyle = $derived([chromeTheme.style, shapeStyle].filter(Boolean).join(";"));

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
  data-skin={player.state.activeSkin}
  data-chrome={chromeTheme.mode}
  style={appStyle}
>
  <DockLayout layout={player.state.layout} onchange={changeLayout} onpreview={previewLayout}>
    {#snippet panel(id)}
      {#if id === "library"}
        <Sidebar />
      {:else if id === "player"}
        <div class="dock-player">
          {#if player.skin}
            <SkinRenderer bundle={player.skin} />
            {#if player.eqOpen}
              <Equalizer />
            {/if}
          {:else}
            <div class="player-card">
              <NowPlaying />
              {#if player.eqOpen}
                <Equalizer />
              {/if}
              <Transport />
            </div>
          {/if}
          {#if player.skin && !nativeStageControls}
            <div class="stage-toggles">
              <PanelToggles variant="overlay" />
            </div>
          {/if}
        </div>
      {:else}
        <Playlist />
      {/if}
    {/snippet}
  </DockLayout>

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

  <LayoutMenu />
  <TrackColorMenu />
  <ConfirmDialog />

  <button
    type="button"
    class="window-resize-grip"
    style={gripStyle}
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
    --dock-gap: 14px;
    display: flex;
    height: 100vh;
    min-width: 0;
    padding: 14px;
  }

  .dock-player {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: var(--dock-gap, 14px);
  }

  /* Modern UI: Now Playing + Equalizer + Transport are one docked player
     panel instead of separate floating cards. The Now Playing area grows to
     fill a dragged-taller player leaf while the transport stays at its bottom. */
  .player-card {
    position: relative;
    flex: 1 1 auto;
    min-width: 0;
    min-height: min-content;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: linear-gradient(135deg, #141b24 0%, #10161d 55%, #12161c 100%);
    overflow: hidden;
  }

  .player-card > :global(.now-playing) {
    flex: 1 1 auto;
    border: 0;
    border-radius: 0;
    background: transparent;
  }

  .player-card > :global(.transport) {
    flex: none;
    border: 0;
    border-top: 1px solid var(--border-soft);
    border-radius: 0;
    background: transparent;
  }

  .player-card > :global(.eq-panel) {
    border: 0;
    border-top: 1px solid var(--border-soft);
    border-radius: 0;
    background: rgba(8, 12, 17, 0.34);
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
      --dock-gap: 10px;
      padding: 10px;
    }
  }
</style>
