<script lang="ts">
  import { player } from "../lib/player.svelte";
  import { formatTime } from "../lib/format";
  import type { Track } from "../lib/ipc/types";
  import CoverImage from "./CoverImage.svelte";

  type LibraryViewId = "list" | "grid" | "thumbnail";

  type FolderGroup = {
    key: string;
    label: string;
    coverPath: string | null;
    totalMs: number;
    items: { track: Track; index: number }[];
  };

  const LIBRARY_VIEWS: { id: LibraryViewId; label: string; title: string }[] = [
    { id: "list", label: "리스트형", title: "리스트형 – 폴더와 곡 목록" },
    { id: "grid", label: "섬네일 그리드", title: "섬네일 – 사각 그리드" },
    {
      id: "thumbnail",
      label: "섬네일 리스트형",
      title: "섬네일 리스트형 – 가로로 길게 제목 바탕에 섬네일",
    },
  ];

  let collapsed = $state<Record<string, boolean>>({});
  const libraryView = $derived(player.state.libraryView);

  function leafName(path: string): string {
    const parts = path.split(/[\\/]/).filter(Boolean);
    return parts.length > 0 ? parts[parts.length - 1] : path;
  }

  const groups: FolderGroup[] = $derived.by(() => {
    const map = new Map<string, FolderGroup>();
    player.state.queue.forEach((track, index) => {
      let group = map.get(track.folderKey);
      if (!group) {
        const label =
          track.folderLabel === "." ? leafName(track.folderKey) : track.folderLabel;
        group = { key: track.folderKey, label, coverPath: null, totalMs: 0, items: [] };
        map.set(track.folderKey, group);
      }
      if (!group.coverPath && track.coverPath) group.coverPath = track.coverPath;
      group.totalMs += track.durationMs;
      group.items.push({ track, index });
    });
    return [...map.values()];
  });

  const sourceSummary = $derived.by(() => {
    const sources = player.state.sources;
    if (sources.length === 0) return null;
    const names = sources.map((source) => leafName(source));
    return names.length === 1 ? names[0] : `${names[0]} 외 ${names.length - 1}개`;
  });

  function toggle(key: string) {
    collapsed = { ...collapsed, [key]: !collapsed[key] };
  }

  /** Folder cards (grid / wide thumbnail) play the first track of the folder. */
  function playFolder(group: FolderGroup) {
    const first = group.items[0];
    if (first) void player.playIndex(first.index);
  }

  function groupHasCurrent(group: FolderGroup): boolean {
    const current = player.state.currentIndex;
    return current !== null && group.items.some((item) => item.index === current);
  }

  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.max(0, Math.min(100, Math.round((progress.scanned / progress.total) * 100)));
  });
</script>

{#snippet viewIcon(id: LibraryViewId)}
  {#if id === "list"}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
      <path d="M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01" />
    </svg>
  {:else if id === "grid"}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="3" width="7" height="7" rx="1.6" />
      <rect x="14" y="3" width="7" height="7" rx="1.6" />
      <rect x="3" y="14" width="7" height="7" rx="1.6" />
      <rect x="14" y="14" width="7" height="7" rx="1.6" />
    </svg>
  {:else}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
      <rect x="2.5" y="5" width="19" height="6" rx="2" />
      <rect x="2.5" y="13" width="19" height="6" rx="2" />
      <circle cx="6.3" cy="8" r="1.5" fill="currentColor" stroke="none" />
      <circle cx="6.3" cy="16" r="1.5" fill="currentColor" stroke="none" />
      <path d="M10 8h8M10 16h8" stroke-width="1.6" />
    </svg>
  {/if}
{/snippet}

<aside class="sidebar">
  <header class="brand">
    <div class="brand-mark" aria-hidden="true">▶</div>
    <div class="brand-text">
      <span class="brand-name">mom<span>sory</span></span>
      <span class="brand-sub">FOLDER AUDIO PLAYER</span>
    </div>
  </header>

  <button class="open-btn" onclick={() => player.chooseFolder()} disabled={player.scanning}>
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      <path d="M12 11v5M9.5 13.5h5" />
    </svg>
    <span class="open-label">{player.scanning ? "폴더 추가 중…" : "음악 폴더 추가"}</span>
    <kbd class="open-kbd" title="폴더는 창으로 끌어다 놓아도 추가됩니다">드래그 OK</kbd>
  </button>

  <div class="library">
    <div class="section-head">
      <span class="section-label">Library</span>
      <div class="lib-views" role="group" aria-label="라이브러리 보기 방식">
        {#each LIBRARY_VIEWS as view (view.id)}
          <button
            type="button"
            class:active={libraryView === view.id}
            onclick={() => void player.setLibraryView(view.id)}
            aria-pressed={libraryView === view.id}
            aria-label={view.label}
            title={view.title}
          >{@render viewIcon(view.id)}</button>
        {/each}
      </div>
      <span class="count">
        {#if player.state.scanning && player.state.queue.length === 0}
          <span class="scan-label">
            {scanPercent !== null ? `불러오는 중… ${scanPercent}%` : "불러오는 중…"}
          </span>
        {:else}
          {player.state.queue.length}곡
        {/if}
      </span>
    </div>

    {#if player.state.queue.length === 0}
      {#if player.state.scanning}
        {@const progress = player.state.scanProgress}
        <div class="empty scanning" role="status" aria-live="polite">
          <span class="scan-bar" class:determinate={scanPercent !== null}>
            <i style={scanPercent !== null ? `width:${scanPercent}%` : undefined}></i>
          </span>
          저장된 음악 폴더의 라이브러리를 불러오는 중…
          {#if progress && progress.total > 0}
            <div class="scan-detail">{progress.scanned} / {progress.total}곡</div>
          {/if}
        </div>
      {:else}
        <div class="empty">
          폴더를 추가하거나 창으로 폴더를 끌어다 놓으면<br />
          하위 폴더의 오디오 파일을 불러옵니다.
        </div>
      {/if}
    {:else}
      <div class="root-path" title={player.state.sources.join("\n")}>
        <span class="root-icon" aria-hidden="true">▸</span>{sourceSummary}
      </div>

      {#if libraryView === "list"}
        <div class="tree">
          {#each groups as group (group.key)}
            <div class="dir">
              <button
                class="dir-head"
                onclick={() => toggle(group.key)}
                aria-expanded={!collapsed[group.key]}
                title={group.key}
              >
                <span class="chevron" class:collapsed={collapsed[group.key]}>▾</span>
                <span class="folder-icon" aria-hidden="true">
                  <svg
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2"
                    stroke-linejoin="round"
                  >
                    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                  </svg>
                </span>
                <span class="dir-name">{group.label}</span>
                <span class="dir-count">{group.items.length}</span>
              </button>

              {#if !collapsed[group.key]}
                <ul class="tracks">
                  {#each group.items as item (item.track.id)}
                    <li>
                      <button
                        class="track-btn"
                        class:active={player.state.currentIndex === item.index}
                        onclick={() => player.playIndex(item.index)}
                        title={`${item.track.title}\n${item.track.fileName}`}
                      >
                        {#if player.state.currentIndex === item.index}
                          <span
                            class="playing-dot"
                            class:paused={player.state.status !== "playing"}
                          ></span>
                        {:else}
                          <span class="dot"></span>
                        {/if}
                        <span class="track-title">{item.track.title}</span>
                        <span class="track-time">
                          {item.track.durationMs > 0 ? formatTime(item.track.durationMs) : "--:--"}
                        </span>
                      </button>
                    </li>
                  {/each}
                </ul>
              {/if}
            </div>
          {/each}
        </div>
      {:else if libraryView === "grid"}
        <div class="lib-grid" role="group" aria-label="음악 폴더 섬네일 그리드">
          {#each groups as group (group.key)}
            <button
              type="button"
              class="lib-tile"
              class:has-current={groupHasCurrent(group)}
              onclick={() => playFolder(group)}
              aria-label={`${group.label} 첫 곡 재생`}
              title={`${group.key} · 첫 곡 재생 (${group.items.length}곡)`}
            >
              <span class="lib-cover">
                <CoverImage path={group.coverPath} alt={`${group.label} 커버`} />
                <span class="lib-play" aria-hidden="true">
                  <svg width="24" height="24" viewBox="0 0 24 24" fill="currentColor">
                    <path d="M8 5.6v12.8a.9.9 0 0 0 1.4.75l9.5-6.4a.9.9 0 0 0 0-1.5l-9.5-6.4A.9.9 0 0 0 8 5.6z" />
                  </svg>
                </span>
                <span class="lib-badge">{group.items.length}곡</span>
              </span>
              <span class="lib-meta">
                <span class="lib-title">{group.label}</span>
                <span class="lib-sub">
                  {group.totalMs > 0 ? formatTime(group.totalMs) : "--:--"} · {group.items.length}곡
                </span>
              </span>
            </button>
          {/each}
        </div>
      {:else}
        <div class="lib-thumbs" role="group" aria-label="음악 폴더 섬네일 리스트">
          {#each groups as group (group.key)}
            <button
              type="button"
              class="lib-thumb"
              class:has-current={groupHasCurrent(group)}
              onclick={() => playFolder(group)}
              aria-label={`${group.label} 첫 곡 재생`}
              title={`${group.key} · 첫 곡 재생 (${group.items.length}곡)`}
            >
              <span class="lib-thumb-bg" aria-hidden="true">
                <CoverImage path={group.coverPath} alt="" />
              </span>
              <span class="lib-thumb-shade" aria-hidden="true"></span>
              <span class="lib-thumb-fore">
                <span class="lib-thumb-title">{group.label}</span>
                <span class="lib-thumb-sub">
                  {group.items.length}곡{group.totalMs > 0 ? ` · ${formatTime(group.totalMs)}` : ""}
                </span>
              </span>
            </button>
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  <footer class="sidebar-foot">
    <span class="foot-keys"><kbd>Space</kbd> 재생 / 일시정지</span>
    <button
      class="options-open"
      onclick={() => player.openOptions()}
      title="옵션 – 음악 폴더 · 환경 설정 · 스킨 · 플러그인 · 업데이트"
      aria-label="옵션"
    >
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <circle cx="12" cy="12" r="3" />
        <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
      </svg>
      옵션
    </button>
  </footer>
</aside>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: linear-gradient(180deg, #121820, #0e1319);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 11px;
    padding: 18px 16px 14px;
  }

  .brand-mark {
    width: 36px;
    height: 36px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 10px;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-size: 13px;
    box-shadow: 0 6px 18px rgba(255, 122, 24, 0.25);
  }

  .brand-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .brand-name {
    font-size: 19px;
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: 1.1;
  }

  .brand-name span {
    color: var(--accent);
  }

  .brand-sub {
    font-family: var(--mono);
    font-size: 8.5px;
    letter-spacing: 0.2em;
    color: var(--dim);
  }

  .open-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    margin: 2px 14px 12px;
    padding: 10px 10px;
    border-radius: 10px;
    border: 1px solid rgba(255, 164, 43, 0.35);
    background: var(--accent-soft);
    color: #ffc46b;
    font-size: 13px;
    font-weight: 600;
    transition: background 0.15s, border-color 0.15s;
  }

  .open-btn:hover:not(:disabled) {
    background: rgba(255, 164, 43, 0.2);
    border-color: rgba(255, 164, 43, 0.55);
  }

  .open-label {
    white-space: nowrap;
  }

  .open-kbd {
    margin: 0 0 0 2px;
    font-family: var(--mono);
    font-size: 8.5px;
    font-weight: 500;
    color: rgba(255, 196, 107, 0.7);
    border: 1px solid rgba(255, 164, 43, 0.25);
    background: rgba(255, 164, 43, 0.08);
    border-radius: 4px;
    padding: 1px 4px;
    white-space: nowrap;
  }

  .library {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding: 0 8px;
  }

  .section-head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 8px 6px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .section-label {
    flex: none;
  }

  .lib-views {
    display: flex;
    gap: 1px;
    padding: 2px;
    border-radius: 7px;
    background: #0d1217;
    border: 1px solid #1f2935;
    flex: none;
  }

  .lib-views button {
    width: 23px;
    height: 20px;
    display: grid;
    place-items: center;
    border-radius: 5px;
    color: #6f8196;
    transition: background 0.12s, color 0.12s;
  }

  .lib-views button:hover {
    color: #c6d2e0;
  }

  .lib-views button.active {
    background: #1e2a37;
    color: var(--accent);
  }

  .section-head .count {
    margin-left: auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--mono);
    font-size: 10.5px;
    font-weight: 500;
    letter-spacing: 0;
    color: var(--dim);
  }

  .root-path {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px 8px;
    color: #b9c6d6;
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .root-icon {
    color: var(--accent);
    font-size: 11px;
  }

  .tree {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding-bottom: 8px;
  }

  .dir + .dir {
    margin-top: 2px;
  }

  .dir-head {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 8px;
    border-radius: 8px;
    color: #c3cedc;
    font-size: 12.5px;
    font-weight: 600;
    text-align: left;
    transition: background 0.12s;
  }

  .dir-head:hover {
    background: rgba(255, 255, 255, 0.04);
  }

  .chevron {
    width: 10px;
    flex: none;
    color: var(--dim);
    font-size: 11px;
    transition: transform 0.15s;
  }

  .chevron.collapsed {
    transform: rotate(-90deg);
  }

  .folder-icon {
    display: grid;
    place-items: center;
    color: #8b9bb0;
    flex: none;
  }

  .dir-name {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .dir-count {
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 500;
    color: var(--dim);
    background: #18212b;
    border-radius: 999px;
    padding: 1px 6px;
    flex: none;
  }

  .tracks {
    list-style: none;
    margin: 0 0 4px;
    padding: 0 0 0 12px;
  }

  .track-btn {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: 7px;
    color: #aab7c8;
    font-size: 12.5px;
    text-align: left;
    transition: background 0.12s, color 0.12s;
  }

  .track-btn:hover {
    background: rgba(255, 255, 255, 0.045);
    color: var(--text);
  }

  .track-btn.active {
    background: var(--accent-soft);
    color: #ffd08a;
  }

  .dot,
  .playing-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex: none;
  }

  .dot {
    background: transparent;
  }

  .playing-dot {
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent);
  }

  .playing-dot.paused {
    background: #8a97a8;
    box-shadow: none;
  }

  .track-title {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-time {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--dim);
    flex: none;
  }

  .track-btn.active .track-time {
    color: rgba(255, 208, 138, 0.75);
  }

  /* ---- Library: square thumbnail grid ---- */
  .lib-grid {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
    align-content: start;
    padding: 2px 4px 10px;
  }

  .lib-tile {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
    padding: 6px;
    border-radius: 10px;
    background: #101821;
    border: 1px solid #1d2733;
    text-align: left;
    transition: border-color 0.12s, transform 0.12s, background 0.12s;
  }

  .lib-tile:hover {
    border-color: #2c3b4c;
    transform: translateY(-1px);
    background: #131c26;
  }

  .lib-tile.has-current {
    border-color: rgba(255, 164, 43, 0.55);
    box-shadow: 0 0 0 1px rgba(255, 164, 43, 0.15);
  }

  .lib-cover {
    position: relative;
    display: block;
    width: 100%;
    aspect-ratio: 1 / 1;
    border-radius: 7px;
    overflow: hidden;
    background: #0c1116;
  }

  .lib-play {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    color: #fff;
    background: rgba(6, 9, 13, 0.42);
    opacity: 0;
    transition: opacity 0.12s;
  }

  .lib-tile:hover .lib-play {
    opacity: 1;
  }

  .lib-badge {
    position: absolute;
    right: 4px;
    bottom: 4px;
    padding: 1px 6px;
    border-radius: 999px;
    background: rgba(8, 12, 17, 0.82);
    color: #ffd08a;
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 600;
  }

  .lib-meta {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
    padding: 0 1px 1px;
  }

  .lib-title {
    font-size: 11.5px;
    font-weight: 600;
    color: #e3eaf2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .lib-tile.has-current .lib-title {
    color: #ffd08a;
  }

  .lib-sub {
    font-family: var(--mono);
    font-size: 9px;
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* ---- Library: wide thumbnail list (title over the cover background) ---- */
  .lib-thumbs {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 2px 4px 10px;
  }

  .lib-thumb {
    position: relative;
    display: block;
    width: 100%;
    height: 56px;
    flex: none;
    border-radius: 9px;
    overflow: hidden;
    border: 1px solid #1f2a36;
    background: #0c1116;
    text-align: left;
    transition: border-color 0.12s, transform 0.12s;
  }

  .lib-thumb:hover {
    border-color: #314255;
    transform: translateY(-1px);
  }

  .lib-thumb.has-current {
    border-color: rgba(255, 164, 43, 0.6);
    box-shadow: 0 0 0 1px rgba(255, 164, 43, 0.18);
  }

  .lib-thumb-bg {
    position: absolute;
    inset: 0;
    display: block;
    opacity: 0.85;
  }

  .lib-thumb-shade {
    position: absolute;
    inset: 0;
    background: linear-gradient(90deg, rgba(8, 12, 17, 0.94) 0%, rgba(8, 12, 17, 0.8) 46%, rgba(8, 12, 17, 0.38) 100%);
  }

  .lib-thumb-fore {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    padding: 0 12px;
    min-width: 0;
    pointer-events: none;
  }

  .lib-thumb-title {
    font-size: 12.5px;
    font-weight: 700;
    color: #f2f6fb;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 1px 4px rgba(0, 0, 0, 0.6);
  }

  .lib-thumb.has-current .lib-thumb-title {
    color: #ffd08a;
  }

  .lib-thumb-sub {
    font-family: var(--mono);
    font-size: 9.5px;
    color: #b7c5d6;
  }

  .empty {
    padding: 18px 10px;
    text-align: center;
    color: var(--dim);
    font-size: 12.5px;
    line-height: 1.65;
  }

  .empty.scanning {
    color: #b9c6d6;
  }

  .scan-label {
    color: var(--accent);
  }

  .scan-detail {
    margin-top: 4px;
    font-family: var(--mono);
    font-size: 10.5px;
    color: #93a4b8;
  }

  .sidebar-foot {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--border-soft);
    color: var(--dim);
    font-size: 11px;
  }

  .foot-keys {
    white-space: nowrap;
  }

  .options-open {
    flex: none;
    display: flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    padding: 0 9px;
    border-radius: 7px;
    background: #131c26;
    border: 1px solid #243140;
    color: #c6d2e0;
    font-size: 11px;
    font-weight: 600;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .options-open:hover {
    background: #1a2632;
    border-color: rgba(255, 164, 43, 0.45);
    color: #ffd08a;
  }

  kbd {
    font-family: var(--mono);
    font-size: 10px;
    color: #a8b6c8;
    background: #1c2530;
    border: 1px solid #2a3644;
    border-radius: 4px;
    padding: 1px 5px;
    margin-right: 4px;
  }
</style>
