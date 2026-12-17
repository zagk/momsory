<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../lib/ipc/api";
  import { player } from "../lib/player.svelte";
  import type { UpdateInfo, UpdateProgress } from "../lib/ipc/types";

  type Phase =
    | "checking"
    | "uptodate"
    | "available"
    | "downloading"
    | "installing"
    | "done"
    | "error";

  let phase = $state<Phase>("checking");
  let currentVersion = $state("");
  let update = $state<UpdateInfo | null>(null);
  let progress = $state<UpdateProgress | null>(null);
  let error = $state<string | null>(null);
  let checkButton: HTMLButtonElement | undefined = $state();
  let unlisten: (() => void) | undefined;

  const busy = $derived(phase === "downloading" || phase === "installing" || phase === "checking");
  const percent = $derived.by(() => {
    if (!progress || progress.phase !== "downloading") return null;
    if (!progress.total || progress.total <= 0) return null;
    return Math.min(100, Math.round((progress.downloaded / progress.total) * 100));
  });
  const downloadedLabel = $derived.by(() => {
    if (!progress) return "";
    const mb = (bytes: number) => `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return progress.total
      ? `${mb(progress.downloaded)} / ${mb(progress.total)}`
      : mb(progress.downloaded);
  });
  const dateLabel = $derived.by(() => {
    if (!update?.date) return null;
    const date = new Date(update.date * 1000);
    if (Number.isNaN(date.getTime())) return null;
    return date.toLocaleString("ko-KR", {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  });

  function message(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  async function check() {
    phase = "checking";
    error = null;
    update = null;
    progress = null;
    try {
      currentVersion = await api.appVersion();
      const found = await api.checkUpdate();
      if (found) {
        update = found;
        phase = "available";
      } else {
        phase = "uptodate";
      }
    } catch (err) {
      error = message(err);
      phase = "error";
    }
  }

  async function install() {
    if (!update) return;
    error = null;
    progress = { phase: "downloading", downloaded: 0, total: null };
    phase = "downloading";
    try {
      await api.installUpdate();
      // Windows exits into the installer inside `install_update`; reaching
      // this point means the installer was not launched (other platform).
      phase = "done";
    } catch (err) {
      error = message(err);
      phase = "error";
    }
  }

  function close() {
    if (phase === "downloading" || phase === "installing") return;
    player.closeUpdater();
  }

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    }
  }

  onMount(() => {
    void (async () => {
      try {
        unlisten = await api.onUpdaterProgress((event) => {
          progress = event;
          if (event.phase === "installing") phase = "installing";
        });
      } catch {
        // Progress events are optional; the install call still reports errors.
      }
      await check();
    })();
    return () => unlisten?.();
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="update-overlay" role="dialog" aria-modal="true" aria-label="자동 업데이트">
  <section class="update-card">
    <header class="update-head">
      <div class="update-heading">
        <span class="update-badge">UPDATE</span>
        <h2 class="update-title">자동 업데이트</h2>
      </div>
      <button
        class="update-close"
        onclick={close}
        disabled={phase === "downloading" || phase === "installing"}
        aria-label="업데이트 창 닫기"
        title={phase === "downloading" || phase === "installing" ? "설치가 끝날 때까지 닫을 수 없습니다" : "닫기"}
      >✕</button>
    </header>

    <div class="update-body">
      {#if phase === "checking"}
        <div class="update-state" role="status" aria-live="polite">
          <span class="update-spinner" aria-hidden="true"></span>
          <p class="update-lead">업데이트 확인 중…</p>
          <p class="update-sub">
            현재 버전 <code>{currentVersion ? `v${currentVersion}` : "…"}</code>
          </p>
        </div>
      {:else if phase === "uptodate"}
        <div class="update-state" role="status" aria-live="polite">
          <div class="update-icon ok" aria-hidden="true">✓</div>
          <p class="update-lead">최신 버전을 사용 중입니다</p>
          <p class="update-sub">
            현재 버전 <code class="update-current">v{currentVersion}</code>
          </p>
          <p class="update-note">새 버전이 배포되면 이 창에서 바로 설치할 수 있습니다.</p>
        </div>
      {:else if phase === "available" && update}
        <div class="update-state">
          <div class="update-icon new" aria-hidden="true">↑</div>
          <p class="update-lead">
            새 버전 <code class="update-version">v{update.version}</code> 사용 가능
          </p>
          <p class="update-sub">
            현재 버전 <code>v{update.currentVersion || currentVersion}</code>
            {#if dateLabel}<span class="update-dot">·</span> 게시 {dateLabel}{/if}
          </p>
          {#if update.notes}
            <div class="update-notes">{update.notes}</div>
          {/if}
          <p class="update-note">
            서명이 확인된 설치 파일만 설치됩니다. 설치는 몇 초 정도 걸리며, 완료 후 앱이 자동으로 다시 시작됩니다.
          </p>
        </div>
      {:else if phase === "downloading" || phase === "installing"}
        <div class="update-state" role="status" aria-live="polite">
          <p class="update-lead">
            {phase === "installing" ? "설치 프로그램을 실행하는 중…" : "업데이트 다운로드 중…"}
          </p>
          <div
            class="update-progress"
            class:indeterminate={percent === null}
            role="progressbar"
            aria-label="업데이트 다운로드 진행률"
            aria-valuemin="0"
            aria-valuemax="100"
            aria-valuenow={percent ?? undefined}
          >
            <span class="update-progress-fill" style={`width:${percent ?? 100}%`}></span>
          </div>
          <p class="update-sub">
            {#if phase === "installing"}
              서명 확인 완료 · 잠시만 기다려 주세요
            {:else}
              {percent !== null ? `${percent}%` : "다운로드 중"}
              {#if downloadedLabel}<span class="update-dot">·</span> {downloadedLabel}{/if}
            {/if}
          </p>
          <p class="update-note">설치가 끝나면 앱이 자동으로 다시 시작됩니다.</p>
        </div>
      {:else if phase === "done"}
        <div class="update-state" role="status">
          <div class="update-icon ok" aria-hidden="true">✓</div>
          <p class="update-lead">업데이트 설치 준비가 끝났습니다</p>
          <p class="update-note">앱을 다시 시작하면 새 버전이 적용됩니다.</p>
        </div>
      {:else if phase === "error"}
        <div class="update-state">
          <div class="update-icon err" aria-hidden="true">!</div>
          <p class="update-lead">업데이트할 수 없습니다</p>
          <p class="update-error" role="alert">{error}</p>
          <p class="update-note left">
            배포 주소는 <code>src-tauri/tauri.conf.json</code>의 <code>plugins.updater.endpoints</code>에서
            설정하며, 테스트/사내 미러는 <code>MOMSORY_UPDATER_ENDPOINT</code> 환경 변수로 바꿀 수 있습니다.
          </p>
        </div>
      {/if}
    </div>

    <footer class="update-actions">
      {#if phase === "checking"}
        <button class="update-btn" onclick={close}>닫기</button>
      {:else if phase === "uptodate"}
        <button class="update-btn" bind:this={checkButton} onclick={() => void check()}>다시 확인</button>
        <button class="update-btn primary" onclick={close}>닫기</button>
      {:else if phase === "available" && update}
        <button class="update-btn" onclick={close}>나중에</button>
        <button class="update-btn primary" onclick={() => void install()}>지금 설치</button>
      {:else if phase === "downloading" || phase === "installing"}
        <button class="update-btn" disabled>설치 중…</button>
      {:else if phase === "done"}
        <button class="update-btn primary" onclick={close}>닫기</button>
      {:else if phase === "error"}
        <button class="update-btn" onclick={close}>닫기</button>
        <button class="update-btn primary" onclick={() => void check()}>다시 확인</button>
      {/if}
    </footer>
  </section>
</div>

<style>
  .update-overlay {
    position: fixed;
    inset: 0;
    z-index: 220;
    display: grid;
    place-items: center;
    padding: 20px;
    background: rgba(5, 8, 12, 0.72);
    backdrop-filter: blur(4px);
  }

  .update-card {
    width: min(460px, 100%);
    max-height: calc(100vh - 40px);
    display: flex;
    flex-direction: column;
    border-radius: 16px;
    background: #111821;
    border: 1px solid #273443;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
    overflow: hidden;
  }

  .update-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px;
    border-bottom: 1px solid #1b2531;
    background: linear-gradient(180deg, #151e29, #111821);
  }

  .update-heading {
    display: flex;
    align-items: center;
    gap: 9px;
  }

  .update-badge {
    padding: 2px 7px;
    border-radius: 999px;
    background: var(--accent-soft);
    border: 1px solid rgba(255, 164, 43, 0.4);
    color: var(--accent);
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 700;
    letter-spacing: 0.08em;
  }

  .update-title {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
  }

  .update-close {
    width: 28px;
    height: 28px;
    display: grid;
    place-items: center;
    border-radius: 8px;
    color: #93a4b8;
    font-size: 13px;
  }

  .update-close:hover:not(:disabled) {
    background: #1c2632;
    color: #fff;
  }

  .update-body {
    padding: 18px 18px 8px;
    overflow-y: auto;
  }

  .update-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 8px;
    padding: 4px 0 10px;
  }

  .update-lead {
    margin: 0;
    font-size: 14px;
    font-weight: 700;
    color: #eef3f9;
  }

  .update-lead code,
  .update-sub code {
    font-family: var(--mono);
    font-size: 0.92em;
    color: var(--accent);
  }

  .update-sub {
    margin: 0;
    color: #9fb0c4;
    font-size: 12px;
  }

  .update-note {
    margin: 2px 0 0;
    color: #7f90a4;
    font-size: 11.5px;
    line-height: 1.6;
  }

  .update-note code {
    font-family: var(--mono);
    font-size: 10.5px;
    color: #b9c6d6;
    background: #0c1218;
    border: 1px solid #1e2935;
    border-radius: 4px;
    padding: 0 3px;
  }

  .update-note.left {
    align-self: stretch;
    text-align: left;
  }

  .update-dot {
    margin: 0 3px;
    color: #55657a;
  }

  .update-icon {
    width: 38px;
    height: 38px;
    display: grid;
    place-items: center;
    border-radius: 12px;
    font-size: 17px;
    font-weight: 700;
  }

  .update-icon.ok {
    background: rgba(86, 217, 139, 0.14);
    border: 1px solid rgba(86, 217, 139, 0.4);
    color: #7de3a6;
  }

  .update-icon.new {
    background: rgba(255, 164, 43, 0.14);
    border: 1px solid rgba(255, 164, 43, 0.45);
    color: var(--accent);
  }

  .update-icon.err {
    background: rgba(255, 112, 112, 0.13);
    border: 1px solid rgba(255, 112, 112, 0.4);
    color: var(--danger);
  }

  .update-spinner {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    border: 3px solid #223040;
    border-top-color: var(--accent);
    animation: update-spin 0.85s linear infinite;
  }

  @keyframes update-spin {
    to {
      transform: rotate(360deg);
    }
  }

  .update-notes {
    width: 100%;
    max-height: 150px;
    overflow-y: auto;
    margin-top: 4px;
    padding: 10px 12px;
    text-align: left;
    white-space: pre-wrap;
    word-break: break-word;
    border-radius: 10px;
    background: #0c1218;
    border: 1px solid #1d2835;
    color: #c6d2e0;
    font-size: 12px;
    line-height: 1.6;
    user-select: text;
  }

  .update-progress {
    width: 100%;
    height: 8px;
    margin-top: 4px;
    border-radius: 999px;
    background: #1a2431;
    overflow: hidden;
  }

  .update-progress-fill {
    display: block;
    height: 100%;
    border-radius: 999px;
    background: linear-gradient(90deg, var(--accent), var(--accent-2));
    transition: width 0.15s linear;
  }

  .update-progress.indeterminate .update-progress-fill {
    width: 40%;
    animation: update-slide 1.15s ease-in-out infinite;
  }

  @keyframes update-slide {
    0% {
      margin-left: -40%;
    }
    100% {
      margin-left: 100%;
    }
  }

  .update-error {
    width: 100%;
    margin: 2px 0 0;
    padding: 9px 11px;
    border-radius: 9px;
    background: rgba(255, 112, 112, 0.09);
    border: 1px solid rgba(255, 112, 112, 0.3);
    color: #ffb3b3;
    font-size: 11.5px;
    line-height: 1.55;
    word-break: break-word;
    text-align: left;
    user-select: text;
  }

  .update-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 16px 15px;
  }

  .update-btn {
    height: 32px;
    padding: 0 14px;
    border-radius: 9px;
    background: #1a2430;
    border: 1px solid #2a3747;
    color: #c6d2e0;
    font-size: 12.5px;
    font-weight: 600;
  }

  .update-btn:hover:not(:disabled) {
    background: #212d3b;
    color: #fff;
  }

  .update-btn.primary {
    background: linear-gradient(135deg, #ffb43a, #ff7a18);
    border-color: transparent;
    color: #1a1208;
  }

  .update-btn.primary:hover:not(:disabled) {
    filter: brightness(1.06);
    color: #1a1208;
  }
</style>
