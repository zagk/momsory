<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { fileExtension } from "../lib/format";
  import CoverImage from "./CoverImage.svelte";
  import VisualizerHost from "./VisualizerHost.svelte";

  const track = $derived(player.state.currentTrack);

  const statusLabel = $derived(
    player.state.status === "playing"
      ? "재생 중"
      : player.state.status === "paused"
        ? "일시정지"
        : track
          ? "정지"
          : "대기",
  );

  const formatBadge = $derived(track ? fileExtension(track.fileName) : "");

  const folder = $derived.by(() => {
    if (!track) return "";
    const parts = track.relativePath.split("/");
    parts.pop();
    return parts.join(" / ");
  });
</script>

{#if player.state.error}
  <div class="error-banner" role="alert">
    <span class="error-text">{player.state.error}</span>
    <button onclick={() => player.dismissError()} aria-label="오류 닫기">✕</button>
  </div>
{/if}

<section class="now-playing" data-tauri-drag-region="true">
  <div class="np-topbar" data-tauri-drag-region="true">
    <button
      type="button"
      class="np-delete"
      onclick={() => void player.promptDeleteTrack(track, player.state.currentIndex)}
      disabled={!track || player.state.currentIndex === null}
      aria-label="현재 곡 삭제"
      title="현재 곡 삭제 (삭제 시 확인·휴지통 설정을 따릅니다)"
    >
      <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14M10 10v6M14 10v6" />
      </svg>
      삭제
    </button>
    <div class="np-topbar-drag" data-tauri-drag-region="true" aria-hidden="true"></div>
    <div class="np-win-controls">
      <button
        type="button"
        class="np-win-btn"
        onclick={() => void player.minimizeWindow()}
        aria-label="창 최소화"
        title="최소화"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M1 5h8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
        </svg>
      </button>
      <button
        type="button"
        class="np-win-btn np-win-close"
        onclick={() => void player.closeWindow()}
        aria-label="창 닫기"
        title="창 닫기 (종료 시 트레이 설정에 따라 트레이로 숨김 / 종료)"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
          <path d="M1.5 1.5l7 7M8.5 1.5l-7 7" />
        </svg>
      </button>
    </div>
  </div>

  <div class="np-art" class:spinning={player.state.status === "playing" && !track?.coverPath} data-tauri-drag-region="true">
    {#if track?.coverPath}
      <div class="cover-art" data-tauri-drag-region="true">
        <CoverImage path={track.coverPath} alt={`${track.title} 커버`} dragRegion={true} />
      </div>
    {:else}
      <div class="vinyl" data-tauri-drag-region="true">
        <div class="vinyl-label" data-tauri-drag-region="true">M</div>
      </div>
    {/if}
  </div>

  <div class="np-info" data-tauri-drag-region="true">
    <div class="np-status" data-tauri-drag-region="true">
      <span
        class="status-dot"
        class:playing={player.state.status === "playing"}
        class:paused={player.state.status === "paused"}
        data-tauri-drag-region="true"
      ></span>
      {statusLabel}
      {#if formatBadge}
        <span class="badge" data-tauri-drag-region="true">{formatBadge}</span>
      {/if}
    </div>

    {#if track}
      <h1 class="np-title" title={track.title} data-tauri-drag-region="true">{track.title}</h1>
      <p class="np-artist" data-tauri-drag-region="true">
        {track.artist ?? "알 수 없는 아티스트"}{#if track.album}<span class="sep" data-tauri-drag-region="true">•</span>{track.album}{/if}
      </p>
      <p class="np-file" title={track.path} data-tauri-drag-region="true">
        {#if folder}<span class="folder" data-tauri-drag-region="true">{folder}/</span>{/if}{track.fileName}
      </p>
    {:else if player.state.queue.length > 0}
      <h1 class="np-title muted" data-tauri-drag-region="true">재생할 곡을 선택하세요</h1>
      <p class="np-artist" data-tauri-drag-region="true">왼쪽 라이브러리나 아래 재생목록에서 곡을 클릭하면 바로 재생됩니다.</p>
    {:else if player.state.scanning}
      <h1 class="np-title muted" data-tauri-drag-region="true">라이브러리를 불러오는 중…</h1>
      <p class="np-artist" data-tauri-drag-region="true">
        {#if player.state.scanProgress && player.state.scanProgress.total > 0}
          저장된 음악 폴더를 스캔하고 있습니다. {player.state.scanProgress.scanned} / {player.state.scanProgress.total}곡
          ({Math.round((player.state.scanProgress.scanned / player.state.scanProgress.total) * 100)}%)
        {:else}
          저장된 음악 폴더를 백그라운드에서 스캔하고 있습니다. 곧 재생목록이 채워집니다.
        {/if}
      </p>
    {:else}
      <h1 class="np-title muted" data-tauri-drag-region="true">음악 폴더를 추가해보세요</h1>
      <p class="np-artist" data-tauri-drag-region="true">
        옵션에서 음악 폴더를 추가하거나 창으로 끌어다 놓으면 오디오 파일과 커버 이미지를 자동으로 찾습니다.
      </p>
    {/if}
  </div>

  <div class="np-spectrum" data-tauri-drag-region="true">
    <VisualizerHost />
  </div>
</section>

<style>
  .now-playing {
    position: relative;
    flex: none;
    display: flex;
    align-items: center;
    gap: 22px;
    padding: 36px 24px 22px;
    background: linear-gradient(135deg, #141b24 0%, #10161d 55%, #12161c 100%);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .np-topbar {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    height: 30px;
    z-index: 3;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 6px 0 12px;
  }

  .np-topbar-drag {
    flex: 1;
    align-self: stretch;
  }

  .np-delete {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 22px;
    padding: 0 8px;
    border-radius: 6px;
    color: #93a4b8;
    font-size: 10.5px;
    font-weight: 600;
    transition: background 0.12s, color 0.12s;
  }

  .np-delete:hover:not(:disabled) {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.14);
  }

  .np-delete:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .np-win-controls {
    flex: none;
    display: flex;
    align-items: center;
    gap: 1px;
  }

  .np-win-btn {
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #7c8da2;
    transition: background 0.12s, color 0.12s;
  }

  .np-win-btn:hover {
    background: #1a2430;
    color: #fff;
  }

  .np-win-close:hover {
    background: rgba(255, 112, 112, 0.18);
    color: #ff9b9b;
  }

  .now-playing::after {
    content: "";
    position: absolute;
    right: -70px;
    top: -90px;
    width: 280px;
    height: 280px;
    background: radial-gradient(circle, rgba(255, 164, 43, 0.13), transparent 65%);
    pointer-events: none;
  }

  .np-art {
    flex: none;
    width: 112px;
    height: 112px;
  }

  .vinyl {
    width: 112px;
    height: 112px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: repeating-radial-gradient(circle at 50% 50%, #171d24 0 2px, #0d1115 2px 5px);
    border: 1px solid #2a3440;
    box-shadow:
      inset 0 0 0 6px rgba(0, 0, 0, 0.3),
      0 10px 28px rgba(0, 0, 0, 0.45);
    animation: spin 9s linear infinite;
    animation-play-state: paused;
  }

  .np-art.spinning .vinyl {
    animation-play-state: running;
  }

  .cover-art {
    width: 112px;
    height: 112px;
    border-radius: 14px;
    overflow: hidden;
    border: 1px solid #2e3a48;
    box-shadow: 0 10px 26px rgba(0, 0, 0, 0.45);
  }

  .vinyl-label {
    width: 40px;
    height: 40px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-family: var(--mono);
    font-weight: 800;
    font-size: 15px;
    box-shadow: 0 0 0 3px #0d1116;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .vinyl {
      animation: none;
    }
  }

  .np-info {
    position: relative;
    z-index: 1;
    flex: 1;
    min-width: 0;
  }

  .np-status {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.09em;
    color: var(--accent);
  }

  .status-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--dim);
  }

  .status-dot.playing {
    background: #56d98b;
    box-shadow: 0 0 8px rgba(86, 217, 139, 0.7);
  }

  .status-dot.paused {
    background: var(--accent);
    box-shadow: 0 0 8px rgba(255, 164, 43, 0.6);
  }

  .badge {
    margin-left: 6px;
    font-family: var(--mono);
    font-size: 9.5px;
    font-weight: 600;
    letter-spacing: 0.06em;
    color: #9fb0c4;
    background: #1c2632;
    border: 1px solid #2a3746;
    border-radius: 4px;
    padding: 1px 6px;
  }

  .np-title {
    margin: 6px 0 2px;
    font-size: 26px;
    font-weight: 700;
    line-height: 1.2;
    letter-spacing: -0.02em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .np-title.muted {
    color: #9aa8ba;
    font-weight: 600;
    font-size: 22px;
  }

  .np-artist {
    margin: 0;
    color: #b6c3d3;
    font-size: 14px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .sep {
    margin: 0 8px;
    color: var(--dim);
  }

  .np-file {
    margin: 9px 0 0;
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .folder {
    color: #7b8a9d;
  }

  .np-spectrum {
    position: relative;
    z-index: 1;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .error-banner {
    position: fixed;
    left: 50%;
    bottom: 64px;
    transform: translateX(-50%);
    z-index: 50;
    max-width: min(72vw, 680px);
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 9px 12px 9px 14px;
    border-radius: 10px;
    background: rgba(64, 20, 22, 0.96);
    border: 1px solid rgba(255, 112, 112, 0.5);
    color: #ffc9c9;
    font-size: 12.5px;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.5);
  }

  .error-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .error-banner button {
    flex: none;
    color: #ffc9c9;
    font-size: 12px;
    opacity: 0.8;
  }

  .error-banner button:hover {
    opacity: 1;
  }

  @media (max-width: 1080px) {
    .np-spectrum {
      display: none;
    }
  }

  @media (max-width: 980px) {
    .now-playing {
      gap: 16px;
      padding: 18px;
    }

    .np-art,
    .vinyl,
    .cover-art {
      width: 88px;
      height: 88px;
    }

    .np-title {
      font-size: 21px;
    }
  }
</style>
