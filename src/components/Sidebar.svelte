<script lang="ts">
  import { onDestroy } from "svelte";
  import { player } from "../lib/player.svelte";
  import { chromeAppearanceColors, resolveChromeTheme } from "../lib/chrome";
  import { formatTime } from "../lib/format";
  import type { Track } from "../lib/ipc/types";
  import CoverImage from "./CoverImage.svelte";

  type LibraryViewId = "list" | "grid" | "thumbnail" | "thumbnailTracks";

  type FolderGroup = {
    key: string;
    label: string;
    coverPath: string | null;
    totalMs: number;
    items: { track: Track }[];
  };

  const LIBRARY_VIEWS: { id: LibraryViewId; label: string; title: string }[] = [
    { id: "list", label: "리스트형", title: "리스트형 – 폴더와 곡 목록" },
    { id: "grid", label: "섬네일 그리드", title: "섬네일 – 사각 그리드" },
    {
      id: "thumbnail",
      label: "섬네일 리스트형",
      title: "섬네일 리스트형 – 가로로 길게 제목 바탕에 섬네일",
    },
    {
      id: "thumbnailTracks",
      label: "섬네일 리스트형 (트랙)",
      title: "섬네일 리스트형 (트랙) – 섬네일 아래에 트랙 목록 표시 (접기 가능)",
    },
  ];

  let collapsed = $state<Record<string, boolean>>({});
  const libraryView = $derived(player.state.libraryView);
  const libAppearance = $derived(player.state.appearance.library);
  // Themed surrounding UI (auto/custom/Odyssey palette): default light
  // appearance text is swapped to readable palette ink (custom picks kept).
  const palette = $derived(resolveChromeTheme(player.skin?.skin ?? null).palette);
  const sidebarStyle = $derived.by(() => {
    let titleColor = libAppearance.titleColor;
    let trackColor = libAppearance.trackColor;
    if (palette) {
      const mapped = chromeAppearanceColors(palette);
      if (titleColor === "#e3eaf2") titleColor = mapped.title;
      if (trackColor === "#c6d2e0") trackColor = mapped.track;
    }
    return (
      `--lib-title-size:${libAppearance.titleSize}px;` +
      `--lib-title-color:${titleColor};` +
      `--lib-track-size:${libAppearance.trackSize}px;` +
      `--lib-track-color:${trackColor};` +
      `--lib-thumb-scale:${libAppearance.thumbnailScale / 100};`
    );
  });

  function leafName(path: string): string {
    const parts = path.split(/[\\/]/).filter(Boolean);
    return parts.length > 0 ? parts[parts.length - 1] : path;
  }

  const groups: FolderGroup[] = $derived.by(() => {
    const map = new Map<string, FolderGroup>();
    for (const track of player.state.libraryTracks) {
      let group = map.get(track.folderKey);
      if (!group) {
        const label =
          track.folderLabel === "." ? leafName(track.folderKey) : track.folderLabel;
        group = { key: track.folderKey, label, coverPath: null, totalMs: 0, items: [] };
        map.set(track.folderKey, group);
      }
      if (!group.coverPath && track.coverPath) group.coverPath = track.coverPath;
      group.totalMs += track.durationMs;
      group.items.push({ track });
    }
    // Library folder order is independent from the playlist queue order.
    const list = [...map.values()];
    const order = new Map<string, number>();
    for (const key of player.state.libraryFolderOrder) {
      if (!order.has(key)) order.set(key, order.size);
    }
    return list
      .map((group, index) => ({ group, index, rank: order.get(group.key) ?? Number.MAX_SAFE_INTEGER }))
      .sort((a, b) => (a.rank !== b.rank ? a.rank - b.rank : a.index - b.index))
      .map((entry) => entry.group);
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

  const allCollapsed = $derived(
    groups.length > 0 && groups.every((group) => Boolean(collapsed[group.key])),
  );
  const supportsFolderCollapse = $derived(
    libraryView === "list" || libraryView === "thumbnailTracks",
  );

  /** Toggle every library folder: collapse all → expand all → collapse all. */
  function toggleAllFolders() {
    if (!supportsFolderCollapse || groups.length === 0) return;
    if (allCollapsed) {
      collapsed = {};
      return;
    }
    const next: Record<string, boolean> = {};
    for (const group of groups) next[group.key] = true;
    collapsed = next;
  }

  /** Folder cards (grid / wide thumbnail) play the first track of the folder. */
  function playFolder(group: FolderGroup) {
    const first = group.items[0];
    if (first) void player.playLibraryTrack(first.track);
  }

  /** True when the library track is the one currently loaded in the player. */
  function isCurrentTrack(track: Track): boolean {
    const current = player.state.currentTrack;
    return Boolean(current && current.path.toLowerCase() === track.path.toLowerCase());
  }

  // ---- Folder/track dragging: reorder inside library OR drop onto playlist ----
  let draggingFolder = $state<string | null>(null);
  let folderDragTarget = $state<{ key: string; after: boolean } | null>(null);
  let pendingFolderDrag: { key: string; x: number; y: number } | null = null;
  let folderDragFrom: string | null = null;
  let folderDropOnPlaylist = false;
  let draggingTrack = $state<Track | null>(null);
  let pendingTrackDrag: { track: Track; x: number; y: number } | null = null;
  let suppressClick = false;

  const canReorderFolders = $derived(groups.length > 1);

  function suppressNextClick() {
    suppressClick = true;
    setTimeout(() => {
      suppressClick = false;
    }, 0);
  }

  function consumeClickSuppression(event: MouseEvent): boolean {
    if (!suppressClick) return false;
    suppressClick = false;
    event.preventDefault();
    event.stopPropagation();
    return true;
  }

  function handleCollapseClick(event: MouseEvent, key: string) {
    if (consumeClickSuppression(event)) return;
    toggle(key);
  }

  function handleFolderPlayClick(event: MouseEvent, group: FolderGroup) {
    if (consumeClickSuppression(event)) return;
    playFolder(group);
  }

  function handleTrackClick(event: MouseEvent, track: Track) {
    if (consumeClickSuppression(event)) return;
    void player.playLibraryTrack(track);
  }

  function handleTrackMenu(event: MouseEvent, track: Track) {
    player.openTrackMenu(event, track, undefined, "library");
  }

  function handleFolderMenu(event: MouseEvent, group: FolderGroup) {
    player.openLibraryFolderMenu(event, {
      key: group.key,
      title: group.label,
      count: group.items.length,
    });
  }

  function playlistUnderPoint(x: number, y: number): boolean {
    const el = document.elementFromPoint(x, y);
    return el instanceof Element && Boolean(el.closest(".playlist"));
  }

  function setPlaylistDropHighlight(active: boolean) {
    if (player.libraryDragActive !== active) player.libraryDragActive = active;
  }

  /** Drag a folder header/card: reorder folders or drop onto the playlist. */
  function startFolderDrag(event: PointerEvent, key: string) {
    if (event.button !== 0) return;
    pendingFolderDrag = { key, x: event.clientX, y: event.clientY };
    folderDropOnPlaylist = false;
    window.addEventListener("pointermove", onFolderDragMove);
    window.addEventListener("pointerup", onFolderDragEnd);
    window.addEventListener("pointercancel", onFolderDragEnd);
  }

  function onFolderDragMove(event: PointerEvent) {
    const pending = pendingFolderDrag;
    if (!pending) return;
    if (draggingFolder === null) {
      if (Math.hypot(event.clientX - pending.x, event.clientY - pending.y) < 5) return;
      folderDragFrom = pending.key;
      draggingFolder = pending.key;
      folderDragTarget = null;
      folderDropOnPlaylist = false;
    }
    event.preventDefault();
    const overPlaylist = playlistUnderPoint(event.clientX, event.clientY);
    folderDropOnPlaylist = overPlaylist;
    setPlaylistDropHighlight(overPlaylist);
    if (overPlaylist) {
      folderDragTarget = null;
      return;
    }
    const el = document.elementFromPoint(event.clientX, event.clientY);
    const targetEl = el instanceof Element ? el.closest<HTMLElement>("[data-folder]") : null;
    const targetKey = targetEl?.dataset.folder ?? null;
    if (!targetKey || !folderDragFrom || targetKey === folderDragFrom) {
      folderDragTarget = null;
      return;
    }
    const sourceIndex = groups.findIndex((group) => group.key === folderDragFrom);
    const targetIndex = groups.findIndex((group) => group.key === targetKey);
    if (sourceIndex < 0 || targetIndex < 0) {
      folderDragTarget = null;
      return;
    }
    folderDragTarget = { key: targetKey, after: targetIndex > sourceIndex };
  }

  async function onFolderDragEnd(event?: PointerEvent) {
    window.removeEventListener("pointermove", onFolderDragMove);
    window.removeEventListener("pointerup", onFolderDragEnd);
    window.removeEventListener("pointercancel", onFolderDragEnd);
    const moved = draggingFolder !== null;
    const from = folderDragFrom;
    const target = folderDragTarget;
    const overPlaylist =
      moved &&
      event?.type !== "pointercancel" &&
      (event ? playlistUnderPoint(event.clientX, event.clientY) : folderDropOnPlaylist);
    pendingFolderDrag = null;
    folderDragFrom = null;
    draggingFolder = null;
    folderDragTarget = null;
    folderDropOnPlaylist = false;
    setPlaylistDropHighlight(false);
    if (!moved || !from) return;
    suppressNextClick();
    if (overPlaylist) {
      const group = groups.find((entry) => entry.key === from);
      if (group) {
        void player.addLibraryToPlaylist(
          group.items.map((item) => item.track.path),
          group.label,
        );
      }
      return;
    }
    if (!target || target.key === from) return;
    await player.moveLibraryFolder(from, target.key, target.after);
  }

  /** Drag one library track row onto the playlist panel to append it there. */
  function startTrackDrag(event: PointerEvent, track: Track) {
    if (event.button !== 0) return;
    pendingTrackDrag = { track, x: event.clientX, y: event.clientY };
    window.addEventListener("pointermove", onTrackDragMove);
    window.addEventListener("pointerup", onTrackDragEnd);
    window.addEventListener("pointercancel", onTrackDragEnd);
  }

  function onTrackDragMove(event: PointerEvent) {
    const pending = pendingTrackDrag;
    if (!pending) return;
    if (draggingTrack === null) {
      if (Math.hypot(event.clientX - pending.x, event.clientY - pending.y) < 5) return;
      draggingTrack = pending.track;
    }
    event.preventDefault();
    const overPlaylist = playlistUnderPoint(event.clientX, event.clientY);
    setPlaylistDropHighlight(overPlaylist);
  }

  function onTrackDragEnd(event: PointerEvent) {
    window.removeEventListener("pointermove", onTrackDragMove);
    window.removeEventListener("pointerup", onTrackDragEnd);
    window.removeEventListener("pointercancel", onTrackDragEnd);
    const moved = draggingTrack !== null;
    const track = draggingTrack;
    const overPlaylist =
      moved &&
      event.type !== "pointercancel" &&
      playlistUnderPoint(event.clientX, event.clientY);
    pendingTrackDrag = null;
    draggingTrack = null;
    setPlaylistDropHighlight(false);
    if (!moved || !track) return;
    suppressNextClick();
    if (overPlaylist) {
      void player.addLibraryToPlaylist([track.path], track.title);
    }
  }

  onDestroy(() => {
    window.removeEventListener("pointermove", onFolderDragMove);
    window.removeEventListener("pointerup", onFolderDragEnd);
    window.removeEventListener("pointercancel", onFolderDragEnd);
    window.removeEventListener("pointermove", onTrackDragMove);
    window.removeEventListener("pointerup", onTrackDragEnd);
    window.removeEventListener("pointercancel", onTrackDragEnd);
    setPlaylistDropHighlight(false);
  });

  function groupHasCurrent(group: FolderGroup): boolean {
    const current = player.state.currentTrack;
    if (!current) return false;
    const path = current.path.toLowerCase();
    return group.items.some((item) => item.track.path.toLowerCase() === path);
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
  {:else if id === "thumbnail"}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
      <rect x="2.5" y="5" width="19" height="6" rx="2" />
      <rect x="2.5" y="13" width="19" height="6" rx="2" />
      <circle cx="6.3" cy="8" r="1.5" fill="currentColor" stroke="none" />
      <circle cx="6.3" cy="16" r="1.5" fill="currentColor" stroke="none" />
      <path d="M10 8h8M10 16h8" stroke-width="1.6" />
    </svg>
  {:else}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
      <rect x="2.5" y="2.5" width="19" height="9" rx="2" />
      <rect x="5.5" y="5" width="4.5" height="4.5" rx="1" fill="currentColor" stroke="none" />
      <path d="M12 5.8h7M12 8.2h5" stroke-width="1.6" />
      <path d="M5 15h14M5 18.3h14M5 21.3h9" stroke-width="1.6" />
    </svg>
  {/if}
{/snippet}

{#snippet libraryTrackItem(item: { track: Track })}
  {@const bg = player.state.trackColors[item.track.id]}
  {@const active = isCurrentTrack(item.track)}
  <li>
    <button
      class="track-btn"
      class:active
      class:custom-color={Boolean(bg)}
      class:dragging={draggingTrack?.path === item.track.path}
      style={bg ? `--track-bg:${bg};` : undefined}
      onclick={(event) => handleTrackClick(event, item.track)}
      onpointerdown={(event) => startTrackDrag(event, item.track)}
      oncontextmenu={(event) => handleTrackMenu(event, item.track)}
      title={`${item.track.title}\n${item.track.fileName}\n재생목록으로 끌어 추가`}
    >
      {#if active}
        <span class="playing-dot" class:paused={player.state.status !== "playing"}></span>
      {:else}
        <span class="dot"></span>
      {/if}
      <span class="track-title">{item.track.title}</span>
      <span class="track-time">
        {item.track.durationMs > 0 ? formatTime(item.track.durationMs) : "--:--"}
      </span>
    </button>
  </li>
{/snippet}

<aside class="sidebar" style={sidebarStyle}>
  <header class="brand" data-tauri-drag-region>
    <div class="brand-mark" aria-hidden="true" data-tauri-drag-region>▶</div>
    <div class="brand-text" data-tauri-drag-region>
      <span class="brand-name" data-tauri-drag-region>mom<span>sory</span></span>
      <span class="brand-sub" data-tauri-drag-region>FOLDER AUDIO PLAYER</span>
    </div>
    <div class="window-controls">
      <button
        type="button"
        class="win-btn"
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
        class="win-btn win-close"
        onclick={() => void player.closeWindow()}
        aria-label="창 닫기"
        title="창 닫기 (종료 시 트레이 설정에 따라 트레이로 숨김 / 종료)"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
          <path d="M1.5 1.5l7 7M8.5 1.5l-7 7" />
        </svg>
      </button>
    </div>
  </header>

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
        {#if player.state.scanning && player.state.libraryTracks.length === 0}
          <span class="scan-label">
            {scanPercent !== null ? `불러오는 중… ${scanPercent}%` : "불러오는 중…"}
          </span>
        {:else}
          {player.state.libraryTracks.length}곡
        {/if}
      </span>
      <button
        type="button"
        class="lib-collapse-btn"
        onclick={toggleAllFolders}
        disabled={!supportsFolderCollapse || groups.length === 0}
        aria-label={allCollapsed ? "모든 폴더 펼치기" : "모든 폴더 접기"}
        title={supportsFolderCollapse
          ? allCollapsed
            ? "모든 폴더 펼치기"
            : "모든 폴더 접기"
          : "폴더 접기/펼치기는 리스트형과 섬네일 리스트형 (트랙)에서 사용할 수 있습니다"}
      >
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
          {#if allCollapsed}
            <path d="M8.5 11.5 12 15l3.5-3.5M8.5 15.5 12 19l3.5-3.5" />
          {:else}
            <path d="M8.5 14.5 12 11l3.5 3.5M8.5 18.5 12 15l3.5 3.5" />
          {/if}
        </svg>
      </button>
    </div>

    {#if player.state.libraryTracks.length === 0}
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
          옵션에서 음악 폴더를 추가하거나<br />
          창으로 폴더를 끌어다 놓으면<br />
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
            <div
              class="dir"
              data-folder={group.key}
              class:dragging={draggingFolder === group.key}
              class:drop-before={folderDragTarget?.key === group.key && !folderDragTarget.after}
              class:drop-after={folderDragTarget?.key === group.key && folderDragTarget.after}
            >
              <button
                class="dir-head"
                onclick={(event) => handleCollapseClick(event, group.key)}
                onpointerdown={(event) => startFolderDrag(event, group.key)}
                oncontextmenu={(event) => handleFolderMenu(event, group)}
                aria-expanded={!collapsed[group.key]}
                title={`${group.key} · 끌어서 재생목록에 추가${canReorderFolders ? " · 끌어 폴더 순서 변경" : ""} · 우클릭 메뉴`}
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
                    {@render libraryTrackItem(item)}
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
              data-folder={group.key}
              class:has-current={groupHasCurrent(group)}
              class:dragging={draggingFolder === group.key}
              class:drop-before={folderDragTarget?.key === group.key && !folderDragTarget.after}
              class:drop-after={folderDragTarget?.key === group.key && folderDragTarget.after}
              onclick={(event) => handleFolderPlayClick(event, group)}
              onpointerdown={(event) => startFolderDrag(event, group.key)}
              oncontextmenu={(event) => handleFolderMenu(event, group)}
              aria-label={`${group.label} 첫 곡 재생`}
              title={`${group.key} · 첫 곡 재생 (${group.items.length}곡) · 끌어서 재생목록에 추가${canReorderFolders ? " · 끌어 폴더 순서 변경" : ""} · 우클릭 메뉴`}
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
      {:else if libraryView === "thumbnail"}
        <div class="lib-thumbs" role="group" aria-label="음악 폴더 섬네일 리스트">
          {#each groups as group (group.key)}
            <button
              type="button"
              class="lib-thumb"
              data-folder={group.key}
              class:has-current={groupHasCurrent(group)}
              class:dragging={draggingFolder === group.key}
              class:drop-before={folderDragTarget?.key === group.key && !folderDragTarget.after}
              class:drop-after={folderDragTarget?.key === group.key && folderDragTarget.after}
              onclick={(event) => handleFolderPlayClick(event, group)}
              onpointerdown={(event) => startFolderDrag(event, group.key)}
              oncontextmenu={(event) => handleFolderMenu(event, group)}
              aria-label={`${group.label} 첫 곡 재생`}
              title={`${group.key} · 첫 곡 재생 (${group.items.length}곡) · 끌어서 재생목록에 추가${canReorderFolders ? " · 끌어 폴더 순서 변경" : ""} · 우클릭 메뉴`}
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
      {:else}
        <div
          class="lib-thumbs lib-thumbs-tracks"
          role="group"
          aria-label="음악 폴더 섬네일 리스트 (트랙)"
        >
          {#each groups as group (group.key)}
            <div
              class="lib-thumb-item"
              data-folder={group.key}
              class:dragging={draggingFolder === group.key}
              class:drop-before={folderDragTarget?.key === group.key && !folderDragTarget.after}
              class:drop-after={folderDragTarget?.key === group.key && folderDragTarget.after}
            >
              <div class="lib-thumb-card">
                <button
                  type="button"
                  class="lib-thumb"
                  class:has-current={groupHasCurrent(group)}
                  onclick={(event) => handleFolderPlayClick(event, group)}
                  onpointerdown={(event) => startFolderDrag(event, group.key)}
                  oncontextmenu={(event) => handleFolderMenu(event, group)}
                  aria-label={`${group.label} 첫 곡 재생`}
                  title={`${group.key} · 첫 곡 재생 (${group.items.length}곡) · 끌어서 재생목록에 추가${canReorderFolders ? " · 끌어 폴더 순서 변경" : ""} · 우클릭 메뉴`}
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
                <button
                  type="button"
                  class="lib-thumb-toggle"
                  aria-expanded={!collapsed[group.key]}
                  aria-label={`${group.label} 트랙 목록 ${collapsed[group.key] ? "펼치기" : "접기"}`}
                  title={collapsed[group.key] ? "트랙 목록 펼치기" : "트랙 목록 접기"}
                  onclick={(event) => {
                    event.stopPropagation();
                    toggle(group.key);
                  }}
                >
                  <svg
                    width="11"
                    height="11"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2.4"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    class:collapsed={collapsed[group.key]}
                    aria-hidden="true"
                  >
                    <path d="m6 9 6 6 6-6" />
                  </svg>
                  {collapsed[group.key] ? "트랙 펼치기" : "트랙 접기"}
                </button>
              </div>
              {#if !collapsed[group.key]}
                <ul class="tracks lib-thumb-tracks">
                  {#each group.items as item (item.track.id)}
                    {@render libraryTrackItem(item)}
                  {/each}
                </ul>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  </div>

  <footer class="sidebar-foot">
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
    width: 100%;
    min-height: 0;
    background: linear-gradient(180deg, #121820, #0e1319);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
    padding: 14px 10px 12px 16px;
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
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .window-controls {
    flex: none;
    display: flex;
    align-items: center;
    gap: 1px;
    align-self: flex-start;
    margin-top: -4px;
  }

  .win-btn {
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #7c8da2;
    transition: background 0.12s, color 0.12s;
  }

  .win-btn:hover {
    background: #1a2430;
    color: #fff;
  }

  .win-close:hover {
    background: rgba(255, 112, 112, 0.18);
    color: #ff9b9b;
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
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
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

  .lib-collapse-btn {
    flex: none;
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 7px;
    background: #0d1217;
    border: 1px solid #1f2935;
    color: #93a4b8;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .lib-collapse-btn:hover:not(:disabled) {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.4);
    background: rgba(255, 164, 43, 0.06);
  }

  .lib-collapse-btn:disabled {
    opacity: 0.35;
    cursor: default;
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

  .dir {
    position: relative;
  }

  .dir + .dir {
    margin-top: 2px;
  }

  /* ---- Folder/track drag: reorder inside library or drop onto playlist ---- */
  .dir.dragging,
  .lib-tile.dragging,
  .lib-thumb.dragging,
  .lib-thumb-item.dragging .lib-thumb,
  .track-btn.dragging {
    opacity: 0.4;
  }

  .dir.drop-before::before,
  .dir.drop-after::after,
  .lib-tile.drop-before::before,
  .lib-tile.drop-after::after,
  .lib-thumb.drop-before::before,
  .lib-thumb.drop-after::after,
  .lib-thumb-item.drop-before::before,
  .lib-thumb-item.drop-after::after {
    content: "";
    position: absolute;
    left: 6px;
    right: 6px;
    height: 2px;
    border-radius: 2px;
    background: var(--accent);
    box-shadow: 0 0 8px rgba(255, 164, 43, 0.6);
    z-index: 3;
    pointer-events: none;
  }

  .dir.drop-before::before,
  .lib-tile.drop-before::before,
  .lib-thumb.drop-before::before,
  .lib-thumb-item.drop-before::before {
    top: -1px;
  }

  .dir.drop-after::after,
  .lib-tile.drop-after::after,
  .lib-thumb.drop-after::after,
  .lib-thumb-item.drop-after::after {
    bottom: -1px;
  }

  .dir-head,
  .lib-tile,
  .lib-thumb,
  .lib-thumb-title,
  .track-btn {
    cursor: grab;
    touch-action: none;
    -webkit-user-select: none;
    user-select: none;
  }

  .dir.dragging .dir-head,
  .lib-tile.dragging,
  .lib-thumb.dragging,
  .lib-thumb-item.dragging .lib-thumb,
  .track-btn.dragging {
    cursor: grabbing;
  }

  .dir-head {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 8px;
    border-radius: 8px;
    color: var(--lib-title-color);
    font-size: var(--lib-title-size);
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
    color: var(--lib-track-color);
    font-size: var(--lib-track-size);
    text-align: left;
    transition: background 0.12s, color 0.12s;
  }

  .track-btn:hover {
    background: rgba(255, 255, 255, 0.045);
    color: var(--lib-title-color);
  }

  .track-btn.custom-color {
    background: var(--track-bg);
    color: #f4f8fd;
  }

  .track-btn.custom-color:hover {
    background: var(--track-bg);
    color: #fff;
    filter: brightness(1.1);
  }

  .track-btn.active {
    background: var(--accent-soft);
    color: #ffd08a;
  }

  .track-btn.custom-color.active {
    background: var(--track-bg);
    color: #ffd08a;
    box-shadow: inset 2px 0 0 var(--accent);
    filter: none;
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
    grid-template-columns: repeat(
      auto-fill,
      minmax(min(100%, calc(124px * var(--lib-thumb-scale))), 1fr)
    );
    gap: 8px;
    align-content: start;
    padding: 2px 4px 10px;
  }

  .lib-tile {
    position: relative;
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
    font-size: var(--lib-title-size);
    font-weight: 600;
    color: var(--lib-title-color);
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
    height: max(calc(56px * var(--lib-thumb-scale)), calc(var(--lib-title-size) + 30px));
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
    pointer-events: auto;
    font-size: var(--lib-title-size);
    font-weight: 700;
    color: var(--lib-title-color);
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

  .lib-thumb-item {
    position: relative;
    flex: none;
    min-width: 0;
  }

  .lib-thumb-card {
    position: relative;
  }

  .lib-thumb-card .lib-thumb-fore {
    padding-right: 92px;
  }

  .lib-thumb-toggle {
    position: absolute;
    top: 6px;
    right: 6px;
    z-index: 2;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 24px;
    padding: 0 8px;
    border-radius: 999px;
    background: rgba(8, 12, 17, 0.84);
    border: 1px solid #314255;
    color: #dbe7f5;
    font-size: 10px;
    font-weight: 600;
    white-space: nowrap;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .lib-thumb-toggle:hover {
    border-color: rgba(255, 164, 43, 0.65);
    background: rgba(20, 28, 38, 0.96);
    color: #ffd08a;
  }

  .lib-thumb-toggle svg {
    transition: transform 0.15s;
  }

  .lib-thumb-toggle svg.collapsed {
    transform: rotate(-90deg);
  }

  .lib-thumb-tracks {
    margin: 4px 0 2px;
    padding: 4px 4px 4px 8px;
    border-radius: 9px;
    background: #0d131a;
    border: 1px solid #1c2733;
  }

  .lib-thumb-tracks .track-btn {
    padding-top: 5px;
    padding-bottom: 5px;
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
    justify-content: flex-end;
    gap: 8px;
    padding: 10px 14px;
    border-top: 1px solid var(--border-soft);
    color: var(--dim);
    font-size: 11px;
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
</style>
