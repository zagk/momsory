<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import { player } from "../lib/player.svelte";
  import { chromeAppearanceColors, resolveChromeTheme } from "../lib/chrome";
  import { formatTime } from "../lib/format";
  import CoverImage from "./CoverImage.svelte";
  import type { SmartPlaylist, SortKey, Track } from "../lib/ipc/types";

  let filter = $state("");
  /** Show only tracks that have a custom background color set via right-click. */
  let onlyColored = $state(false);
  /** Queue indices matching the advanced search (null when no filter is active). */
  let matchedIndices = $state<number[] | null>(null);
  let searchToken = 0;
  let lastSearchKey = "";

  let sortKey = $state<SortKey>("title");
  let sortDesc = $state(false);

  function onSortSelect(event: Event) {
    sortKey = (event.currentTarget as HTMLSelectElement).value as SortKey;
    void player.sortQueue(sortKey, sortDesc);
  }

  function toggleSortDirection() {
    sortDesc = !sortDesc;
    void player.sortQueue(sortKey, sortDesc);
  }

  // ---- Smart playlists (saved search queries) ----
  let smartOpen = $state(false);
  let smartName = $state("");
  let smartPopoverEl: HTMLDivElement | undefined = $state();
  let smartButtonEl: HTMLButtonElement | undefined = $state();
  let smartInputEl: HTMLInputElement | undefined = $state();

  const smartPlaylists = $derived(player.state.smartPlaylists);
  /** Saved playlist whose query equals the current filter (highlights the bookmark). */
  const activeSmart = $derived.by(() => {
    const query = filter.trim();
    if (!query) return null;
    return smartPlaylists.find((item) => item.query.trim() === query) ?? null;
  });

  async function toggleSmartPopover() {
    smartOpen = !smartOpen;
    if (smartOpen) {
      smartName = activeSmart?.name ?? "";
      await tick();
      smartInputEl?.focus();
      smartInputEl?.select();
    }
  }

  function closeSmartPopover() {
    smartOpen = false;
  }

  // ---- Playlist title menu (M3U 저장 / M3U 열기) ----
  type PopoverEl = HTMLDivElement & {
    showPopover?: () => void;
    hidePopover?: () => void;
  };
  let titleMenuOpen = $state(false);
  let titleBtnEl: HTMLButtonElement | undefined = $state();
  let titleMenuEl: PopoverEl | undefined = $state();
  let titleMenuStyle = $state("");
  const TITLE_MENU_WIDTH = 244;

  const m3uFiles = $derived.by(() =>
    player.state.m3uPaths.map((path) => {
      const parts = path.split(/[\\/]/);
      const name = parts.pop() || path;
      return { path, name, dir: parts.join("\\") || path };
    }),
  );

  async function refreshM3uFiles() {
    await player.syncM3uPaths();
    await tick();
    if (titleMenuOpen) positionTitleMenu();
  }

  function positionTitleMenu() {
    if (!titleBtnEl) return;
    const rect = titleBtnEl.getBoundingClientRect();
    const width = titleMenuEl?.offsetWidth || TITLE_MENU_WIDTH;
    const height = titleMenuEl?.offsetHeight || 170;
    const left = Math.max(8, Math.min(window.innerWidth - width - 8, rect.left));
    const top = Math.max(8, Math.min(window.innerHeight - height - 8, rect.bottom + 6));
    titleMenuStyle = `left:${Math.round(left)}px; top:${Math.round(top)}px;`;
  }

  function syncTitleMenu(event: Event) {
    titleMenuOpen = (event.currentTarget as HTMLElement).matches(":popover-open");
    if (titleMenuOpen) positionTitleMenu();
  }

  function toggleTitleMenu() {
    const el = titleMenuEl;
    if (!el?.showPopover || !el.hidePopover) return;
    if (el.matches(":popover-open")) {
      el.hidePopover();
      return;
    }
    positionTitleMenu();
    el.showPopover();
    titleMenuOpen = true;
    positionTitleMenu();
    void refreshM3uFiles();
  }

  function closeTitleMenu() {
    if (titleMenuEl?.matches(":popover-open")) titleMenuEl.hidePopover?.();
    titleMenuOpen = false;
  }

  function applySmartPlaylist(item: SmartPlaylist) {
    filter = item.query;
    closeSmartPopover();
  }

  async function submitSmartPlaylist() {
    const query = filter.trim();
    const name = smartName.trim();
    if (!query || !name) return;
    const ok = await player.saveSmartPlaylist(name, query);
    if (ok) closeSmartPopover();
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (!smartOpen) return;
    if (event.key === "Escape") {
      event.preventDefault();
      closeSmartPopover();
    } else if (event.key === "Enter" && event.target === smartInputEl) {
      event.preventDefault();
      void submitSmartPlaylist();
    }
  }

  function onWindowPointerDown(event: PointerEvent) {
    if (!smartOpen) return;
    const target = event.target as Node | null;
    if (!target) return;
    if (smartPopoverEl?.contains(target) || smartButtonEl?.contains(target)) return;
    closeSmartPopover();
  }

  // ---- List / gallery view ----
  const filtered = $derived.by(() => {
    const queue = player.state.queue;
    const colored = player.state.trackColors;
    let rows: { track: Track; index: number }[];
    if (!filter.trim()) {
      rows = queue.map((track, index) => ({ track, index }));
    } else {
      const indices = matchedIndices;
      if (!indices) return [];
      rows = [];
      for (const index of indices) {
        const track = queue[index];
        if (track) rows.push({ track, index });
      }
    }
    if (onlyColored) rows = rows.filter((row) => Boolean(colored[row.track.id]));
    return rows;
  });

  // Advanced search runs in Rust (field filters, "phrases", -negation, AND terms).
  // Re-run when the query or the queue content changes; stale responses are dropped.
  $effect(() => {
    const query = filter.trim();
    if (!query) {
      matchedIndices = null;
      lastSearchKey = "";
      searchToken++;
      return;
    }
    const signature = player.state.queue
      .map(
        (track) =>
          `${track.id}\u0001${track.title}\u0001${track.artist ?? ""}\u0001${track.album ?? ""}\u0001${track.relativePath}\u0001${track.folderLabel}`,
      )
      .join("\u0002");
    const key = `${query}\u0000${signature}`;
    if (key === lastSearchKey) return;
    lastSearchKey = key;
    const token = ++searchToken;
    void player.searchQueue(query).then((indices) => {
      if (token !== searchToken) return;
      matchedIndices = indices;
    });
  });

  type GalleryGroup = {
    key: string;
    title: string;
    coverPath: string | null;
    totalMs: number;
    items: { track: Track; index: number }[];
  };

  function leafName(path: string): string {
    const parts = path.split(/[\\/]/).filter(Boolean);
    return parts.length > 0 ? parts[parts.length - 1] : path;
  }

  function folderTitle(track: Track): string {
    return track.folderLabel === "." ? leafName(track.folderKey) : track.folderLabel;
  }

  // Gallery view: one card per folder (with music), using the auto-detected folder cover.
  const galleryGroups: GalleryGroup[] = $derived.by(() => {
    const map = new Map<string, GalleryGroup>();
    for (const row of filtered) {
      let group = map.get(row.track.folderKey);
      if (!group) {
        group = {
          key: row.track.folderKey,
          title: folderTitle(row.track),
          coverPath: row.track.coverPath,
          totalMs: 0,
          items: [],
        };
        map.set(row.track.folderKey, group);
      }
      if (!group.coverPath && row.track.coverPath) {
        group.coverPath = row.track.coverPath;
      }
      group.totalMs += row.track.durationMs;
      group.items.push(row);
    }
    return [...map.values()];
  });

  const isGallery = $derived(player.state.playlistView === "gallery");
  const isThumbList = $derived(player.state.playlistView === "thumbnail");
  const isMasonry = $derived(player.state.playlistView === "masonry");
  const isList = $derived(!isGallery && !isThumbList && !isMasonry);

  // ---- Appearance (options: album title / track list size+color, thumbnail scale) ----
  const appearance = $derived(player.state.appearance.playlist);
  const thumbScale = $derived(appearance.thumbnailScale / 100);

  // ---- Collapsible folder/album groups (playlist list view) ----
  let collapsedGroups = $state<Record<string, boolean>>({});

  function toggleGroup(key: string) {
    collapsedGroups = { ...collapsedGroups, [key]: !collapsedGroups[key] };
  }

  const allGroupsCollapsed = $derived(
    galleryGroups.length > 0 &&
      galleryGroups.every((group) => Boolean(collapsedGroups[group.key])),
  );

  /** Toggle every folder group: collapse all → expand all → collapse all (list & thumbnail list views). */
  function toggleAllGroups() {
    if ((!isList && !isThumbList) || galleryGroups.length === 0) return;
    if (allGroupsCollapsed) {
      collapsedGroups = {};
      return;
    }
    const next: Record<string, boolean> = {};
    for (const group of galleryGroups) next[group.key] = true;
    collapsedGroups = next;
  }

  /** While searching, every group with matches is shown expanded. */
  function isGroupCollapsed(key: string): boolean {
    return !filter.trim() && Boolean(collapsedGroups[key]);
  }

  // ---- Masonry layout (shortest-column-first, Pinterest style) ----
  // Folder cards contain the cover, meta and the FULL track list, so their
  // heights differ; each card is appended to the currently shortest column
  // (like react-photo-gallery's column layout / masonry-snap-grid-layout) so
  // columns stay balanced while reading roughly left-to-right. The column
  // width follows the thumbnail scale option and the measured container width.
  const MASONRY_GUTTER = 14;
  const masonryMinCol = $derived(236 * thumbScale);
  const masonryTrackRow = $derived(Math.max(22, Math.round(appearance.trackSize + 11)));
  let masonryWidth = $state(0);
  const masonryColCount = $derived.by(() => {
    const width = masonryWidth > 0 ? masonryWidth : 560;
    return Math.max(
      1,
      Math.floor((width + MASONRY_GUTTER) / (masonryMinCol + MASONRY_GUTTER)),
    );
  });
  /** Estimated card height: square cover + meta + all track rows + paddings. */
  function masonryCardHeight(group: GalleryGroup): number {
    const width = masonryWidth > 0 ? masonryWidth : 560;
    const columnWidth =
      (width - MASONRY_GUTTER * (masonryColCount - 1)) / masonryColCount;
    return Math.round(columnWidth + 78 + group.items.length * masonryTrackRow);
  }
  const masonryColumns = $derived.by(() => {
    const columns: { groups: GalleryGroup[]; height: number }[] = Array.from(
      { length: masonryColCount },
      () => ({ groups: [], height: 0 }),
    );
    for (const group of galleryGroups) {
      let best = 0;
      for (let index = 1; index < columns.length; index++) {
        if (columns[index].height < columns[best].height) best = index;
      }
      columns[best].groups.push(group);
      columns[best].height += masonryCardHeight(group) + MASONRY_GUTTER;
    }
    return columns;
  });

  // ---- List view: folder/album groups + virtualized rows ----
  // Row heights are fixed in CSS (.row-wrap height: 46px, .pl-group height: 38px)
  // and the sticky header is 32px, so the visible window follows from offsets
  // without measuring every row.
  const ROW_HEIGHT = 46;
  const HEADER_HEIGHT = 32;
  const LIST_GROUP_HEIGHT = 38;
  const VIRTUAL_THRESHOLD = 80;
  const OVERSCAN = 8;

  type ListEntry =
    | { kind: "header"; key: string; group: GalleryGroup; top: number; height: number }
    | {
        kind: "track";
        key: string;
        row: { track: Track; index: number };
        top: number;
        height: number;
      };

  let tableEl: HTMLDivElement | undefined = $state();
  let tableHeight = $state(0);
  let scrollTop = $state(0);

  const listLayout = $derived.by(() => {
    const entries: ListEntry[] = [];
    let top = 0;
    for (const group of galleryGroups) {
      entries.push({
        kind: "header",
        key: `h:${group.key}`,
        group,
        top,
        height: LIST_GROUP_HEIGHT,
      });
      top += LIST_GROUP_HEIGHT;
      if (!isGroupCollapsed(group.key)) {
        for (const row of group.items) {
          entries.push({
            kind: "track",
            key: `t:${row.track.id}`,
            row,
            top,
            height: ROW_HEIGHT,
          });
          top += ROW_HEIGHT;
        }
      }
    }
    return { entries, totalHeight: top };
  });

  const listVirtual = $derived(filtered.length > VIRTUAL_THRESHOLD);
  const listWindow = $derived.by(() => {
    const { entries, totalHeight } = listLayout;
    if (!listVirtual || entries.length === 0) {
      return { start: 0, end: entries.length, topSpacer: 0, bottomSpacer: 0 };
    }
    const viewHeight = tableHeight > 0 ? tableHeight : 600;
    const viewStart = scrollTop - HEADER_HEIGHT;
    const viewEnd = viewStart + viewHeight;
    let lo = 0;
    let hi = entries.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (entries[mid].top + entries[mid].height < viewStart) lo = mid + 1;
      else hi = mid;
    }
    const start = Math.max(0, lo - OVERSCAN);
    let end = start;
    while (end < entries.length && entries[end].top <= viewEnd) end++;
    end = Math.min(entries.length, end + OVERSCAN);
    const topSpacer = start > 0 ? (entries[start]?.top ?? totalHeight) : 0;
    const endTop = end < entries.length ? entries[end].top : totalHeight;
    return { start, end, topSpacer, bottomSpacer: Math.max(0, totalHeight - endTop) };
  });
  const listVisibleEntries = $derived.by(() => {
    const { entries } = listLayout;
    if (!listVirtual) return entries;
    return entries.slice(listWindow.start, listWindow.end);
  });

  function onTableScroll(event: Event) {
    scrollTop = (event.currentTarget as HTMLDivElement).scrollTop;
  }

  // ---- Thumbnail list view: ONE cover photo per album (folder group) ----
  // Each album block shows its folder title and all track rows over a single
  // cover image instead of repeating the cover on every row. Albums live on a
  // canvas and rows are windowed for very large libraries.
  const TL_GAP = 10;
  const TL_PAD_TOP = 8;
  const TL_PAD_BOTTOM = 8;
  const TL_ALBUM_BOTTOM = 6;
  const TL_OVERSCAN = 4;

  let thumbTableEl: HTMLDivElement | undefined = $state();
  let thumbTableHeight = $state(0);
  let thumbScrollTop = $state(0);

  const thumbHeaderHeight = $derived(Math.max(34, Math.round(appearance.titleSize + 18)));
  const thumbRowHeight = $derived(
    Math.max(36, Math.round(54 * thumbScale), Math.round(appearance.trackSize + 24)),
  );
  const thumbLayout = $derived.by(() => {
    let top = TL_PAD_TOP;
    const albums = galleryGroups.map((group) => {
      const collapsed = isGroupCollapsed(group.key);
      const rowCount = collapsed ? 0 : group.items.length;
      const height = thumbHeaderHeight + rowCount * thumbRowHeight + TL_ALBUM_BOTTOM;
      const album = {
        group,
        top,
        height,
        headerHeight: thumbHeaderHeight,
        rowHeight: thumbRowHeight,
        collapsed,
      };
      top += height + TL_GAP;
      return album;
    });
    const totalHeight = albums.length > 0 ? top - TL_GAP + TL_PAD_BOTTOM : 0;
    return { albums, totalHeight };
  });
  const thumbVirtual = $derived(filtered.length > VIRTUAL_THRESHOLD);
  const thumbVisibleAlbums = $derived.by(() => {
    const { albums } = thumbLayout;
    const viewHeight = thumbTableHeight > 0 ? thumbTableHeight : 600;
    const overscanPx = thumbVirtual
      ? TL_OVERSCAN * thumbRowHeight + 160
      : Number.POSITIVE_INFINITY;
    const startY = thumbScrollTop - overscanPx;
    const endY = thumbScrollTop + viewHeight + overscanPx;
    const visible: {
      group: GalleryGroup;
      top: number;
      height: number;
      headerHeight: number;
      rowHeight: number;
      collapsed: boolean;
      rows: { item: { track: Track; index: number }; y: number; height: number }[];
    }[] = [];
    for (const album of albums) {
      if (thumbVirtual && (album.top + album.height < startY || album.top > endY)) {
        continue;
      }
      const count = album.collapsed ? 0 : album.group.items.length;
      let first = 0;
      let last = count;
      if (thumbVirtual) {
        const rowsTop = album.top + album.headerHeight;
        const relStart = startY - rowsTop;
        const relEnd = endY - rowsTop;
        first = Math.max(0, Math.min(count, Math.floor(relStart / album.rowHeight)));
        last = Math.max(first, Math.min(count, Math.ceil(relEnd / album.rowHeight)));
      }
      const rows = [];
      for (let index = first; index < last; index++) {
        rows.push({
          item: album.group.items[index],
          y: album.headerHeight + index * album.rowHeight,
          height: album.rowHeight,
        });
      }
      visible.push({ ...album, rows });
    }
    return visible;
  });

  function onThumbScroll(event: Event) {
    thumbScrollTop = (event.currentTarget as HTMLDivElement).scrollTop;
  }

  const palette = $derived(resolveChromeTheme(player.skin?.skin ?? null).palette);

  const playlistStyle = $derived.by(() => {
    // Skins with a surrounding-UI palette (auto/custom/Odyssey) swap the
    // default light appearance colors to readable palette ink; custom picks
    // are kept as-is.
    let titleColor = appearance.titleColor;
    let trackColor = appearance.trackColor;
    if (palette) {
      const mapped = chromeAppearanceColors(palette);
      if (titleColor === "#e3eaf2") titleColor = mapped.title;
      if (trackColor === "#c6d2e0") trackColor = mapped.track;
    }
    return (
      `--pl-title-size:${appearance.titleSize}px;` +
      `--pl-title-color:${titleColor};` +
      `--pl-track-size:${appearance.trackSize}px;` +
      `--pl-track-color:${trackColor};` +
      `--pl-thumb-scale:${thumbScale};` +
      `--tl-head-h:${thumbHeaderHeight}px;` +
      `--tl-row-h:${thumbRowHeight}px;`
    );
  });

  // A new filter (search text or colored-only toggle) starts at the top.
  let lastResetQuery = "";
  let lastResetColored = false;
  $effect(() => {
    const query = filter.trim();
    const colored = onlyColored;
    if (query === lastResetQuery && colored === lastResetColored) return;
    lastResetQuery = query;
    lastResetColored = colored;
    scrollTop = 0;
    thumbScrollTop = 0;
    if (tableEl) tableEl.scrollTop = 0;
    if (thumbTableEl) thumbTableEl.scrollTop = 0;
  });

  // Virtual list windows (list & thumbnail-list) are derived from scroll state.
  // A freshly mounted view starts at DOM scrollTop 0, so reset the remembered
  // scroll offsets whenever the view changes; otherwise stale offsets would
  // render spacer/window ranges far below the top and look like blank space.
  let lastPlaylistView = player.state.playlistView;
  $effect(() => {
    const view = player.state.playlistView;
    if (view === lastPlaylistView) return;
    lastPlaylistView = view;
    scrollTop = 0;
    thumbScrollTop = 0;
    if (tableEl) tableEl.scrollTop = 0;
    if (thumbTableEl) thumbTableEl.scrollTop = 0;
  });

  // ---- Pointer-based reordering (HTML5 DnD is reserved by Tauri for file drops) ----
  let draggingIndex = $state<number | null>(null);
  let dragTarget = $state<{ index: number; after: boolean } | null>(null);
  let dragFrom: number | null = null;

  // Folder-group drag reorder (list view, only when the full queue is shown).
  let draggingGroup = $state<string | null>(null);
  let groupDragTarget = $state<{ key: string; after: boolean } | null>(null);
  let pendingGroupDrag: { key: string; x: number; y: number } | null = null;
  let groupDragFrom: string | null = null;
  let pendingTrackDrag: { index: number; x: number; y: number } | null = null;
  /** Suppresses the click that follows a drag release on a title/row. */
  let suppressClick = false;

  const canReorder = $derived(
    filter.trim() === "" && !onlyColored && player.state.queue.length > 1,
  );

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

  function onTrackClick(event: MouseEvent, index: number) {
    if (consumeClickSuppression(event)) return;
    player.playIndex(index);
  }

  function onGroupClick(event: MouseEvent, key: string) {
    if (consumeClickSuppression(event)) return;
    toggleGroup(key);
  }

  // Initial background scan progress / cancel.
  let cancelBusy = $state(false);
  const scanPercent = $derived.by(() => {
    const progress = player.state.scanProgress;
    if (!progress || progress.total <= 0) return null;
    return Math.max(0, Math.min(100, Math.round((progress.scanned / progress.total) * 100)));
  });

  async function cancelScan() {
    cancelBusy = true;
    try {
      await player.cancelScan();
    } finally {
      cancelBusy = false;
    }
  }

  // ---- Drag by title (no handles): press the title, move ≥5px to start ----
  function startDragFromTitle(event: PointerEvent, index: number) {
    if (!canReorder || event.button !== 0) return;
    const target = event.target;
    if (!(target instanceof Element) || !target.closest(".col-title")) return;
    pendingTrackDrag = { index, x: event.clientX, y: event.clientY };
    window.addEventListener("pointermove", onDragMove);
    window.addEventListener("pointerup", onDragEnd);
    window.addEventListener("pointercancel", onDragEnd);
  }

  // Target row is derived from the pointer position over the grouped list
  // offsets (works for both full rendering and the virtualized window).
  function updateTrackDropTarget(clientY: number) {
    if (!tableEl || filtered.length === 0) return;
    const rect = tableEl.getBoundingClientRect();
    const y = clientY - rect.top + tableEl.scrollTop - HEADER_HEIGHT;
    let target: { track: Track; index: number } | null = null;
    let lastTrack: { track: Track; index: number } | null = null;
    let after = false;
    for (const entry of listLayout.entries) {
      if (entry.kind !== "track") continue;
      lastTrack = entry.row;
      if (y < entry.top + entry.height) {
        target = entry.row;
        after = y > entry.top + entry.height / 2;
        break;
      }
    }
    if (!target && lastTrack) {
      target = lastTrack;
      after = true;
    }
    if (!target) return;
    dragTarget = { index: target.index, after };
  }

  function onDragMove(event: PointerEvent) {
    const pending = pendingTrackDrag;
    if (!pending) return;
    if (draggingIndex === null) {
      if (Math.hypot(event.clientX - pending.x, event.clientY - pending.y) < 5) return;
      dragFrom = pending.index;
      dragTarget = null;
      draggingIndex = pending.index;
    }
    event.preventDefault();
    updateTrackDropTarget(event.clientY);
  }

  async function onDragEnd() {
    window.removeEventListener("pointermove", onDragMove);
    window.removeEventListener("pointerup", onDragEnd);
    window.removeEventListener("pointercancel", onDragEnd);
    const moved = draggingIndex !== null;
    const from = dragFrom;
    const target = dragTarget;
    pendingTrackDrag = null;
    dragFrom = null;
    draggingIndex = null;
    dragTarget = null;
    if (!moved || from === null || !target) return;
    suppressNextClick();
    let to = target.index + (target.after ? 1 : 0);
    if (from < to) to -= 1;
    to = Math.max(0, Math.min(player.state.queue.length - 1, to));
    if (to !== from) {
      await player.moveTrack(from, to);
    }
  }

  function startGroupDrag(event: PointerEvent, key: string) {
    if (!canReorder || galleryGroups.length < 2 || event.button !== 0) return;
    const target = event.target;
    if (!(target instanceof Element) || !target.closest(".pl-group-title")) return;
    pendingGroupDrag = { key, x: event.clientX, y: event.clientY };
    window.addEventListener("pointermove", onGroupDragMove);
    window.addEventListener("pointerup", onGroupDragEnd);
    window.addEventListener("pointercancel", onGroupDragEnd);
  }

  function onGroupDragMove(event: PointerEvent) {
    const pending = pendingGroupDrag;
    if (!pending || !tableEl) return;
    if (draggingGroup === null) {
      if (Math.hypot(event.clientX - pending.x, event.clientY - pending.y) < 5) return;
      groupDragFrom = pending.key;
      draggingGroup = pending.key;
      groupDragTarget = null;
    }
    event.preventDefault();
    const headers = listLayout.entries.filter(
      (entry): entry is Extract<ListEntry, { kind: "header" }> => entry.kind === "header",
    );
    if (headers.length === 0) return;
    const rect = tableEl.getBoundingClientRect();
    const y = event.clientY - rect.top + tableEl.scrollTop - HEADER_HEIGHT;
    let targetPos = headers.length - 1;
    let after = true;
    if (y < headers[0].top) {
      targetPos = 0;
      after = false;
    } else {
      for (let i = 0; i < headers.length; i++) {
        const entry = headers[i];
        if (y < entry.top + entry.height) {
          targetPos = i;
          after = y > entry.top + entry.height / 2;
          break;
        }
      }
    }
    groupDragTarget = { key: headers[targetPos].group.key, after };
  }

  async function onGroupDragEnd() {
    window.removeEventListener("pointermove", onGroupDragMove);
    window.removeEventListener("pointerup", onGroupDragEnd);
    window.removeEventListener("pointercancel", onGroupDragEnd);
    const moved = draggingGroup !== null;
    const from = groupDragFrom;
    const target = groupDragTarget;
    pendingGroupDrag = null;
    groupDragFrom = null;
    draggingGroup = null;
    groupDragTarget = null;
    if (!moved || !from || !target || target.key === from) return;
    suppressNextClick();
    await player.moveFolder(from, target.key, target.after);
  }

  onDestroy(() => {
    window.removeEventListener("pointermove", onDragMove);
    window.removeEventListener("pointerup", onDragEnd);
    window.removeEventListener("pointercancel", onDragEnd);
    window.removeEventListener("pointermove", onGroupDragMove);
    window.removeEventListener("pointerup", onGroupDragEnd);
    window.removeEventListener("pointercancel", onGroupDragEnd);
  });
</script>

<svelte:window onkeydown={onWindowKeydown} onpointerdown={onWindowPointerDown} />

{#snippet folderCard(group: GalleryGroup)}
  <article
    class="g-card"
    class:has-current={group.items.some((item) => item.index === player.state.currentIndex)}
  >
    <button
      class="g-cover"
      onclick={() => player.playIndex(group.items[0].index)}
      aria-label={`${group.title} 첫 곡 재생`}
      title={`${group.title} · 첫 곡 재생`}
    >
      <CoverImage path={group.coverPath} alt={`${group.title} 커버`} />
      <span class="g-play" aria-hidden="true">
        <svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor">
          <path d="M8 5.6v12.8a.9.9 0 0 0 1.4.75l9.5-6.4a.9.9 0 0 0 0-1.5l-9.5-6.4A.9.9 0 0 0 8 5.6z" />
        </svg>
      </span>
      <span class="g-count">{group.items.length}곡</span>
    </button>

    <div class="g-meta">
      <div class="g-title" title={group.key}>{group.title}</div>
      <div class="g-sub">
        {group.totalMs > 0 ? formatTime(group.totalMs) : "--:--"} · {group.items.length}곡
      </div>
      <button
        class="g-remove"
        onclick={() => void player.promptDeleteFolder({ key: group.key, title: group.title, count: group.items.length })}
        aria-label={`${group.title} 폴더 삭제`}
        title="삭제"
      >✕</button>
    </div>

    <div class="g-tracks">
      {#each group.items as item (item.track.id)}
        {@const bg = player.state.trackColors[item.track.id]}
        <button
          class="g-track"
          class:active={player.state.currentIndex === item.index}
          class:custom-color={Boolean(bg)}
          style={bg ? `--track-bg:${bg};` : undefined}
          onclick={() => player.playIndex(item.index)}
          oncontextmenu={(event) => player.openTrackMenu(event, item.track, item.index)}
          title={`${item.track.title}${item.track.artist ? ` — ${item.track.artist}` : ""}`}
        >
          <span class="g-marker">
            {#if player.state.currentIndex === item.index}
              <span
                class="eq"
                class:running={player.state.status === "playing"}
                aria-hidden="true"
              ><i></i><i></i><i></i></span>
            {:else}
              <span class="g-dot" aria-hidden="true">•</span>
            {/if}
          </span>
          <span class="g-track-title">{item.track.title}</span>
          <span class="g-track-time">
            {item.track.durationMs > 0 ? formatTime(item.track.durationMs) : "--:--"}
          </span>
        </button>
      {/each}
    </div>
  </article>
{/snippet}

<section
  class="playlist panel"
  class:library-drop-target={player.libraryDragActive}
  style={playlistStyle}
>
  {#if player.libraryDragActive}
    <div class="library-drop-hint" aria-hidden="true">
      <span class="library-drop-icon">＋</span>
      여기에 놓아 재생목록에 추가
    </div>
  {/if}
  <header class="playlist-head">
    <button
      type="button"
      class="pl-title"
      class:menu-open={titleMenuOpen}
      bind:this={titleBtnEl}
      onclick={toggleTitleMenu}
      aria-haspopup="menu"
      aria-expanded={titleMenuOpen}
      aria-label="재생목록 메뉴 (M3U 저장 / M3U 열기 / M3U 파일 목록)"
      title="재생목록 메뉴 · M3U 저장 / M3U 열기 / 저장한 M3U 파일"
    >
      <span class="pl-icon" aria-hidden="true">≡</span>
      재생목록
      <span class="count">
        {filter.trim() || onlyColored ? `${filtered.length}/${player.state.queue.length}` : player.state.queue.length}
      </span>
      {#if (isGallery || isMasonry) && player.state.queue.length > 0}
        <span class="sub-count">
          {galleryGroups.length}개 폴더{isMasonry ? ` · ${masonryColumns.length}열` : ""}
        </span>
      {/if}
      <svg class="pl-caret" width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m6 9 6 6 6-6" />
      </svg>
    </button>

    <div
      class="pl-menu"
      popover="auto"
      bind:this={titleMenuEl}
      data-tauri-drag-region="false"
      role="menu"
      aria-label="재생목록 메뉴"
      tabindex="-1"
      style={titleMenuStyle}
      ontoggle={syncTitleMenu}
      onkeydown={(event) => {
        if (event.key === "Escape") closeTitleMenu();
      }}
    >
      <div class="pl-menu-title">재생목록</div>
      <button
        type="button"
        class="pl-menu-item"
        role="menuitem"
        onclick={() => {
          void player.saveM3u();
          closeTitleMenu();
        }}
        disabled={player.state.queue.length === 0}
        title={player.state.queue.length === 0
          ? "저장할 곡이 없습니다"
          : "현재 재생목록을 M3U 파일로 저장"}
      >
        <span class="pl-menu-item-icon" aria-hidden="true">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 3v12M7.5 10.5 12 15l4.5-4.5M4 20h16" />
          </svg>
        </span>
        <span class="pl-menu-item-text">
          <span class="pl-menu-item-name">M3U 저장</span>
          <span class="pl-menu-item-desc">현재 재생목록을 M3U 파일로 내보내기</span>
        </span>
      </button>
      <button
        type="button"
        class="pl-menu-item"
        role="menuitem"
        onclick={() => {
          void player.importM3u();
          closeTitleMenu();
        }}
        title="M3U 파일을 재생목록에 추가"
      >
        <span class="pl-menu-item-icon" aria-hidden="true">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 15V3M7.5 7.5 12 3l4.5 4.5M4 20h16" />
          </svg>
        </span>
        <span class="pl-menu-item-text">
          <span class="pl-menu-item-name">M3U 열기</span>
          <span class="pl-menu-item-desc">M3U 파일을 재생목록에 추가</span>
        </span>
      </button>
      {#if m3uFiles.length > 0}
        <div class="pl-menu-sep" role="separator"></div>
        <div class="pl-menu-title">M3U 파일</div>
        <div class="pl-m3u-list" role="group" aria-label="저장한 M3U 파일 목록">
          {#each m3uFiles as item (item.path)}
            <button
              type="button"
              class="pl-menu-item pl-m3u-item"
              role="menuitem"
              onclick={() => {
                void player.openM3uPath(item.path);
                closeTitleMenu();
              }}
              aria-label={`${item.name} M3U 파일 열기`}
              title={`${item.path} · 클릭하여 재생목록에 추가`}
            >
              <span class="pl-menu-item-icon" aria-hidden="true">
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z" />
                  <path d="M14 3v6h6" />
                  <path d="M9.5 17.5v-5l5-1v4.5" />
                  <circle cx="8" cy="17.5" r="1.5" fill="currentColor" stroke="none" />
                  <circle cx="13" cy="16" r="1.5" fill="currentColor" stroke="none" />
                </svg>
              </span>
              <span class="pl-menu-item-text">
                <span class="pl-menu-item-name">{item.name}</span>
                <span class="pl-menu-item-desc pl-m3u-path">{item.dir}</span>
              </span>
            </button>
          {/each}
        </div>
      {/if}
    </div>

    <div class="head-tools">
      <div class="sort-tools" role="group" aria-label="재생목록 정렬">
        <select
          value={sortKey}
          onchange={onSortSelect}
          aria-label="정렬 기준"
          title="정렬 기준 (선택하면 바로 정렬)"
        >
          <option value="title">제목순</option>
          <option value="artist">아티스트순</option>
          <option value="album">앨범순</option>
          <option value="duration">시간순</option>
          <option value="fileName">파일명순</option>
          <option value="folder">폴더순</option>
        </select>
        <button
          class="sort-dir"
          onclick={toggleSortDirection}
          aria-label={sortDesc ? "내림차순 (클릭하면 오름차순)" : "오름차순 (클릭하면 내림차순)"}
          title={sortDesc ? "내림차순 ↓ (클릭: 오름차순)" : "오름차순 ↑ (클릭: 내림차순)"}
        >{sortDesc ? "↓" : "↑"}</button>
      </div>

      <div class="view-toggle" role="group" aria-label="재생목록 보기 방식">
        <button
          class:active={!isGallery && !isThumbList && !isMasonry}
          onclick={() => void player.setPlaylistView("list")}
          aria-pressed={!isGallery && !isThumbList && !isMasonry}
          aria-label="리스트형"
          title="리스트형 – 표 형식 목록"
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01" />
          </svg>
        </button>
        <button
          class:active={isGallery}
          onclick={() => void player.setPlaylistView("gallery")}
          aria-pressed={isGallery}
          aria-label="섬네일 그리드"
          title="섬네일 – 사각 그리드 (폴더 커버)"
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="3" width="7" height="7" rx="1.6" />
            <rect x="14" y="3" width="7" height="7" rx="1.6" />
            <rect x="3" y="14" width="7" height="7" rx="1.6" />
            <rect x="14" y="14" width="7" height="7" rx="1.6" />
          </svg>
        </button>
        <button
          class:active={isThumbList}
          onclick={() => void player.setPlaylistView("thumbnail")}
          aria-pressed={isThumbList}
          aria-label="섬네일 리스트형"
          title="섬네일 리스트형 – 가로로 길게 제목 바탕에 섬네일"
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
            <rect x="2.5" y="5" width="19" height="6" rx="2" />
            <rect x="2.5" y="13" width="19" height="6" rx="2" />
            <circle cx="6.3" cy="8" r="1.5" fill="currentColor" stroke="none" />
            <circle cx="6.3" cy="16" r="1.5" fill="currentColor" stroke="none" />
            <path d="M10 8h8M10 16h8" stroke-width="1.6" />
          </svg>
        </button>
        <button
          class:active={isMasonry}
          onclick={() => void player.setPlaylistView("masonry")}
          aria-pressed={isMasonry}
          aria-label="메이슨리 그리드"
          title="메이슨리 그리드 – 폴더별 카드(전체 곡 목록)를 가장 짧은 열부터 채움"
        >
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="3" width="5" height="8" rx="1.2" />
            <rect x="3" y="13.5" width="5" height="7.5" rx="1.2" />
            <rect x="9.5" y="3" width="5" height="5" rx="1.2" />
            <rect x="9.5" y="10.5" width="5" height="10.5" rx="1.2" />
            <rect x="16" y="3" width="5" height="11" rx="1.2" />
            <rect x="16" y="16.5" width="5" height="4.5" rx="1.2" />
          </svg>
        </button>
      </div>

      <div class="search">
        <button
          type="button"
          class="color-filter-btn"
          class:active={onlyColored}
          onclick={() => (onlyColored = !onlyColored)}
          aria-pressed={onlyColored}
          aria-label="색 지정한 곡만 보기"
          title="우클릭으로 색을 지정한 곡만 표시"
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12 3a9 9 0 1 0 0 18h1.4a2.3 2.3 0 0 0 0-4.6H12a2 2 0 0 1 0-4h3.2A4.8 4.8 0 0 0 12 3z" />
            <circle cx="7.6" cy="11.6" r="1.1" fill="currentColor" stroke="none" />
            <circle cx="10.2" cy="7.8" r="1.1" fill="currentColor" stroke="none" />
            <circle cx="14.8" cy="7.4" r="1.1" fill="currentColor" stroke="none" />
          </svg>
        </button>
        <button
          type="button"
          class="smart-btn"
          class:open={smartOpen}
          class:saved={activeSmart !== null}
          bind:this={smartButtonEl}
          onclick={() => void toggleSmartPopover()}
          aria-label="스마트 재생목록"
          aria-expanded={smartOpen}
          title="스마트 재생목록 (저장된 검색식 불러오기 / 현재 검색 저장)"
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
            <path d="M6 3h12a1 1 0 0 1 1 1v17l-7-4-7 4V4a1 1 0 0 1 1-1z" />
          </svg>
        </button>
        <input
          type="search"
          placeholder={'검색 · artist:값 -제외'}
          title={'고급 검색: 공백으로 여러 단어(AND), "문구", -단어(제외), 필드 지정 title: artist: album: file: path: folder: ext:'}
          bind:value={filter}
          aria-label="재생목록 검색"
        />
        {#if filter}
          <button class="search-clear" onclick={() => (filter = "")} aria-label="검색 지우기">✕</button>
        {/if}

        {#if smartOpen}
          <div class="smart-pop" bind:this={smartPopoverEl} role="dialog" aria-label="스마트 재생목록">
            <div class="smart-pop-title">스마트 재생목록</div>
            {#if smartPlaylists.length === 0}
              <div class="smart-empty">저장된 스마트 재생목록이 없습니다.</div>
            {:else}
              <div class="smart-list">
                {#each smartPlaylists as item (item.name)}
                  <div class="smart-item-row" class:active={activeSmart?.name === item.name}>
                    <button
                      type="button"
                      class="smart-item"
                      onclick={() => applySmartPlaylist(item)}
                      title={`검색식 적용: ${item.query}`}
                    >
                      <span class="smart-item-name">{item.name}</span>
                      <span class="smart-item-query">{item.query}</span>
                    </button>
                    <button
                      type="button"
                      class="smart-item-delete"
                      onclick={() => void player.deleteSmartPlaylist(item.name)}
                      aria-label={`${item.name} 스마트 재생목록 삭제`}
                      title="스마트 재생목록 삭제"
                    >✕</button>
                  </div>
                {/each}
              </div>
            {/if}
            <div class="smart-save">
              {#if filter.trim()}
                <input
                  type="text"
                  placeholder="이름 (예: Rock 90s)"
                  maxlength="40"
                  bind:this={smartInputEl}
                  bind:value={smartName}
                  aria-label="스마트 재생목록 이름"
                />
                <button
                  type="button"
                  class="smart-save-btn"
                  onclick={() => void submitSmartPlaylist()}
                  disabled={!smartName.trim()}
                  title="현재 검색식을 이 이름으로 저장 (같은 이름은 덮어쓰기)"
                >저장</button>
              {:else}
                <div class="smart-empty">검색식을 입력하면 현재 검색을 스마트 재생목록으로 저장할 수 있습니다.</div>
              {/if}
            </div>
          </div>
        {/if}
      </div>

      <button
        type="button"
        class="collapse-all-btn"
        onclick={toggleAllGroups}
        disabled={!(isList || isThumbList) || galleryGroups.length === 0}
        aria-label={allGroupsCollapsed ? "모든 폴더 펼치기" : "모든 폴더 접기"}
        title={(isList || isThumbList)
          ? allGroupsCollapsed
            ? "모든 폴더 펼치기 (리스트형·섬네일 리스트형)"
            : "모든 폴더 접기 (리스트형·섬네일 리스트형)"
          : "모든 폴더 접기/펼치기는 리스트형과 섬네일 리스트형에서 사용할 수 있습니다"}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
          {#if allGroupsCollapsed}
            <path d="M8.5 11.5 12 15l3.5-3.5M8.5 15.5 12 19l3.5-3.5" />
          {:else}
            <path d="M8.5 15 12 11.5 15.5 15M8.5 19 12 15.5 15.5 19" />
          {/if}
        </svg>
      </button>
    </div>
  </header>

  {#if player.state.queue.length === 0}
    {#if player.state.scanning}
      {@const progress = player.state.scanProgress}
      <div class="playlist-empty scanning" role="status" aria-live="polite">
        <span class="scan-bar" class:determinate={scanPercent !== null}>
          <i style={scanPercent !== null ? `width:${scanPercent}%` : undefined}></i>
        </span>
        <div class="scan-title">음악 라이브러리를 불러오는 중…</div>
        {#if progress && progress.total > 0}
          <div class="scan-detail">{progress.scanned} / {progress.total}곡 · {scanPercent}%</div>
        {/if}
        <button
          type="button"
          class="scan-cancel"
          onclick={() => void cancelScan()}
          disabled={cancelBusy}
          title="스캔을 멈추고 지금까지 읽은 곡만 유지합니다"
        >{cancelBusy ? "취소 중…" : "스캔 취소"}</button>
      </div>
    {:else}
      <div class="playlist-empty">
        표시할 곡이 없습니다. 옵션에서 음악 폴더를 추가하거나<br />
        창으로 폴더를 끌어다 놓으세요.
      </div>
    {/if}
  {:else if filtered.length === 0}
    <div class="playlist-empty">
      {#if onlyColored && !filter.trim()}
        색을 지정한 곡이 없습니다.<br />
        <span class="search-hint">곡을 우클릭해 색을 지정하면 여기에만 표시됩니다.</span>
      {:else if onlyColored}
        “{filter}” 검색 결과 중 색을 지정한 곡이 없습니다.<br />
        <span class="search-hint">색 지정 보기를 끄면 검색 결과가 모두 표시됩니다.</span>
      {:else}
        “{filter}” 검색 결과가 없습니다.<br />
        <span class="search-hint">
          필드 검색: title: artist: album: file: path: folder: ext: · 제외: -단어 · 문구: "여러 단어"
        </span>
      {/if}
    </div>
  {:else if isGallery}
    <div class="gallery">
      {#each galleryGroups as group (group.key)}
        {@render folderCard(group)}
      {/each}
    </div>
  {:else if isMasonry}
    <div
      class="masonry"
      bind:clientWidth={masonryWidth}
      role="group"
      aria-label="폴더별 메이슨리 그리드"
    >
      {#each masonryColumns as column, columnIndex (columnIndex)}
        <div class="masonry-col">
          {#each column.groups as group (group.key)}
            {@render folderCard(group)}
          {/each}
        </div>
      {/each}
    </div>
  {:else if isThumbList}
    <div
      class="thumb-list"
      bind:this={thumbTableEl}
      bind:clientHeight={thumbTableHeight}
      onscroll={onThumbScroll}
      role="group"
      aria-label="앨범별 썸네일 리스트"
    >
      <div class="tl-canvas" style={`height:${thumbLayout.totalHeight}px`}>
        {#each thumbVisibleAlbums as album (album.group.key)}
          <section
            class="tl-album"
            class:collapsed={album.collapsed}
            class:has-current={album.group.items.some(
              (item) => item.index === player.state.currentIndex,
            )}
            style={`top:${album.top}px;height:${album.height}px;`}
            aria-label={`${album.group.title} 앨범`}
          >
            <span class="tl-album-bg" aria-hidden="true">
              <CoverImage path={album.group.coverPath} alt="" />
            </span>
            <span class="tl-album-shade" aria-hidden="true"></span>
            <button
              type="button"
              class="tl-album-head"
              onclick={() => toggleGroup(album.group.key)}
              aria-expanded={!album.collapsed}
              title={`${album.group.title} · ${album.collapsed ? "펼치기" : "접기"} (${album.group.items.length}곡)`}
            >
              <span class="pl-chevron tl-chevron" class:collapsed={album.collapsed} aria-hidden="true">▾</span>
              <span class="tl-album-icon" aria-hidden="true">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                  <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                </svg>
              </span>
              <span class="tl-album-title" title={album.group.key}>{album.group.title}</span>
              <span class="tl-album-meta">
                {album.group.items.length}곡{album.group.totalMs > 0
                  ? ` · ${formatTime(album.group.totalMs)}`
                  : ""}
              </span>
            </button>
            {#each album.rows as row (row.item.track.id)}
              {@const bg = player.state.trackColors[row.item.track.id]}
              <div
                class="tl-wrap"
                class:current={player.state.currentIndex === row.item.index}
                style={`top:${row.y}px;height:${row.height}px;`}
              >
                <button
                  type="button"
                  class="tl-row"
                  class:custom-color={Boolean(bg)}
                  style={bg ? `--track-bg:${bg};` : undefined}
                  onclick={() => player.playIndex(row.item.index)}
                  oncontextmenu={(event) => player.openTrackMenu(event, row.item.track, row.item.index)}
                  title={`${row.item.track.title} — ${row.item.track.relativePath}`}
                >
                  <span class="tl-idx">
                    {#if player.state.currentIndex === row.item.index}
                      <span
                        class="eq"
                        class:running={player.state.status === "playing"}
                        aria-hidden="true"
                      ><i></i><i></i><i></i></span>
                    {:else}
                      {row.item.index + 1}
                    {/if}
                  </span>
                  <span class="tl-text">
                    <span class="tl-title">{row.item.track.title}</span>
                    <span class="tl-sub">
                      {row.item.track.artist ?? "알 수 없는 아티스트"}{#if row.item.track.album} · {row.item.track.album}{/if}
                    </span>
                  </span>
                  <span class="tl-time">
                    {row.item.track.durationMs > 0 ? formatTime(row.item.track.durationMs) : "--:--"}
                  </span>
                </button>
                <button
                  type="button"
                  class="tl-remove"
                  onclick={() => void player.promptDeleteTrack(row.item.track, row.item.index)}
                  aria-label={`${row.item.track.title} 삭제`}
                  title="삭제"
                >✕</button>
              </div>
            {/each}
          </section>
        {/each}
      </div>
    </div>
  {:else}
    <div
      class="pl-table"
      class:reorderable={canReorder}
      bind:this={tableEl}
      bind:clientHeight={tableHeight}
      onscroll={onTableScroll}
    >
      <div class="pl-row header-row" aria-hidden="true">
        <span class="col-idx">#</span>
        <span class="col-title">제목</span>
        <span class="col-artist">아티스트</span>
        <span class="col-album">앨범</span>
        <span class="col-time">시간</span>
      </div>

      {#if listVirtual && listWindow.topSpacer > 0}
        <div class="v-spacer" style={`height:${listWindow.topSpacer}px`} aria-hidden="true"></div>
      {/if}

      {#each listVisibleEntries as entry (entry.key)}
        {#if entry.kind === "header"}
          {@const group = entry.group}
          <div
            class="pl-group"
            data-folder={group.key}
            class:dragging={draggingGroup === group.key}
            class:drop-before={groupDragTarget?.key === group.key && !groupDragTarget.after}
            class:drop-after={groupDragTarget?.key === group.key && groupDragTarget.after}
          >
            <button
              type="button"
              class="pl-group-head"
              onclick={(event) => onGroupClick(event, group.key)}
              onpointerdown={(event) => startGroupDrag(event, group.key)}
              aria-expanded={!isGroupCollapsed(group.key)}
              title={`${group.title} · ${isGroupCollapsed(group.key) ? "펼치기" : "접기"} (${group.items.length}곡)${canReorder ? " · 제목을 끌어 폴더 순서 변경" : ""}`}
            >
              <span class="pl-chevron" class:collapsed={isGroupCollapsed(group.key)} aria-hidden="true">▾</span>
              <span class="pl-group-icon" aria-hidden="true">
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
                  <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                </svg>
              </span>
              <span class="pl-group-title">{group.title}</span>
              <span class="pl-group-meta">
                {group.items.length}곡{group.totalMs > 0 ? ` · ${formatTime(group.totalMs)}` : ""}
              </span>
            </button>
          </div>
        {:else}
          {@const row = entry.row}
          {@const bg = player.state.trackColors[row.track.id]}
          <div
            class="row-wrap"
            class:dragging={draggingIndex === row.index}
            class:drop-before={dragTarget?.index === row.index && !dragTarget.after}
            class:drop-after={dragTarget?.index === row.index && dragTarget.after}
            data-index={row.index}
          >
            <button
              class="pl-row track-row"
              class:current={player.state.currentIndex === row.index}
              class:custom-color={Boolean(bg)}
              style={bg ? `--track-bg:${bg};` : undefined}
              onclick={(event) => onTrackClick(event, row.index)}
              onpointerdown={(event) => startDragFromTitle(event, row.index)}
              oncontextmenu={(event) => player.openTrackMenu(event, row.track, row.index)}
              title={`${row.track.title} — ${row.track.relativePath}${canReorder ? " · 제목을 끌어 순서 변경" : ""}`}
            >
              <span class="col-idx">
                {#if player.state.currentIndex === row.index}
                  <span
                    class="eq"
                    class:running={player.state.status === "playing"}
                    aria-hidden="true"
                  ><i></i><i></i><i></i></span>
                {:else}
                  {row.index + 1}
                {/if}
              </span>
              <span class="col-title">
                <span class="cell-title">{row.track.title}</span>
                <span class="cell-file">{row.track.relativePath}</span>
              </span>
              <span class="col-artist">{row.track.artist ?? "—"}</span>
              <span class="col-album">{row.track.album ?? "—"}</span>
              <span class="col-time">
                {row.track.durationMs > 0 ? formatTime(row.track.durationMs) : "--:--"}
              </span>
            </button>

            <button
              class="row-remove"
              onclick={() => void player.promptDeleteTrack(row.track, row.index)}
              aria-label={`${row.track.title} 삭제`}
              title="삭제"
            >✕</button>
          </div>
        {/if}
      {/each}

      {#if listVirtual && listWindow.bottomSpacer > 0}
        <div class="v-spacer" style={`height:${listWindow.bottomSpacer}px`} aria-hidden="true"></div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .panel {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    overflow: hidden;
  }

  .library-drop-hint {
    position: absolute;
    inset: 0;
    z-index: 90;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    border-radius: var(--radius);
    border: 2px dashed rgba(255, 164, 43, 0.9);
    background: rgba(8, 12, 17, 0.78);
    color: #ffe2b8;
    font-size: 13px;
    font-weight: 700;
    letter-spacing: -0.01em;
    pointer-events: none;
    backdrop-filter: blur(2px);
  }

  .library-drop-icon {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border-radius: 8px;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    color: #1a1208;
    font-size: 15px;
    font-weight: 700;
  }

  .playlist-head {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 16px;
    border-bottom: 1px solid var(--border-soft);
  }

  .pl-title {
    position: relative;
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 4px 7px;
    margin: -4px -7px;
    border-radius: 8px;
    font-size: 13px;
    font-weight: 700;
    letter-spacing: 0.01em;
    white-space: nowrap;
    transition: background 0.12s, color 0.12s;
  }

  .pl-title:hover,
  .pl-title.menu-open {
    background: #17212c;
  }

  .pl-caret {
    flex: none;
    color: #6b7c90;
    transition: transform 0.12s, color 0.12s;
  }

  .pl-title:hover .pl-caret,
  .pl-title.menu-open .pl-caret {
    color: var(--accent);
  }

  .pl-title.menu-open .pl-caret {
    transform: rotate(180deg);
  }

  .pl-icon {
    color: var(--accent);
    font-size: 15px;
    line-height: 1;
  }

  .pl-menu {
    position: fixed;
    inset: auto;
    margin: 0;
    width: 244px;
    max-width: calc(100vw - 16px);
    height: auto;
    padding: 8px;
    border: 1px solid #2a3644;
    border-radius: 12px;
    background: #101821;
    color: #cbd7e4;
    box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55);
    overflow: visible;
    font-size: 12px;
    text-align: left;
  }

  .pl-menu:not(:popover-open) {
    display: none;
  }

  .pl-menu-title {
    padding: 2px 8px 6px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .pl-menu-sep {
    height: 1px;
    margin: 6px 4px;
    background: #223040;
  }

  .pl-m3u-list {
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-height: 228px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .pl-m3u-item .pl-menu-item-text {
    flex: 1;
  }

  .pl-m3u-item .pl-menu-item-name,
  .pl-m3u-item .pl-menu-item-desc {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pl-menu-item {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 8px;
    border-radius: 8px;
    text-align: left;
    color: #cbd7e4;
    transition: background 0.12s;
  }

  .pl-menu-item:hover:not(:disabled) {
    background: #182330;
  }

  .pl-menu-item:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .pl-menu-item-icon {
    flex: none;
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 7px;
    background: #17212c;
    border: 1px solid #243140;
    color: var(--accent);
  }

  .pl-menu-item-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .pl-menu-item-name {
    font-size: 12px;
    font-weight: 700;
    color: #e9eef5;
  }

  .pl-menu-item-desc {
    font-size: 10px;
    line-height: 1.35;
    color: #8b9bb0;
    white-space: normal;
  }

  .count {
    font-family: var(--mono);
    font-size: 10.5px;
    font-weight: 500;
    color: var(--dim);
    background: #1a232e;
    border-radius: 999px;
    padding: 1px 7px;
  }

  .sub-count {
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 500;
    color: var(--dim);
  }

  .head-tools {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }

  .view-toggle {
    display: flex;
    gap: 2px;
    padding: 2px;
    border-radius: 8px;
    background: #0d1217;
    border: 1px solid #202b37;
    flex: none;
  }

  .view-toggle button {
    width: 28px;
    height: 26px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: var(--dim);
    transition: background 0.12s, color 0.12s;
  }

  .view-toggle button:hover {
    color: var(--text);
  }

  .view-toggle button.active {
    background: #1e2a37;
    color: var(--accent);
  }

  .sort-tools {
    display: flex;
    align-items: center;
    gap: 1px;
    flex: none;
    padding: 2px;
    border-radius: 8px;
    background: #0d1217;
    border: 1px solid #202b37;
  }

  .sort-tools select {
    height: 26px;
    padding: 0 2px 0 4px;
    border: none;
    background: transparent;
    color: #93a4b8;
    font-size: 10.5px;
    font-weight: 600;
    outline: none;
    cursor: pointer;
  }

  .sort-tools select:hover {
    color: #ffd08a;
  }

  .sort-tools select option {
    background: #0f151c;
    color: #e6edf5;
  }

  .sort-tools .sort-dir {
    width: 24px;
    height: 26px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: var(--accent);
    font-size: 12px;
    font-weight: 700;
    transition: background 0.12s, color 0.12s;
  }

  .sort-tools .sort-dir:hover {
    background: #1a2431;
    color: #ffd08a;
  }

  .collapse-all-btn {
    flex: none;
    width: 30px;
    height: 30px;
    display: grid;
    place-items: center;
    border-radius: 8px;
    background: #0d1217;
    border: 1px solid #202b37;
    color: #93a4b8;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .collapse-all-btn:hover:not(:disabled) {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.4);
    background: rgba(255, 164, 43, 0.06);
  }

  .collapse-all-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .search {
    position: relative;
    display: flex;
    align-items: center;
    min-width: 0;
  }

  .search > input {
    width: 176px;
    max-width: 100%;
    background: #0d1217;
    border: 1px solid #202b37;
    border-radius: 8px;
    padding: 7px 28px 7px 54px;
    font-size: 12px;
    color: var(--text);
    outline: none;
    transition: border-color 0.15s;
  }

  .search > input::placeholder {
    color: var(--dim);
  }

  .search > input:focus {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .search > input::-webkit-search-cancel-button {
    display: none;
  }

  .search > .search-clear {
    position: absolute;
    right: 7px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--dim);
    font-size: 10.5px;
    padding: 2px;
    z-index: 2;
  }

  .search > .search-clear:hover {
    color: var(--text);
  }

  .color-filter-btn,
  .smart-btn {
    position: absolute;
    top: 50%;
    transform: translateY(-50%);
    width: 22px;
    height: 22px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #6b7c90;
    z-index: 2;
    transition: color 0.12s, background 0.12s;
  }

  .color-filter-btn {
    left: 4px;
  }

  .color-filter-btn:hover {
    color: #ffd08a;
    background: #182330;
  }

  .color-filter-btn.active {
    color: var(--accent);
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px rgba(255, 164, 43, 0.35);
  }

  .smart-btn {
    left: 28px;
  }

  .smart-btn:hover,
  .smart-btn.open {
    color: #ffd08a;
    background: #182330;
  }

  .smart-btn.saved {
    color: var(--accent);
  }

  .smart-pop {
    position: absolute;
    top: calc(100% + 8px);
    right: 0;
    z-index: 40;
    width: 312px;
    max-width: min(312px, calc(100vw - 40px));
    padding: 10px;
    border-radius: 12px;
    border: 1px solid #263445;
    background: #101821;
    box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55);
    color: #cbd7e4;
    font-size: 12px;
    text-align: left;
  }

  .smart-pop-title {
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--muted);
    margin-bottom: 6px;
  }

  .smart-empty {
    color: var(--dim);
    font-size: 11px;
    line-height: 1.55;
    padding: 4px 2px;
  }

  .smart-list {
    display: flex;
    flex-direction: column;
    gap: 3px;
    max-height: 210px;
    overflow-y: auto;
    margin-bottom: 8px;
  }

  .smart-item-row {
    display: flex;
    align-items: stretch;
    gap: 3px;
    border-radius: 8px;
    border: 1px solid transparent;
  }

  .smart-item-row:hover {
    background: #15202b;
  }

  .smart-item-row.active {
    border-color: rgba(255, 164, 43, 0.45);
    background: rgba(255, 164, 43, 0.08);
  }

  .smart-item {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 6px 8px;
    text-align: left;
    border-radius: 7px;
  }

  .smart-item-name {
    font-size: 12px;
    font-weight: 600;
    color: #e6edf5;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .smart-item-query {
    font-family: var(--mono);
    font-size: 9.5px;
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .smart-item-delete {
    flex: none;
    width: 26px;
    border-radius: 7px;
    color: #5b6878;
    font-size: 10px;
  }

  .smart-item-delete:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.12);
  }

  .smart-save {
    display: flex;
    align-items: center;
    gap: 6px;
    padding-top: 8px;
    border-top: 1px solid var(--border-soft);
  }

  .smart-save input {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0 8px;
    border-radius: 8px;
    background: #0b1117;
    border: 1px solid #24303e;
    color: var(--text);
    font-size: 12px;
    outline: none;
  }

  .smart-save input:focus {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .smart-save-btn {
    flex: none;
    height: 30px;
    padding: 0 11px;
    border-radius: 8px;
    background: var(--accent);
    color: #1a1208;
    font-size: 11.5px;
    font-weight: 700;
  }

  .smart-save-btn:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .smart-save .smart-empty {
    padding: 0;
  }

  .v-spacer {
    flex: none;
    pointer-events: none;
  }

  .search-hint {
    display: inline-block;
    margin-top: 6px;
    font-size: 11px;
    color: var(--dim);
    opacity: 0.85;
  }

  .playlist-empty {
    padding: 32px 20px;
    text-align: center;
    color: var(--dim);
    font-size: 13px;
    line-height: 1.7;
  }

  .playlist-empty.scanning {
    color: #b9c6d6;
  }

  .playlist-empty.scanning .scan-bar {
    margin-bottom: 12px;
  }

  .scan-title {
    color: #c6d2e0;
    font-weight: 600;
  }

  .scan-detail {
    margin-top: 4px;
    font-family: var(--mono);
    font-size: 11px;
    color: #93a4b8;
  }

  .scan-cancel {
    margin-top: 12px;
    height: 28px;
    padding: 0 14px;
    border-radius: 8px;
    background: #1a2430;
    border: 1px solid #2a3747;
    color: #c6d2e0;
    font-size: 11.5px;
    font-weight: 600;
  }

  .scan-cancel:hover:not(:disabled) {
    background: #223040;
    color: #fff;
  }

  /* ---------------- Masonry view (shortest-column folder cards) ---------------- */
  .masonry {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    align-items: flex-start;
    gap: 14px;
    padding: 14px;
  }

  .masonry-col {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .masonry .g-card {
    width: 100%;
  }

  /* Masonry shows the complete track list of every folder (no inner scroll). */
  .masonry .g-tracks {
    max-height: none;
    overflow-y: visible;
  }

  /* ---------------- Thumbnail list view (one cover photo per album) ---------------- */
  .thumb-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .tl-canvas {
    position: relative;
    width: 100%;
  }

  .tl-album {
    position: absolute;
    left: 12px;
    right: 12px;
    border-radius: 12px;
    border: 1px solid #1f2a36;
    background: #0c1116;
    overflow: hidden;
    transition: border-color 0.12s, box-shadow 0.12s;
  }

  .tl-album:hover {
    border-color: #314255;
  }

  .tl-album.has-current {
    border-color: rgba(255, 164, 43, 0.55);
    box-shadow: 0 0 0 1px rgba(255, 164, 43, 0.16);
  }

  .tl-album-bg {
    position: absolute;
    inset: 0;
    display: block;
    opacity: 0.78;
    pointer-events: none;
  }

  .tl-album-shade {
    position: absolute;
    inset: 0;
    pointer-events: none;
    background:
      linear-gradient(180deg, rgba(8, 12, 17, 0.5) 0%, rgba(8, 12, 17, 0.12) 40%, rgba(8, 12, 17, 0.32) 100%),
      linear-gradient(90deg, rgba(8, 12, 17, 0.94) 0%, rgba(8, 12, 17, 0.82) 48%, rgba(8, 12, 17, 0.46) 100%);
  }

  .tl-album-head {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    width: 100%;
    height: var(--tl-head-h, 34px);
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 14px;
    border: 0;
    border-bottom: 1px solid rgba(255, 255, 255, 0.07);
    border-radius: 0;
    background: linear-gradient(180deg, rgba(8, 12, 17, 0.42), rgba(8, 12, 17, 0.08));
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background 0.12s;
  }

  .tl-album-head:hover {
    background: linear-gradient(180deg, rgba(22, 32, 44, 0.72), rgba(8, 12, 17, 0.2));
  }

  .tl-album-head:focus-visible {
    outline: 1px solid rgba(255, 164, 43, 0.75);
    outline-offset: -2px;
  }

  .tl-chevron {
    color: var(--pl-track-color);
    opacity: 0.8;
    font-size: 12px;
  }

  .tl-album.collapsed .tl-album-bg {
    opacity: 0.5;
  }

  .tl-album-icon {
    flex: none;
    display: grid;
    place-items: center;
    color: var(--accent);
    opacity: 0.9;
  }

  .tl-album-title {
    flex: 1;
    min-width: 0;
    font-size: var(--pl-title-size);
    font-weight: 700;
    color: var(--pl-title-color);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 1px 4px rgba(0, 0, 0, 0.7);
  }

  .tl-album-meta {
    flex: none;
    font-family: var(--mono);
    font-size: 10px;
    color: var(--pl-track-color);
    opacity: 0.72;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.65);
  }

  .tl-wrap {
    position: absolute;
    left: 0;
    right: 0;
  }

  .tl-row {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    height: 100%;
    padding: 0 84px 0 14px;
    background: transparent;
    text-align: left;
    transition: background 0.12s;
  }

  .tl-row:hover {
    background: rgba(255, 255, 255, 0.07);
  }

  .tl-wrap.current .tl-row {
    background: linear-gradient(90deg, rgba(255, 164, 43, 0.22), rgba(255, 164, 43, 0.04));
    box-shadow: inset 3px 0 0 var(--accent);
  }

  .tl-row.custom-color,
  .tl-row.custom-color:hover {
    background: var(--track-bg);
  }

  .tl-row.custom-color:hover {
    filter: brightness(1.1);
  }

  .tl-wrap.current .tl-row.custom-color {
    background:
      linear-gradient(90deg, rgba(255, 164, 43, 0.22), rgba(255, 164, 43, 0.04)),
      var(--track-bg);
    box-shadow: inset 3px 0 0 var(--accent);
    filter: none;
  }

  .tl-idx {
    flex: none;
    width: 24px;
    display: flex;
    align-items: center;
    font-family: var(--mono);
    font-size: 10.5px;
    color: #a9b8ca;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.65);
  }

  .tl-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .tl-title {
    color: var(--pl-track-color);
    font-size: var(--pl-track-size);
    font-weight: 700;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 1px 4px rgba(0, 0, 0, 0.65);
  }

  .tl-wrap.current .tl-title {
    color: #ffd08a;
  }

  .tl-sub {
    color: var(--pl-track-color);
    opacity: 0.72;
    font-size: max(9px, calc(var(--pl-track-size) - 1.5px));
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.6);
  }

  .tl-time {
    flex: none;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--pl-track-color);
    opacity: 0.82;
    text-shadow: 0 1px 3px rgba(0, 0, 0, 0.6);
  }

  .tl-remove {
    position: absolute;
    right: 10px;
    top: 50%;
    transform: translateY(-50%);
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #a7b5c6;
    font-size: 10px;
    opacity: 0;
    transition: opacity 0.12s, color 0.12s, background 0.12s;
    z-index: 2;
  }

  .tl-wrap:hover .tl-remove,
  .tl-wrap:focus-within .tl-remove {
    opacity: 1;
  }

  .tl-remove:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.16);
  }

  /* ---------------- List view ---------------- */
  .pl-table {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .pl-row {
    display: grid;
    grid-template-columns: 34px minmax(0, 1.7fr) minmax(0, 1fr) minmax(0, 1fr) 56px;
    align-items: center;
    gap: 12px;
    width: 100%;
    padding: 0 30px 0 16px;
    text-align: left;
  }

  .reorderable .pl-row {
    padding-left: 16px;
  }

  .header-row {
    position: sticky;
    top: 0;
    z-index: 2;
    height: 32px;
    background: #121820;
    border-bottom: 1px solid var(--border-soft);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.09em;
    text-transform: uppercase;
    color: var(--dim);
  }

  .pl-group {
    position: relative;
    height: 38px;
    display: flex;
    align-items: center;
    padding: 0 4px 0 6px;
    background: #101720;
    border-bottom: 1px solid rgba(255, 255, 255, 0.05);
  }

  .pl-group.dragging {
    opacity: 0.4;
  }

  .pl-group.drop-before::before,
  .pl-group.drop-after::after {
    content: "";
    position: absolute;
    left: 10px;
    right: 10px;
    height: 2px;
    border-radius: 2px;
    background: var(--accent);
    box-shadow: 0 0 8px rgba(255, 164, 43, 0.6);
    z-index: 3;
    pointer-events: none;
  }

  .pl-group.drop-before::before {
    top: -1px;
  }

  .pl-group.drop-after::after {
    bottom: -1px;
  }

  .pl-group-head {
    display: flex;
    align-items: center;
    gap: 7px;
    width: 100%;
    height: 30px;
    padding: 0 8px;
    border-radius: 8px;
    text-align: left;
    transition: background 0.12s;
  }

  .pl-group-head:hover {
    background: rgba(255, 255, 255, 0.05);
  }

  .pl-chevron {
    flex: none;
    width: 12px;
    display: grid;
    place-items: center;
    color: var(--dim);
    font-size: 11px;
    transition: transform 0.15s;
  }

  .pl-chevron.collapsed {
    transform: rotate(-90deg);
  }

  .pl-group-icon {
    flex: none;
    display: grid;
    place-items: center;
    color: var(--accent);
    opacity: 0.85;
  }

  .pl-group-title {
    flex: 1;
    min-width: 0;
    font-size: var(--pl-title-size);
    font-weight: 700;
    color: var(--pl-title-color);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .pl-group-meta {
    flex: none;
    font-family: var(--mono);
    font-size: 10px;
    color: var(--pl-track-color);
    opacity: 0.68;
    white-space: nowrap;
  }

  .row-wrap {
    position: relative;
    height: 46px;
  }

  .row-wrap.dragging {
    opacity: 0.4;
  }

  .row-wrap.drop-before::before,
  .row-wrap.drop-after::after {
    content: "";
    position: absolute;
    left: 10px;
    right: 10px;
    height: 2px;
    border-radius: 2px;
    background: var(--accent);
    box-shadow: 0 0 8px rgba(255, 164, 43, 0.8);
    z-index: 3;
    pointer-events: none;
  }

  .row-wrap.drop-before::before {
    top: -1px;
  }

  .row-wrap.drop-after::after {
    bottom: -1px;
  }

  .track-row {
    height: 46px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.035);
    color: var(--pl-track-color);
    font-size: var(--pl-track-size);
    transition: background 0.12s;
  }

  .track-row:hover {
    background: rgba(255, 255, 255, 0.035);
  }

  .track-row.current {
    background: var(--accent-soft);
  }

  .track-row.current .cell-title {
    color: #ffd08a;
  }

  .track-row.custom-color,
  .track-row.custom-color:hover {
    background: var(--track-bg);
  }

  .track-row.custom-color:hover {
    filter: brightness(1.1);
  }

  .reorderable .pl-group-title,
  .reorderable .col-title {
    cursor: grab;
    touch-action: none;
  }

  .pl-group.dragging .pl-group-title,
  .row-wrap.dragging .col-title {
    cursor: grabbing;
  }

  .row-remove {
    position: absolute;
    right: 3px;
    top: 50%;
    transform: translateY(-50%);
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #5b6878;
    font-size: 10px;
    opacity: 0;
    transition: opacity 0.12s, color 0.12s, background 0.12s;
    z-index: 2;
  }

  .row-wrap:hover .row-remove,
  .row-wrap:focus-within .row-remove {
    opacity: 1;
  }

  .row-remove:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.12);
  }

  .col-idx {
    display: flex;
    align-items: center;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--dim);
  }

  .track-row.current .col-idx {
    color: var(--accent);
  }

  .col-title {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .cell-title {
    color: var(--pl-track-color);
    font-size: var(--pl-track-size);
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .cell-file {
    font-family: var(--mono);
    font-size: 9.5px;
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .col-artist,
  .col-album {
    color: var(--pl-track-color);
    opacity: 0.78;
    font-size: max(9px, calc(var(--pl-track-size) - 0.5px));
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .col-time {
    justify-self: end;
    font-family: var(--mono);
    font-size: 11px;
    color: var(--muted);
  }

  /* ---------------- Gallery view ---------------- */
  .gallery {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 14px;
    display: grid;
    grid-template-columns: repeat(
      auto-fill,
      minmax(min(100%, calc(204px * var(--pl-thumb-scale))), 1fr)
    );
    gap: 14px;
    align-content: start;
  }

  .g-card {
    display: flex;
    flex-direction: column;
    min-width: 0;
    border-radius: 12px;
    background: #0f151c;
    border: 1px solid #1f2a36;
    overflow: hidden;
    transition: border-color 0.15s, transform 0.15s, box-shadow 0.15s;
  }

  .g-card:hover {
    border-color: #2e3d4e;
    transform: translateY(-1px);
    box-shadow: 0 10px 24px rgba(0, 0, 0, 0.35);
  }

  .g-card.has-current {
    border-color: rgba(255, 164, 43, 0.5);
    box-shadow: 0 0 0 1px rgba(255, 164, 43, 0.15);
  }

  .g-cover {
    position: relative;
    display: block;
    width: 100%;
    aspect-ratio: 1 / 1;
    overflow: hidden;
    background: #0c1116;
  }

  .g-cover :global(.cover) {
    transition: transform 0.25s ease;
  }

  .g-cover:hover :global(.cover),
  .g-cover:focus-visible :global(.cover) {
    transform: scale(1.04);
  }

  .g-play {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgba(6, 9, 12, 0.38);
    color: #fff;
    opacity: 0;
    transition: opacity 0.15s;
    filter: drop-shadow(0 2px 10px rgba(0, 0, 0, 0.6));
  }

  .g-cover:hover .g-play,
  .g-cover:focus-visible .g-play {
    opacity: 1;
  }

  .g-count {
    position: absolute;
    left: 8px;
    bottom: 8px;
    background: rgba(8, 11, 15, 0.78);
    color: #ffd08a;
    font-family: var(--mono);
    font-size: 10px;
    padding: 2px 7px;
    border-radius: 999px;
    border: 1px solid rgba(255, 164, 43, 0.25);
  }

  .g-meta {
    position: relative;
    padding: 10px 34px 8px 12px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.04);
  }

  .g-title {
    font-size: var(--pl-title-size);
    font-weight: 600;
    color: var(--pl-title-color);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .g-sub {
    margin-top: 2px;
    font-family: var(--mono);
    font-size: 10px;
    color: var(--dim);
  }

  .g-remove {
    position: absolute;
    right: 6px;
    top: 8px;
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 6px;
    color: #5b6878;
    font-size: 10px;
    opacity: 0;
    transition: opacity 0.12s, color 0.12s, background 0.12s;
  }

  .g-card:hover .g-remove,
  .g-card:focus-within .g-remove {
    opacity: 1;
  }

  .g-remove:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.12);
  }

  .g-tracks {
    padding: 5px;
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-height: calc(12 * var(--pl-track-size) + 8px);
    overflow-y: auto;
  }

  .g-track {
    display: flex;
    align-items: center;
    gap: 7px;
    width: 100%;
    padding: 5px 7px;
    border-radius: 6px;
    color: var(--pl-track-color);
    font-size: var(--pl-track-size);
    text-align: left;
    transition: background 0.12s, color 0.12s;
  }

  .g-track:hover {
    background: rgba(255, 255, 255, 0.045);
    color: #fff;
  }

  .g-track.active {
    background: var(--accent-soft);
    color: #ffd08a;
  }

  .g-track.custom-color {
    background: var(--track-bg);
    color: #f4f8fd;
  }

  .g-track.custom-color:hover {
    background: var(--track-bg);
    color: #fff;
    filter: brightness(1.1);
  }

  .g-track.custom-color.active {
    background: var(--track-bg);
    color: #ffd08a;
    box-shadow: inset 2px 0 0 var(--accent);
    filter: none;
  }

  .g-marker {
    width: 14px;
    flex: none;
    display: grid;
    place-items: center;
    font-size: 10px;
    color: var(--dim);
  }

  .g-track.active .g-marker {
    color: var(--accent);
  }

  .g-track-title {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .g-track-time {
    font-family: var(--mono);
    font-size: 10px;
    color: var(--dim);
    flex: none;
  }

  /* ---------------- Equalizer mini bars ---------------- */
  .eq {
    display: inline-flex;
    align-items: flex-end;
    gap: 2px;
    height: 12px;
  }

  .eq i {
    width: 3px;
    height: 5px;
    border-radius: 1px;
    background: var(--accent);
  }

  .eq i:nth-child(2) {
    height: 9px;
  }

  .eq i:nth-child(3) {
    height: 6px;
  }

  .eq.running i {
    animation: eq-bounce 0.9s ease-in-out infinite;
  }

  .eq.running i:nth-child(2) {
    animation-delay: 0.2s;
  }

  .eq.running i:nth-child(3) {
    animation-delay: 0.4s;
  }

  .g-marker .eq {
    height: 10px;
  }

  @keyframes eq-bounce {
    0%,
    100% {
      height: 4px;
    }
    50% {
      height: 12px;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .eq.running i {
      animation: none;
    }

    .g-cover :global(.cover) {
      transition: none;
    }
  }

  @media (max-width: 1160px) {
    .search > input {
      width: 132px;
    }
  }

  @media (max-width: 1040px) {
    .pl-row {
      grid-template-columns: 30px minmax(0, 1.6fr) minmax(0, 1fr) 52px;
    }

    .col-album {
      display: none;
    }

    .search > input {
      width: 112px;
    }

    .sort-tools select {
      max-width: 74px;
      font-size: 10px;
    }

    .sub-count {
      display: none;
    }
  }
</style>
