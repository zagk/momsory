// Declarative in-window panel layout (library / player / playlist).
// Mirrors crates/app-core/src/layout.rs: a versioned row/column tree with
// pixel / intrinsic ("auto") / remaining-space ("fill") child sizes. The
// backend validates and persists the tree; these helpers build presets,
// migrate legacy visibility flags and edit sizes during splitter previews.

export type PanelId = "library" | "player" | "playlist";
export type LayoutDirection = "row" | "column";
export type LayoutSize = number | "fill" | "auto";

export type LayoutNode =
  | { type: "panel"; panel: PanelId; hidden?: boolean }
  | {
      type: "split";
      direction: LayoutDirection;
      sizes: LayoutSize[];
      children: LayoutNode[];
    };

export interface LayoutConfig {
  version: number;
  preset: string;
  root: LayoutNode;
}

export const LAYOUT_VERSION = 1;
export const LAYOUT_PRESET_DEFAULT = "default";
export const LAYOUT_PRESET_PLAYER_TOP = "player-top";
export const LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT = "player-top-library-right";
export const LAYOUT_PRESET_PLAYER_BOTTOM = "player-bottom";
export const LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT = "player-bottom-library-right";
export const LAYOUT_PRESET_LIBRARY_RIGHT = "library-right";
export const LAYOUT_PRESET_CUSTOM = "custom";
export const MIN_LIBRARY_WIDTH = 220;
export const MAX_LIBRARY_WIDTH = 560;
export const DEFAULT_LIBRARY_WIDTH = 310;
export const MIN_PLAYER_HEIGHT = 140;
export const MIN_PLAYLIST_HEIGHT = 120;
export const MIN_PANEL_SIZE = 40;
export const MAX_PANEL_SIZE = 4000;
/** Playlist pane never shrinks below this width in any layout preset. */
export const MIN_PLAYLIST_WIDTH = 560;
/** Player stage floor (Modern or any skin); wider skins raise it to their authored width. */
export const MIN_STAGE_WIDTH = 560;
/** Baseline window minimums (kept in sync with src-tauri/tauri.conf.json). */
export const MIN_WINDOW_WIDTH = 860;
export const MIN_WINDOW_HEIGHT = 560;
/** App padding and dock gap match App.svelte / DockLayout.svelte (14px, compact 10px <= 940px). */
const APP_PADDING = 14;
const APP_PADDING_COMPACT = 10;
const DOCK_GAP = 14;
const DOCK_GAP_COMPACT = 10;
const COMPACT_BREAKPOINT = 940;

export interface LayoutPresetInfo {
  id: string;
  label: string;
  desc: string;
}

export const LAYOUT_PRESETS: LayoutPresetInfo[] = [
  {
    id: LAYOUT_PRESET_DEFAULT,
    label: "기본",
    desc: "라이브러리 왼쪽 · 플레이어 위 / 재생목록 아래",
  },
  {
    id: LAYOUT_PRESET_PLAYER_TOP,
    label: "플레이어 상단",
    desc: "플레이어 전체 너비 · 아래 [라이브러리][재생목록]",
  },
  {
    id: LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT,
    label: "플레이어 상단 · 라이브러리 우측",
    desc: "플레이어 전체 너비 · 아래 [재생목록][라이브러리 우측]",
  },
  {
    id: LAYOUT_PRESET_PLAYER_BOTTOM,
    label: "플레이어 하단",
    desc: "아래 플레이어 전체 너비 · 위 [라이브러리][재생목록]",
  },
  {
    id: LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT,
    label: "플레이어 하단 · 라이브러리 우측",
    desc: "아래 플레이어 전체 너비 · 위 [재생목록][라이브러리 우측]",
  },
  {
    id: LAYOUT_PRESET_LIBRARY_RIGHT,
    label: "라이브러리 오른쪽",
    desc: "플레이어·재생목록 왼쪽 · 라이브러리 오른쪽",
  },
];

const KNOWN_PRESETS = new Set(LAYOUT_PRESETS.map((preset) => preset.id));

export function presetLabel(id: string): string {
  return LAYOUT_PRESETS.find((preset) => preset.id === id)?.label ?? "사용자 지정";
}

function clampPx(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Math.round(value)));
}

export function panelLeaf(panel: PanelId, hidden = false): LayoutNode {
  return { type: "panel", panel, hidden };
}

function splitNode(
  direction: LayoutDirection,
  sizes: LayoutSize[],
  children: LayoutNode[],
): LayoutNode {
  return { type: "split", direction, sizes, children };
}

/** Default layout: library on the left, player above playlist on the right. */
export function defaultLayout(
  width = DEFAULT_LIBRARY_WIDTH,
  libraryHidden = false,
  playlistHidden = false,
): LayoutConfig {
  return {
    version: LAYOUT_VERSION,
    preset: LAYOUT_PRESET_DEFAULT,
    root: splitNode(
      "row",
      [clampPx(width, MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH), "fill"],
      [
        panelLeaf("library", libraryHidden),
        splitNode("column", ["auto", "fill"], [
          panelLeaf("player", false),
          panelLeaf("playlist", playlistHidden),
        ]),
      ],
    ),
  };
}

function cloneNode(node: LayoutNode): LayoutNode {
  if (node.type === "panel") {
    return { type: "panel", panel: node.panel, hidden: !!node.hidden };
  }
  return {
    type: "split",
    direction: node.direction,
    sizes: node.sizes.slice(),
    children: node.children.map(cloneNode),
  };
}

export function cloneLayout(layout: LayoutConfig): LayoutConfig {
  return { version: layout.version, preset: layout.preset, root: cloneNode(layout.root) };
}

/** Finds whether a panel leaf is hidden. */
export function findPanelHidden(node: LayoutNode, panel: PanelId): boolean {
  if (node.type === "panel") return node.panel === panel && !!node.hidden;
  return node.children.some((child) => findPanelHidden(child, panel));
}

/** Immutable edit: sets one panel leaf's hidden flag. */
export function setPanelHiddenInTree(
  node: LayoutNode,
  panel: PanelId,
  hidden: boolean,
): LayoutNode {
  if (node.type === "panel") {
    if (node.panel !== panel) return node;
    return { type: "panel", panel: node.panel, hidden };
  }
  return { ...node, children: node.children.map((child) => setPanelHiddenInTree(child, panel, hidden)) };
}

/**
 * Immutable edit: sets the numeric/auto size of a panel leaf on its parent
 * split. Fill slots are never overwritten; returns null when nothing changed.
 */
export function setPanelSizeInTree(
  node: LayoutNode,
  panel: PanelId,
  size: LayoutSize,
): LayoutNode | null {
  if (size === "fill") return null;
  let changed = false;
  const visit = (current: LayoutNode): LayoutNode => {
    if (current.type === "panel") return current;
    const children = current.children.map((child, index) => {
      if (child.type === "panel" && child.panel === panel) {
        const slot = current.sizes[index] ?? "fill";
        if (slot !== "fill" && slot !== size) {
          changed = true;
          return child;
        }
      }
      return visit(child);
    });
    if (!changed) return current;
    return {
      ...current,
      sizes: current.sizes.map((slot, index) => {
        const child = current.children[index];
        if (child.type === "panel" && child.panel === panel && slot !== "fill") {
          return size;
        }
        return slot;
      }),
      children,
    };
  };
  const root = visit(node);
  return changed ? root : null;
}

/** The size stored for a panel leaf on its parent split (null if missing/root). */
export function findPanelSize(node: LayoutNode, panel: PanelId): LayoutSize | null {
  if (node.type === "panel") return null;
  for (let index = 0; index < node.children.length; index++) {
    const child = node.children[index];
    if (child.type === "panel" && child.panel === panel) {
      return node.sizes[index] ?? "fill";
    }
    const nested = findPanelSize(child, panel);
    if (nested !== null) return nested;
  }
  return null;
}

function containsPanel(node: LayoutNode, panel: PanelId): boolean {
  return node.type === "panel" ? node.panel === panel : node.children.some((child) => containsPanel(child, panel));
}

/**
 * Minimum inner window width that keeps one panel at least `minWidth` px wide
 * for this layout. Walks the path from the root to the panel leaf: fixed
 * siblings in row splits plus their dock gaps and app padding are added to
 * the panel width. Hidden panels take no space. The compact spacing (<= 940px)
 * is used whenever its result fits that breakpoint, otherwise regular spacing
 * applies.
 */
export function requiredWindowWidthForPanel(
  layout: LayoutConfig,
  target: PanelId,
  minWidth: number,
): number {
  if (findPanelHidden(layout.root, target)) return 0;
  let fixedSiblings = 0;
  let rowGaps = 0;
  let node: LayoutNode = layout.root;
  while (node.type === "split") {
    const pathIndex = node.children.findIndex((child) => containsPanel(child, target));
    if (pathIndex < 0) return 0;
    if (node.direction === "row") {
      const visible = node.children
        .map((child, index) => ({ child, index }))
        .filter(({ child }) => !(child.type === "panel" && child.hidden));
      rowGaps += Math.max(0, visible.length - 1);
      for (const { index } of visible) {
        if (index === pathIndex) continue;
        const size = node.sizes[index] ?? "fill";
        if (typeof size === "number") fixedSiblings += size;
      }
    }
    node = node.children[pathIndex];
  }
  const compactNeed =
    minWidth + fixedSiblings + rowGaps * DOCK_GAP_COMPACT + APP_PADDING_COMPACT * 2;
  if (compactNeed <= COMPACT_BREAKPOINT) return compactNeed;
  return minWidth + fixedSiblings + rowGaps * DOCK_GAP + APP_PADDING * 2;
}

export function layoutLibraryWidth(layout: LayoutConfig): number | null {
  const size = findPanelSize(layout.root, "library");
  return typeof size === "number" ? clampPx(size, MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH) : null;
}

/** True when player and playlist are stacked in the same column (default / library-right). */
function locksPlaylistHidden(node: LayoutNode): boolean {
  if (node.type === "panel") return false;
  if (node.direction === "column" && node.children.length === 2) {
    const hasPlayer = node.children.some((child) => child.type === "panel" && child.panel === "player");
    const hasPlaylist = node.children.some((child) => child.type === "panel" && child.panel === "playlist");
    if (hasPlayer && hasPlaylist) return true;
  }
  return node.children.some(locksPlaylistHidden);
}

/** Whether the current layout allows hiding the playlist pane. */
export function canHidePlaylist(layout: LayoutConfig): boolean {
  return !locksPlaylistHidden(layout.root);
}

/** Client-side mirror of the backend clamping rules (keeps sizes valid). */
export function normalizeLayout(layout: LayoutConfig): LayoutConfig {
  let root = normalizeNode(layout.root);
  if (locksPlaylistHidden(root) && findPanelHidden(root, "playlist")) {
    root = setPanelHiddenInTree(root, "playlist", false);
  }
  return {
    version: LAYOUT_VERSION,
    preset: KNOWN_PRESETS.has(layout.preset) || layout.preset === LAYOUT_PRESET_CUSTOM
      ? layout.preset
      : LAYOUT_PRESET_CUSTOM,
    root,
  };
}

function normalizeNode(node: LayoutNode): LayoutNode {
  if (node.type === "panel") {
    return { type: "panel", panel: node.panel, hidden: !!node.hidden };
  }
  const direction = node.direction;
  let sizes = node.sizes.map((size, index) => {
    const child = node.children[index];
    if (typeof size !== "number") return size;
    if (!Number.isFinite(size)) return "auto";
    if (child?.type === "panel" && direction === "row" && child.panel === "library") {
      return clampPx(size, MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH);
    }
    if (child?.type === "panel" && direction === "column" && child.panel === "player") {
      return clampPx(size, MIN_PLAYER_HEIGHT, MAX_PANEL_SIZE);
    }
    if (child?.type === "panel" && direction === "column" && child.panel === "playlist") {
      return clampPx(size, MIN_PLAYLIST_HEIGHT, MAX_PANEL_SIZE);
    }
    return clampPx(size, MIN_PANEL_SIZE, MAX_PANEL_SIZE);
  });
  // Lock the player/playlist height split: player stays at its natural height
  // and the other pane takes the remaining space. Older saved drag heights are
  // normalized away.
  if (direction === "column") {
    const playerIndex = node.children.findIndex(
      (child) => child.type === "panel" && child.panel === "player",
    );
    if (playerIndex >= 0) {
      const fillIndex = node.children.findIndex(
        (_, index) => index !== playerIndex && sizes[index] === "fill",
      );
      sizes = sizes.map((size, index) => {
        if (index === playerIndex) return "auto";
        if (index === fillIndex) return "fill";
        return size;
      });
    }
  }
  return {
    type: "split",
    direction,
    sizes,
    children: node.children.map(normalizeNode),
  };
}

/**
 * Builds a preset arrangement while keeping the current hidden flags and
 * tuned sizes: switching presets only moves panes, never resets the user's
 * library width or player height.
 */
export function layoutForPreset(preset: string, current: LayoutConfig): LayoutConfig {
  const root = current.root;
  const libraryHidden = findPanelHidden(root, "library");
  const playerHidden = findPanelHidden(root, "player");
  const playlistHidden = findPanelHidden(root, "playlist");
  const libraryRaw = findPanelSize(root, "library");
  const librarySize =
    typeof libraryRaw === "number"
      ? clampPx(libraryRaw, MIN_LIBRARY_WIDTH, MAX_LIBRARY_WIDTH)
      : DEFAULT_LIBRARY_WIDTH;
  // Player height is locked to natural content height; presets only move panes.
  const playerSize: LayoutSize = "auto";

  const playerPane = panelLeaf("player", playerHidden);
  const libraryPane = panelLeaf("library", libraryHidden);
  const playlistPane = panelLeaf("playlist", playlistHidden);

  if (preset === LAYOUT_PRESET_PLAYER_TOP) {
    return {
      version: LAYOUT_VERSION,
      preset,
      root: splitNode("column", [playerSize, "fill"], [
        playerPane,
        splitNode("row", [librarySize, "fill"], [libraryPane, playlistPane]),
      ]),
    };
  }
  if (preset === LAYOUT_PRESET_PLAYER_TOP_LIBRARY_RIGHT) {
    return {
      version: LAYOUT_VERSION,
      preset,
      root: splitNode("column", [playerSize, "fill"], [
        playerPane,
        splitNode("row", ["fill", librarySize], [playlistPane, libraryPane]),
      ]),
    };
  }
  if (preset === LAYOUT_PRESET_PLAYER_BOTTOM) {
    return {
      version: LAYOUT_VERSION,
      preset,
      root: splitNode("column", ["fill", playerSize], [
        splitNode("row", [librarySize, "fill"], [libraryPane, playlistPane]),
        playerPane,
      ]),
    };
  }
  if (preset === LAYOUT_PRESET_PLAYER_BOTTOM_LIBRARY_RIGHT) {
    return {
      version: LAYOUT_VERSION,
      preset,
      root: splitNode("column", ["fill", playerSize], [
        splitNode("row", ["fill", librarySize], [playlistPane, libraryPane]),
        playerPane,
      ]),
    };
  }
  if (preset === LAYOUT_PRESET_LIBRARY_RIGHT) {
    return {
      version: LAYOUT_VERSION,
      preset,
      root: splitNode("row", ["fill", librarySize], [
        splitNode("column", [playerSize, "fill"], [playerPane, playlistPane]),
        libraryPane,
      ]),
    };
  }
  return {
    version: LAYOUT_VERSION,
    preset: LAYOUT_PRESET_DEFAULT,
    root: splitNode("row", [librarySize, "fill"], [
      libraryPane,
      splitNode("column", [playerSize, "fill"], [playerPane, playlistPane]),
    ]),
  };
}

/** Returns a copy of the tree with one split's `sizes` replaced. */
export function replaceSplitSizes(
  node: LayoutNode,
  path: number[],
  sizes: LayoutSize[],
): LayoutNode {
  if (node.type !== "split") return cloneNode(node);
  if (path.length === 0) {
    return {
      type: "split",
      direction: node.direction,
      sizes: sizes.slice(),
      children: node.children.map(cloneNode),
    };
  }
  const [head, ...rest] = path;
  return {
    type: "split",
    direction: node.direction,
    sizes: node.sizes.slice(),
    children: node.children.map((child, index) =>
      index === head ? replaceSplitSizes(child, rest, sizes) : cloneNode(child),
    ),
  };
}
