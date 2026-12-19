// Non-rectangular skin window support: CSS clipping/masking for the visual
// silhouette, alpha-mask sampling for the native Windows region, and
// shape-aware resize-grip placement.
import type { SkinBundle, SkinShape } from "./types";

export type WindowShapePayload =
  | { type: "ellipse" }
  | { type: "roundedRect"; radius: number }
  | { type: "polygon"; points: [number, number][] }
  | { type: "mask"; rows: number; spans: [number, number, number][] };

export interface MaskGeometry {
  rows: number;
  /** [rowIndex, normalizedX0, normalizedX1] runs per sampled mask row. */
  spans: [number, number, number][];
}

export const FALLBACK_SHAPE: SkinShape = { type: "roundedRect", radius: 14 };
const MASK_SAMPLES = 384;
const MASK_ALPHA_THRESHOLD = 16;
const GRIP_HALF = 11;
const GRIP_SIZE = GRIP_HALF * 2;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/** CSS for the whole-window silhouette (applied to the `.app` root). */
export function shapeVisualStyle(
  shape: SkinShape | null | undefined,
  bundle: SkinBundle | null,
): string {
  if (!shape) return "";
  if (shape.type === "ellipse") {
    return "clip-path:ellipse(50% 50% at 50% 50%);";
  }
  if (shape.type === "roundedRect") {
    return `clip-path:inset(0 round ${Math.max(0, shape.radius)}px);`;
  }
  if (shape.type === "polygon") {
    const points = shape.points
      .map(([x, y]) => `${(x * 100).toFixed(3)}% ${(y * 100).toFixed(3)}%`)
      .join(",");
    return `clip-path:polygon(${points});`;
  }
  const resource = bundle?.skin.resources[shape.resource];
  const src = resource ? bundle?.assets[resource.src] : undefined;
  if (!src) {
    return "clip-path:inset(0 round 14px);";
  }
  return [
    `-webkit-mask-image:url("${src}")`,
    `mask-image:url("${src}")`,
    "-webkit-mask-size:100% 100%",
    "mask-size:100% 100%",
    "-webkit-mask-repeat:no-repeat",
    "mask-repeat:no-repeat",
    "-webkit-mask-position:center",
    "mask-position:center",
  ].join(";") + ";";
}

/** Payload for analytic (non-mask) shapes. */
export function windowShapePayload(shape: SkinShape): WindowShapePayload | null {
  if (shape.type === "ellipse") return { type: "ellipse" };
  if (shape.type === "roundedRect") {
    return { type: "roundedRect", radius: Math.max(0, shape.radius) };
  }
  if (shape.type === "polygon") return { type: "polygon", points: shape.points };
  return null;
}

/**
 * Samples a mask image's alpha channel on a fixed grid and converts it into
 * normalized horizontal runs. Runs are independent of window size; the native
 * region builder scales them to physical pixels on every resize.
 */
export async function analyzeAlphaMask(
  bundle: SkinBundle,
  resourceKey: string,
): Promise<MaskGeometry> {
  const resource = bundle.skin.resources[resourceKey];
  const src = resource ? bundle.assets[resource.src] : undefined;
  if (!src) {
    throw new Error(`마스크 리소스 '${resourceKey}'를 찾을 수 없습니다.`);
  }
  const image = new Image();
  image.decoding = "async";
  image.src = src;
  if (typeof image.decode === "function") {
    await image.decode();
  } else {
    await new Promise<void>((resolve, reject) => {
      image.onload = () => resolve();
      image.onerror = () => reject(new Error("마스크 이미지를 불러오지 못했습니다."));
    });
  }
  const canvas = document.createElement("canvas");
  canvas.width = MASK_SAMPLES;
  canvas.height = MASK_SAMPLES;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("마스크 캔버스를 만들지 못했습니다.");
  ctx.clearRect(0, 0, MASK_SAMPLES, MASK_SAMPLES);
  ctx.drawImage(image, 0, 0, MASK_SAMPLES, MASK_SAMPLES);
  let pixels: Uint8ClampedArray;
  try {
    pixels = ctx.getImageData(0, 0, MASK_SAMPLES, MASK_SAMPLES).data;
  } catch {
    throw new Error("마스크 이미지의 알파 채널을 읽지 못했습니다.");
  }
  const spans: [number, number, number][] = [];
  for (let y = 0; y < MASK_SAMPLES; y++) {
    let start = -1;
    for (let x = 0; x < MASK_SAMPLES; x++) {
      const opaque = pixels[(y * MASK_SAMPLES + x) * 4 + 3] >= MASK_ALPHA_THRESHOLD;
      if (opaque && start < 0) start = x;
      if ((!opaque || x === MASK_SAMPLES - 1) && start >= 0) {
        const end = opaque ? x + 1 : x;
        spans.push([y, start / MASK_SAMPLES, end / MASK_SAMPLES]);
        start = -1;
      }
    }
  }
  if (spans.length === 0) {
    throw new Error("마스크 이미지에 표시할 알파 영역이 없습니다.");
  }
  return { rows: MASK_SAMPLES, spans };
}

export function maskPayload(geometry: MaskGeometry): WindowShapePayload {
  return { type: "mask", rows: geometry.rows, spans: geometry.spans };
}

function insideMaskRuns(
  geometry: MaskGeometry,
  normalizedX: number,
  normalizedY: number,
): boolean {
  if (normalizedX < 0 || normalizedX > 1 || normalizedY < 0 || normalizedY > 1) return false;
  const row = Math.min(geometry.rows - 1, Math.max(0, Math.floor(normalizedY * geometry.rows)));
  for (const [spanRow, x0, x1] of geometry.spans) {
    if (spanRow !== row) continue;
    if (normalizedX >= x0 && normalizedX <= x1) return true;
  }
  return false;
}

function insidePolygon(
  px: number,
  py: number,
  points: [number, number][],
  width: number,
  height: number,
): boolean {
  let inside = false;
  for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
    const xi = points[i][0] * width;
    const yi = points[i][1] * height;
    const xj = points[j][0] * width;
    const yj = points[j][1] * height;
    const intersects =
      yi > py !== yj > py && px < ((xj - xi) * (py - yi)) / (yj - yi || 1e-9) + xi;
    if (intersects) inside = !inside;
  }
  return inside;
}

function clampGrip(x: number, y: number, width: number, height: number): { x: number; y: number } {
  const minX = Math.min(GRIP_HALF + 1, width / 2);
  const maxX = Math.max(minX, width - GRIP_HALF - 1);
  const minY = Math.min(GRIP_HALF + 1, height / 2);
  const maxY = Math.max(minY, height - GRIP_HALF - 1);
  return { x: clamp(x, minX, maxX), y: clamp(y, minY, maxY) };
}

function squareInside(
  x: number,
  y: number,
  inside: (px: number, py: number) => boolean,
): boolean {
  const offsets = [-GRIP_HALF, 0, GRIP_HALF];
  for (const dx of offsets) {
    for (const dy of offsets) {
      if (!inside(x + dx, y + dy)) return false;
    }
  }
  return true;
}

function searchDiagonalGrip(
  width: number,
  height: number,
  inside: (px: number, py: number) => boolean,
): { x: number; y: number } {
  const cx = width / 2;
  const cy = height / 2;
  const startX = Math.max(GRIP_HALF + 1, width - GRIP_HALF - 2);
  const startY = Math.max(GRIP_HALF + 1, height - GRIP_HALF - 2);
  for (let step = 0; step <= 36; step++) {
    const t = step / 40; // 0 .. 0.9 toward the center
    const x = startX + (cx - startX) * t;
    const y = startY + (cy - startY) * t;
    if (squareInside(x, y, inside)) return { x, y };
  }
  if (inside(cx, cy)) return { x: cx, y: cy };
  return clampGrip(cx, cy, width, height);
}

/** Shape-aware 22px resize-grip center in CSS pixels inside the silhouette. */
export function shapeGripPosition(
  shape: SkinShape | null | undefined,
  width: number,
  height: number,
  mask: MaskGeometry | null,
): { x: number; y: number } | null {
  if (!shape || width < 2 || height < 2) return null;
  if (shape.type === "ellipse") {
    const rx = width / 2;
    const ry = height / 2;
    const dx = Math.SQRT1_2;
    const dy = Math.SQRT1_2;
    const t = 1 / Math.sqrt((dx / rx) ** 2 + (dy / ry) ** 2);
    const inset = GRIP_HALF * Math.SQRT2 + 4;
    return clampGrip(width / 2 + dx * t - dx * inset, height / 2 + dy * t - dy * inset, width, height);
  }
  if (shape.type === "roundedRect") {
    const r = clamp(shape.radius, 0, Math.min(width, height) / 2);
    const dx = Math.SQRT1_2;
    const dy = Math.SQRT1_2;
    const inset = GRIP_HALF * Math.SQRT2 + 5;
    const arcX = width - r + (r > 0 ? r * dx : 0);
    const arcY = height - r + (r > 0 ? r * dy : 0);
    return clampGrip(arcX - dx * inset, arcY - dy * inset, width, height);
  }
  if (shape.type === "polygon") {
    return searchDiagonalGrip(width, height, (px, py) =>
      insidePolygon(px, py, shape.points, width, height),
    );
  }
  if (mask) {
    return searchDiagonalGrip(width, height, (px, py) =>
      insideMaskRuns(mask, px / width, py / height),
    );
  }
  return clampGrip(width - GRIP_HALF - 2, height - GRIP_HALF - 2, width, height);
}

export { GRIP_SIZE };
