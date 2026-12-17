<script lang="ts">
  import { onMount } from "svelte";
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

<div class="app">
  <Sidebar />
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
    <Playlist />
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
</div>

<style>
  .app {
    display: grid;
    grid-template-columns: 310px minmax(0, 1fr);
    gap: 14px;
    height: 100vh;
    padding: 14px;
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
      grid-template-columns: 250px minmax(0, 1fr);
      gap: 10px;
      padding: 10px;
    }

    .stage {
      gap: 10px;
    }
  }
</style>
