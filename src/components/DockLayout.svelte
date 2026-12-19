<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";
  import {
    DEFAULT_LIBRARY_WIDTH,
    LAYOUT_PRESET_CUSTOM,
    MAX_LIBRARY_WIDTH,
    MIN_LIBRARY_WIDTH,
    MIN_PANEL_SIZE,
    MIN_PLAYER_HEIGHT,
    MIN_PLAYLIST_HEIGHT,
    replaceSplitSizes,
    type LayoutConfig,
    type LayoutNode,
    type LayoutSize,
    type PanelId,
  } from "../lib/layout";

  type LayoutSplit = Extract<LayoutNode, { type: "split" }>;
  type PanelLeaf = Extract<LayoutNode, { type: "panel" }>;

  let {
    layout,
    panel,
    onchange,
    onpreview,
  }: {
    layout: LayoutConfig;
    panel: Snippet<[PanelId]>;
    /** Called once after a splitter drag / double-click reset is released. */
    onchange: (root: LayoutNode, preset: string) => void;
    /** Called during a row splitter drag so the host can grow the window before commit. */
    onpreview?: (root: LayoutNode) => void;
  } = $props();

  interface SlotInfo {
    node: LayoutNode;
    index: number;
    size: LayoutSize;
    fill: boolean;
  }

  interface DragState {
    path: number[];
    pathKey: string;
    direction: "row" | "column";
    sizes: LayoutSize[];
    startSizes: LayoutSize[];
    startRoot: LayoutNode;
    startCoord: number;
    pointerId: number;
    adjustIndex: number;
    adjustStart: number;
    sign: 1 | -1;
    min: number;
    max: number;
  }

  let drag = $state<DragState | null>(null);
  let stopDrag: (() => void) | null = null;

  onDestroy(() => stopDrag?.());

  function pathKey(path: number[]): string {
    return path.length > 0 ? `root.${path.join(".")}` : "root";
  }

  function isHidden(node: LayoutNode): boolean {
    return node.type === "panel" && !!node.hidden;
  }

  /** Visible children with effective sizes (single child / no fill promote).
   *  The player/playlist height split is locked: the player always keeps its
   *  intrinsic ("auto") height and the playlist takes the remaining space.
   *  Saved numeric player heights from older drags are ignored. */
  function slotsFor(node: LayoutSplit, sizes: LayoutSize[]): SlotInfo[] {
    const visible = node.children
      .map((child, index) => ({ child, index }))
      .filter(({ child }) => !isHidden(child));
    if (visible.length === 0) return [];
    const raw = visible.map(({ index }) => sizes[index] ?? "fill");
    const hasFill = raw.includes("fill");
    return visible.map(({ child, index }, order) => {
      let size = raw[order];
      if (visible.length === 1) size = "fill";
      else if (!hasFill && order === visible.length - 1) size = "fill";
      if (
        node.direction === "column" &&
        visible.length === 2 &&
        child.type === "panel" &&
        child.panel === "player"
      ) {
        size = "auto";
      } else if (
        node.direction === "column" &&
        visible.length === 2 &&
        visible.some(
          ({ child: other }) =>
            other.type === "panel" && other.panel === "player",
        )
      ) {
        size = "fill";
      }
      return { node: child, index, size, fill: size === "fill" };
    });
  }

  function sizeStyle(size: LayoutSize): string {
    if (typeof size !== "number") return "";
    return `flex:0 0 ${Math.max(0, Math.round(size))}px;`;
  }

  function boundaryMeta(
    node: LayoutSplit,
    beforeIndex: number,
    afterIndex: number,
  ): { label: string; title: string } {
    const direct = [node.children[beforeIndex], node.children[afterIndex]];
    const leaf = direct.find((child): child is PanelLeaf => child?.type === "panel");
    if (node.direction === "row" && leaf?.panel === "library") {
      return {
        label: "라이브러리 창 너비 조절",
        title:
          "드래그하여 라이브러리 창 너비 조절 · 두 번 클릭하면 310px로 초기화 (220~560px)",
      };
    }
    if (
      node.direction === "column" &&
      (leaf?.panel === "player" || leaf?.panel === "playlist")
    ) {
      return {
        label: "플레이어·재생목록 높이 조절",
        title:
          "드래그하여 플레이어·재생목록 높이 조절 · 두 번 클릭하면 플레이어 높이를 자동으로 초기화",
      };
    }
    return {
      label: "패널 크기 조절",
      title: "드래그하여 패널 크기 조절 · 두 번 클릭하면 기본 크기로 초기화",
    };
  }

  function snapshotRoot(): LayoutNode {
    return JSON.parse(JSON.stringify(layout.root)) as LayoutNode;
  }

  function startResize(
    event: PointerEvent,
    node: LayoutSplit,
    path: number[],
    beforeIndex: number,
    afterIndex: number,
    resizerEl: HTMLElement,
  ) {
    if (event.button !== 0 || drag) return;
    // Vertical (player/playlist) layout is locked; only row splitters resize.
    if (node.direction !== "row") return;
    event.preventDefault();
    event.stopPropagation();
    stopDrag?.();

    const slotEl = resizerEl.closest<HTMLElement>(".dock-slot");
    const container = slotEl?.parentElement;
    if (!slotEl || !container) return;

    const direction = node.direction;
    const key = pathKey(path);
    const startSizes = node.sizes.slice();
    const specA = startSizes[beforeIndex] ?? "fill";
    const specB = startSizes[afterIndex] ?? "fill";
    // Only boundaries between a sized pane and the fill pane are resizable.
    if ((specA === "fill") === (specB === "fill")) return;

    const adjustIndex = specA === "fill" ? afterIndex : beforeIndex;
    const sign: 1 | -1 = specA === "fill" ? -1 : 1;
    const adjustSpec = startSizes[adjustIndex];
    if (adjustSpec === "fill" || adjustSpec === undefined) return;

    const slotEls = Array.from(
      container.querySelectorAll<HTMLElement>(":scope > .dock-slot"),
    );
    const targetEl = slotEls.find((el) => el.dataset.index === String(adjustIndex));
    if (!targetEl) return;
    const targetRect = targetEl.getBoundingClientRect();
    const measured = direction === "row" ? targetRect.width : targetRect.height;
    if (adjustSpec === "auto" && measured <= 0) return;
    const adjustStart = typeof adjustSpec === "number" ? adjustSpec : measured;

    const containerRect = container.getBoundingClientRect();
    const axisTotal = direction === "row" ? containerRect.width : containerRect.height;
    const computed = getComputedStyle(container);
    const gap = parseFloat(direction === "row" ? computed.columnGap : computed.rowGap) || 0;

    let min = MIN_PANEL_SIZE;
    let max = Math.max(min, axisTotal);
    const child = node.children[adjustIndex];
    if (child?.type === "panel") {
      if (child.panel === "library") {
        min = MIN_LIBRARY_WIDTH;
        max = MAX_LIBRARY_WIDTH;
      } else if (child.panel === "player") {
        min = MIN_PLAYER_HEIGHT;
        max = Math.max(min, axisTotal - gap - MIN_PLAYLIST_HEIGHT);
      } else if (child.panel === "playlist") {
        min = MIN_PLAYLIST_HEIGHT;
        max = Math.max(min, axisTotal - gap - MIN_PLAYER_HEIGHT);
      }
    }

    const startCoord = direction === "row" ? event.clientX : event.clientY;
    drag = {
      path: path.slice(),
      pathKey: key,
      direction,
      sizes: startSizes.slice(),
      startSizes,
      startRoot: snapshotRoot(),
      startCoord,
      pointerId: event.pointerId,
      adjustIndex,
      adjustStart,
      sign,
      min,
      max,
    };

    const onMove = (ev: PointerEvent) => {
      const current = drag;
      if (!current) return;
      // Ignore hover moves from another pointer (or after the button was
      // released outside the window): they would otherwise jump the splitter
      // to the stray cursor position.
      if (ev.pointerId !== current.pointerId || (ev.buttons & 1) === 0) return;
      const coord = current.direction === "row" ? ev.clientX : ev.clientY;
      const delta = coord - current.startCoord;
      const next = Math.min(
        current.max,
        Math.max(current.min, Math.round(current.adjustStart + current.sign * delta)),
      );
      if (current.sizes[current.adjustIndex] === next) return;
      const sizes = current.startSizes.slice();
      sizes[current.adjustIndex] = next;
      drag = { ...current, sizes };
      if (current.direction === "row" && onpreview) {
        onpreview(replaceSplitSizes(current.startRoot, current.path, sizes));
      }
    };

    const finish = (commit: boolean) => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      stopDrag = null;
      const current = drag;
      drag = null;
      if (!commit || !current) return;
      if (JSON.stringify(current.startSizes) === JSON.stringify(current.sizes)) return;
      const root = replaceSplitSizes(current.startRoot, current.path, current.sizes);
      onchange(root, LAYOUT_PRESET_CUSTOM);
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    stopDrag = () => finish(false);

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  }

  function resetBoundary(
    event: MouseEvent,
    node: LayoutSplit,
    path: number[],
    beforeIndex: number,
    afterIndex: number,
  ) {
    event.preventDefault();
    event.stopPropagation();
    if (node.direction !== "row") return;
    const sizes = node.sizes.slice();
    const beforeSpec = sizes[beforeIndex] ?? "fill";
    const afterSpec = sizes[afterIndex] ?? "fill";
    if ((beforeSpec === "fill") === (afterSpec === "fill")) return;
    const adjustIndex = beforeSpec === "fill" ? afterIndex : beforeIndex;
    const child = node.children[adjustIndex];
    if (child?.type !== "panel") return;
    if (child.panel === "library") sizes[adjustIndex] = DEFAULT_LIBRARY_WIDTH;
    else if (child.panel === "player") sizes[adjustIndex] = "auto";
    else return;
    if (JSON.stringify(sizes) === JSON.stringify(node.sizes)) return;
    onchange(replaceSplitSizes(snapshotRoot(), path, sizes), LAYOUT_PRESET_CUSTOM);
  }
</script>

{#snippet renderNode(node: LayoutNode, path: number[])}
  {#if node.type === "panel"}
    {@render panel(node.panel)}
  {:else}
    {@const key = pathKey(path)}
    {@const liveSizes = drag && drag.pathKey === key ? drag.sizes : node.sizes}
    {@const slots = slotsFor(node, liveSizes)}
    <div class="dock-split {node.direction}" data-dock-split={key} data-direction={node.direction}>
      {#each slots as slot, order (slot.index)}
        {@const next = order < slots.length - 1 ? slots[order + 1] : null}
        {@const meta = next ? boundaryMeta(node, slot.index, next.index) : null}
        <div
          class="dock-slot"
          class:fill={slot.fill}
          class:auto={slot.size === "auto"}
          data-index={slot.index}
          data-panel={slot.node.type === "panel" ? slot.node.panel : undefined}
          style={sizeStyle(slot.size)}
        >
          {@render renderNode(slot.node, [...path, slot.index])}
          {#if next && meta && node.direction === "row"}
            <div
              class="dock-resizer {node.direction}"
              class:dragging={drag?.pathKey === key}
              role="separator"
              aria-orientation="vertical"
              aria-label={meta.label}
              aria-valuemin={MIN_LIBRARY_WIDTH}
              title={meta.title}
              onpointerdown={(event) =>
                startResize(event, node, path, slot.index, next.index, event.currentTarget as HTMLElement)}
              ondblclick={(event) => resetBoundary(event, node, path, slot.index, next.index)}
            ></div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
{/snippet}

<div
  class="dock-root"
  class:resizing-row={drag?.direction === "row"}
  class:resizing-column={drag?.direction === "column"}
  data-layout-preset={layout.preset}
>
  {@render renderNode(layout.root, [])}
</div>

<style>
  .dock-root {
    flex: 1 1 0;
    width: 100%;
    min-width: 0;
    min-height: 0;
    display: flex;
  }

  .dock-root.resizing-row,
  .dock-root.resizing-row * {
    cursor: col-resize !important;
  }

  .dock-root.resizing-column,
  .dock-root.resizing-column * {
    cursor: row-resize !important;
  }

  .dock-split {
    display: flex;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    gap: var(--dock-gap, 14px);
  }

  .dock-split.row {
    flex-direction: row;
  }

  .dock-split.column {
    flex-direction: column;
  }

  .dock-slot {
    position: relative;
    display: flex;
    min-width: 0;
    min-height: 0;
  }

  .dock-slot.fill {
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
  }

  .dock-slot.auto {
    flex: 0 0 auto;
    min-height: min-content;
  }

  /* The player leaf grows to fit Now Playing + Equalizer + Transport even
     when a numeric height was dragged smaller; the playlist absorbs it. */
  .dock-slot[data-panel="player"] {
    min-height: min-content;
  }

  .dock-resizer {
    position: absolute;
    z-index: 25;
    display: flex;
    align-items: center;
    justify-content: center;
    touch-action: none;
  }

  .dock-resizer.row {
    top: 0;
    bottom: 0;
    width: 12px;
    right: calc(0px - (var(--dock-gap, 14px) + 12px) / 2);
    cursor: col-resize;
  }

  .dock-resizer.column {
    left: 0;
    right: 0;
    height: 12px;
    bottom: calc(0px - (var(--dock-gap, 14px) + 12px) / 2);
    cursor: row-resize;
  }

  .dock-resizer::after {
    content: "";
    border-radius: 999px;
    background: #273341;
    transition:
      background 0.12s,
      width 0.12s,
      height 0.12s,
      box-shadow 0.12s;
  }

  .dock-resizer.row::after {
    width: 3px;
    height: 46px;
  }

  .dock-resizer.column::after {
    height: 3px;
    width: 46px;
  }

  .dock-resizer:hover::after,
  .dock-resizer.dragging::after {
    background: var(--accent);
    box-shadow: 0 0 10px rgba(255, 164, 43, 0.55);
  }

  .dock-resizer.row:hover::after,
  .dock-resizer.row.dragging::after {
    height: 64px;
  }

  .dock-resizer.column:hover::after,
  .dock-resizer.column.dragging::after {
    width: 64px;
  }
</style>
