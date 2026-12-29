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

var state = null;
var initial = null;
var lastSavedId = "";
var previews = 0;

function isValidHex(value) {
  return typeof value === "string" && /^#[0-9a-fA-F]{6}$/.test(value.trim());
}

function clampText(value, max) {
  var text = typeof value === "string" ? value.trim() : "";
  return text.length > max ? text.slice(0, max) : text;
}

function isHexColor(value) {
  return typeof value === "string" && /^#[0-9a-fA-F]{6}$/.test(value.trim());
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
  var backdrop = src.backdrop === "gradient" ? "gradient" : "solid";
  var textScale = typeof src.textScale === "number" && isFinite(src.textScale)
    ? Math.round(Math.max(0.85, Math.min(1.2, src.textScale)) * 100) / 100
    : 1;
  return {
    name: clampText(src.name, 40) || "My Studio Theme",
    author: clampText(src.author, 40) || "momsory",
    about: clampText(src.about, 160),
    mode: mode,
    corners: corners,
    backdrop: backdrop,
    stripes: src.stripes === true,
    textScale: textScale,
    uiFont: clampText(src.uiFont, 48),
    monoFont: clampText(src.monoFont, 48),
    colors: colors
  };
}

function stateFromTheme(theme) {
  var src = theme && typeof theme === "object" ? theme : {};
  var fonts = src.fonts && typeof src.fonts === "object" ? src.fonts : {};
  var style = src.style && typeof src.style === "object" ? src.style : {};
  var fontName = function (value) {
    if (Array.isArray(value)) return typeof value[0] === "string" ? value[0] : "";
    return typeof value === "string" ? value : "";
  };
  return sanitizeState({
    name: src.name,
    author: src.author,
    about: src.about,
    mode: src.mode,
    corners: style.corners,
    backdrop: style.backdrop,
    stripes: style.stripes === true,
    textScale: style.textScale,
    uiFont: fontName(fonts.ui),
    monoFont: fontName(fonts.mono),
    colors: src.colors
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

function validFont(value) {
  if (!value) return true;
  return value.length <= 48 && /^[A-Za-z0-9 _.\-]+$/.test(value) &&
    !/^[.\-]/.test(value) && !/[.\-]$/.test(value);
}

function errorText() {
  var bad = invalidColorKeys();
  var parts = [];
  if (bad.length > 0) parts.push("색상 형식 오류 (#rrggbb): " + bad.join(", "));
  if (!validFont(state.uiFont)) parts.push("UI 글꼴 이름이 올바르지 않습니다");
  if (!validFont(state.monoFont)) parts.push("고정폭 글꼴 이름이 올바르지 않습니다");
  return parts.join(" · ");
}

function themeFrom() {
  var theme = {
    momsory: "theme",
    version: 1,
    name: state.name,
    author: state.author,
    about: state.about || "Theme Studio에서 만든 테마",
    tags: ["studio"],
    mode: state.mode,
    colors: {}
  };
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    theme.colors[key] = state.colors[key].toLowerCase();
  }
  var fonts = {};
  if (state.uiFont) fonts.ui = state.uiFont;
  if (state.monoFont) fonts.mono = state.monoFont;
  if (fonts.ui || fonts.mono) theme.fonts = fonts;
  theme.style = { corners: state.corners, backdrop: state.backdrop, stripes: state.stripes, textScale: state.textScale };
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

function slugFor(name) {
  var slug = String(name).toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  if (slug.length < 2) slug = "studio-theme-" + Date.now().toString(36);
  slug = slug.slice(0, 48).replace(/-+$/g, "");
  // Saved plugin themes live in <themes>/<id>.json, while built-in ids always
  // win in load_themes(); keep the slug away from the five embedded ids.
  if (BUILTIN_THEME_IDS[slug]) {
    slug = slug.slice(0, 41).replace(/-+$/g, "") + "-custom";
  }
  return slug.length >= 2 ? slug : "studio-theme";
}

function postUi() {
  postMessage({ type: "ui", tree: tree() });
}

function postPreview(note) {
  if (errorText()) return false;
  previews += 1;
  postMessage({ type: "theme-preview", id: "theme-studio-preview", theme: themeFrom() });
  if (note) postMessage({ type: "notice", text: note });
  return true;
}

function tree() {
  var children = [
    { type: "heading", text: "Theme Studio" },
    { type: "text", text: "앱 테마의 14가지 색·폰트·모드·모서리·배경·줄무늬·글자 배율을 편집하고 라이브로 미리 본 뒤 저장합니다. 입력 중에는 자동 미리보기, Enter/적용 시 저장 초안에 반영됩니다.", muted: true }
  ];
  var error = errorText();
  if (error) {
    children.push({ type: "text", text: "⚠ " + error });
  }
  children.push({ type: "heading", text: "테마 정보" });
  children.push({ type: "input", id: "name", label: "이름", value: state.name, placeholder: "테마 이름 (최대 40자)", maxLength: 40 });
  children.push({ type: "row", children: [
    { type: "input", id: "author", label: "작성자", value: state.author, placeholder: "작성자", maxLength: 40 },
    { type: "input", id: "about", label: "설명", value: state.about, placeholder: "짧은 설명 (최대 160자)", maxLength: 160 }
  ]});
  children.push({ type: "choice", id: "mode", label: "모드", value: state.mode, options: [
    { value: "dark", label: "다크" },
    { value: "light", label: "라이트" },
    { value: "system", label: "시스템" }
  ]});
  children.push({ type: "choice", id: "corners", label: "모서리", value: state.corners, options: [
    { value: "default", label: "기본" },
    { value: "square", label: "각짐 (square)" },
    { value: "soft", label: "부드러움 (soft)" },
    { value: "round", label: "둥글게 (round)" }
  ]});
  children.push({ type: "toggle", id: "stripes", label: "목록 줄무늬 (stripes)", value: state.stripes });
  children.push({ type: "choice", id: "backdrop", label: "배경 스타일 (backdrop)", value: state.backdrop, options: [
    { value: "solid", label: "단색 (solid)" },
    { value: "gradient", label: "그라데이션 (gradient)" }
  ]});
  children.push({ type: "slider", id: "textScale", label: "글자 배율 (textScale)", value: state.textScale, min: 0.85, max: 1.2, step: 0.05, unit: "×" });
  children.push({ type: "row", children: [
    { type: "input", id: "uiFont", label: "UI 글꼴", value: state.uiFont, placeholder: "비우면 기본 글꼴", maxLength: 48 },
    { type: "input", id: "monoFont", label: "고정폭 글꼴", value: state.monoFont, placeholder: "비우면 기본 글꼴", maxLength: 48 }
  ]});
  children.push({ type: "heading", text: "색상" });
  for (var i = 0; i < COLOR_FIELDS.length; i++) {
    var key = COLOR_FIELDS[i][0];
    children.push({
      type: "input",
      id: "color-" + key,
      label: COLOR_FIELDS[i][1] + " (" + key + ")",
      value: state.colors[key],
      placeholder: "#rrggbb",
      color: true,
      maxLength: 7
    });
  }
  children.push({ type: "row", children: [
    { type: "button", id: "try-on", label: "Try on", primary: true },
    { type: "button", id: "save", label: "테마 저장" },
    { type: "button", id: "reload", label: "현재 테마 불러오기" }
  ]});
  var summary = "미리보기 " + previews + "회 · 색상 " + COLOR_FIELDS.length +
    "개 · 모서리 " + state.corners + (state.stripes ? " · 줄무늬" : "") +
    (state.backdrop === "gradient" ? " · 배경 gradient" : "");
  if (Math.abs(state.textScale - 1) > 0.001) summary += " · 글자 " + state.textScale + "×";
  if (lastSavedId) summary += " · 마지막 저장 id: " + lastSavedId;
  children.push({ type: "text", text: summary, muted: true });
  return { type: "page", title: "Theme Studio", children: children };
}

function onInput(id, value) {
  if (id.indexOf("color-") === 0) {
    var key = id.slice(6);
    if (Object.prototype.hasOwnProperty.call(state.colors, key)) {
      state.colors[key] = value;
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
  } else if (id === "backdrop") {
    state.backdrop = value === "gradient" ? "gradient" : "solid";
    postPreview("");
  } else if (id === "textScale") {
    var scale = Number(value);
    if (isFinite(scale)) {
      state.textScale = Math.round(Math.max(0.85, Math.min(1.2, scale)) * 100) / 100;
      postPreview("");
    }
  } else if (id === "name") {
    state.name = clampText(value, 40);
  } else if (id === "author") {
    state.author = clampText(value, 40);
  } else if (id === "about") {
    state.about = clampText(value, 160);
  } else if (id === "uiFont") {
    state.uiFont = clampText(value, 48);
    if (validFont(state.uiFont)) postPreview("");
  } else if (id === "monoFont") {
    state.monoFont = clampText(value, 48);
    if (validFont(state.monoFont)) postPreview("");
  }
}

onmessage = function (event) {
  var msg = event.data;
  if (msg.type === "init") {
    var saved = msg.storage && typeof msg.storage === "object" ? msg.storage : {};
    initial = stateFromTheme(msg.theme);
    if (saved.draft && typeof saved.draft === "object") {
      state = sanitizeState(saved.draft);
      lastSavedId = typeof saved.lastSavedId === "string" ? saved.lastSavedId : "";
    } else {
      state = sanitizeState(initial);
    }
    previews = 0;
    postUi();
    return;
  }
  if (msg.type !== "event") return;
  if (msg.id === "stripes" && msg.action === "toggle") {
    state.stripes = !!msg.value;
    persist();
    postPreview("");
    postUi();
    return;
  }
  if (msg.action === "input") {
    onInput(msg.id, msg.value === undefined ? "" : String(msg.value));
    postUi();
    return;
  }
  if (msg.action === "change") {
    onInput(msg.id, msg.value === undefined ? "" : String(msg.value));
    persist();
    postUi();
    return;
  }
  if (msg.id === "try-on" && msg.action === "click") {
    if (!postPreview("Theme Studio 미리보기: " + state.name)) {
      postMessage({ type: "notice", text: "미리보기 불가: " + errorText() });
    }
    postUi();
  } else if (msg.id === "save" && msg.action === "click") {
    var error = errorText();
    if (!state.name) error = "테마 이름을 입력하세요";
    else if (!state.author) error = "작성자를 입력하세요";
    if (error) {
      postMessage({ type: "notice", text: "저장 불가: " + error });
      postUi();
      return;
    }
    lastSavedId = slugFor(state.name);
    initial = stateFromTheme(themeFrom());
    persist();
    postMessage({ type: "theme-save", id: lastSavedId, theme: themeFrom() });
    postUi();
  } else if (msg.id === "reload" && msg.action === "click") {
    state = sanitizeState(initial);
    persist();
    if (errorText()) {
      postMessage({ type: "notice", text: "현재 테마를 불러왔지만 미리보기는 갱신되지 않았습니다: " + errorText() });
    } else {
      postPreview("");
      postMessage({ type: "notice", text: "현재 테마를 다시 불러왔습니다" });
    }
    postUi();
  }
};
