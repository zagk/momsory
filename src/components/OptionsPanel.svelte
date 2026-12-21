<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "../lib/ipc/api";
  import { player } from "../lib/player.svelte";
  import type { AppearanceScope } from "../lib/ipc/types";
  import { showRangeTooltip, sliderTooltip } from "../lib/slider-tooltip.svelte";

  const APPEARANCE_SCOPES: { id: AppearanceScope; label: string }[] = [
    { id: "library", label: "라이브러리" },
    { id: "playlist", label: "재생목록" },
  ];

  function formatNumber(value: number): string {
    return Number.isInteger(value) ? String(value) : value.toFixed(1);
  }

  let version = $state("");
  let folderBusy = $state(false);
  let clearBusy = $state(false);
  let storageBusy = $state(false);
  let deleteSkinBusy = $state(false);

  const activeSkinInfo = $derived(
    player.state.skins.find((item) => item.id === player.state.activeSkin) ?? null,
  );

  const scanning = $derived(player.state.scanning || player.scanning);
  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.min(100, Math.round((progress.scanned / progress.total) * 100));
  });

  async function deleteActiveSkin() {
    const skin = activeSkinInfo;
    if (!skin || skin.builtIn || deleteSkinBusy) return;
    if (player.state.confirmDelete) {
      const ok = await player.askConfirm({
        title: "스킨 삭제",
        message: `“${skin.name}” 스킨을 삭제할까요?`,
        detail: "스킨 폴더를 Windows 휴지통으로 이동합니다 (휴지통에서 복원 가능).",
        note: "현재 적용 중인 스킨이면 기본(Modern) UI로 전환됩니다.",
        confirmLabel: "삭제",
        cancelLabel: "취소",
        tone: "danger",
      });
      if (!ok) return;
    }
    deleteSkinBusy = true;
    try {
      await player.deleteSkin(skin.id);
    } finally {
      deleteSkinBusy = false;
    }
  }

  async function removeSource(path: string) {
    if (player.state.confirmDelete) {
      const ok = await player.askConfirm({
        title: "음악 폴더 제외",
        message: `“${path}” 폴더를 라이브러리에서 제거할까요?`,
        detail: "음악 파일은 삭제되지 않고 라이브러리에서만 제외됩니다.",
        confirmLabel: "라이브러리에서 제거",
        cancelLabel: "취소",
        tone: "normal",
      });
      if (!ok) return;
    }
    await player.removeSource(path);
  }

  async function togglePortable(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const enabled = input.checked;
    if (storageBusy || player.state.scanning || player.scanning) {
      input.checked = player.state.portable;
      return;
    }
    storageBusy = true;
    try {
      await player.setPortableStorage(enabled);
    } finally {
      storageBusy = false;
      input.checked = player.state.portable;
    }
  }

  const enabledPluginCount = $derived(
    player.state.plugins.filter((plugin) => plugin.enabled).length,
  );

  onMount(() => {
    void api
      .appVersion()
      .then((value) => {
        version = value;
      })
      .catch(() => {});
  });

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      player.closeOptions();
    }
  }

  async function addFolder() {
    if (folderBusy || scanning) return;
    folderBusy = true;
    try {
      await player.chooseFolder();
    } finally {
      folderBusy = false;
    }
  }

  async function removeAllSources() {
    if (clearBusy || folderBusy || scanning) return;
    if (player.state.sources.length === 0 && player.state.queue.length === 0) return;
    if (player.state.confirmDelete) {
      const ok = await player.askConfirm({
        title: "음악 폴더 모두 제거",
        message: "모든 음악 폴더와 곡을 라이브러리에서 제거할까요?",
        detail: "파일은 삭제되지 않고 라이브러리에서만 제외됩니다.",
        confirmLabel: "모두 제거",
        cancelLabel: "취소",
        tone: "normal",
      });
      if (!ok) return;
    }
    clearBusy = true;
    try {
      await player.removeAllSources();
    } finally {
      clearBusy = false;
    }
  }

  function openPlugins() {
    player.closeOptions();
    player.openPluginPanel();
  }

  function openSkinEditor() {
    player.closeOptions();
    player.openSkinEditor();
  }

  function openUpdater() {
    player.closeOptions();
    player.openUpdater();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="options-overlay">
  <div class="options-backdrop" role="presentation" onclick={() => player.closeOptions()}></div>
  <div class="options-card" role="dialog" aria-modal="true" aria-label="옵션">
    <header class="options-head">
      <div class="options-heading">
        <span class="options-badge">OPTIONS</span>
        <h2>옵션</h2>
      </div>
      <button
        class="options-close"
        onclick={() => player.closeOptions()}
        aria-label="옵션 닫기"
        title="닫기 (Esc)"
      >✕</button>
    </header>

    <div class="options-body">
      <!-- 음악 폴더 -->
      <section class="opt-section">
        <div class="opt-title-row">
          <h3>음악 폴더</h3>
          <div class="opt-title-actions">
            <button
              type="button"
              class="opt-remove-all"
              onclick={() => void removeAllSources()}
              disabled={clearBusy || folderBusy || scanning || (player.state.sources.length === 0 && player.state.queue.length === 0)}
              title="등록된 모든 음악 폴더와 곡을 라이브러리에서 제거합니다 (파일은 삭제하지 않음)"
            >모두 제거</button>
            <button
              type="button"
              class="opt-primary"
              onclick={() => void addFolder()}
              disabled={scanning || folderBusy || clearBusy}
              title="음악 폴더를 선택하면 하위 폴더의 오디오 파일을 모두 읽어 폴더별로 정리합니다"
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                <path d="M12 11v5M9.5 13.5h5" />
              </svg>
              {player.state.scanning
                ? scanPercent !== null
                  ? `불러오는 중… ${scanPercent}%`
                  : "불러오는 중…"
                : player.scanning
                  ? "불러오는 중…"
                  : "음악 폴더 추가"}
            </button>
          </div>
        </div>
        <p class="opt-desc">
          음악 폴더를 지정하면 하위 폴더까지 모든 오디오 파일을 자동으로 읽어 폴더별로 정리합니다.
          (mp3 · flac · wav · ogg · m4a · aac, 창으로 끌어다 놓아도 추가됩니다)
        </p>
        {#if player.state.scanning}
          {@const progress = player.state.scanProgress}
          <div class="opt-scan" role="status" aria-live="polite">
            <div class="opt-scan-head">
              <span class="opt-scan-label">
                {scanPercent !== null ? `음악을 불러오는 중… ${scanPercent}%` : "음악을 불러오는 중…"}
              </span>
              {#if progress && progress.total > 0}
                <span class="opt-scan-count">{progress.scanned} / {progress.total}곡</span>
              {/if}
              <button
                type="button"
                class="opt-scan-cancel"
                onclick={() => void player.cancelScan()}
                title="스캔을 멈추고 지금까지 읽은 곡만 유지합니다"
              >스캔 취소</button>
            </div>
            <span class="scan-bar" class:determinate={scanPercent !== null}>
              <i style={scanPercent !== null ? `width:${scanPercent}%` : undefined}></i>
            </span>
          </div>
        {/if}
        {#if player.state.sources.length === 0}
          <div class="source-empty">지정된 음악 폴더가 없습니다. “음악 폴더 추가”로 폴더를 선택하세요.</div>
        {:else}
          <ul class="source-list">
            {#each player.state.sources as source (source)}
              <li class="source-row">
                <span class="source-icon" aria-hidden="true">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                  </svg>
                </span>
                <span class="source-name" title={source}>{source}</span>
                <button
                  type="button"
                  class="source-remove"
                  onclick={() => void removeSource(source)}
                  aria-label={`${source} 음악 폴더 제외`}
                  title="이 음악 폴더와 곡을 라이브러리에서 제외 (파일은 삭제하지 않음)"
                >✕</button>
              </li>
            {/each}
          </ul>
        {/if}
        {#if player.state.sources.length > 0 || player.state.libraryTracks.length > 0}
          <div class="opt-meta">라이브러리 {player.state.libraryTracks.length}곡 · 음악 폴더 {player.state.sources.length}개</div>
        {/if}
      </section>

      <!-- 환경 설정 -->
      <section class="opt-section">
        <h3>환경 설정</h3>
        <label class="opt-switch-row" title="로그인할 때 momsory를 트레이에서 자동으로 시작합니다">
          <span class="opt-switch-text">
            <span class="opt-name">로그인 시 자동 시작</span>
            <span class="opt-sub">Windows 로그인 시 트레이에서 자동으로 시작합니다</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.autostart}
            onchange={(event) => player.setAutostart((event.currentTarget as HTMLInputElement).checked)}
          />
        </label>
        <label class="opt-switch-row" title="켜면 창을 닫을 때 종료하지 않고 Windows 트레이에 남습니다. 트레이 메뉴의 '종료'로 완전히 종료합니다. 끄면 트레이 아이콘을 제거하고 창을 닫을 때 바로 종료합니다">
          <span class="opt-switch-text">
            <span class="opt-name">종료 시 트레이</span>
            <span class="opt-sub">켜면 창을 닫아도 트레이에 남고 트레이의 '종료'로 완전히 종료합니다 · 끄면 창을 닫을 때 바로 종료합니다</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.state.closeToTray}
            onchange={(event) => void player.setCloseToTray((event.currentTarget as HTMLInputElement).checked)}
            aria-label="종료 시 트레이"
          />
        </label>
        <label class="opt-switch-row" title="켜면 곡·폴더를 삭제할 때 확인 메시지를 표시합니다. 끄면 확인 없이 바로 삭제합니다">
          <span class="opt-switch-text">
            <span class="opt-name">삭제 시 확인</span>
            <span class="opt-sub">삭제 전에 확인 메시지를 표시합니다 (기본 켜짐)</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.state.confirmDelete}
            onchange={(event) => void player.setConfirmDelete((event.currentTarget as HTMLInputElement).checked)}
            aria-label="삭제 시 확인"
          />
        </label>
        <label class="opt-switch-row" title="끄면 재생목록에서만 삭제합니다(파일 유지). 켜면 삭제 시 실제 곡·폴더 파일을 Windows 휴지통으로 이동합니다">
          <span class="opt-switch-text">
            <span class="opt-name">삭제 시 휴지통으로 이동</span>
            <span class="opt-sub">끄면 재생목록에서만 삭제 · 켜면 실제 파일을 Windows 휴지통으로 이동 (기본 꺼짐)</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.state.deleteToTrash}
            onchange={(event) => void player.setDeleteToTrash((event.currentTarget as HTMLInputElement).checked)}
            aria-label="삭제 시 휴지통으로 이동"
          />
        </label>
        <label class="opt-switch-row" title="추가한 음악 폴더를 감시해 파일이 추가·삭제·변경되면 재생목록에 자동 반영합니다">
          <span class="opt-switch-text">
            <span class="opt-name">폴더 변경 감시</span>
            <span class="opt-sub">음악 폴더의 파일 추가·삭제·변경을 감지해 자동으로 반영합니다</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.state.watchFolders}
            onchange={(event) => player.setWatchFolders((event.currentTarget as HTMLInputElement).checked)}
          />
        </label>
      </section>

      <!-- 화면 설정 -->
      <section class="opt-section">
        <div class="opt-title-row">
          <h3>화면 설정</h3>
          <button
            type="button"
            class="opt-btn opt-reset"
            onclick={() => player.resetAppearance()}
            title="라이브러리와 재생목록의 크기·색을 모두 기본값으로 되돌립니다"
          >기본값</button>
        </div>
        <p class="opt-desc">
          앨범(폴더) 제목과 노래 목록의 크기(px)·색, 썸네일 크기(%)를 라이브러리와 재생목록 각각 조절합니다.
          슬라이더를 <strong>두 번 클릭</strong>하면 그 값이 기본값으로 돌아갑니다.
        </p>
        <div class="appearance-grid">
          {#each APPEARANCE_SCOPES as item (item.id)}
            {@const a = player.state.appearance[item.id]}
            <div class="appearance-card" role="group" aria-label={`${item.label} 화면 설정`}>
              <div class="appearance-card-title">{item.label}</div>
              <label class="range-row">
                <span class="range-label">썸네일</span>
                <input
                  type="range"
                  min="60"
                  max="160"
                  step="5"
                  value={a.thumbnailScale}
                  oninput={(event) => {
                    const input = event.currentTarget as HTMLInputElement;
                    const value = Number(input.value);
                    player.setAppearance(item.id, { thumbnailScale: value });
                    showRangeTooltip(input, `${Math.round(value)}%`);
                  }}
                  onchange={() => sliderTooltip.hide(220)}
                  ondblclick={(event) => {
                    event.preventDefault();
                    player.resetAppearanceField(item.id, "thumbnailScale");
                  }}
                  aria-label={`${item.label} 썸네일 크기`}
                  title="더블클릭하면 기본값 100%로 초기화"
                />
                <output class="range-value">{Math.round(a.thumbnailScale)}%</output>
              </label>
              <label class="range-row">
                <span class="range-label">앨범 제목</span>
                <input
                  type="range"
                  min="10"
                  max="24"
                  step="0.5"
                  value={a.titleSize}
                  oninput={(event) => {
                    const input = event.currentTarget as HTMLInputElement;
                    const value = Number(input.value);
                    player.setAppearance(item.id, { titleSize: value });
                    showRangeTooltip(input, `${formatNumber(value)}px`);
                  }}
                  onchange={() => sliderTooltip.hide(220)}
                  ondblclick={(event) => {
                    event.preventDefault();
                    player.resetAppearanceField(item.id, "titleSize");
                  }}
                  aria-label={`${item.label} 앨범 제목 크기`}
                  title="더블클릭하면 기본값 13px로 초기화"
                />
                <output class="range-value">{formatNumber(a.titleSize)}px</output>
                <input
                  type="color"
                  class="color-input"
                  value={a.titleColor}
                  oninput={(event) => player.setAppearance(item.id, { titleColor: (event.currentTarget as HTMLInputElement).value })}
                  aria-label={`${item.label} 앨범 제목 색`}
                  title="앨범 제목 색"
                />
              </label>
              <label class="range-row">
                <span class="range-label">노래 목록</span>
                <input
                  type="range"
                  min="9"
                  max="22"
                  step="0.5"
                  value={a.trackSize}
                  oninput={(event) => {
                    const input = event.currentTarget as HTMLInputElement;
                    const value = Number(input.value);
                    player.setAppearance(item.id, { trackSize: value });
                    showRangeTooltip(input, `${formatNumber(value)}px`);
                  }}
                  onchange={() => sliderTooltip.hide(220)}
                  ondblclick={(event) => {
                    event.preventDefault();
                    player.resetAppearanceField(item.id, "trackSize");
                  }}
                  aria-label={`${item.label} 노래 목록 크기`}
                  title="더블클릭하면 기본값 12.5px로 초기화"
                />
                <output class="range-value">{formatNumber(a.trackSize)}px</output>
                <input
                  type="color"
                  class="color-input"
                  value={a.trackColor}
                  oninput={(event) => player.setAppearance(item.id, { trackColor: (event.currentTarget as HTMLInputElement).value })}
                  aria-label={`${item.label} 노래 목록 색`}
                  title="노래 목록 색"
                />
              </label>
            </div>
          {/each}
        </div>
      </section>

      <!-- 설정 저장 -->
      <section class="opt-section">
        <h3>설정 저장</h3>
        <label class="opt-switch-row" title="켜면 설정(settings.json)과 라이브러리(library-index.sqlite3)를 실행 파일이 있는 폴더에 저장합니다. 끄면 Windows 앱 데이터 폴더에 저장합니다">
          <span class="opt-switch-text">
            <span class="opt-name">실행 파일과 같은 폴더에 저장</span>
            <span class="opt-sub">설정과 라이브러리 인덱스를 실행 파일이 있는 폴더에 저장합니다 · 끄면 앱 데이터 폴더에 저장합니다</span>
          </span>
          <input
            type="checkbox"
            class="pref-switch"
            checked={player.state.portable}
            disabled={storageBusy || player.scanning || player.state.scanning}
            onchange={togglePortable}
            aria-label="실행 파일과 같은 폴더에 저장"
          />
        </label>
        <div class="storage-path">
          <span class="storage-badge" class:portable={player.state.portable}>
            {player.state.portable ? "실행 파일 폴더" : "앱 데이터 폴더"}
          </span>
          <code title={player.state.storageDir ?? ""}>{player.state.storageDir ?? "-"}</code>
        </div>
        <p class="opt-desc">
          켜면 현재 설정과 라이브러리 인덱스를 실행 파일 옆으로 복사해 휴대용으로 사용할 수 있습니다.
          사용자 스킨은 항상 실행 파일 옆 <code>skins/</code>, 플러그인은 Windows 앱 데이터 폴더에 보관합니다.
        </p>
      </section>

      <!-- 스킨 -->
      <section class="opt-section">
        <h3>스킨</h3>
        <div class="opt-row">
          <select
            class="opt-select"
            value={player.state.activeSkin}
            onchange={(event) => void player.setSkin((event.currentTarget as HTMLSelectElement).value)}
            aria-label="스킨 선택"
            title="플레이어 스킨 선택 (사용자 스킨은 실행 파일 옆 skins/<id>/ 폴더에 보관)"
          >
            {#each player.state.skins as item (item.id)}
              <option value={item.id}>{item.name}</option>
            {/each}
          </select>
          <button
            type="button"
            class="opt-btn"
            onclick={openSkinEditor}
            title="스킨 메이커 열기 (편집·제작, 별도 창)"
            aria-label="스킨 메이커 열기"
          >편집</button>
          <button
            type="button"
            class="opt-btn opt-btn-danger"
            onclick={() => void deleteActiveSkin()}
            disabled={!activeSkinInfo || activeSkinInfo.builtIn || deleteSkinBusy || folderBusy || clearBusy || storageBusy}
            title={activeSkinInfo?.builtIn
              ? "내장 스킨은 삭제할 수 없습니다"
              : activeSkinInfo
                ? "선택한 사용자 스킨 폴더를 Windows 휴지통으로 이동합니다"
                : "삭제할 사용자 스킨이 없습니다"}
            aria-label="스킨 삭제"
          >{deleteSkinBusy ? "삭제 중…" : "삭제"}</button>
        </div>
        <p class="opt-desc">
          스킨 메이커는 별도 창으로 열리며, 팔레트 색을 바꾸면 메인 창의 주변 UI에 실시간 미리보기가 적용됩니다.
          사용자 스킨 폴더는 실행 파일 옆 <code>skins/&lt;id&gt;/</code>에 저장되고, <code>삭제</code>는 스킨 폴더를 Windows 휴지통으로 이동합니다.
        </p>
      </section>

      <!-- 플러그인 · 업데이트 -->
      <section class="opt-section">
        <h3>플러그인 · 업데이트</h3>
        <div class="opt-entry-grid">
          <button
            type="button"
            class="opt-entry"
            onclick={openPlugins}
            title="WASM DSP · 시각화 플러그인 관리"
          >
            <span class="opt-entry-title">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
                <path d="M9 3v4M15 3v4M7 7h10v5a5 5 0 0 1-5 5 5 5 0 0 1-5-5zM12 17v4" />
              </svg>
              플러그인
            </span>
            <span class="opt-entry-meta">{enabledPluginCount}/{player.state.plugins.length} 사용</span>
          </button>
          <button
            type="button"
            class="opt-entry"
            onclick={openUpdater}
            title="새 버전 확인 및 자동 업데이트"
          >
            <span class="opt-entry-title">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 12a9 9 0 0 1-15.5 6.2M3 12a9 9 0 0 1 15.5-6.2" />
                <path d="M21 3v6h-6M3 21v-6h6" />
              </svg>
              업데이트
            </span>
            <span class="opt-entry-meta">{version ? `v${version}` : ""}</span>
          </button>
        </div>
        <p class="opt-desc opt-keys">
          <kbd>Space</kbd> 재생 / 일시정지 · <kbd>Ctrl+Q</kbd> 앱 완전 종료 · <kbd>Esc</kbd> 옵션 닫기
        </p>
      </section>
    </div>
  </div>
</div>

<style>
  .options-overlay {
    position: fixed;
    inset: 0;
    z-index: 210;
    display: grid;
    place-items: center;
    padding: 20px;
  }

  .options-backdrop {
    position: absolute;
    inset: 0;
    background: rgba(5, 8, 12, 0.72);
    backdrop-filter: blur(4px);
  }

  .options-card {
    position: relative;
    width: min(540px, 100%);
    max-height: calc(100vh - 40px);
    display: flex;
    flex-direction: column;
    border-radius: 16px;
    background: #111821;
    border: 1px solid #273443;
    box-shadow: 0 24px 60px rgba(0, 0, 0, 0.55);
    overflow: hidden;
  }

  .options-head {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px;
    border-bottom: 1px solid #1b2531;
    background: linear-gradient(180deg, #151e29, #111821);
  }

  .options-heading {
    display: flex;
    align-items: center;
    gap: 9px;
  }

  .options-badge {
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

  .options-heading h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
  }

  .options-close {
    width: 28px;
    height: 28px;
    display: grid;
    place-items: center;
    border-radius: 8px;
    color: #93a4b8;
    font-size: 13px;
  }

  .options-close:hover {
    background: #1c2632;
    color: #fff;
  }

  .options-body {
    padding: 14px 16px 16px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .opt-section {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 11px 12px;
    border-radius: 11px;
    background: #0e141c;
    border: 1px solid #1b2632;
  }

  .opt-section h3 {
    margin: 0;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.06em;
    color: #a9b8ca;
  }

  .opt-title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .opt-title-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .opt-remove-all {
    height: 28px;
    padding: 0 9px;
    border-radius: 8px;
    background: rgba(255, 112, 112, 0.08);
    border: 1px solid rgba(255, 112, 112, 0.28);
    color: #f2a3a3;
    font-size: 10.5px;
    font-weight: 600;
    white-space: nowrap;
    transition: background 0.12s, border-color 0.12s, color 0.12s;
  }

  .opt-remove-all:hover:not(:disabled) {
    background: rgba(255, 112, 112, 0.18);
    border-color: rgba(255, 112, 112, 0.5);
    color: #ffc1c1;
  }

  .opt-remove-all:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .opt-primary {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 10px;
    border-radius: 8px;
    background: linear-gradient(135deg, #ffb43a, #ff7a18);
    color: #1a1208;
    font-size: 11.5px;
    font-weight: 700;
    white-space: nowrap;
  }

  .opt-primary:hover:not(:disabled) {
    filter: brightness(1.06);
  }

  .opt-primary:disabled {
    opacity: 0.5;
  }

  .opt-desc {
    margin: 0;
    color: #7f90a4;
    font-size: 11.5px;
    line-height: 1.55;
  }

  .opt-scan {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 9px;
    border-radius: 8px;
    background: #0b1118;
    border: 1px solid #1e2a37;
  }

  .opt-scan-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .opt-scan-label {
    flex: 1;
    min-width: 0;
    font-size: 11px;
    font-weight: 600;
    color: #cfdbe8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .opt-scan-count {
    flex: none;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #8fa1b5;
  }

  .opt-scan-cancel {
    flex: none;
    height: 22px;
    padding: 0 8px;
    border-radius: 6px;
    background: #1a2430;
    border: 1px solid #2a394a;
    color: #ffd08a;
    font-size: 10px;
    font-weight: 600;
  }

  .opt-scan-cancel:hover {
    border-color: rgba(255, 164, 43, 0.55);
    background: #202c3a;
  }

  .scan-bar {
    position: relative;
    display: block;
    height: 5px;
    border-radius: 999px;
    overflow: hidden;
    background: #17222e;
  }

  .scan-bar > i {
    position: absolute;
    inset: 0 auto 0 0;
    width: 34%;
    border-radius: 999px;
    background: linear-gradient(90deg, var(--accent), var(--accent-2));
    animation: opt-scan-slide 1.2s ease-in-out infinite;
  }

  .scan-bar.determinate > i {
    animation: none;
  }

  @keyframes opt-scan-slide {
    0% {
      transform: translateX(-110%);
    }
    100% {
      transform: translateX(310%);
    }
  }

  .opt-keys {
    margin-top: 2px;
  }

  .opt-keys kbd {
    font-family: var(--mono);
    font-size: 9.5px;
    color: #b9c6d6;
    background: #0c1218;
    border: 1px solid #1e2935;
    border-radius: 4px;
    padding: 1px 5px;
    margin-right: 3px;
  }

  .opt-meta {
    font-family: var(--mono);
    font-size: 10.5px;
    color: #7f90a4;
  }

  .source-empty {
    padding: 9px 10px;
    border-radius: 8px;
    background: #0b1016;
    border: 1px dashed #1f2b38;
    color: #7f90a4;
    font-size: 11.5px;
  }

  .source-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
    max-height: 160px;
    overflow-y: auto;
  }

  .source-row {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 6px 7px;
    border-radius: 8px;
    background: #0b1118;
    border: 1px solid #1a2531;
  }

  .source-icon {
    flex: none;
    display: grid;
    place-items: center;
    color: var(--accent);
  }

  .source-name {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
    font-size: 10.5px;
    color: #c6d2e0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    user-select: text;
  }

  .source-remove {
    flex: none;
    width: 22px;
    height: 22px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #6d7d90;
    font-size: 10px;
  }

  .source-remove:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.12);
  }

  .appearance-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .appearance-card {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    padding: 8px 9px 9px;
    border-radius: 9px;
    background: #0b1118;
    border: 1px solid #1a2531;
  }

  .appearance-card-title {
    font-size: 11px;
    font-weight: 700;
    color: #cbd7e4;
    letter-spacing: 0.02em;
  }

  .range-row {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .range-label {
    flex: none;
    width: 48px;
    font-size: 10.5px;
    color: #8c9db1;
    white-space: nowrap;
  }

  .range-row input[type="range"] {
    flex: 1;
    min-width: 0;
    height: 16px;
    margin: 0;
    accent-color: var(--accent);
    cursor: pointer;
  }

  .range-value {
    flex: none;
    width: 34px;
    text-align: right;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #a9b8ca;
    white-space: nowrap;
  }

  .color-input {
    flex: none;
    width: 24px;
    height: 22px;
    padding: 0;
    border: 1px solid #2a3747;
    border-radius: 6px;
    background: #0b1016;
    cursor: pointer;
  }

  .color-input::-webkit-color-swatch-wrapper {
    padding: 2px;
  }

  .color-input::-webkit-color-swatch {
    border: none;
    border-radius: 4px;
  }

  .opt-reset {
    height: 24px;
    padding: 0 9px;
    font-size: 10.5px;
  }

  .storage-path {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    padding: 7px 8px;
    border-radius: 8px;
    background: #0b1118;
    border: 1px solid #1a2531;
  }

  .storage-badge {
    flex: none;
    padding: 2px 7px;
    border-radius: 999px;
    background: #18222e;
    border: 1px solid #263445;
    color: #9fb0c4;
    font-size: 9.5px;
    font-weight: 700;
    white-space: nowrap;
  }

  .storage-badge.portable {
    background: rgba(255, 164, 43, 0.12);
    border-color: rgba(255, 164, 43, 0.42);
    color: #ffbe5c;
  }

  .storage-path code {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #9fb0c4;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    user-select: text;
  }

  @media (max-width: 620px) {
    .appearance-grid {
      grid-template-columns: 1fr;
    }
  }

  .opt-switch-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 5px 2px;
    cursor: pointer;
    user-select: none;
  }

  .opt-switch-row + .opt-switch-row {
    border-top: 1px solid #16202b;
    padding-top: 9px;
  }

  .opt-switch-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .opt-name {
    color: #d7e2ee;
    font-size: 12.5px;
    font-weight: 600;
  }

  .opt-sub {
    color: #738498;
    font-size: 10.5px;
  }

  .pref-switch {
    appearance: none;
    -webkit-appearance: none;
    position: relative;
    flex: none;
    width: 32px;
    height: 17px;
    margin: 0;
    border-radius: 999px;
    background: #1c2530;
    border: 1px solid #2c3948;
    cursor: pointer;
    transition: background 0.15s, border-color 0.15s;
  }

  .pref-switch::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 11px;
    height: 11px;
    border-radius: 50%;
    background: #7b8ca0;
    transition: transform 0.15s, background 0.15s;
  }

  .pref-switch:checked {
    background: rgba(255, 164, 43, 0.28);
    border-color: rgba(255, 164, 43, 0.6);
  }

  .pref-switch:checked::after {
    transform: translateX(15px);
    background: #ffbe5c;
  }

  .pref-switch:focus-visible {
    outline: 2px solid rgba(255, 164, 43, 0.55);
    outline-offset: 2px;
  }

  .opt-row {
    display: flex;
    align-items: center;
    gap: 7px;
  }

  .opt-select {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0 8px;
    border-radius: 8px;
    background: #0b1016;
    border: 1px solid #223040;
    color: #d7e2ee;
    font-size: 12px;
    outline: none;
    cursor: pointer;
  }

  .opt-select:focus-visible {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .opt-select option {
    background: #0f151c;
    color: #e6edf5;
  }

  .opt-btn {
    flex: none;
    height: 30px;
    padding: 0 11px;
    border-radius: 8px;
    background: #131c26;
    border: 1px solid #243140;
    color: #c6d2e0;
    font-size: 11.5px;
    font-weight: 600;
  }

  .opt-btn:hover {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.45);
    background: #1a2632;
  }

  .opt-btn-danger:not(:disabled):hover {
    color: #ffb3b3;
    border-color: rgba(255, 112, 112, 0.55);
    background: rgba(255, 112, 112, 0.12);
  }

  .opt-entry-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 7px;
  }

  .opt-entry {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 34px;
    padding: 0 10px;
    border-radius: 9px;
    background: #101822;
    border: 1px solid #1f2b39;
    color: #c6d2e0;
    font-size: 12px;
    font-weight: 600;
    transition: border-color 0.12s, background 0.12s, color 0.12s;
  }

  .opt-entry:hover {
    border-color: #2e3e50;
    background: #141e29;
    color: #fff;
  }

  .opt-entry-title {
    display: flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
  }

  .opt-entry-title svg {
    color: #8da0b6;
  }

  .opt-entry:hover .opt-entry-title svg {
    color: var(--accent);
  }

  .opt-entry-meta {
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 500;
    color: #8496aa;
    white-space: nowrap;
  }
</style>
