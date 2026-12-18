// App-chrome palette derivation and resolution.
//
// A player skin only designs the player panel; the surrounding app UI
// (library sidebar, playlist, options/dialogs/menus, toasts) is styled by the
// --c-* palette variables consumed in skin-chrome.css.
//
// Precedence for the active skin:
//   1. skin.chromePalette (custom colors edited in the Skin Maker)
//   2. skin.chrome === "odyssey" -> built-in Odyssey palette
//   3. skin.chrome === "default" -> plain Modern dark chrome
//   4. otherwise (new/default skins) -> palette auto-derived from theme.colors

import type { ChromePalette, Skin } from "./skin/types";

export interface Rgb {
  r: number;
  g: number;
  b: number;
}

/** Built-in Odyssey (cream paper / dark brown keys / orange-red) palette. */
export const ODYSSEY_PALETTE: ChromePalette = {
  panel: "#ece6da",
  panelAlt: "#f6f1e6",
  text: "#2b2523",
  muted: "#7d6f5f",
  border: "#3d342e",
  control: "#2c2521",
  onControl: "#fff4dc",
  accent: "#d8692c",
  accentAlt: "#c8392b",
};

/** Dark Modern-like palette shown when the explicit "default" chrome is chosen. */
export const DEFAULT_DARK_PALETTE: ChromePalette = {
  panel: "#121820",
  panelAlt: "#17202a",
  text: "#e9eef5",
  muted: "#8795a7",
  border: "#222d3a",
  control: "#1a2430",
  onControl: "#e9eef5",
  accent: "#ffa42b",
  accentAlt: "#ff6a00",
};

export const CHROME_PALETTE_FIELDS: {
  key: keyof ChromePalette;
  label: string;
  hint: string;
}[] = [
  { key: "panel", label: "패널", hint: "라이브러리·재생목록·창의 주 배경" },
  { key: "panelAlt", label: "보조 패널", hint: "헤더·입력·밝은/어두운 보조 면" },
  { key: "text", label: "글자", hint: "패널 위 기본 글자" },
  { key: "muted", label: "보조 글자", hint: "설명·시간·비활성 글자" },
  { key: "border", label: "테두리", hint: "패널·버튼·구분선" },
  { key: "control", label: "버튼/키", hint: "버튼·키캡·어두운 스트립 바탕" },
  { key: "onControl", label: "버튼 글자", hint: "버튼/키 위의 글자·아이콘" },
  { key: "accent", label: "강조", hint: "포인트·선택·재생 강조" },
  { key: "accentAlt", label: "강조 2", hint: "두 번째 포인트·경고 강조" },
];

const BLACK: Rgb = { r: 0, g: 0, b: 0 };
const WHITE: Rgb = { r: 255, g: 255, b: 255 };

function clampByte(value: number): number {
  return Math.max(0, Math.min(255, Math.round(value)));
}

export function parseColor(value: string | null | undefined): Rgb | null {
  if (!value) return null;
  const trimmed = value.trim();
  const hex = /^#([0-9a-f]{3,8})$/i.exec(trimmed);
  if (hex) {
    let h = hex[1];
    if (h.length === 3 || h.length === 4) {
      h = h
        .slice(0, 3)
        .split("")
        .map((ch) => ch + ch)
        .join("");
    }
    if (h.length !== 6 && h.length !== 8) return null;
    return {
      r: parseInt(h.slice(0, 2), 16),
      g: parseInt(h.slice(2, 4), 16),
      b: parseInt(h.slice(4, 6), 16),
    };
  }
  const rgb = /^rgba?\(\s*([0-9.]+)[\s,]+([0-9.]+)[\s,]+([0-9.]+)/i.exec(trimmed);
  if (rgb) {
    return {
      r: clampByte(Number(rgb[1])),
      g: clampByte(Number(rgb[2])),
      b: clampByte(Number(rgb[3])),
    };
  }
  return null;
}

export function toHex(color: Rgb): string {
  const part = (value: number) => clampByte(value).toString(16).padStart(2, "0");
  return `#${part(color.r)}${part(color.g)}${part(color.b)}`;
}

/** base*(1-amount) + target*amount */
function mix(base: Rgb, target: Rgb, amount: number): Rgb {
  const t = Math.max(0, Math.min(1, amount));
  return {
    r: base.r * (1 - t) + target.r * t,
    g: base.g * (1 - t) + target.g * t,
    b: base.b * (1 - t) + target.b * t,
  };
}

function channelLuminance(value: number): number {
  const s = value / 255;
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

function luminance(color: Rgb): number {
  return (
    0.2126 * channelLuminance(color.r) +
    0.7152 * channelLuminance(color.g) +
    0.0722 * channelLuminance(color.b)
  );
}

function contrast(a: Rgb, b: Rgb): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function saturation(color: Rgb): number {
  const max = Math.max(color.r, color.g, color.b);
  const min = Math.min(color.r, color.g, color.b);
  return max === 0 ? 0 : (max - min) / max;
}

type TokenColor = { name: string; color: Rgb };

function colorEntries(colors: Record<string, string> | undefined): TokenColor[] {
  const list: TokenColor[] = [];
  if (!colors) return list;
  for (const [name, value] of Object.entries(colors)) {
    const color = parseColor(value);
    if (color) list.push({ name: name.toLowerCase(), color });
  }
  return list;
}

function pickToken(
  entries: TokenColor[],
  exact: string[],
  exclude: RegExp | null,
  partial: string[] = exact,
): Rgb | null {
  for (const name of exact) {
    const hit = entries.find((entry) => entry.name === name);
    if (hit && (!exclude || !exclude.test(hit.name))) return hit.color;
  }
  for (const wanted of partial) {
    const hit = entries.find((entry) => entry.name.includes(wanted));
    if (hit && (!exclude || !exclude.test(hit.name))) return hit.color;
  }
  return null;
}

/**
 * Derives an app-chrome palette from the player skin's theme colors. Semantic
 * token names (panel/paper, text/ink, accent, brand-orange, line, ...) are
 * preferred; missing roles are computed from the found colors with light/dark
 * contrast guards so any skin gets a usable surrounding UI palette.
 */
export function deriveChromePalette(colors: Record<string, string> | undefined): ChromePalette {
  const entries = colorEntries(colors);
  if (entries.length === 0) return { ...DEFAULT_DARK_PALETTE };
  const all = entries.map((entry) => entry.color);

  let panel = pickToken(
    entries,
    ["panel", "paper", "background", "bg", "surface", "base", "card", "window", "canvas"],
    /light|alt|deep|soft|text|ink|hover|border|line|shadow|accent|dark|strip/,
  );
  let text = pickToken(
    entries,
    ["text", "ink", "foreground", "fg"],
    /strip|muted|dim|soft|shadow|panel|paper|background|bg|accent|line|border|inverse|on-/,
  );

  if (!panel) {
    if (text) {
      // Pick the color that contrasts most with text (background candidate).
      panel = [...all].sort((a, b) => contrast(b, text!) - contrast(a, text!))[0];
    } else {
      panel = { r: 18, g: 24, b: 32 };
    }
  }
  if (!text) {
    const candidate = [...all].sort((a, b) => contrast(b, panel!) - contrast(a, panel!))[0];
    text = candidate && contrast(candidate, panel) >= 3
      ? candidate
      : luminance(panel) > 0.5
        ? { r: 27, g: 25, b: 23 }
        : { r: 233, g: 238, b: 245 };
  }
  if (contrast(panel, text) < 3) {
    text = luminance(panel) > 0.5 ? { r: 27, g: 25, b: 23 } : { r: 240, g: 243, b: 247 };
  }
  const light = luminance(panel) > 0.45;

  const panelAlt =
    pickToken(entries, ["paper-light", "panel-light", "panel-alt", "surface-light", "surface-alt", "panel2", "panel-2", "panel-2"], null) ??
    (light ? mix(panel, WHITE, 0.45) : mix(panel, WHITE, 0.06));

  const muted =
    pickToken(entries, ["muted", "subtext", "secondary-text", "dim"], /accent|bg|panel|paper|border|line|strip/) ??
    mix(text, panel, 0.45);

  let border =
    pickToken(entries, ["line", "border", "stroke", "divider", "outline"], /soft|light|text|accent/) ??
    mix(panel, text, light ? 0.86 : 0.1);
  if (contrast(border, panel) < 1.12) {
    border = mix(panel, text, light ? 0.8 : 0.18);
  }

  let control =
    pickToken(entries, ["strip", "dark", "keycap", "button", "control", "key"], /text|line|border|shadow|paper|panel|accent|bg|background/) ??
    (light ? mix(panel, BLACK, 0.82) : mix(panel, WHITE, 0.075));

  let onControl =
    pickToken(entries, ["cream", "strip-text", "on-dark", "button-text", "key-text", "light-text"], /paper|panel/) ??
    (luminance(control) > 0.5 ? { r: 27, g: 25, b: 23 } : light ? mix(panel, WHITE, 0.92) : text);
  if (contrast(control, onControl) < 2.5) {
    onControl =
      luminance(control) > 0.5
        ? { r: 27, g: 25, b: 23 }
        : light
          ? mix(panel, WHITE, 0.92)
          : text;
  }

  const reserved = new Set(
    [panel, panelAlt, text, muted, border, control, onControl].map((color) => toHex(color)),
  );
  const vividCandidates = entries.filter(
    (entry) => !reserved.has(toHex(entry.color)) && saturation(entry.color) > 0.18,
  );
  const mostVivid = (list: TokenColor[]): Rgb | null => {
    const sorted = [...list].sort((a, b) => {
      const score = (c: Rgb) => saturation(c) * (0.45 + luminance(c));
      return score(b.color) - score(a.color);
    });
    return sorted[0]?.color ?? null;
  };

  const accent =
    pickToken(entries, ["accent", "primary", "brand-orange", "orange", "highlight", "amber"], /hot|alt|soft|dark|bg|panel|paper|line|border|track/) ??
    mostVivid(vividCandidates) ??
    (light ? { r: 216, g: 105, b: 44 } : { r: 255, g: 164, b: 43 });

  const accentAlt =
    pickToken(entries, ["accent-alt", "accent-hot", "brand-red", "accent-2", "red", "danger", "hot"], /orange/) ??
    mix(accent, { r: 220, g: 60, b: 45 }, 0.35);

  return {
    panel: toHex(panel),
    panelAlt: toHex(panelAlt),
    text: toHex(text),
    muted: toHex(muted),
    border: toHex(border),
    control: toHex(control),
    onControl: toHex(onControl),
    accent: toHex(accent),
    accentAlt: toHex(accentAlt),
  };
}

/** Coerces a stored palette into valid #rrggbb hex values, falling back per field. */
export function normalizePalette(
  palette: Partial<ChromePalette> | null | undefined,
  fallback: ChromePalette = DEFAULT_DARK_PALETTE,
): ChromePalette {
  const result = { ...fallback };
  if (!palette) return result;
  for (const { key } of CHROME_PALETTE_FIELDS) {
    const parsed = parseColor(palette[key]);
    if (parsed) result[key] = toHex(parsed);
  }
  return result;
}

export type ChromeMode = "default" | "odyssey" | "custom";

/** Live preview emitted from the standalone Skin Maker window to the main window. */
export interface ChromePreviewState {
  mode: ChromeMode;
  palette: ChromePalette | null;
}

export function chromeModeOf(skin: Skin): "auto" | "default" | "odyssey" | "custom" {
  if (skin.chromePalette) return "custom";
  if (skin.chrome === "odyssey") return "odyssey";
  if (skin.chrome === "default") return "default";
  return "auto";
}

/** Effective palette for display/editing in the Skin Maker (never mutates constants). */
export function effectiveEditorPalette(skin: Skin): ChromePalette {
  const derived = deriveChromePalette(skin.theme.colors);
  if (skin.chromePalette) return normalizePalette(skin.chromePalette, derived);
  if (skin.chrome === "odyssey") return { ...ODYSSEY_PALETTE };
  if (skin.chrome === "default") return { ...DEFAULT_DARK_PALETTE };
  return derived;
}

/**
 * Default appearance title/track colors remapped to a chrome palette when a
 * skin themes the surrounding UI (custom/auto/odyssey). Users' custom color
 * picks are kept by the caller.
 */
export function chromeAppearanceColors(palette: ChromePalette): { title: string; track: string } {
  const text = parseColor(palette.text) ?? parseColor(DEFAULT_DARK_PALETTE.text)!;
  const muted = parseColor(palette.muted) ?? text;
  return {
    title: toHex(text),
    // Slightly softer than the title but still clearly readable on the panel.
    track: toHex(mix(text, muted, 0.25)),
  };
}

export function paletteCssVars(palette: ChromePalette): string {
  return [
    `--c-panel:${palette.panel}`,
    `--c-panel-alt:${palette.panelAlt}`,
    `--c-text:${palette.text}`,
    `--c-muted:${palette.muted}`,
    `--c-border:${palette.border}`,
    `--c-control:${palette.control}`,
    `--c-on-control:${palette.onControl}`,
    `--c-accent:${palette.accent}`,
    `--c-accent-alt:${palette.accentAlt}`,
  ].join(";");
}

export interface ResolvedChromeTheme {
  mode: ChromeMode;
  palette: ChromePalette | null;
  style: string;
}

/** Resolves what the app root should render for the active player skin. */
export function resolveChromeTheme(skin: Skin | null | undefined): ResolvedChromeTheme {
  if (!skin) return { mode: "default", palette: null, style: "" };
  if (skin.chromePalette) {
    const palette = normalizePalette(skin.chromePalette, deriveChromePalette(skin.theme.colors));
    return { mode: "custom", palette, style: paletteCssVars(palette) };
  }
  if (skin.chrome === "odyssey") {
    return { mode: "odyssey", palette: ODYSSEY_PALETTE, style: paletteCssVars(ODYSSEY_PALETTE) };
  }
  if (skin.chrome === "default") return { mode: "default", palette: null, style: "" };
  // New/default skins: automatically derive the surrounding UI colors.
  const palette = deriveChromePalette(skin.theme.colors);
  return { mode: "custom", palette, style: paletteCssVars(palette) };
}
