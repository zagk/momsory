// Tree helpers + anchor layout for nested skin elements.
// Mirrors crates/skin-core/src/layout.rs (anchored rect math and re-flow rules).
import type { AnchorEdge, ContainerElement, Rect, Skin, SkinElement } from "./types";

export const ANCHOR_EDGES: AnchorEdge[] = ["left", "top", "right", "bottom"];

export const ANCHOR_OPTIONS: { edge: AnchorEdge; label: string; title: string }[] = [
  { edge: "left", label: "왼쪽", title: "왼쪽 가장자리 고정 (오른쪽도 켜면 가로 늘이기)" },
  { edge: "top", label: "위", title: "위쪽 가장자리 고정 (아래도 켜면 세로 늘이기)" },
  { edge: "right", label: "오른쪽", title: "오른쪽 가장자리 고정 (왼쪽도 켜면 가로 늘이기)" },
  { edge: "bottom", label: "아래", title: "아래쪽 가장자리 고정 (위도 켜면 세로 늘이기)" },
];

export function anchorEdges(element: Pick<SkinElement, "anchor">): AnchorEdge[] {
  return element.anchor ?? ["left", "top"];
}

export function normalizeAnchor(edges: AnchorEdge[]): AnchorEdge[] {
  return ANCHOR_EDGES.filter((edge) => edges.includes(edge));
}

export function isDefaultAnchor(edges: AnchorEdge[]): boolean {
  const normalized = normalizeAnchor(edges);
  return normalized.length === 2 && normalized[0] === "left" && normalized[1] === "top";
}

export function anchorSummary(element: Pick<SkinElement, "anchor">): string {
  const edges = anchorEdges(element);
  const left = edges.includes("left");
  const right = edges.includes("right");
  const top = edges.includes("top");
  const bottom = edges.includes("bottom");
  const horizontal =
    left && right ? "가로 늘이기" : right ? "오른쪽 고정" : left ? "왼쪽 고정" : "가로 가운데";
  const vertical =
    top && bottom ? "세로 늘이기" : bottom ? "아래 고정" : top ? "위 고정" : "세로 가운데";
  return `${horizontal} · ${vertical}`;
}

/** Computes a child's rect after its parent changes from `from` to `to` size. */
export function anchoredRect(
  rect: Rect,
  anchor: AnchorEdge[] | undefined,
  fromW: number,
  fromH: number,
  toW: number,
  toH: number,
): Rect {
  const edges = anchor ?? ["left", "top"];
  const left = edges.includes("left");
  const right = edges.includes("right");
  const top = edges.includes("top");
  const bottom = edges.includes("bottom");
  const dx = toW - fromW;
  const dy = toH - fromH;
  const [x, y, w, h] = rect;

  let nx = x;
  let nw = w;
  if (left && right) nw = Math.max(1, w + dx);
  else if (right) nx = x + dx;
  else if (!left) nx = x + dx / 2;

  let ny = y;
  let nh = h;
  if (top && bottom) nh = Math.max(1, h + dy);
  else if (bottom) ny = y + dy;
  else if (!top) ny = y + dy / 2;

  return [nx, ny, nw, nh];
}

/**
 * Rounds and clamps a rect inside a parent of `width` x `height`.
 * Defaults keep at least 1px so thin anchored lines (e.g. 2px dividers) survive re-flow.
 */
export function clampRectToBounds(
  rect: Rect,
  width: number,
  height: number,
  minWidth = 1,
  minHeight = 1,
): Rect {
  const w = Math.max(1, Math.min(Math.max(minWidth, Math.round(rect[2])), Math.round(width)));
  const h = Math.max(1, Math.min(Math.max(minHeight, Math.round(rect[3])), Math.round(height)));
  const x = Math.max(0, Math.min(Math.floor(width - w), Math.round(rect[0])));
  const y = Math.max(0, Math.min(Math.floor(height - h), Math.round(rect[1])));
  return [x, y, w, h];
}

/**
 * Re-flows children when their parent's size changes from `from` to `to`.
 * Nested containers whose size changes re-flow their own children too.
 */
export function resizeChildren(
  children: SkinElement[],
  fromW: number,
  fromH: number,
  toW: number,
  toH: number,
): void {
  if (fromW === toW && fromH === toH) return;
  for (const child of children) {
    const oldRect = child.rect;
    const next = anchoredRect(oldRect, child.anchor, fromW, fromH, toW, toH);
    child.rect = next;
    if (child.type === "Container" && (next[2] !== oldRect[2] || next[3] !== oldRect[3])) {
      resizeChildren(child.children, oldRect[2], oldRect[3], next[2], next[3]);
    }
  }
}

/**
 * Returns elements laid out for a parent that changed from `from` to `to` size.
 * When both sizes match the original array is returned unchanged; otherwise each
 * element is copied with its anchored rect and containers recursively lay out
 * their children for the container's new local size.
 */
export function resolvedElements(
  elements: SkinElement[],
  fromW: number,
  fromH: number,
  toW: number,
  toH: number,
): SkinElement[] {
  if (fromW === toW && fromH === toH) return elements;
  return elements.map((element) => {
    const rect = anchoredRect(element.rect, element.anchor, fromW, fromH, toW, toH);
    if (element.type === "Container") {
      const children = resolvedElements(
        element.children,
        element.rect[2],
        element.rect[3],
        rect[2],
        rect[3],
      );
      return { ...element, rect, children } as SkinElement;
    }
    return { ...element, rect } as SkinElement;
  });
}

/** Clamps every rect in a subtree inside its parent bounds (rounded to whole pixels). */
export function clampTree(children: SkinElement[], width: number, height: number): void {
  for (const child of children) {
    child.rect = clampRectToBounds(child.rect, width, height);
    if (child.type === "Container") {
      clampTree(child.children, child.rect[2], child.rect[3]);
    }
  }
}

export interface FlatEntry {
  element: SkinElement;
  depth: number;
  parent: ContainerElement | null;
}

/** Depth-first (draw order) list of every element with its depth and parent container. */
export function flattenTree(
  elements: SkinElement[],
  depth = 0,
  parent: ContainerElement | null = null,
  out: FlatEntry[] = [],
): FlatEntry[] {
  for (const element of elements) {
    out.push({ element, depth, parent });
    if (element.type === "Container") {
      flattenTree(element.children, depth + 1, element, out);
    }
  }
  return out;
}

export interface ElementContext extends FlatEntry {
  siblings: SkinElement[];
  index: number;
}

/** Locates an element anywhere in the tree, returning its live sibling array. */
export function findContext(
  elements: SkinElement[],
  id: string,
  parent: ContainerElement | null = null,
  depth = 0,
): ElementContext | null {
  for (let index = 0; index < elements.length; index++) {
    const element = elements[index];
    if (element.id === id) return { element, siblings: elements, index, parent, depth };
    if (element.type === "Container") {
      const found = findContext(element.children, id, element, depth + 1);
      if (found) return found;
    }
  }
  return null;
}

export function collectIds(elements: SkinElement[], out: Set<string> = new Set()): Set<string> {
  for (const element of elements) {
    out.add(element.id);
    if (element.type === "Container") collectIds(element.children, out);
  }
  return out;
}

/** Absolute (skin-space) rect for every element; children are offset by their ancestors. */
export function absoluteRects(skin: Skin): Map<string, Rect> {
  const map = new Map<string, Rect>();
  const visit = (elements: SkinElement[], originX: number, originY: number) => {
    for (const element of elements) {
      const [x, y, w, h] = element.rect;
      const abs: Rect = [originX + x, originY + y, w, h];
      map.set(element.id, abs);
      if (element.type === "Container") visit(element.children, abs[0], abs[1]);
    }
  };
  visit(skin.elements, 0, 0);
  return map;
}
