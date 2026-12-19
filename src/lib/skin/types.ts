// Mirror of skin-core's Skin model (crates/skin-core/src/model.rs) and the
// SkinBundle returned by the `get_skin_bundle` Tauri command.

export type Rect = [number, number, number, number];

export interface SkinSize {
  width: number;
  height: number;
}

export interface SkinTheme {
  colors: Record<string, string>;
  fonts: Record<string, string>;
}

/** Colors of the surrounding app UI (library, playlist, dialogs, menus). */
export interface ChromePalette {
  /** Main panel surface (library / playlist / dialogs). */
  panel: string;
  /** Secondary surface (headers, inputs, elevated areas). */
  panelAlt: string;
  /** Primary text on panels. */
  text: string;
  /** Secondary/muted text. */
  muted: string;
  /** Borders and dividers. */
  border: string;
  /** Button/key/strip surface. */
  control: string;
  /** Text/icons on controls. */
  onControl: string;
  /** Primary highlight color. */
  accent: string;
  /** Secondary accent / alert color. */
  accentAlt: string;
}

export interface SkinResource {
  src: string;
}

/** Non-rectangular window silhouette; polygon points are normalized 0..1. */
export type SkinShape =
  | { type: "ellipse" }
  | { type: "roundedRect"; radius: number }
  | { type: "polygon"; points: [number, number][] }
  | { type: "mask"; resource: string };

export interface Skin {
  $schema?: string;
  formatVersion: number;
  id: string;
  name: string;
  author?: string;
  description?: string;
  size: SkinSize;
  /** Stretch the root width to the available stage width using anchor rules (default true; false = fixed size). */
  responsive?: boolean;
  /** Optional non-rectangular window shape (whole app window). */
  shape?: SkinShape;
  /** Optional app chrome theme preset ("default" or "odyssey"); omit to auto-derive the surrounding UI colors from `theme.colors`. */
  chrome?: string;
  /** Optional custom app-chrome palette (edited in the Skin Maker); overrides `chrome` and auto-derivation. */
  chromePalette?: ChromePalette;
  theme: SkinTheme;
  resources: Record<string, SkinResource>;
  elements: SkinElement[];
}

export interface SkinBundle {
  id: string;
  skin: Skin;
  /** resource src path (as written in skin.json) -> data URL */
  assets: Record<string, string>;
}

export interface SkinInfo {
  id: string;
  name: string;
  author: string | null;
  description: string | null;
  builtIn: boolean;
}

export type AnchorEdge = "left" | "top" | "right" | "bottom";

interface ElementBase {
  id: string;
  rect: Rect;
  /** Parent edges this element is pinned to; default ["left", "top"], [] = centered. */
  anchor?: AnchorEdge[];
}

export interface ImageElement extends ElementBase {
  type: "Image";
  resource?: string;
  color?: string;
  /** Flat-fill color token while playing (optional). */
  colorPlaying?: string;
  /** Flat-fill color token while paused (optional). */
  colorPaused?: string;
  /** Optional boolean binding; image hidden while false. */
  visibleWhen?: string;
  opacity?: number;
  radius?: number;
  /** 9-slice insets [left, top, right, bottom] in source pixels. */
  inset?: [number, number, number, number];
}

export type TextAlign = "left" | "center" | "right";

export interface TextStyle {
  font?: string;
  color?: string;
  align?: TextAlign;
  letterSpacing?: string;
  uppercase?: boolean;
  opacity?: number;
}

export interface TextElement extends ElementBase {
  type: "Text";
  bind?: string;
  text?: string;
  fallback?: string;
  style?: TextStyle;
}

export interface Alternate {
  when: string;
  resource: string;
}

export interface ButtonElement extends ElementBase {
  type: "Button";
  resource: string;
  action: string;
  hoverResource?: string;
  pressedResource?: string;
  disabledResource?: string;
  alternate?: Alternate;
  tooltip?: string;
  disabledWhen?: string;
  activeWhen?: string;
}

export interface SliderStyle {
  trackColor?: string;
  fillColor?: string;
  thumbColor?: string;
  thumbSize?: number;
  trackHeight?: number;
  /** Resource key: slider track image (overrides vector track) or knob dial backdrop. */
  trackResource?: string;
  /** Resource key: slider fill image clipped to the current value. */
  fillResource?: string;
  /** Resource key: slider thumb image (size = thumbSize or slider rect height). */
  thumbResource?: string;
  /** Resource key: knob center cap image (replaces the vector cap circle). */
  capResource?: string;
}

export interface SliderElement extends ElementBase {
  type: "Slider" | "SeekBar" | "Knob";
  bind: string;
  maxBind?: string;
  action: string;
  style?: SliderStyle;
}

export interface CoverArtElement extends ElementBase {
  type: "CoverArt";
  radius?: number;
  /** Artwork placeholder when the track has no cover ("note" default, "vinyl"). */
  placeholder?: "note" | "vinyl";
}

export interface SpectrumStyle {
  lowColor?: string;
  highColor?: string;
  gap?: number;
}

export interface SpectrumElement extends ElementBase {
  type: "Spectrum";
  bars?: number;
  style?: SpectrumStyle;
}

export type VuMeterChannels = "mono" | "stereo";
export type VuMeterOrientation = "horizontal" | "vertical";

export interface VuMeterStyle {
  lowColor?: string;
  midColor?: string;
  highColor?: string;
  offColor?: string;
  peakColor?: string;
  gap?: number;
  peakHold?: boolean;
}

export interface VuMeterElement extends ElementBase {
  type: "VuMeter";
  /** LED segments per channel (4..=32, default 12). */
  segments?: number;
  /** mono (one bar) or stereo (left + right rows/columns, default stereo). */
  channels?: VuMeterChannels;
  /** horizontal fills left-to-right (default); vertical fills bottom-to-top. */
  orientation?: VuMeterOrientation;
  style?: VuMeterStyle;
}

export interface AnimatorElement extends ElementBase {
  type: "Animator";
  /** Resource key of a horizontal strip of `frames` equal-width frames. */
  resource: string;
  frames: number;
  fps?: number;
  loop?: boolean;
  playWhen?: string;
}

/** Layout group: children use coordinates relative to the container's top-left. */
export interface ContainerElement extends ElementBase {
  type: "Container";
  /** Clip children to the container bounds (default true). */
  clip?: boolean;
  /** Clip corner radius in pixels. */
  radius?: number;
  children: SkinElement[];
}

export type SkinElement =
  | ImageElement
  | TextElement
  | ButtonElement
  | SliderElement
  | CoverArtElement
  | SpectrumElement
  | VuMeterElement
  | AnimatorElement
  | ContainerElement;
