// Theme Studio — built-in momsory tool plugin (declarative page + looks/storage).
// Edits every app-theme color, UI/mono font, mode, metadata and style with live preview.

var COLOR_FIELDS = [
  ["bg", "배경"],
  ["panel", "패널"],
  ["panelAlt", "보조 패널"],
  ["border", "테두리"],
  ["borderSoft", "약한 테두리"],
  ["text", "글자"],
  ["muted", "보조 글자"],
  ["dim", "희미한 글자"],
  ["accent", "강조"],
  ["accentAlt", "강조 2"],
  ["control", "컨트롤"],
  ["onControl", "컨트롤 글자"],
  ["coverBg", "커버 배경"],
  ["glow", "포커스 글로우"]
];

var DEFAULT_COLORS = {
  bg: "#0c1117", panel: "#121820", panelAlt: "#17202a",
  border: "#222d3a", borderSoft: "#1a222c", text: "#e9eef5",
  muted: "#8795a7", dim: "#5c6a7b", accent: "#ffa42b",
  accentAlt: "#ff6a00", control: "#17202a", onControl: "#e9eef5",
  coverBg: "#16202b", glow: "#ffa42b"
};

// Known color presets (dark + one light). Only the core colors are stored;
// the remaining 14-slot tokens are derived the same way palette.rs does.
var COLOR_PRESETS = [
  { id: "nord", name: "Nord", mode: "dark", bg: "#2e3440", panel: "#3b4252", text: "#eceff4", accent: "#88c0d0", accentAlt: "#81a1c1" },
  { id: "dracula", name: "Dracula", mode: "dark", bg: "#282a36", panel: "#343746", text: "#f8f8f2", accent: "#bd93f9", accentAlt: "#ff79c6" },
  { id: "catppuccin-mocha", name: "Catppuccin Mocha", mode: "dark", bg: "#1e1e2e", panel: "#181825", text: "#cdd6f4", accent: "#cba6f7", accentAlt: "#f5c2e7" },
  { id: "gruvbox-dark", name: "Gruvbox Dark", mode: "dark", bg: "#282828", panel: "#3c3836", text: "#ebdbb2", accent: "#fabd2f", accentAlt: "#fe8019" },
  { id: "tokyo-night", name: "Tokyo Night", mode: "dark", bg: "#1a1b26", panel: "#24283b", text: "#c0caf5", accent: "#7aa2f7", accentAlt: "#bb9af7" },
  { id: "solarized-dark", name: "Solarized Dark", mode: "dark", bg: "#002b36", panel: "#073642", text: "#eee8d5", accent: "#b58900", accentAlt: "#cb4b16" },
  { id: "one-dark", name: "One Dark", mode: "dark", bg: "#282c34", panel: "#2c313a", text: "#abb2bf", accent: "#61afef", accentAlt: "#c678dd" },
  { id: "rose-pine", name: "Rosé Pine", mode: "dark", bg: "#191724", panel: "#1f1d2e", text: "#e0def4", accent: "#c4a7e7", accentAlt: "#ebbcba" },
  { id: "catppuccin-latte", name: "Catppuccin Latte", mode: "light", bg: "#eff1f5", panel: "#e6e9ef", text: "#4c4f69", accent: "#8839ef", accentAlt: "#ea76cb" }
];
var PRESET_OPTIONS = [];
for (var presetOptionIndex = 0; presetOptionIndex < COLOR_PRESETS.length; presetOptionIndex++) {
  PRESET_OPTIONS.push({ value: COLOR_PRESETS[presetOptionIndex].id, label: COLOR_PRESETS[presetOptionIndex].name });
}

// Font-pair presets: the first clears both font overrides (app defaults);
// missing families fall back through the host's normal font resolution.
var FONT_PRESETS = [
  { id: "default", name: "기본 글꼴 (비움)", ui: "", mono: "" },
  { id: "segoe", name: "Segoe UI + Cascadia Mono", ui: "Segoe UI", mono: "Cascadia Mono" },
  { id: "inter", name: "Inter + JetBrains Mono", ui: "Inter", mono: "JetBrains Mono" },
  { id: "georgia", name: "Georgia + Consolas", ui: "Georgia", mono: "Consolas" },
  { id: "bahnschrift", name: "Bahnschrift + Cascadia Code", ui: "Bahnschrift", mono: "Cascadia Code" },
  { id: "malgun", name: "Malgun Gothic + Consolas", ui: "Malgun Gothic", mono: "Consolas" },
  { id: "trebuchet", name: "Trebuchet MS + Lucida Console", ui: "Trebuchet MS", mono: "Lucida Console" },
  { id: "verdana", name: "Verdana + Consolas", ui: "Verdana", mono: "Consolas" },
  { id: "typewriter", name: "Arial + Courier New", ui: "Arial", mono: "Courier New" }
];
var FONT_PRESET_OPTIONS = [];
for (var fontPresetOptionIndex = 0; fontPresetOptionIndex < FONT_PRESETS.length; fontPresetOptionIndex++) {
  FONT_PRESET_OPTIONS.push({ value: FONT_PRESETS[fontPresetOptionIndex].id, label: FONT_PRESETS[fontPresetOptionIndex].name });
}

// Contrast pairs checked in the Theme Studio (WCAG relative-luminance
// ratios). The "대비 보정" action nudges only the failing foreground colors
// toward white/black until they clear these minimums.
var CONTRAST_CHECKS = [
  { fg: "text", bg: "panel", min: 4.5, label: "글자/패널" },
  { fg: "text", bg: "bg", min: 4.5, label: "글자/배경" },
  { fg: "muted", bg: "panel", min: 3.0, label: "보조 글자/패널" },
  { fg: "dim", bg: "panel", min: 2.2, label: "희미한 글자/패널" },
  { fg: "accent", bg: "panel", min: 3.0, label: "강조/패널" },
  { fg: "accentAlt", bg: "panel", min: 3.0, label: "강조 2/패널" },
  { fg: "onControl", bg: "control", min: 4.5, label: "컨트롤 글자/컨트롤" }
];

// Choice value shown when the current colors / font pair match no preset; it
// is not one of the options, so the host renders the label verbatim and ◀/▶
// jump straight to the first/last preset (choice_neighbor fallback).
var CUSTOM_PRESET_LABEL = "사용자 지정";

var state = null;
var initial = null;
var lastSavedId = "";
var previews = 0;
// Snapshot of the saved/active theme state (`initial`) used by `isDirty()`.
var savedSnapshot = "";
// User-authored theme ids on disk from init.userThemes (not built-ins), used
// to warn when saving would overwrite an existing theme file.
var existingThemeIds = {};
// Bundle folder theme ids (<themes>/<id>/theme.json) from init.bundleThemes.
// These ids belong to bundle folders: saving <id>.json would shadow the
// folder, so they are rejected like built-in ids (the host refuses them too).
var bundleThemeIds = {};
// Read-only palette snapshot of the active player skin from init.skin (plain
// data for the one-way theme ← skin bridge; never touches skin.json).
var skinSnapshot = null;
var undoStack = [];
var redoStack = [];
var liveBase = null;
var MAX_HISTORY = 30;

function stateSnapshot() {
  return JSON.stringify(state);
}

// Serializes a state for the unsaved-changes indicator. It deliberately does
// not run sanitizeState(): an intentionally blank name/author or a half-typed
// invalid color must differ from the saved state (sanitizing would substitute
// the defaults back and could hide the edit). Only the `about` fallback that
// themeFrom fills for empty descriptions is applied, so saving a theme with a
// blank about field still compares clean until the next edit.
function dirtySnapshot(value) {
  var copy = JSON.parse(JSON.stringify(value));
  if (!copy.about) copy.about = "Theme Studio에서 만든 테마";
  return JSON.stringify(copy);
}

function isDirty() {
  return savedSnapshot !== "" && dirtySnapshot(state) !== savedSnapshot;
}

function pushUndoText(text) {
  undoStack.push(text);
  if (undoStack.length > MAX_HISTORY) undoStack.shift();
  redoStack = [];
}

function beginAction() {
  if (liveBase !== null) {
    pushUndoText(liveBase);
    liveBase = null;
  } else {
    pushUndoText(stateSnapshot());
  }
}

function labelWithCount(label, count) {
  return count > 0 ? label + " (" + count + ")" : label;
}

function hexToRgb(value) {
  if (!isHexColor(value)) return null;
  var hex = value.trim().slice(1);
  return [
    parseInt(hex.slice(0, 2), 16),
    parseInt(hex.slice(2, 4), 16),
    parseInt(hex.slice(4, 6), 16)
  ];
}

function byteHex(value) {
  var n = Math.max(0, Math.min(255, Math.round(value)));
  var text = n.toString(16);
  return text.length < 2 ? "0" + text : text;
}

function mixHex(a, b, amount) {
  var ca = hexToRgb(a);
  var cb = hexToRgb(b);
  if (!ca || !cb) return a;
  return "#" + byteHex(ca[0] + (cb[0] - ca[0]) * amount) +
    byteHex(ca[1] + (cb[1] - ca[1]) * amount) +
    byteHex(ca[2] + (cb[2] - ca[2]) * amount);
}

function presetColors(preset) {
  var panelAlt = mixHex(preset.panel, preset.text, 0.07);
  var border = mixHex(preset.panel, preset.text, 0.16);
  var borderSoft = mixHex(preset.panel, preset.text, 0.09);
  var accentAlt = isHexColor(preset.accentAlt) ? preset.accentAlt : mixHex(preset.accent, preset.panel, 0.10);
  return {
    bg: preset.bg,
    panel: preset.panel,
    panelAlt: panelAlt,
    border: border,
    borderSoft: borderSoft,
    text: preset.text,
    muted: mixHex(preset.text, preset.panel, 0.36),
    dim: mixHex(preset.text, preset.panel, 0.56),
    accent: preset.accent,
    accentAlt: accentAlt,
    control: panelAlt,
    onControl: preset.text,
    coverBg: mixHex(preset.panel, preset.bg, 0.5),
    glow: preset.accent
  };
}

function linearChannel(value) {
  var c = value / 255;
  return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

function relativeLuminance(hex) {
  var rgb = hexToRgb(hex);
  if (!rgb) return null;
  return 0.2126 * linearChannel(rgb[0]) +
    0.7152 * linearChannel(rgb[1]) +
    0.0722 * linearChannel(rgb[2]);
}

function contrastRatio(a, b) {
  var la = relativeLuminance(a);
  var lb = relativeLuminance(b);
  if (la === null || lb === null) return null;
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function formatRatio(value) {
  return (Math.round(value * 100) / 100).toFixed(2);
}

function contrastIssues() {
  var issues = [];
  for (var i = 0; i < CONTRAST_CHECKS.length; i++) {
    var check = CONTRAST_CHECKS[i];
    var ratio = contrastRatio(state.colors[check.fg], state.colors[check.bg]);
    if (ratio !== null && ratio < check.min) {
      issues.push({ check: check, ratio: ratio });
    }
  }
  return issues;
}

function contrastSummary() {
  var issues = contrastIssues();
  if (issues.length === 0) {
    return "대비 검사: 통과 (" + CONTRAST_CHECKS.length + "개 조합)";
  }
  var parts = [];
  for (var i = 0; i < issues.length; i++) {
    parts.push(issues[i].check.label + " " + formatRatio(issues[i].ratio) + "/" + issues[i].check.min);
  }
  return "⚠ 낮은 대비: " + parts.join(" · ");
}

function fixContrastColors() {
  var changed = {};
  // Two passes: a foreground shared by several checks (e.g. text against
  // panel and bg) is re-checked after the first adjustment.
  for (var pass = 0; pass < 2; pass++) {
    for (var i = 0; i < CONTRAST_CHECKS.length; i++) {
      var check = CONTRAST_CHECKS[i];
      var bg = state.colors[check.bg];
      var ratio = contrastRatio(state.colors[check.fg], bg);
      if (ratio === null || ratio >= check.min) continue;
      var whiteRatio = contrastRatio("#ffffff", bg);
      var blackRatio = contrastRatio("#000000", bg);
      var target = (whiteRatio === null ? 0 : whiteRatio) >= (blackRatio === null ? 0 : blackRatio) ? "#ffffff" : "#000000";
      for (var step = 5; step <= 100; step += 5) {
        var candidate = mixHex(state.colors[check.fg], target, step / 100);
        var candidateRatio = contrastRatio(candidate, bg);
        if (candidateRatio !== null && candidateRatio >= check.min) {
          state.colors[check.fg] = candidate;
          changed[check.fg] = true;
          break;
        }
      }
    }
  }
  return Object.keys(changed);
}

function applyPreset(preset) {
  var colors = presetColors(preset);
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    state.colors[key] = colors[key].toLowerCase();
  }
  state.mode = preset.mode;
}

// Preset choices are derived from the current state instead of a remembered
// index, so reopening the page on a saved draft (or undo/redo, reload, a raw
// color/font edit) always shows the preset that actually matches.
function currentPresetId() {
  for (var i = 0; i < COLOR_PRESETS.length; i++) {
    // A preset covers colors + mode, so switching mode alone makes the theme
    // custom even when the 14 colors still match the preset.
    if (state.mode !== COLOR_PRESETS[i].mode) continue;
    var colors = presetColors(COLOR_PRESETS[i]);
    var matches = true;
    for (var k = 0; k < COLOR_FIELDS.length; k++) {
      var key = COLOR_FIELDS[k][0];
      if (String(state.colors[key]).toLowerCase() !== String(colors[key]).toLowerCase()) {
        matches = false;
        break;
      }
    }
    if (matches) return COLOR_PRESETS[i].id;
  }
  return CUSTOM_PRESET_LABEL;
}

function sameFontStack(value, presetName) {
  var names = fontFamilyList(value);
  if (!presetName) return names.length === 0;
  // Font family names resolve case-insensitively on Windows (DirectWrite), so
  // "segoe ui" still matches the "Segoe UI" preset while the entered spelling
  // stays in the theme.
  return names.length === 1 && names[0].toLowerCase() === presetName.toLowerCase();
}

function currentFontPresetId() {
  for (var i = 0; i < FONT_PRESETS.length; i++) {
    if (sameFontStack(state.uiFont, FONT_PRESETS[i].ui) &&
      sameFontStack(state.monoFont, FONT_PRESETS[i].mono)) {
      return FONT_PRESETS[i].id;
    }
  }
  return CUSTOM_PRESET_LABEL;
}

function normalizeSkinHex(value) {
  if (typeof value !== "string") return "";
  var text = value.trim().toLowerCase();
  if (/^#[0-9a-f]{3}$/.test(text)) {
    return "#" + text.charAt(1) + text.charAt(1) + text.charAt(2) + text.charAt(2) + text.charAt(3) + text.charAt(3);
  }
  return /^#[0-9a-f]{6}$/.test(text) ? text : "";
}

function sanitizeSkinSnapshot(value) {
  if (!value || typeof value !== "object") return null;
  var colors = {};
  var rawColors = value.colors && typeof value.colors === "object" ? value.colors : {};
  var keys = Object.keys(rawColors).slice(0, 64);
  for (var i = 0; i < keys.length; i++) {
    var hex = normalizeSkinHex(rawColors[keys[i]]);
    if (hex) colors[takeChars(String(keys[i]), 48)] = hex;
  }
  var chrome = {};
  var rawChrome = value.chromePalette && typeof value.chromePalette === "object" ? value.chromePalette : null;
  if (rawChrome) {
    var chromeKeys = ["panel", "panelAlt", "text", "muted", "border", "control", "onControl", "accent", "accentAlt"];
    for (var k = 0; k < chromeKeys.length; k++) {
      var chromeHex = normalizeSkinHex(rawChrome[chromeKeys[k]]);
      if (chromeHex) chrome[chromeKeys[k]] = chromeHex;
    }
  }
  // Trim id/name and treat a whitespace-only name as missing (falls back to
  // the id, then "스킨") so the "활성 스킨: …" line and import notice never
  // show a blank name or stray padding.
  var skinId = typeof value.id === "string" ? value.id.trim() : "";
  var skinName = typeof value.name === "string" ? value.name.trim() : "";
  return {
    id: takeChars(skinId, 64),
    name: takeChars(skinName || skinId || "스킨", 80),
    colors: colors,
    chromePalette: chrome
  };
}

// Maps a skin's arbitrary theme color tokens (e.g. Modern's accent/panel/mode
// or Odyssey's paper/ink/brand-orange) onto the 14 app-theme slots. Explicit
// skin.chromePalette values win; secondary slots are derived with the same
// mixHex ratios as the color presets; the mode follows the background
// luminance. Returns null when the skin has no recognizable core colors.
function skinPaletteColors() {
  if (!skinSnapshot) return null;
  var raw = skinSnapshot.colors || {};
  var source = {};
  var keys = Object.keys(raw);
  for (var i = 0; i < keys.length; i++) {
    var hex = normalizeSkinHex(raw[keys[i]]);
    if (hex) source[keys[i].toLowerCase()] = hex;
  }
  var chrome = skinSnapshot.chromePalette || {};
  // A skin whose theme tokens are non-hex (e.g. rgba()) can still import when
  // it carries an explicit chromePalette; bg/borderSoft/coverBg are derived.
  if (Object.keys(source).length === 0 && Object.keys(chrome).length === 0) return null;
  var pick = function (names) {
    for (var n = 0; n < names.length; n++) {
      if (Object.prototype.hasOwnProperty.call(source, names[n])) return source[names[n]];
    }
    return "";
  };
  var bg = chrome.bg || pick(["bg", "background", "window", "base", "mode", "paper"]);
  var panel = chrome.panel || pick(["panel", "surface", "paper-light", "paper", "mode", "control"]);
  if (!bg && !panel) return null;
  var text = chrome.text || pick(["text", "ink", "foreground", "fg", "cream"]);
  var muted = chrome.muted || pick(["muted", "ink-soft", "artist", "badge-text", "subtle"]);
  var dim = pick(["dim", "line", "mode-icon", "border-soft", "border"]);
  var accent = chrome.accent || pick(["accent", "brand-orange", "amber", "yellow", "brand-red"]);
  var accentAlt = chrome.accentAlt || pick(["accent-2", "yellow", "brand-red", "amber"]);
  var border = chrome.border || pick(["border", "line", "control-border", "mode-border"]);
  var borderSoft = pick(["border-soft", "line", "border"]);
  var control = chrome.control || pick(["control", "mode", "paper-light", "panel"]);
  var onControl = chrome.onControl || pick(["on-control", "text", "ink", "cream"]);
  var panelAlt = chrome.panelAlt || pick(["panel-alt", "panelalt"]);
  var coverBg = pick(["cover-bg", "coverbg", "mode", "screen", "paper-light", "panel"]);
  var lightBg;
  if (!bg) {
    var panelLum = relativeLuminance(panel);
    bg = panelLum !== null && panelLum >= 0.45 ? mixHex(panel, "#ffffff", 0.35) : mixHex(panel, "#000000", 0.24);
  }
  lightBg = (relativeLuminance(bg) || 0) >= 0.45;
  if (!panel) panel = lightBg ? mixHex(bg, "#000000", 0.05) : mixHex(bg, "#ffffff", 0.06);
  if (!text) text = lightBg ? "#1d232b" : "#e9eef5";
  if (!accent) accent = lightBg ? "#b45309" : "#ffa42b";
  if (!border) border = mixHex(panel, text, 0.16);
  if (!borderSoft) borderSoft = mixHex(panel, text, 0.09);
  if (!panelAlt) panelAlt = mixHex(panel, text, 0.07);
  if (!muted) muted = mixHex(text, panel, 0.36);
  if (!dim) dim = mixHex(text, panel, 0.56);
  if (!accentAlt) accentAlt = mixHex(accent, panel, 0.10);
  if (!control) control = panelAlt;
  if (!onControl) onControl = text;
  if (!coverBg) coverBg = mixHex(panel, bg, 0.5);
  return {
    mode: lightBg ? "light" : "dark",
    colors: {
      bg: bg, panel: panel, panelAlt: panelAlt, border: border, borderSoft: borderSoft,
      text: text, muted: muted, dim: dim, accent: accent, accentAlt: accentAlt,
      control: control, onControl: onControl, coverBg: coverBg, glow: accent
    }
  };
}

function isValidHex(value) {
  return typeof value === "string" && /^#[0-9a-fA-F]{6}$/.test(value.trim());
}

// Truncates to at most `max` Unicode code points: Array.from() keeps astral
// characters (emoji) as one element, so a surrogate pair is never cut in half
// (a lone surrogate would be emitted as a `\ud83d` escape that the host's JSON
// parser rejects). Rust's chars().count() counts the same way, so emoji names
// and tags also match the host's 40/16 character limits.
function takeChars(value, max) {
  var chars = Array.from(String(value));
  return chars.length > max ? chars.slice(0, max).join("") : String(value);
}

function clampText(value, max) {
  var text = typeof value === "string" ? value.trim() : "";
  return takeChars(text, max).trim();
}

function isHexColor(value) {
  return typeof value === "string" && /^#[0-9a-fA-F]{6}$/.test(value.trim());
}

// Mirrors palette.rs parse_theme: at most 5 tags, each 1..=16 characters and
// no tag starting with "http" (link-looking tags). Longer tags are cut to 16
// chars and http-prefixed tags are dropped, so everything the editor emits
// passes the host's theme validation.
var MAX_TAGS = 5;
var MAX_TAG_CHARS = 16;
function normalizeTags(items) {
  var tags = [];
  for (var i = 0; i < items.length && tags.length < MAX_TAGS; i++) {
    if (typeof items[i] !== "string") continue;
    var tag = takeChars(items[i].trim().toLowerCase(), MAX_TAG_CHARS).trim();
    if (!tag || tag.indexOf("http") === 0) continue;
    if (tags.indexOf(tag) === -1) tags.push(tag);
  }
  return tags;
}

function parseTags(text) {
  return normalizeTags(String(text).split(/[,\n]/));
}

function sanitizeTags(value) {
  // Older drafts without `tags` keep the historical default; an explicit
  // empty list is preserved so a theme can have no tags.
  if (value === undefined) return ["studio"];
  if (typeof value === "string") return parseTags(value);
  if (!Array.isArray(value)) return ["studio"];
  return normalizeTags(value);
}

function sanitizeRoleScale(value) {
  var n = typeof value === "number" && isFinite(value) ? value : 1;
  return Math.round(Math.max(0.8, Math.min(1.3, n)) * 100) / 100;
}

// Font inputs hold one family or a comma-separated fallback stack (up to 4
// families, exported as a JSON array like theme JSON `fonts.ui`/`fonts.mono`).
function clampFontText(value) {
  var text = typeof value === "string" ? value.trim() : "";
  return takeChars(text, 200).trim();
}

function fontFamilyList(value) {
  var text = typeof value === "string" ? value : "";
  var parts = text.split(",");
  var names = [];
  for (var i = 0; i < parts.length; i++) {
    var name = parts[i].trim();
    if (name && names.indexOf(name) === -1) names.push(name);
  }
  return names;
}

function normalizeFontText(value) {
  return fontFamilyList(clampFontText(value)).join(", ");
}

function sanitizeThemeIds(value) {
  var map = {};
  if (!Array.isArray(value)) return map;
  for (var i = 0; i < value.length && i < 256; i++) {
    var id = typeof value[i] === "string" ? value[i].trim() : "";
    if (id.length >= 2 && id.length <= 64 && /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(id)) {
      map[id] = true;
    }
  }
  return map;
}

function validFontStack(value) {
  var names = fontFamilyList(value);
  if (names.length > 4) return false;
  for (var i = 0; i < names.length; i++) {
    if (!validFont(names[i])) return false;
  }
  return true;
}

// Optional manual save id. Input is normalized live (lowercase ASCII kebab
// characters only) while validation errors keep the save button blocked:
// 2-64 chars, no leading/trailing hyphen, no double hyphen, no built-in id.
function normalizeCustomId(value) {
  var text = typeof value === "string" ? value.trim().toLowerCase() : "";
  // Spaces, underscores and dots become hyphens; other symbols are dropped.
  // Existing hyphens stay verbatim so leading/trailing/double ones still fail
  // customIdError() instead of being silently repaired while typing.
  return text.replace(/[\s_.]+/g, "-").replace(/[^a-z0-9-]/g, "").slice(0, 64);
}

function customIdError(id) {
  if (!id) return "";
  if (id.length < 2 || id.length > 64 || id.charAt(0) === "-" ||
    id.charAt(id.length - 1) === "-" || id.indexOf("--") !== -1) {
    return "저장 id는 소문자·숫자·- 2~64자, 앞뒤/연속 - 불가";
  }
  if (hasOwnKey(BUILTIN_THEME_IDS, id)) return "저장 id로 내장 테마 id를 사용할 수 없습니다";
  if (hasOwnKey(bundleThemeIds, id)) return "저장 id로 번들 테마 폴더 id를 사용할 수 없습니다";
  return "";
}

// Own-property lookup for plain-object maps: a kebab id such as "constructor"
// must not collide with Object.prototype members.
function hasOwnKey(map, key) {
  return Object.prototype.hasOwnProperty.call(map, key);
}

function saveIdForState() {
  if (state.saveId) return state.saveId;
  return state.name ? slugFor(state.name) : "";
}

// Editor save id of the active theme from init.themeId: empty when the theme
// was saved under its name-derived slug (slugFor(name) === themeId), is one of
// the five built-ins (slugFor maps them to "<id>-custom"), or the id is
// missing/invalid. Otherwise the manual save id is restored so reopening or
// reloading keeps the real save target instead of creating a second file
// under the name slug (and a theme saved under a manual id does not reopen
// dirty just because saveId is remembered in the draft).
function activeThemeSaveId(themeId, activeState) {
  if (typeof themeId !== "string" || !themeId) return "";
  if (normalizeCustomId(themeId) !== themeId) return "";
  if (customIdError(themeId)) return "";
  if (activeState && activeState.name && slugFor(activeState.name) === themeId) return "";
  return themeId;
}

function sanitizeState(source) {
  var src = source && typeof source === "object" ? source : {};
  var colors = {};
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    var value = src.colors && typeof src.colors === "object" ? src.colors[key] : null;
    colors[key] = isHexColor(value) ? value.trim().toLowerCase() : DEFAULT_COLORS[key];
  }
  var mode = src.mode === "light" || src.mode === "system" ? src.mode : "dark";
  var corners = src.corners === "square" || src.corners === "soft" || src.corners === "round" ? src.corners : "default";
  var density = src.density === "compact" ? "compact" : "default";
  var backdrop = src.backdrop === "gradient" ? "gradient" : "solid";
  var motion = src.motion === "reduced" ? "reduced" : "full";
  // Outer content margin in px (0 = grid: flush panels, square corners).
  var margin = typeof src.margin === "number" && isFinite(src.margin)
    ? Math.round(Math.max(0, Math.min(32, src.margin)))
    : 14;
  var textScale = typeof src.textScale === "number" && isFinite(src.textScale)
    ? Math.round(Math.max(0.85, Math.min(1.2, src.textScale)) * 100) / 100
    : 1;
  return {
    name: clampText(src.name, 40) || "My Studio Theme",
    saveId: normalizeCustomId(src.saveId),
    author: clampText(src.author, 40) || "momsory",
    about: clampText(src.about, 160),
    tags: sanitizeTags(src.tags),
    mode: mode,
    corners: corners,
    density: density,
    backdrop: backdrop,
    motion: motion,
    stripes: src.stripes === true,
    margin: margin,
    textScale: textScale,
    roleHeading: sanitizeRoleScale(src.roleHeading),
    roleBody: sanitizeRoleScale(src.roleBody),
    roleCaption: sanitizeRoleScale(src.roleCaption),
    widgetSidebar: sanitizeRoleScale(src.widgetSidebar),
    widgetPlaylist: sanitizeRoleScale(src.widgetPlaylist),
    widgetPlayer: sanitizeRoleScale(src.widgetPlayer),
    widgetPages: sanitizeRoleScale(src.widgetPages),
    uiFont: normalizeFontText(src.uiFont),
    monoFont: normalizeFontText(src.monoFont),
    colors: colors
  };
}

function themeHex(value) {
  return isHexColor(value) ? value.trim().toLowerCase() : "";
}

// Mirrors palette.rs: a theme needs only bg/panel/text/accent; every other
// slot falls back to the same mixHex ratios instead of the editor's defaults.
function colorsFromTheme(raw) {
  if (!raw || typeof raw !== "object") return raw;
  var bg = themeHex(raw.bg);
  var panel = themeHex(raw.panel);
  var text = themeHex(raw.text);
  var accent = themeHex(raw.accent);
  if (!bg || !panel || !text || !accent) return raw;
  var panelAlt = themeHex(raw.panelAlt) || mixHex(panel, text, 0.07);
  return {
    bg: bg,
    panel: panel,
    panelAlt: panelAlt,
    border: themeHex(raw.border) || mixHex(panel, text, 0.16),
    borderSoft: themeHex(raw.borderSoft) || mixHex(panel, text, 0.09),
    text: text,
    muted: themeHex(raw.muted) || mixHex(text, panel, 0.36),
    dim: themeHex(raw.dim) || mixHex(text, panel, 0.56),
    accent: accent,
    accentAlt: themeHex(raw.accentAlt) || mixHex(accent, panel, 0.10),
    control: themeHex(raw.control) || panelAlt,
    onControl: themeHex(raw.onControl) || text,
    coverBg: themeHex(raw.coverBg) || mixHex(panel, bg, 0.5),
    glow: themeHex(raw.glow) || accent
  };
}

function stateFromTheme(theme) {
  var src = theme && typeof theme === "object" ? theme : {};
  var fonts = src.fonts && typeof src.fonts === "object" ? src.fonts : {};
  var style = src.style && typeof src.style === "object" ? src.style : {};
  var roles = style.typeRoles && typeof style.typeRoles === "object" ? style.typeRoles : {};
  var widgets = style.widgetScales && typeof style.widgetScales === "object" ? style.widgetScales : {};
  var fontName = function (value) {
    if (Array.isArray(value)) {
      return normalizeFontText(value.filter(function (item) {
        return typeof item === "string";
      }).join(", "));
    }
    return typeof value === "string" ? value : "";
  };
  return sanitizeState({
    name: src.name,
    author: src.author,
    about: src.about,
    tags: src.tags,
    mode: src.mode,
    corners: style.corners,
    density: style.density,
    backdrop: style.backdrop,
    motion: style.motion,
    stripes: style.stripes === true,
    margin: style.margin,
    textScale: style.textScale,
    roleHeading: roles.heading,
    roleBody: roles.body,
    roleCaption: roles.caption,
    widgetSidebar: widgets.sidebar,
    widgetPlaylist: widgets.playlist,
    widgetPlayer: widgets.player,
    widgetPages: widgets.pages,
    uiFont: fontName(fonts.ui),
    monoFont: fontName(fonts.mono),
    colors: colorsFromTheme(src.colors)
  });
}

function invalidColorKeys() {
  var bad = [];
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    if (!isValidHex(state.colors[key])) bad.push(key);
  }
  return bad;
}

// Mirrors palette.rs validate_font_family (Rust char::is_alphanumeric): ASCII
// plus cased Unicode letters and common caseless scripts (Hangul, Kana, CJK),
// so Korean font names like "맑은 고딕" are accepted.
function isFontLetter(ch) {
  if (/[A-Za-z0-9]/.test(ch)) return true;
  if (ch.toUpperCase() !== ch.toLowerCase()) return true;
  var code = ch.charCodeAt(0);
  return (code >= 0xAC00 && code <= 0xD7A3) ||
    (code >= 0x1100 && code <= 0x11FF) ||
    (code >= 0x3130 && code <= 0x318F) ||
    (code >= 0x3040 && code <= 0x30FF) ||
    (code >= 0x3400 && code <= 0x4DBF) ||
    (code >= 0x4E00 && code <= 0x9FFF);
}

function validFont(value) {
  if (!value) return true;
  if (Array.from(value).length > 48) return false;
  if (/^[.\-]/.test(value) || /[.\-]$/.test(value)) return false;
  for (var i = 0; i < value.length; i++) {
    var ch = value.charAt(i);
    if (!isFontLetter(ch) && ch !== " " && ch !== "-" && ch !== "_" && ch !== ".") {
      return false;
    }
  }
  return true;
}

// Errors in the theme content itself (name, colors, fonts): all of these
// travel in the exported theme JSON, so they block previews / Try on and
// `JSON 복사`.
function themeErrorText() {
  var bad = invalidColorKeys();
  var parts = [];
  // The host's theme schema requires a non-empty name (`name` is required);
  // flag it here so previews / Try on / JSON copy fail with a clear message
  // instead of asking the host to validate an unnamed theme.
  if (!state.name) parts.push("테마 이름을 입력하세요");
  if (bad.length > 0) parts.push("색상 형식 오류 (#rrggbb): " + bad.join(", "));
  if (!validFontStack(state.uiFont)) {
    parts.push("UI 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)");
  }
  if (!validFontStack(state.monoFont)) {
    parts.push("고정폭 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)");
  }
  return parts.join(" · ");
}

// All editor errors: theme content plus the optional manual save id. The save
// id only names the target file (previews use the fixed "theme-studio-preview"
// id and copied JSON has no id), so a saveId issue blocks saving only — the
// error banner and the save handler show this full text.
function errorText() {
  var parts = [];
  var contentIssue = themeErrorText();
  if (contentIssue) parts.push(contentIssue);
  var customIdIssue = customIdError(state.saveId);
  if (customIdIssue) parts.push(customIdIssue);
  return parts.join(" · ");
}

function themeFrom() {
  var theme = {
    momsory: "theme",
    version: 1,
    name: state.name,
    author: state.author,
    about: state.about || "Theme Studio에서 만든 테마",
    tags: state.tags.slice(),
    mode: state.mode,
    colors: {}
  };
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    theme.colors[key] = state.colors[key].toLowerCase();
  }
  var fonts = {};
  var uiNames = fontFamilyList(state.uiFont);
  var monoNames = fontFamilyList(state.monoFont);
  if (uiNames.length === 1) fonts.ui = uiNames[0];
  else if (uiNames.length > 1) fonts.ui = uiNames;
  if (monoNames.length === 1) fonts.mono = monoNames[0];
  else if (monoNames.length > 1) fonts.mono = monoNames;
  if (fonts.ui || fonts.mono) theme.fonts = fonts;
  theme.style = {
    corners: state.corners,
    density: state.density,
    backdrop: state.backdrop,
    motion: state.motion,
    stripes: state.stripes,
    margin: state.margin,
    textScale: state.textScale,
    typeRoles: {
      heading: state.roleHeading,
      body: state.roleBody,
      caption: state.roleCaption
    }
  };
  var widgetScales = {};
  if (Math.abs(state.widgetSidebar - 1) > 0.0005) widgetScales.sidebar = state.widgetSidebar;
  if (Math.abs(state.widgetPlaylist - 1) > 0.0005) widgetScales.playlist = state.widgetPlaylist;
  if (Math.abs(state.widgetPlayer - 1) > 0.0005) widgetScales.player = state.widgetPlayer;
  if (Math.abs(state.widgetPages - 1) > 0.0005) widgetScales.pages = state.widgetPages;
  if (Object.keys(widgetScales).length > 0) theme.style.widgetScales = widgetScales;
  return theme;
}

// JSON 복사용: themeFrom()에서 기본값인 style 필드를 덜어낸 깔끔한 내보내기.
// (미리보기/저장 메시지는 계약대로 모든 필드를 유지한다.)
function themeForCopy() {
  var theme = JSON.parse(JSON.stringify(themeFrom()));
  var style = theme.style || {};
  var clean = {};
  if (style.corners && style.corners !== "default") clean.corners = style.corners;
  if (style.stripes === true) clean.stripes = true;
  if (style.density && style.density !== "default") clean.density = style.density;
  if (style.backdrop && style.backdrop !== "solid") clean.backdrop = style.backdrop;
  if (style.motion && style.motion !== "full") clean.motion = style.motion;
  if (typeof style.margin === "number" && Math.abs(style.margin - 14) > 0.001) {
    clean.margin = style.margin;
  }
  if (typeof style.textScale === "number" && Math.abs(style.textScale - 1) > 0.005) {
    clean.textScale = style.textScale;
  }
  if (style.typeRoles && typeof style.typeRoles === "object") {
    var roles = {};
    var roleNames = ["heading", "body", "caption"];
    for (var i = 0; i < roleNames.length; i++) {
      var roleValue = style.typeRoles[roleNames[i]];
      if (typeof roleValue === "number" && Math.abs(roleValue - 1) > 0.0005) {
        roles[roleNames[i]] = roleValue;
      }
    }
    if (Object.keys(roles).length > 0) clean.typeRoles = roles;
  }
  if (style.widgetScales && typeof style.widgetScales === "object" &&
    Object.keys(style.widgetScales).length > 0) {
    clean.widgetScales = style.widgetScales;
  }
  if (Object.keys(clean).length > 0) theme.style = clean;
  else delete theme.style;
  return theme;
}

function persist() {
  postMessage({ type: "storage-set", data: { draft: state, lastSavedId: lastSavedId } });
}

var BUILTIN_THEME_IDS = {
  "midnight-studio": true,
  "odyssey-paper": true,
  "matcha-grove": true,
  "neon-harbor": true,
  "ember-slate": true
};

// FNV-1a 32-bit hash written without Math.imul (simple 32-bit integer ops).
function slugHash(text) {
  var hash = 2166136261 >>> 0;
  for (var i = 0; i < text.length; i++) {
    hash = (hash ^ text.charCodeAt(i)) >>> 0;
    hash = (hash + (hash << 1) + (hash << 4) + (hash << 7) + (hash << 8) + (hash << 24)) >>> 0;
  }
  return hash.toString(36);
}

function slugFor(name) {
  var slug = String(name).toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  // Non-ASCII (e.g. Korean) or one-letter names get an id derived
  // deterministically from the name itself. A time-based suffix used to pick a
  // new file every render/save and defeat the overwrite warning.
  if (slug.length < 2) slug = "studio-theme-" + slugHash(String(name));
  slug = slug.slice(0, 48).replace(/-+$/g, "");
  // Saved plugin themes live in <themes>/<id>.json, while built-in ids always
  // win in load_themes(); keep the slug away from the five embedded ids.
  if (hasOwnKey(BUILTIN_THEME_IDS, slug)) {
    slug = slug.slice(0, 41).replace(/-+$/g, "") + "-custom";
  }
  return slug.length >= 2 ? slug : "studio-theme";
}

function postUi() {
  postMessage({ type: "ui", tree: tree() });
}

function postPreview(note) {
  if (themeErrorText()) return false;
  previews += 1;
  postMessage({ type: "theme-preview", id: "theme-studio-preview", theme: themeFrom() });
  if (note) postMessage({ type: "notice", text: note });
  return true;
}

// Known theme JSON fields (mirrors palette.rs ThemeFile with
// deny_unknown_fields, so pasted JSON with stray keys is rejected before any
// draft/preview side effect instead of failing later in the host).
var THEME_TOP_KEYS = { momsory: true, version: true, name: true, author: true, about: true, tags: true, mode: true, fonts: true, colors: true, style: true };
var THEME_COLOR_KEYS = {};
for (var themeColorKeyIndex = 0; themeColorKeyIndex < COLOR_FIELDS.length; themeColorKeyIndex++) {
  THEME_COLOR_KEYS[COLOR_FIELDS[themeColorKeyIndex][0]] = true;
}
var THEME_FONT_KEYS = { ui: true, mono: true };
var THEME_STYLE_KEYS = { corners: true, stripes: true, density: true, margin: true, textScale: true, typeRoles: true, widgetScales: true, motion: true, backdrop: true };
var THEME_ROLE_KEYS = { heading: true, body: true, caption: true };
var THEME_WIDGET_KEYS = { sidebar: true, playlist: true, player: true, pages: true };

function unknownThemeField(parsed) {
  var firstUnknown = function (obj, allowed, prefix) {
    if (!obj || typeof obj !== "object" || Array.isArray(obj)) return "";
    for (var key in obj) {
      if (!Object.prototype.hasOwnProperty.call(obj, key)) continue;
      if (!Object.prototype.hasOwnProperty.call(allowed, key)) return prefix + key;
    }
    return "";
  };
  return firstUnknown(parsed, THEME_TOP_KEYS, "") ||
    firstUnknown(parsed.colors, THEME_COLOR_KEYS, "colors.") ||
    firstUnknown(parsed.fonts, THEME_FONT_KEYS, "fonts.") ||
    firstUnknown(parsed.style, THEME_STYLE_KEYS, "style.") ||
    (parsed.style ? firstUnknown(parsed.style.typeRoles, THEME_ROLE_KEYS, "style.typeRoles.") : "") ||
    (parsed.style ? firstUnknown(parsed.style.widgetScales, THEME_WIDGET_KEYS, "style.widgetScales.") : "");
}

// JSON 붙여넣기: the host answers a clipboard-read request with the clipboard
// text (empty when unavailable/too large). Accepts only momsory theme JSON
// with the four required core colors and loads it as one undoable edit.
function importClipboardTheme(raw) {
  var text = typeof raw === "string" ? raw : "";
  if (!text.trim()) {
    postMessage({ type: "notice", text: "클립보드에 붙여넣을 JSON 텍스트가 없거나 너무 큽니다 (최대 64 KiB)" });
    postUi();
    return;
  }
  var parsed;
  try {
    parsed = JSON.parse(text);
  } catch (e) {
    postMessage({ type: "notice", text: "JSON 붙여넣기 실패: 올바른 JSON이 아닙니다" });
    postUi();
    return;
  }
  var validTheme = parsed && typeof parsed === "object" && !Array.isArray(parsed) &&
    parsed.momsory === "theme" && parsed.version === 1 &&
    parsed.colors && typeof parsed.colors === "object" &&
    isHexColor(parsed.colors.bg) && isHexColor(parsed.colors.panel) &&
    isHexColor(parsed.colors.text) && isHexColor(parsed.colors.accent);
  if (!validTheme) {
    postMessage({ type: "notice", text: "JSON 붙여넣기 실패: momsory 테마 JSON이 아닙니다 (momsory, version 1, colors.bg/panel/text/accent 필요)" });
    postUi();
    return;
  }
  var badThemeField = unknownThemeField(parsed);
  if (badThemeField) {
    postMessage({ type: "notice", text: "JSON 붙여넣기 실패: 지원하지 않는 필드: " + badThemeField });
    postUi();
    return;
  }
  // Reject an invalid font stack before applying anything: otherwise the
  // pasted theme would replace the draft and push an undo entry while the
  // notice still said the paste failed.
  var candidate = stateFromTheme(parsed);
  var candidateFontIssue = !validFontStack(candidate.uiFont) ?
    "UI 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)" :
    (!validFontStack(candidate.monoFont) ?
      "고정폭 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)" : "");
  if (candidateFontIssue) {
    postMessage({ type: "notice", text: "JSON 붙여넣기 실패: " + candidateFontIssue });
    postUi();
    return;
  }
  beginAction();
  state = candidate;
  persist();
  var pastedPreview = postPreview("");
  postMessage({
    type: "notice",
    text: pastedPreview ? "JSON 붙여넣기: " + state.name : "JSON 붙여넣기 실패: " + themeErrorText()
  });
  postUi();
}

function tree() {
  var children = [
    { type: "text", text: "앱 테마의 14가지 색·폰트·모드·모서리·배경·줄무늬·배치 밀도·재생 바/재생목록 여백·모션·글자 배율·역할별 배율을 편집하고 라이브로 미리 본 뒤 저장합니다. 위 탭에서 항목을 골라 편집합니다. 입력 중에는 자동 미리보기(Player 탭에서도 유지), Enter/적용 시 저장 초안에 반영됩니다.", muted: true }
  ];
  var error = errorText();
  if (error) {
    children.push({ type: "text", text: "⚠ " + error });
  }
  var presetChildren = [
    { type: "text", text: "선택하면 즉시 적용됩니다. 색상 프리셋은 14가지 색과 모드를, 글꼴 프리셋은 UI·고정폭 글꼴을 바꾸며 이름·설명·스타일은 유지합니다.", muted: true },
    { type: "choice", id: "preset", label: "색상 프리셋", value: currentPresetId(), options: PRESET_OPTIONS },
    { type: "choice", id: "fontPreset", label: "글꼴 프리셋", value: currentFontPresetId(), options: FONT_PRESET_OPTIONS },
    { type: "text", text: skinSnapshot ? "활성 스킨: " + skinSnapshot.name + " (" + skinSnapshot.id + ") — 색상 " + Object.keys(skinSnapshot.colors).length + "개" : "활성 스킨 없음 — 스킨을 선택하면 색상 팔레트를 가져올 수 있습니다", muted: true }
  ];
  if (skinSnapshot) {
    presetChildren.push({ type: "row", children: [
      { type: "button", id: "import-skin", label: "활성 스킨 색상 가져오기" }
    ]});
  }
  presetChildren.push({ type: "row", children: [
    { type: "button", id: "undo", label: labelWithCount("실행 취소", undoStack.length) },
    { type: "button", id: "redo", label: labelWithCount("다시 실행", redoStack.length) }
  ]});
  var saveId = saveIdForState();
  var bundleConflict = !!saveId && hasOwnKey(bundleThemeIds, saveId);
  var overwriteExisting = !!saveId && !bundleConflict &&
    hasOwnKey(existingThemeIds, saveId) && existingThemeIds[saveId] === true;
  var saveIdNote = bundleConflict ? " (번들 테마 폴더 id — 저장 불가)" :
    (overwriteExisting ? " (기존 테마 덮어쓰기)" : "");
  var infoChildren = [
    { type: "input", id: "name", label: "이름", value: state.name, placeholder: "테마 이름 (최대 40자)", maxLength: 40 },
    { type: "input", id: "saveId", label: "저장 id (선택 · 비우면 이름에서 자동)", value: state.saveId, placeholder: "예: my-theme (소문자·숫자·-)", maxLength: 64 },
    { type: "text", text: "저장 id 미리보기: " + (saveId ? saveId + saveIdNote : "(이름 필요)"), muted: true },
    { type: "row", children: [
      { type: "input", id: "author", label: "작성자", value: state.author, placeholder: "작성자", maxLength: 40 },
      { type: "input", id: "about", label: "설명", value: state.about, placeholder: "짧은 설명 (최대 160자)", maxLength: 160 }
    ]},
    { type: "input", id: "tags", label: "태그 (쉼표 구분)", value: state.tags.join(", "), placeholder: "예: dark, modern, amber (최대 5개)", maxLength: 120 },
    { type: "choice", id: "mode", label: "모드", value: state.mode, options: [
      { value: "dark", label: "다크" },
      { value: "light", label: "라이트" },
      { value: "system", label: "시스템" }
    ]}
  ];
  var styleChildren = [
    { type: "choice", id: "corners", label: "모서리", value: state.corners, options: [
      { value: "default", label: "기본" },
      { value: "square", label: "각짐 (square)" },
      { value: "soft", label: "부드러움 (soft)" },
      { value: "round", label: "둥글게 (round)" }
    ]},
    { type: "toggle", id: "stripes", label: "목록 줄무늬 (stripes)", value: state.stripes },
    { type: "choice", id: "density", label: "배치 밀도 (density)", value: state.density, options: [
      { value: "default", label: "보통 (default)" },
      { value: "compact", label: "촘촘히 (compact)" }
    ]},
    { type: "slider", id: "margin", label: "재생 바·재생목록 여백 (margin · 0 = 그리드)", value: state.margin, min: 0, max: 32, step: 1, unit: "px" },
    { type: "text", text: "Player 탭의 재생 바와 재생목록 둘레/사이 간격입니다 (Theme Studio·Theme Gallery·Plugin Market 페이지 여백과는 별개). 0으로 두면 재생 바·재생목록 여백과 간격이 사라지고 모서리가 각진 그리드로 표시됩니다.", muted: true },
    { type: "choice", id: "backdrop", label: "배경 스타일 (backdrop)", value: state.backdrop, options: [
      { value: "solid", label: "단색 (solid)" },
      { value: "gradient", label: "그라데이션 (gradient)" }
    ]},
    { type: "choice", id: "motion", label: "모션 (motion)", value: state.motion, options: [
      { value: "full", label: "전체 (full)" },
      { value: "reduced", label: "줄이기 (reduced)" }
    ]},
    { type: "divider" },
    { type: "slider", id: "textScale", label: "글자 배율 (textScale)", value: state.textScale, min: 0.85, max: 1.2, step: 0.05, unit: "×" },
    { type: "slider", id: "roleHeading", label: "제목 배율 (heading)", value: state.roleHeading, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "slider", id: "roleBody", label: "본문 배율 (body)", value: state.roleBody, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "slider", id: "roleCaption", label: "설명 배율 (caption)", value: state.roleCaption, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "divider" },
    { type: "slider", id: "widgetSidebar", label: "사이드바 글자 배율 (sidebar)", value: state.widgetSidebar, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "slider", id: "widgetPlaylist", label: "재생목록 글자 배율 (playlist)", value: state.widgetPlaylist, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "slider", id: "widgetPlayer", label: "플레이어 글자 배율 (player)", value: state.widgetPlayer, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "slider", id: "widgetPages", label: "페이지 글자 배율 (pages)", value: state.widgetPages, min: 0.8, max: 1.3, step: 0.05, unit: "×" },
    { type: "divider" },
    { type: "row", children: [
      { type: "input", id: "uiFont", label: "UI 글꼴 (쉼표로 대체 글꼴)", value: state.uiFont, placeholder: "예: Inter, Segoe UI, Malgun Gothic", maxLength: 200 },
      { type: "input", id: "monoFont", label: "고정폭 글꼴 (쉼표로 대체 글꼴)", value: state.monoFont, placeholder: "예: JetBrains Mono, Consolas", maxLength: 200 }
    ]},
    { type: "text", text: "글꼴은 쉼표로 구분해 최대 4개까지 대체 글꼴 스택으로 지정할 수 있습니다 (각 1~48자, 첫 번째 설치된 글꼴 사용). 비우면 기본 글꼴입니다.", muted: true }
  ];
  var colorChildren = [];
  var contrastIssuesList = contrastIssues();
  colorChildren.push({ type: "text", text: contrastSummary(), muted: contrastIssuesList.length === 0 });
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    colorChildren.push({
      type: "input",
      id: "color-" + key,
      label: COLOR_FIELDS[i][1] + " (" + key + ")",
      value: state.colors[key],
      placeholder: "#rrggbb",
      color: true,
      maxLength: 7
    });
  }
  var summary = "미리보기 " + previews + "회 · 색상 " + COLOR_FIELDS.length +
    "개 · 모서리 " + state.corners + (state.stripes ? " · 줄무늬" : "") +
    (state.density === "compact" ? " · 밀도 compact" : "") +
    (state.backdrop === "gradient" ? " · 배경 gradient" : "") +
    (state.motion === "reduced" ? " · 모션 reduced" : "");
  if (state.margin !== 14) summary += " · 여백 " + state.margin + "px" + (state.margin === 0 ? " (그리드)" : "");
  if (Math.abs(state.textScale - 1) > 0.001) summary += " · 글자 " + state.textScale + "×";
  if (Math.abs(state.roleHeading - 1) > 0.001 || Math.abs(state.roleBody - 1) > 0.001 ||
    Math.abs(state.roleCaption - 1) > 0.001) {
    summary += " · 역할 제목 " + state.roleHeading + "× · 본문 " + state.roleBody + "× · 설명 " + state.roleCaption + "×";
  }
  var widgetSummary = [];
  if (Math.abs(state.widgetSidebar - 1) > 0.001) widgetSummary.push("사이드바 " + state.widgetSidebar + "×");
  if (Math.abs(state.widgetPlaylist - 1) > 0.001) widgetSummary.push("재생목록 " + state.widgetPlaylist + "×");
  if (Math.abs(state.widgetPlayer - 1) > 0.001) widgetSummary.push("플레이어 " + state.widgetPlayer + "×");
  if (Math.abs(state.widgetPages - 1) > 0.001) widgetSummary.push("페이지 " + state.widgetPages + "×");
  if (widgetSummary.length > 0) summary += " · 위젯 " + widgetSummary.join(" · ");
  if (lastSavedId) summary += " · 마지막 저장 id: " + lastSavedId;
  var dirty = isDirty();
  var actionChildren = [
    { type: "row", children: [
      { type: "button", id: "try-on", label: "Try on", primary: true },
      { type: "button", id: "save", label: overwriteExisting ? "덮어쓰기 저장" : "테마 저장" },
      { type: "button", id: "reload", label: "현재 테마 불러오기" },
      { type: "button", id: "fix-contrast", label: "대비 보정" },
      { type: "button", id: "copy-json", label: "JSON 복사" },
      { type: "button", id: "paste-json", label: "JSON 붙여넣기" }
    ]},
    { type: "text", text: summary, muted: true },
    { type: "text", text: dirty ? "● 저장되지 않은 변경 사항 있음" : "변경 사항 없음 (현재 테마와 같음)", muted: !dirty }
  ];
  children.push({
    type: "tabs",
    id: "studio",
    tabs: [
      { id: "presets", label: "프리셋", children: presetChildren },
      { id: "info", label: "기본 정보", children: infoChildren },
      { id: "style", label: "스타일", children: styleChildren },
      { id: "colors", label: "색상", children: colorChildren },
      { id: "actions", label: "미리보기 · 저장", children: actionChildren }
    ]
  });
  return { type: "page", title: "Theme Studio", children: children };
}

function onInput(id, value) {
  if (id.indexOf("color-") === 0) {
    var key = id.slice(6);
    if (Object.prototype.hasOwnProperty.call(state.colors, key)) {
      // Normalize hex input (trim + lowercase) so it matches themeFrom()/host
      // output; otherwise "#AABBCC" would look dirty right after saving.
      state.colors[key] = typeof value === "string" ? value.trim().toLowerCase() : "";
      postPreview("");
    }
  } else if (id === "mode") {
    state.mode = value === "light" || value === "system" ? value : "dark";
    postPreview("");
  } else if (id === "corners") {
    state.corners = value === "square" || value === "soft" || value === "round" ? value : "default";
    postPreview("");
  } else if (id === "stripes") {
    state.stripes = value === true || value === "true";
    postPreview("");
  } else if (id === "density") {
    state.density = value === "compact" ? "compact" : "default";
    postPreview("");
  } else if (id === "backdrop") {
    state.backdrop = value === "gradient" ? "gradient" : "solid";
    postPreview("");
  } else if (id === "motion") {
    state.motion = value === "reduced" ? "reduced" : "full";
    postPreview("");
  } else if (id === "margin") {
    var marginValue = Number(value);
    if (isFinite(marginValue)) {
      state.margin = Math.round(Math.max(0, Math.min(32, marginValue)));
      postPreview("");
    }
  } else if (id === "textScale") {
    var scale = Number(value);
    if (isFinite(scale)) {
      state.textScale = Math.round(Math.max(0.85, Math.min(1.2, scale)) * 100) / 100;
      postPreview("");
    }
  } else if (id === "roleHeading" || id === "roleBody" || id === "roleCaption" ||
    id === "widgetSidebar" || id === "widgetPlaylist" || id === "widgetPlayer" || id === "widgetPages") {
    var roleValue = Number(value);
    if (isFinite(roleValue)) {
      var roleScale = Math.round(Math.max(0.8, Math.min(1.3, roleValue)) * 100) / 100;
      if (id === "roleHeading") state.roleHeading = roleScale;
      else if (id === "roleBody") state.roleBody = roleScale;
      else if (id === "roleCaption") state.roleCaption = roleScale;
      else if (id === "widgetSidebar") state.widgetSidebar = roleScale;
      else if (id === "widgetPlaylist") state.widgetPlaylist = roleScale;
      else if (id === "widgetPlayer") state.widgetPlayer = roleScale;
      else state.widgetPages = roleScale;
      postPreview("");
    }
  } else if (id === "saveId") {
    state.saveId = normalizeCustomId(value);
  } else if (id === "name") {
    state.name = clampText(value, 40);
  } else if (id === "author") {
    state.author = clampText(value, 40);
  } else if (id === "about") {
    state.about = clampText(value, 160);
  } else if (id === "tags") {
    state.tags = parseTags(value);
  } else if (id === "uiFont") {
    state.uiFont = normalizeFontText(value);
    if (validFontStack(state.uiFont)) postPreview("");
  } else if (id === "monoFont") {
    state.monoFont = normalizeFontText(value);
    if (validFontStack(state.monoFont)) postPreview("");
  }
}

onmessage = function (event) {
  var msg = event.data;
  if (msg.type === "init") {
    var saved = msg.storage && typeof msg.storage === "object" ? msg.storage : {};
    // Known ids must be ready before activeThemeSaveId() validates themeId.
    existingThemeIds = sanitizeThemeIds(msg.userThemes);
    bundleThemeIds = sanitizeThemeIds(msg.bundleThemes);
    initial = stateFromTheme(msg.theme);
    initial.saveId = activeThemeSaveId(msg.themeId, initial);
    if (saved.draft && typeof saved.draft === "object") {
      state = sanitizeState(saved.draft);
      lastSavedId = typeof saved.lastSavedId === "string" ? saved.lastSavedId : "";
    } else {
      state = sanitizeState(initial);
    }
    previews = 0;
    savedSnapshot = dirtySnapshot(initial);
    var hasSavedDraft = !!(saved.draft && typeof saved.draft === "object");
    var restoreDraftPreview = hasSavedDraft && dirtySnapshot(state) !== savedSnapshot;
    skinSnapshot = sanitizeSkinSnapshot(msg.skin);
    undoStack = [];
    redoStack = [];
    liveBase = null;
    postUi();
    if (restoreDraftPreview) {
      // Reopening with an unsaved draft that differs from the active theme
      // previews the draft immediately so the window matches the controls
      // (and the dirty indicator). The host keeps this preview when walking to
      // the Player view; leaving for Theme Gallery/Plugin Market/Skin Maker
      // discards it like any other Try on.
      postMessage({ type: "theme-preview", id: "theme-studio-preview", theme: themeFrom() });
    }
    return;
  }
  if (msg.type !== "event") return;
  if (msg.action === "clipboard") {
    if (msg.id === "paste-json") importClipboardTheme(msg.value);
    return;
  }
  if (msg.action === "cancel") {
    // Host closed the inline editor without committing: discard live edits.
    if (liveBase !== null) {
      state = JSON.parse(liveBase);
      liveBase = null;
      persist();
      postPreview("");
      postUi();
    }
    return;
  }
  if (msg.id === "undo" && msg.action === "click") {
    // A color picker slider drag leaves a live preview (`liveBase`) without a
    // committed change yet: record it so undo restores the pre-drag state.
    if (liveBase !== null) {
      pushUndoText(liveBase);
      liveBase = null;
      persist();
    }
    if (undoStack.length === 0) {
      postMessage({ type: "notice", text: "실행 취소할 변경이 없습니다" });
      postUi();
      return;
    }
    redoStack.push(stateSnapshot());
    state = JSON.parse(undoStack.pop());
    persist();
    postPreview("");
    postMessage({
      type: "notice",
      text: undoStack.length > 0 ? "실행 취소 (남은 " + undoStack.length + ")" : "실행 취소됨"
    });
    postUi();
    return;
  }
  if (msg.id === "redo" && msg.action === "click") {
    liveBase = null;
    if (redoStack.length === 0) {
      postMessage({ type: "notice", text: "다시 실행할 변경이 없습니다" });
      postUi();
      return;
    }
    undoStack.push(stateSnapshot());
    if (undoStack.length > MAX_HISTORY) undoStack.shift();
    state = JSON.parse(redoStack.pop());
    persist();
    postPreview("");
    postMessage({
      type: "notice",
      text: redoStack.length > 0 ? "다시 실행 (남은 " + redoStack.length + ")" : "다시 실행됨"
    });
    postUi();
    return;
  }
  if (msg.id === "preset" && msg.action === "change") {
    var chosen = null;
    for (var p = 0; p < COLOR_PRESETS.length; p++) {
      if (COLOR_PRESETS[p].id === String(msg.value)) {
        chosen = COLOR_PRESETS[p];
        break;
      }
    }
    if (chosen) {
      beginAction();
      applyPreset(chosen);
      persist();
      var presetPreview = postPreview("");
      postMessage({
        type: "notice",
        text: "프리셋 적용: " + chosen.name + (presetPreview ? "" : " — " + themeErrorText())
      });
      postUi();
    }
    return;
  }
  if (msg.id === "fontPreset" && msg.action === "change") {
    var chosenFont = null;
    for (var f = 0; f < FONT_PRESETS.length; f++) {
      if (FONT_PRESETS[f].id === String(msg.value)) {
        chosenFont = FONT_PRESETS[f];
        break;
      }
    }
    if (chosenFont) {
      beginAction();
      state.uiFont = chosenFont.ui;
      state.monoFont = chosenFont.mono;
      persist();
      var fontPreview = postPreview("");
      postMessage({
        type: "notice",
        text: "글꼴 프리셋 적용: " + chosenFont.name + (fontPreview ? "" : " — " + themeErrorText())
      });
      postUi();
    }
    return;
  }
  if (msg.id === "stripes" && msg.action === "toggle") {
    beginAction();
    state.stripes = !!msg.value;
    persist();
    postPreview("");
    postUi();
    return;
  }
  if (msg.action === "input") {
    if (liveBase === null) liveBase = stateSnapshot();
    onInput(msg.id, msg.value === undefined ? "" : String(msg.value));
    postUi();
    return;
  }
  if (msg.action === "change") {
    beginAction();
    onInput(msg.id, msg.value === undefined ? "" : String(msg.value));
    persist();
    postUi();
    return;
  }
  if (msg.id === "try-on" && msg.action === "click") {
    if (!postPreview("Theme Studio 미리보기: " + state.name)) {
      postMessage({ type: "notice", text: "미리보기 불가: " + themeErrorText() });
    }
    postUi();
  } else if (msg.id === "import-skin" && msg.action === "click") {
    var skinPalette = skinPaletteColors();
    if (!skinPalette) {
      postMessage({
        type: "notice",
        text: skinSnapshot ? "활성 스킨에서 팔레트 색상을 찾지 못했습니다" : "활성 스킨이 없습니다"
      });
      postUi();
      return;
    }
    beginAction();
    for (var s = 0; s < COLOR_FIELDS.length; s++) {
      var skinColorKey = COLOR_FIELDS[s][0];
      state.colors[skinColorKey] = skinPalette.colors[skinColorKey];
    }
    state.mode = skinPalette.mode;
    persist();
    var skinPreview = postPreview("");
    postMessage({
      type: "notice",
      text: "스킨 팔레트 적용: " + skinSnapshot.name + " (" + skinPalette.mode + ")" + (skinPreview ? "" : " — " + themeErrorText())
    });
    postUi();
  } else if (msg.id === "copy-json" && msg.action === "click") {
    var copyIssue = themeErrorText();
    if (copyIssue) {
      postMessage({ type: "notice", text: "JSON 복사 불가: " + copyIssue });
      postUi();
      return;
    }
    postMessage({ type: "copy", text: JSON.stringify(themeForCopy(), null, 2) });
    postMessage({ type: "notice", text: "현재 테마 JSON을 클립보드에 복사했습니다" });
    postUi();
  } else if (msg.id === "paste-json" && msg.action === "click") {
    // Reply arrives as an event with action "clipboard" on a later request.
    postMessage({ type: "clipboard-read", id: "paste-json" });
  } else if (msg.id === "fix-contrast" && msg.action === "click") {
    // Dry-run the repair on a copy so a passing theme adds no history entry.
    var originalState = state;
    state = JSON.parse(JSON.stringify(state));
    var fixedColors = fixContrastColors();
    state = originalState;
    if (fixedColors.length === 0) {
      postMessage({ type: "notice", text: "대비 보정: 변경 없음" });
      postUi();
      return;
    }
    beginAction();
    fixContrastColors();
    persist();
    var fixedPreview = postPreview("");
    postMessage({
      type: "notice",
      text: "대비 보정: " + fixedColors.length + "개 색상 조정 (" + fixedColors.join(", ") + ")" +
        (fixedPreview ? "" : " — " + themeErrorText())
    });
    postUi();
  } else if (msg.id === "save" && msg.action === "click") {
    var error = errorText();
    if (!state.name) error = "테마 이름을 입력하세요";
    else if (!state.author) error = "작성자를 입력하세요";
    else if (!error) {
      // A name-derived slug can hit a bundle folder id even when the manual
      // saveId field is empty; block it here instead of letting the host
      // reject the save after lastSavedId was already recorded. (An invalid
      // manual saveId is already reported by errorText().)
      var saveTarget = saveIdForState();
      if (saveTarget && hasOwnKey(bundleThemeIds, saveTarget)) {
        error = "번들 테마 폴더 id에는 저장할 수 없습니다: " + saveTarget + " (다른 이름을 사용하세요)";
      }
    }
    if (error) {
      postMessage({ type: "notice", text: "저장 불가: " + error });
      postUi();
      return;
    }
    lastSavedId = saveIdForState();
    existingThemeIds[lastSavedId] = true;
    initial = stateFromTheme(themeFrom());
    initial.saveId = state.saveId;
    savedSnapshot = dirtySnapshot(initial);
    persist();
    postMessage({ type: "theme-save", id: lastSavedId, theme: themeFrom() });
    postUi();
  } else if (msg.id === "reload" && msg.action === "click") {
    liveBase = null;
    beginAction();
    state = sanitizeState(initial);
    persist();
    if (themeErrorText()) {
      postMessage({ type: "notice", text: "현재 테마를 불러왔지만 미리보기는 갱신되지 않았습니다: " + themeErrorText() });
    } else {
      postPreview("");
      postMessage({ type: "notice", text: "현재 테마를 다시 불러왔습니다" });
    }
    postUi();
  }
};
