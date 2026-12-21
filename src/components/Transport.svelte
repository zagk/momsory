<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { formatTime } from "../lib/format";
  import { showRangeTooltip, sliderTooltip } from "../lib/slider-tooltip.svelte";

  let dragging = $state(false);
  let dragValue = $state(0);
  let volumeInputEl: HTMLInputElement | undefined = $state();

  const queueLength = $derived(player.state.queue.length);
  const hasTrack = $derived(player.state.currentTrack !== null);
  const isPlaying = $derived(player.state.status === "playing");
  const canSeek = $derived(hasTrack && player.state.status !== "stopped" && player.durationMs > 0);
  const canNext = $derived(
    player.state.currentIndex !== null &&
      (player.state.currentIndex + 1 < queueLength || player.state.repeatMode === "all"),
  );

  const repeatTitle = $derived(
    player.state.repeatMode === "off"
      ? "반복: 꺼짐"
      : player.state.repeatMode === "all"
        ? "반복: 전체"
        : "반복: 한 곡",
  );

  const replayGainTitle = $derived(
    player.state.replayGain === "off"
      ? "ReplayGain: 꺼짐"
      : player.state.replayGain === "track"
        ? "ReplayGain: 트랙 단위"
        : "ReplayGain: 앨범 단위",
  );

  const displayPosition = $derived(dragging ? dragValue : player.positionMs);
  const seekValue = $derived(dragging ? dragValue : player.positionMs);
  const seekFill = $derived.by(() => {
    if (dragging) {
      return player.durationMs > 0 ? Math.min(100, (dragValue / player.durationMs) * 100) : 0;
    }
    return player.progress * 100;
  });

  function onSeekInput(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    dragging = true;
    dragValue = Number(input.value);
    showRangeTooltip(input, formatTime(dragValue));
  }

  async function onSeekChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const value = Number(input.value);
    dragging = false;
    sliderTooltip.hide(180);
    await player.seek(value);
  }

  function onVolumeInput(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const volume = Number(input.value);
    player.setVolume(volume);
    showRangeTooltip(input, String(Math.round(volume * 100)));
  }

  // Mouse wheel over the volume slider: one notch (100 delta) = 1% volume.
  // Small trackpad deltas accumulate until they reach a notch.
  let volumeWheelAccum = 0;
  function onVolumeWheel(event: WheelEvent) {
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 40 : event.deltaMode === 2 ? 800 : 1;
    volumeWheelAccum += event.deltaY * unit;
    const steps = Math.trunc(volumeWheelAccum / 100);
    if (steps === 0) return;
    volumeWheelAccum -= steps * 100;
    const next = Math.min(
      1,
      Math.max(0, Math.round((player.state.volume - steps * 0.01) * 100) / 100),
    );
    player.setVolume(next);
    showRangeTooltip(volumeInputEl, String(Math.round(next * 100)));
    sliderTooltip.hide(900);
  }

  function toggleMute() {
    player.toggleMute();
    showRangeTooltip(volumeInputEl, String(Math.round(player.state.volume * 100)));
    sliderTooltip.hide(850);
  }
</script>

<section class="transport">
  <div class="seek-row">
    <span class="time">{formatTime(displayPosition)}</span>
    <input
      class="seek"
      type="range"
      min="0"
      max={Math.max(1, player.durationMs)}
      step="100"
      value={seekValue}
      disabled={!canSeek}
      oninput={onSeekInput}
      onchange={onSeekChange}
      aria-label="재생 위치"
      style={`--fill:${seekFill}%`}
    />
    <span class="time">{formatTime(player.durationMs)}</span>
  </div>

  <div class="controls-row">
    <div class="transport-buttons">
      <button class="icon-btn" onclick={() => player.prev()} disabled={queueLength === 0} aria-label="이전 곡" title="이전 곡">
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <rect x="5" y="5" width="2.6" height="14" rx="1" />
          <path d="M19 6.2v11.6a.8.8 0 0 1-1.25.66L9 12.66a.8.8 0 0 1 0-1.32l8.75-5.8A.8.8 0 0 1 19 6.2z" />
        </svg>
      </button>

      <button
        class="play-btn"
        onclick={() => player.togglePlay()}
        disabled={queueLength === 0}
        aria-label={isPlaying ? "일시정지" : "재생"}
        title={isPlaying ? "일시정지 (Space)" : "재생 (Space)"}
      >
        {#if isPlaying}
          <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <rect x="6" y="5" width="4.2" height="14" rx="1.2" />
            <rect x="13.8" y="5" width="4.2" height="14" rx="1.2" />
          </svg>
        {:else}
          <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <path d="M8 5.6v12.8a.9.9 0 0 0 1.4.75l9.5-6.4a.9.9 0 0 0 0-1.5l-9.5-6.4A.9.9 0 0 0 8 5.6z" />
          </svg>
        {/if}
      </button>

      <button class="icon-btn" onclick={() => player.next()} disabled={!canNext} aria-label="다음 곡" title="다음 곡">
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <rect x="16.4" y="5" width="2.6" height="14" rx="1" />
          <path d="M5 6.2v11.6a.8.8 0 0 0 1.25.66l8.75-5.8a.8.8 0 0 0 0-1.32l-8.75-5.8A.8.8 0 0 0 5 6.2z" />
        </svg>
      </button>

      <button
        class="icon-btn"
        onclick={() => player.stop()}
        disabled={player.state.status === "stopped"}
        aria-label="정지"
        title="정지"
      >
        <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <rect x="5" y="5" width="14" height="14" rx="2" />
        </svg>
      </button>
    </div>

    <div class="right-controls">
      <div class="modes">
        <button
          class="mode-btn"
          class:active={player.state.shuffle}
          onclick={() => player.toggleShuffle()}
          aria-pressed={player.state.shuffle}
          aria-label="셔플"
          title={player.state.shuffle ? "셔플: 켜짐" : "셔플: 꺼짐"}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M16 3h5v5" />
            <path d="M4 20 21 3" />
            <path d="M21 16v5h-5" />
            <path d="M15 15l6 6" />
            <path d="M4 4l5 5" />
          </svg>
        </button>

        <button
          class="mode-btn"
          class:active={player.state.repeatMode !== "off"}
          onclick={() => player.cycleRepeat()}
          aria-label={repeatTitle}
          title={repeatTitle}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m17 2 4 4-4 4" />
            <path d="M3 11v-1a4 4 0 0 1 4-4h14" />
            <path d="m7 22-4-4 4-4" />
            <path d="M21 13v1a4 4 0 0 1-4 4H3" />
          </svg>
          {#if player.state.repeatMode === "one"}
            <span class="one-badge" aria-hidden="true">1</span>
          {/if}
        </button>

        <button
          class="mode-btn"
          class:active={player.eqOpen}
          onclick={() => player.toggleEqPanel()}
          aria-pressed={player.eqOpen}
          aria-label="이퀄라이저"
          title="이퀄라이저"
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3" />
            <path d="M2 17h4M10 11h4M18 9h4" />
          </svg>
        </button>

        <button
          class="mode-btn"
          class:active={player.state.replayGain !== "off"}
          onclick={() => player.cycleReplayGain()}
          aria-label={replayGainTitle}
          title={`${replayGainTitle} (클릭하여 전환)`}
        >
          <span class="rg-text" aria-hidden="true">RG</span>
          {#if player.state.replayGain !== "off"}
            <span class="rg-badge" aria-hidden="true">
              {player.state.replayGain === "track" ? "T" : "A"}
            </span>
          {/if}
        </button>
      </div>

      <span class="divider" aria-hidden="true"></span>

      <div class="volume">
        <button class="icon-btn small" onclick={toggleMute} aria-label="음소거" title="음소거">
          {#if player.state.volume <= 0}
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M11 5 6.5 9H3v6h3.5L11 19z" fill="currentColor" stroke="none" />
              <path d="m16 9 5 6M21 9l-5 6" />
            </svg>
          {:else}
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M11 5 6.5 9H3v6h3.5L11 19z" fill="currentColor" stroke="none" />
              <path d="M15.5 8.5a5 5 0 0 1 0 7M18 6a8.5 8.5 0 0 1 0 12" />
            </svg>
          {/if}
        </button>
        <input
          class="volume-slider"
          bind:this={volumeInputEl}
          type="range"
          min="0"
          max="1"
          step="0.01"
          value={player.state.volume}
          oninput={onVolumeInput}
          onchange={() => sliderTooltip.hide(180)}
          onblur={() => sliderTooltip.hide(0)}
          onwheel={onVolumeWheel}
          aria-label="볼륨"
          title="볼륨 (마우스 휠로도 조절)"
          style={`--fill:${player.state.volume * 100}%`}
        />
        <span class="vol-value">{Math.round(player.state.volume * 100)}</span>
      </div>
    </div>
  </div>
</section>

<style>
  .transport {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 16px 22px 14px;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .seek-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .time {
    flex: none;
    min-width: 44px;
    text-align: center;
    font-family: var(--mono);
    font-size: 11.5px;
    color: var(--muted);
  }

  .seek {
    flex: 1;
  }

  .controls-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
  }

  .transport-buttons {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .icon-btn {
    width: 38px;
    height: 38px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 10px;
    background: #17202a;
    border: 1px solid #222e3b;
    color: #b9c6d6;
    transition: background 0.15s, color 0.15s, transform 0.1s;
  }

  .icon-btn:hover:not(:disabled) {
    background: #1f2b39;
    color: #fff;
  }

  .icon-btn:active:not(:disabled) {
    transform: scale(0.95);
  }

  .icon-btn.small {
    width: 32px;
    height: 32px;
    border-radius: 8px;
  }

  .play-btn {
    width: 50px;
    height: 50px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    box-shadow:
      0 8px 22px rgba(255, 122, 24, 0.3),
      inset 0 1px 0 rgba(255, 255, 255, 0.35);
    transition: filter 0.15s, transform 0.1s;
  }

  .play-btn:hover:not(:disabled) {
    filter: brightness(1.06);
  }

  .play-btn:active:not(:disabled) {
    transform: scale(0.95);
  }

  .right-controls {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }

  .modes {
    display: flex;
    align-items: center;
    gap: 5px;
  }

  .mode-btn {
    position: relative;
    width: 34px;
    height: 34px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 9px;
    background: #121922;
    border: 1px solid #1f2935;
    color: #8492a3;
    transition: background 0.15s, color 0.15s, border-color 0.15s;
  }

  .mode-btn:hover {
    color: #fff;
    background: #1a2431;
  }

  .mode-btn.active {
    color: var(--accent);
    border-color: rgba(255, 164, 43, 0.45);
    background: var(--accent-soft);
  }

  .one-badge {
    position: absolute;
    right: 5px;
    bottom: 2px;
    font-family: var(--mono);
    font-size: 8px;
    font-weight: 700;
    color: var(--accent);
  }

  .rg-text {
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.02em;
  }

  .rg-badge {
    position: absolute;
    right: 3px;
    bottom: 2px;
    font-family: var(--mono);
    font-size: 7.5px;
    font-weight: 700;
    color: var(--accent);
  }

  .divider {
    width: 1px;
    height: 24px;
    background: #263140;
    flex: none;
  }

  .volume {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .volume-slider {
    width: 120px;
  }

  .vol-value {
    min-width: 26px;
    text-align: right;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--muted);
  }

  @media (max-width: 1020px) {
    .transport {
      padding: 14px 16px 12px;
    }

    .volume-slider {
      width: 88px;
    }

    .right-controls {
      gap: 9px;
    }
  }

  @media (max-width: 900px) {
    .volume-slider {
      width: 64px;
    }

    .divider {
      display: none;
    }
  }
</style>
