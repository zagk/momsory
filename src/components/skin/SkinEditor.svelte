<script lang="ts">
  import { onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { api } from "../../lib/ipc/api";
  import { player } from "../../lib/player.svelte";
  import {
    BOOLEAN_BINDINGS,
    BUTTON_ACTIONS,
    SLIDER_ACTIONS,
    TEXT_BINDINGS,
  } from "../../lib/skin/catalog";
  import { rectStyle } from "../../lib/skin/runtime";
  import { emitTo } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import {
    CHROME_PALETTE_FIELDS,
    chromeModeOf,
    deriveChromePalette,
    effectiveEditorPalette,
    type ChromeMode,
    type ChromePreviewState,
  } from "../../lib/chrome";
  import {
    ANCHOR_OPTIONS,
    absoluteRects,
    anchorEdges,
    anchorSummary,
    clampTree,
    collectIds,
    findContext,
    flattenTree,
    isDefaultAnchor,
    normalizeAnchor,
    resizeChildren,
  } from "../../lib/skin/tree";
  import type {
    AnchorEdge,
    AnimatorElement,
    ButtonElement,
    ChromePalette,
    ContainerElement,
    ImageElement,
    Rect,
    Skin,
    SkinBundle,
    SkinElement,
    SliderElement,
    SliderStyle,
    SpectrumElement,
    TextElement,
    TextStyle,
    VuMeterElement,
  } from "../../lib/skin/types";
  import { shapeVisualStyle } from "../../lib/skin/shape";
  import SkinRenderer from "./SkinRenderer.svelte";

  let {
    standalone = false,
    onsaved,
  }: { standalone?: boolean; onsaved?: () => void } = $props();

  // ---------------- Editor state ----------------
  let draft = $state<Skin | null>(null);
  let assets = $state<Record<string, string>>({});
  let selectedId = $state<string | null>(null);
  let sourceNote = $state("");
  let error = $state<string | null>(null);
  let saving = $state(false);
  let loading = $state(false);
  let zoom = $state(1);
  let newType = $state<SkinElement["type"]>("Text");
  let canvasEl: HTMLDivElement | undefined = $state();
  let canvasScrollEl: HTMLDivElement | undefined = $state();
  let fitRaf = 0;

  /** Fit the whole authored skin inside the editor canvas (so nothing looks cut off). */
  function fitZoomToStage() {
    const el = canvasScrollEl;
    if (!el || !draft) return;
    const availW = el.clientWidth - 52;
    const availH = el.clientHeight - 52;
    if (availW <= 0 || availH <= 0) return;
    const scale = Math.min(1, availW / draft.size.width, availH / draft.size.height);
    zoom = Math.max(0.25, Math.min(1.5, Math.round(scale * 20) / 20));
  }

  function scheduleFitZoom() {
    cancelAnimationFrame(fitRaf);
    fitRaf = requestAnimationFrame(() => {
      fitRaf = requestAnimationFrame(() => fitZoomToStage());
    });
  }

  // ---------------- Undo / redo history ----------------
  type EditorSnapshot = { skin: string; assets: string; selectedId: string | null };
  let undoStack: EditorSnapshot[] = [];
  let redoStack: EditorSnapshot[] = [];
  let historyVersion = $state(0);
  let dragRecorded = false;
  const canUndo = $derived.by(() => {
    historyVersion;
    return undoStack.length > 0;
  });
  const canRedo = $derived.by(() => {
    historyVersion;
    return redoStack.length > 0;
  });

  type DragState = {
    mode: "move" | "resize";
    id: string;
    startX: number;
    startY: number;
    origin: Rect;
    /** Container children captured at drag start so resize re-flows from a clean base. */
    childrenSnapshot?: string;
  };
  let dragState: DragState | null = null;
  /** Container under the pointer during a move drag (re-parent target, highlighted). */
  let dropTargetId = $state<string | null>(null);

  const selectedCtx = $derived.by(() => {
    if (!draft || !selectedId) return null;
    return findContext(draft.elements, selectedId);
  });
  const selected = $derived.by<SkinElement | null>(() => selectedCtx?.element ?? null);
  /** Every element in draw order (parents before children). */
  const flatElements = $derived.by(() => (draft ? flattenTree(draft.elements) : []));
  /** Layer panel rows: top-most (last drawn) first, with depth indentation. */
  const layerRows = $derived([...flatElements].reverse());
  const editBoxes = $derived.by(() => {
    if (!draft) return [];
    const rects = absoluteRects(draft);
    return flattenTree(draft.elements).map((row) => ({
      ...row,
      abs: rects.get(row.element.id) ?? row.element.rect,
    }));
  });
  const selectedAbs = $derived.by<Rect | null>(() => {
    if (!draft || !selected) return null;
    return absoluteRects(draft).get(selected.id) ?? selected.rect;
  });
  const colorTokens = $derived(draft ? Object.keys(draft.theme.colors) : []);
  const fontTokens = $derived(draft ? Object.keys(draft.theme.fonts) : []);
  const resourceKeys = $derived(draft ? Object.keys(draft.resources) : []);
  /** App chrome mode + effective palette shown in the palette section. */
  const chromeMode = $derived(draft ? chromeModeOf(draft) : "auto");
  const editorPalette = $derived.by<ChromePalette | null>(() =>
    draft ? effectiveEditorPalette(draft) : null,
  );
  const derivedPalette = $derived.by<ChromePalette | null>(() =>
    draft ? deriveChromePalette(draft.theme.colors) : null,
  );

  function makePreviewBundle(): SkinBundle | null {
    if (!draft) return null;
    return { id: draft.id, skin: draft, assets };
  }
  const previewBundle = $derived(makePreviewBundle());

  function captureSnapshot(): EditorSnapshot | null {
    if (!draft) return null;
    return { skin: JSON.stringify(draft), assets: JSON.stringify(assets), selectedId };
  }

  function recordHistory() {
    const snapshot = captureSnapshot();
    if (!snapshot) return;
    undoStack.push(snapshot);
    if (undoStack.length > 50) undoStack.shift();
    redoStack = [];
    historyVersion++;
  }

  function resetHistory() {
    undoStack = [];
    redoStack = [];
    historyVersion++;
  }

  function applySnapshot(snapshot: EditorSnapshot) {
    draft = JSON.parse(snapshot.skin) as Skin;
    assets = JSON.parse(snapshot.assets) as Record<string, string>;
    const stillExists =
      !!draft &&
      !!snapshot.selectedId &&
      findContext(draft.elements, snapshot.selectedId) !== null;
    selectedId = stillExists ? snapshot.selectedId : (draft?.elements[0]?.id ?? null);
    error = null;
  }

  function undo() {
    if (!draft || undoStack.length === 0) return;
    const current = captureSnapshot();
    if (current) redoStack.push(current);
    const previous = undoStack.pop();
    if (previous) applySnapshot(previous);
    historyVersion++;
  }

  function redo() {
    if (!draft || redoStack.length === 0) return;
    const current = captureSnapshot();
    if (current) undoStack.push(current);
    const next = redoStack.pop();
    if (next) applySnapshot(next);
    historyVersion++;
  }

  function onEditorKeydown(event: KeyboardEvent) {
    if (!draft) return;
    const target = event.target;
    const textEditing =
      (target instanceof HTMLInputElement &&
        ["text", "search", "url", "email", "password", "tel"].includes(target.type)) ||
      target instanceof HTMLTextAreaElement ||
      (target instanceof HTMLElement && target.isContentEditable);
    if (textEditing) return;
    if (!(event.ctrlKey || event.metaKey)) return;
    const key = event.key.toLowerCase();
    if (key === "z") {
      event.preventDefault();
      if (event.shiftKey) redo();
      else undo();
    } else if (key === "y") {
      event.preventDefault();
      redo();
    }
  }

  // ---------------- Loading / templates ----------------
  function makeCopyId(base: string): string {
    const existing = new Set(player.state.skins.map((item) => item.id));
    let id = `${base}-copy`;
    let counter = 2;
    while (existing.has(id) || id === "default") {
      id = `${base}-copy-${counter++}`;
    }
    return id.slice(0, 64).replace(/-+$/, "");
  }

  function loadBundleIntoDraft(bundle: SkinBundle, asCopy: boolean) {
    const parsed: Skin = JSON.parse(JSON.stringify(bundle.skin));
    if (asCopy) {
      const builtin = player.state.skins.some((item) => item.id === parsed.id && item.builtIn);
      if (builtin || parsed.id === "modern") {
        parsed.id = makeCopyId(parsed.id);
        parsed.name = `${parsed.name} Copy`;
      }
    }
    draft = parsed;
    assets = { ...bundle.assets };
    selectedId = parsed.elements[0]?.id ?? null;
    error = null;
    resetHistory();
    scheduleFitZoom();
    sourceNote = asCopy
      ? "템플릿을 복사했습니다. id/이름을 바꾸고 요소를 편집한 뒤 저장하세요."
      : `'${bundle.skin.name}' 불러옴 — 편집 후 저장하면 같은 스킨이 업데이트됩니다.`;
  }

  function nextCopyName(base: string): string {
    const existingNames = new Set(
      player.state.skins.map((item) => (item.name || "").trim().toLowerCase()),
    );
    let candidate = `${base} Copy`;
    let n = 2;
    while (existingNames.has(candidate.toLowerCase())) {
      candidate = `${base} Copy ${n++}`;
    }
    return candidate;
  }

  async function openSkinById(id: string, asCopy: boolean) {
    loading = true;
    error = null;
    try {
      const bundle = await api.getSkinBundleFor(id);
      if (!bundle) {
        error = `스킨을 찾을 수 없습니다: ${id}`;
        return;
      }
      loadBundleIntoDraft(bundle, asCopy);
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  /**
   * The built-in Modern UI is rendered by Svelte, not a skin bundle. Editing it
   * starts from the hidden built-in Modern template (`modern`) renamed to an
   * editable "Modern Copy" draft, mirroring other built-in skin copies.
   */
  async function openModernTemplate() {
    loading = true;
    error = null;
    try {
      const bundle = await api.getSkinBundleFor("modern");
      if (!bundle) {
        error = "Modern 템플릿 스킨을 찾을 수 없습니다.";
        return;
      }
      const parsed: Skin = JSON.parse(JSON.stringify(bundle.skin));
      parsed.id = makeCopyId("modern");
      parsed.name = nextCopyName("Modern");
      parsed.description =
        "Modern 기본 플레이어(Now Playing + Transport)를 편집 가능한 선언형 스킨으로 복사한 템플릿";
      draft = parsed;
      assets = { ...bundle.assets };
      selectedId = parsed.elements[0]?.id ?? null;
      error = null;
      resetHistory();
      scheduleFitZoom();
      sourceNote =
        "Modern 기본 스킨을 편집용 복사본(Modern Copy)으로 불러왔습니다. 편집 후 저장하면 사용자 스킨으로 저장됩니다.";
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }

  function onOpenSelect(event: Event) {
    const select = event.currentTarget as HTMLSelectElement;
    const id = select.value;
    select.value = "";
    if (!id) return;
    if (id === "default") {
      void openModernTemplate();
      return;
    }
    const builtin = player.state.skins.some((item) => item.id === id && item.builtIn);
    void openSkinById(id, builtin);
  }

  onMount(() => {
    if (draft) return;
    const startId = player.state.activeSkin;
    if (startId === "default") {
      void openModernTemplate();
      return;
    }
    // Built-in skins are always opened as an editable copy (reserved ids
    // cannot be overwritten by save_skin).
    const builtin = player.state.skins.some((item) => item.id === startId && item.builtIn);
    void openSkinById(startId, builtin);
  });

  async function closeEditor() {
    if (standalone) {
      try {
        await getCurrentWindow().close();
      } catch {
        // Window API unavailable.
      }
      return;
    }
    player.closeSkinEditor();
  }

  function previewMode(): ChromeMode {
    if (chromeMode === "default") return "default";
    if (chromeMode === "odyssey") return "odyssey";
    return "custom";
  }

  // Standalone Skin Maker: stream the draft palette to the main window so the
  // surrounding UI previews every color pick live (cleared on close/cancel).
  $effect(() => {
    if (!standalone || !draft || !editorPalette) return;
    const mode = previewMode();
    const payload: ChromePreviewState = {
      mode,
      palette: mode === "default" ? null : { ...editorPalette },
    };
    void emitTo("main", "skin-editor:palette", payload).catch(() => {});
  });

  // ---------------- Skin metadata / theme ----------------
  function setResponsive(value: boolean) {
    if (!draft) return;
    if ((draft.responsive !== false) === value) return;
    recordHistory();
    // Responsive is the default (omitted); only a fixed-size skin writes false.
    if (value) delete draft.responsive;
    else draft.responsive = false;
  }

  function setShapeType(type: string) {
    if (!draft) return;
    recordHistory();
    if (type === "ellipse") draft.shape = { type: "ellipse" };
    else if (type === "roundedRect") draft.shape = { type: "roundedRect", radius: 24 };
    else if (type === "polygon") draft.shape = { type: "polygon", points: [[0.5, 0], [1, 1], [0, 1]] };
    else if (type === "mask") draft.shape = { type: "mask", resource: resourceKeys[0] ?? "" };
    else delete draft.shape;
    error = null;
  }

  function setShapeRadius(value: number) {
    if (!draft || draft.shape?.type !== "roundedRect" || !Number.isFinite(value)) return;
    const radius = Math.min(500, Math.max(0, value));
    if (draft.shape.radius === radius) return;
    recordHistory();
    draft.shape.radius = radius;
  }

  function setShapeResource(value: string) {
    if (!draft || draft.shape?.type !== "mask") return;
    if (draft.shape.resource === value) return;
    recordHistory();
    draft.shape = { type: "mask", resource: value };
  }

  function shapePointsText(points: [number, number][]): string {
    return points.map(([x, y]) => `${Number(x.toFixed(4))},${Number(y.toFixed(4))}`).join("; ");
  }

  function setShapePoints(value: string) {
    if (!draft || draft.shape?.type !== "polygon") return;
    const parts = value
      .split(/[;\n]+/)
      .map((part) => part.trim())
      .filter(Boolean);
    const points = parts.map((part) => part.split(/[\s,]+/).filter(Boolean).map(Number));
    if (
      points.length !== parts.length ||
      points.some(
        (point) =>
          point.length !== 2 || point.some((number) => !Number.isFinite(number) || number < 0 || number > 1),
      )
    ) {
      error = "다각형 점은 0~1 사이의 x,y 쌍을 세미콜론(;)으로 구분해 입력하세요. 예: 0.5,0; 1,1; 0,1";
      return;
    }
    if (points.length < 3) {
      error = "다각형은 3개 이상의 점이 필요합니다.";
      return;
    }
    recordHistory();
    draft.shape = { type: "polygon", points: points as [number, number][] };
    error = null;
  }

  function setChromeMode(mode: string) {
    if (!draft) return;
    recordHistory();
    if (mode === "custom") {
      const palette = effectiveEditorPalette(draft);
      delete draft.chrome;
      draft.chromePalette = { ...palette };
    } else if (mode === "odyssey" || mode === "default") {
      delete draft.chromePalette;
      draft.chrome = mode;
    } else {
      // Auto: no preset and no custom palette -> derived from theme colors.
      delete draft.chromePalette;
      delete draft.chrome;
    }
    error = null;
  }

  function setPaletteColor(key: keyof ChromePalette, value: string) {
    if (!draft || !editorPalette) return;
    if (draft.chromePalette && editorPalette[key] === value) return;
    recordHistory();
    draft.chromePalette = { ...editorPalette, [key]: value };
    delete draft.chrome;
    error = null;
  }

  function resetPaletteToAuto() {
    if (!draft) return;
    recordHistory();
    delete draft.chromePalette;
    delete draft.chrome;
    error = null;
  }

  function setAuthor(value: string) {
    if (!draft) return;
    const trimmed = value.trim();
    if (trimmed === (draft.author ?? "")) return;
    recordHistory();
    if (trimmed) draft.author = trimmed;
    else delete draft.author;
  }

  function setDescription(value: string) {
    if (!draft) return;
    const trimmed = value.trim();
    if (trimmed === (draft.description ?? "")) return;
    recordHistory();
    if (trimmed) draft.description = trimmed;
    else delete draft.description;
  }

  function clampMove(rect: Rect, width: number, height: number): Rect {
    const w = Math.min(Math.max(8, Math.round(rect[2])), width);
    const h = Math.min(Math.max(8, Math.round(rect[3])), height);
    const x = Math.max(0, Math.min(width - w, Math.round(rect[0])));
    const y = Math.max(0, Math.min(height - h, Math.round(rect[1])));
    return [x, y, w, h];
  }

  /** Resize handle clamp: origin stays, size grows/shrinks within the parent bounds. */
  function clampSize(
    origin: Rect,
    width: number,
    height: number,
    parentWidth: number,
    parentHeight: number,
  ): Rect {
    const maxW = Math.max(12, parentWidth - origin[0]);
    const maxH = Math.max(8, parentHeight - origin[1]);
    return [
      Math.round(origin[0]),
      Math.round(origin[1]),
      Math.max(12, Math.min(maxW, Math.round(width))),
      Math.max(8, Math.min(maxH, Math.round(height))),
    ];
  }

  function setSkinSize(width: number, height: number) {
    if (!draft) return;
    const w = Number.isFinite(width) ? Math.min(4000, Math.max(120, Math.round(width))) : draft.size.width;
    const h = Number.isFinite(height) ? Math.min(4000, Math.max(60, Math.round(height))) : draft.size.height;
    if (w === draft.size.width && h === draft.size.height) return;
    const oldW = draft.size.width;
    const oldH = draft.size.height;
    recordHistory();
    // Top-level elements re-flow by their anchors (stretch / pin / center), then clamp.
    resizeChildren(draft.elements, oldW, oldH, w, h);
    draft.size = { width: w, height: h };
    clampTree(draft.elements, w, h);
  }

  function toColorInput(value: string): string {
    const v = value.trim();
    if (/^#[0-9a-f]{6}$/i.test(v)) return v;
    if (/^#[0-9a-f]{3}$/i.test(v)) {
      return `#${v[1]}${v[1]}${v[2]}${v[2]}${v[3]}${v[3]}`;
    }
    if (/^#[0-9a-f]{8}$/i.test(v)) return v.slice(0, 7);
    const match = v.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i);
    if (match) {
      const hex = (n: string) => Math.min(255, Number(n)).toString(16).padStart(2, "0");
      return `#${hex(match[1])}${hex(match[2])}${hex(match[3])}`;
    }
    return "#000000";
  }

  function addColorToken() {
    if (!draft) return;
    let name = "color";
    let n = 1;
    while (draft.theme.colors[name] !== undefined) name = `color-${n++}`;
    recordHistory();
    draft.theme.colors[name] = "#ffffff";
  }
  function setColorValue(token: string, value: string) {
    if (!draft) return;
    if (draft.theme.colors[token] === undefined || draft.theme.colors[token] === value) return;
    recordHistory();
    draft.theme.colors[token] = value;
  }
  function removeColorToken(token: string) {
    if (!draft || draft.theme.colors[token] === undefined) return;
    recordHistory();
    delete draft.theme.colors[token];
  }
  function addFontToken() {
    if (!draft) return;
    let name = "font";
    let n = 1;
    while (draft.theme.fonts[name] !== undefined) name = `font-${n++}`;
    recordHistory();
    draft.theme.fonts[name] = "500 13px 'Segoe UI', sans-serif";
  }
  function setFontValue(token: string, value: string) {
    if (!draft) return;
    if (draft.theme.fonts[token] === undefined || draft.theme.fonts[token] === value) return;
    recordHistory();
    draft.theme.fonts[token] = value;
  }
  function removeFontToken(token: string) {
    if (!draft || draft.theme.fonts[token] === undefined) return;
    recordHistory();
    delete draft.theme.fonts[token];
  }

  // ---------------- Resources ----------------
  function mimeFor(path: string): string {
    const lower = path.toLowerCase();
    if (lower.endsWith(".svg")) return "image/svg+xml";
    if (lower.endsWith(".png")) return "image/png";
    if (lower.endsWith(".webp")) return "image/webp";
    if (lower.endsWith(".gif")) return "image/gif";
    if (lower.endsWith(".bmp")) return "image/bmp";
    return "image/jpeg";
  }

  async function addResourceFromFile() {
    if (!draft) return;
    try {
      const selectedPath = await open({
        title: "스킨 이미지 추가",
        multiple: false,
        filters: [
          { name: "이미지", extensions: ["svg", "png", "jpg", "jpeg", "webp", "gif", "bmp"] },
        ],
      });
      if (typeof selectedPath !== "string" || !selectedPath) return;
      const raw = await api.readCover(selectedPath);
      const bytes = raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw);
      if (bytes.byteLength === 0) {
        error = "빈 이미지 파일입니다.";
        return;
      }
      let binary = "";
      const chunk = 3 * 8192;
      for (let offset = 0; offset < bytes.length; offset += chunk) {
        binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
      }
      const dataUrl = `data:${mimeFor(selectedPath)};base64,${btoa(binary)}`;
      const fileName = selectedPath.split(/[\\/]/).pop() ?? "image";
      const ext = (fileName.split(".").pop() ?? "png").toLowerCase();
      const stem =
        fileName
          .replace(/\.[^.]+$/, "")
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/^-+|-+$/g, "") || "image";
      let key = stem;
      let n = 2;
      while (draft.resources[key] !== undefined) key = `${stem}-${n++}`;
      let src = `assets/${stem}.${ext}`;
      let s = 2;
      while (Object.values(draft.resources).some((resource) => resource.src === src)) {
        src = `assets/${stem}-${s++}.${ext}`;
      }
      recordHistory();
      draft.resources[key] = { src };
      assets[src] = dataUrl;
      error = null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    }
  }

  function removeResource(key: string) {
    if (!draft) return;
    const resource = draft.resources[key];
    if (!resource) return;
    recordHistory();
    delete draft.resources[key];
    if (!Object.values(draft.resources).some((item) => item.src === resource.src)) {
      delete assets[resource.src];
    }
  }

  // ---------------- Elements ----------------
  function uniqueIdFrom(existing: Set<string>, base: string): string {
    const candidate =
      base
        .toLowerCase()
        .replace(/[^a-z0-9-]/g, "-")
        .replace(/-+/g, "-")
        .replace(/^-+|-+$/g, "") || "element";
    if (!existing.has(candidate)) {
      existing.add(candidate);
      return candidate;
    }
    let n = 2;
    while (existing.has(`${candidate}-${n}`)) n++;
    const id = `${candidate}-${n}`;
    existing.add(id);
    return id;
  }

  function uniqueId(base: string): string {
    return uniqueIdFrom(collectIds(draft?.elements ?? []), base);
  }

  function addElement() {
    if (!draft) return;
    const type = newType;
    const firstColor = Object.keys(draft.theme.colors)[0];
    const firstFont = Object.keys(draft.theme.fonts)[0];
    const firstRes = Object.keys(draft.resources)[0];
    if ((type === "Image" || type === "Button" || type === "Animator") && !firstRes) {
      error = "이미지 리소스를 먼저 추가하세요 (오른쪽 Resources 섹션의 '+ 이미지 파일 추가').";
      return;
    }
    const existing = collectIds(draft.elements);
    const id = uniqueIdFrom(existing, `${type.toLowerCase()}-${existing.size + 1}`);
    // A selected Container receives the new element; a selected child adds to
    // the same container; otherwise the element is added at the skin root.
    const selectedItem = selectedCtx?.element;
    const targetContainer: ContainerElement | null =
      selectedItem?.type === "Container" ? selectedItem : (selectedCtx?.parent ?? null);
    const targetList = targetContainer ? targetContainer.children : draft.elements;
    const parentW = targetContainer ? targetContainer.rect[2] : draft.size.width;
    const parentH = targetContainer ? targetContainer.rect[3] : draft.size.height;
    const baseX = Math.round(parentW * 0.15);
    const baseY = Math.round(parentH * 0.15);
    const place = (w: number, h: number): Rect => clampMove([baseX, baseY, w, h], parentW, parentH);
    let element: SkinElement;
    switch (type) {
      case "Image":
        element = {
          type: "Image",
          id,
          rect: place(80, 48),
          resource: firstRes,
        };
        break;
      case "Text":
        element = {
          type: "Text",
          id,
          rect: place(180, 24),
          bind: "track.title",
          fallback: "텍스트",
          style: { font: firstFont, color: firstColor },
        };
        break;
      case "Button":
        element = {
          type: "Button",
          id,
          rect: place(40, 40),
          resource: firstRes!,
          action: "player.togglePlay",
          tooltip: "버튼",
        };
        break;
      case "Slider":
      case "SeekBar":
        element = {
          type: "Slider",
          id,
          rect: place(140, 12),
          bind: "player.volume",
          action: "player.setVolume",
          style: {
            trackColor: firstColor,
            fillColor: firstColor,
            thumbColor: firstColor,
            thumbSize: 10,
            trackHeight: 4,
          },
        };
        break;
      case "Knob":
        element = {
          type: "Knob",
          id,
          rect: place(48, 48),
          bind: "player.volume",
          action: "player.setVolume",
          style: {
            trackColor: firstColor,
            fillColor: firstColor,
            thumbColor: firstColor,
            trackHeight: 6,
          },
        };
        break;
      case "CoverArt":
        element = {
          type: "CoverArt",
          id,
          rect: place(96, 96),
          radius: 8,
        };
        break;
      case "Spectrum":
        element = {
          type: "Spectrum",
          id,
          rect: place(140, 56),
          bars: 20,
          style: { lowColor: firstColor, highColor: firstColor, gap: 2 },
        };
        break;
      case "VuMeter":
        element = {
          type: "VuMeter",
          id,
          rect: place(140, 42),
          segments: 12,
          channels: "stereo",
          orientation: "horizontal",
          style: { lowColor: firstColor, highColor: firstColor, gap: 2 },
        };
        break;
      case "Animator":
        element = {
          type: "Animator",
          id,
          rect: place(56, 20),
          resource: firstRes!,
          frames: 6,
          fps: 10,
          loop: true,
          playWhen: "player.playing",
        };
        break;
      case "Container":
        element = {
          type: "Container",
          id,
          rect: place(Math.min(220, parentW), Math.min(120, parentH)),
          children: [],
        };
        break;
    }
    recordHistory();
    targetList.push(element);
    selectedId = element.id;
    error = null;
  }

  function removeElement(id: string) {
    if (!draft) return;
    const ctx = findContext(draft.elements, id);
    if (!ctx) return;
    recordHistory();
    ctx.siblings.splice(ctx.index, 1);
    if (selectedId === id) {
      const next = ctx.siblings[Math.min(ctx.index, ctx.siblings.length - 1)];
      selectedId = next?.id ?? ctx.parent?.id ?? null;
    }
  }

  /** Gives a duplicated subtree fresh unique ids (parent before children). */
  function regenerateIds(element: SkinElement, existing: Set<string>) {
    element.id = uniqueIdFrom(existing, `${element.id}-copy`);
    if (element.type === "Container") {
      for (const child of element.children) regenerateIds(child, existing);
    }
  }

  function duplicateElement(id: string) {
    if (!draft) return;
    const ctx = findContext(draft.elements, id);
    if (!ctx) return;
    recordHistory();
    const clone: SkinElement = JSON.parse(JSON.stringify(ctx.element));
    regenerateIds(clone, collectIds(draft.elements));
    const parentW = ctx.parent ? ctx.parent.rect[2] : draft.size.width;
    const parentH = ctx.parent ? ctx.parent.rect[3] : draft.size.height;
    clone.rect = clampMove(
      [clone.rect[0] + 8, clone.rect[1] + 8, clone.rect[2], clone.rect[3]],
      parentW,
      parentH,
    );
    ctx.siblings.splice(ctx.index + 1, 0, clone);
    selectedId = clone.id;
  }

  function moveElement(id: string, delta: number) {
    if (!draft) return;
    const ctx = findContext(draft.elements, id);
    if (!ctx) return;
    const target = ctx.index + delta;
    if (target < 0 || target >= ctx.siblings.length) return;
    recordHistory();
    const [element] = ctx.siblings.splice(ctx.index, 1);
    ctx.siblings.splice(target, 0, element);
  }

  /** Containers the selected element may be moved into (root is implicit; self/descendants excluded). */
  function containerTargets(): { id: string; label: string }[] {
    if (!draft || !selected) return [];
    const excluded = new Set<string>();
    const exclude = (element: SkinElement) => {
      excluded.add(element.id);
      if (element.type === "Container") element.children.forEach(exclude);
    };
    exclude(selected);
    return flattenTree(draft.elements)
      .filter((row) => row.element.type === "Container" && !excluded.has(row.element.id))
      .map((row) => ({
        id: row.element.id,
        label: `${"· ".repeat(row.depth)}${row.element.id}`,
      }));
  }

  /** Moves the selected element to the skin root (targetId "") or into another container. */
  function moveSelectedTo(targetId: string, record = true) {
    if (!draft || !selectedId) return;
    const ctx = findContext(draft.elements, selectedId);
    if (!ctx) return;
    const currentParent = ctx.parent?.id ?? "";
    if (currentParent === targetId) return;
    const targetCtx = targetId ? findContext(draft.elements, targetId) : null;
    const targetContainer =
      targetId && targetCtx && targetCtx.element.type === "Container" ? targetCtx.element : null;
    if (targetId && !targetContainer) return;

    // Keep the element's absolute position where it fits; clamp into the new parent.
    const rects = absoluteRects(draft);
    const abs = rects.get(selectedId) ?? ctx.element.rect;
    const targetRect = targetContainer ? rects.get(targetContainer.id) : null;
    const parentW = targetContainer ? targetContainer.rect[2] : draft.size.width;
    const parentH = targetContainer ? targetContainer.rect[3] : draft.size.height;
    const originX = targetRect ? targetRect[0] : 0;
    const originY = targetRect ? targetRect[1] : 0;

    if (record) recordHistory();
    ctx.siblings.splice(ctx.index, 1);
    ctx.element.rect = clampMove(
      [abs[0] - originX, abs[1] - originY, abs[2], abs[3]],
      parentW,
      parentH,
    );
    if (targetContainer) {
      targetContainer.children.push(ctx.element);
      if (ctx.element.type === "Container") {
        clampTree(ctx.element.children, ctx.element.rect[2], ctx.element.rect[3]);
      }
    } else {
      draft.elements.push(ctx.element);
    }
    selectedId = ctx.element.id;
    error = null;
  }

  function onElementIdChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const current = selected;
    if (!current || !draft) return;
    const id = input.value.trim();
    if (id !== current.id) {
      const validShape = /^[a-z0-9][a-z0-9-]{0,63}$/.test(id) && !id.endsWith("-") && !id.includes("--");
      if (!validShape) {
        error = "요소 id는 소문자/숫자/하이픈만 사용하며 하이픈으로 끝나거나 연속될 수 없습니다.";
      } else if (findContext(draft.elements, id)) {
        error = `이미 사용 중인 id입니다: ${id}`;
      } else {
        const ctx = findContext(draft.elements, current.id);
        if (ctx) {
          recordHistory();
          ctx.element.id = id;
          selectedId = id;
          error = null;
        }
      }
    }
    input.value = selectedId ?? "";
  }

  function updateRect(index: number, value: number) {
    const element = selected;
    const ctx = selectedCtx;
    if (!element || !draft || !ctx || !Number.isFinite(value)) return;
    const parentW = ctx.parent ? ctx.parent.rect[2] : draft.size.width;
    const parentH = ctx.parent ? ctx.parent.rect[3] : draft.size.height;
    const rect = [...element.rect] as Rect;
    rect[index] = value;
    const next = clampMove(rect, parentW, parentH);
    if (next.every((coordinate, position) => coordinate === element.rect[position])) return;
    recordHistory();
    const old = element.rect;
    element.rect = next;
    if (element.type === "Container" && (next[2] !== old[2] || next[3] !== old[3])) {
      // Container size changed from the inspector: re-flow children by anchors.
      resizeChildren(element.children, old[2], old[3], next[2], next[3]);
      clampTree(element.children, next[2], next[3]);
    }
  }

  function setOptionalField(target: object, key: string, value: string) {
    const record = target as Record<string, unknown>;
    const current = typeof record[key] === "string" ? (record[key] as string) : undefined;
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setOptionalNumber(
    target: object,
    key: string,
    value: number,
    min: number,
    max: number,
  ) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.min(max, Math.max(min, value));
    const record = target as Record<string, unknown>;
    if (record[key] === clamped) return;
    recordHistory();
    record[key] = clamped;
  }

  function setImageInset(element: ImageElement, index: number, value: number) {
    const current = element.inset
      ? ([...element.inset] as [number, number, number, number])
      : ([0, 0, 0, 0] as [number, number, number, number]);
    current[index] = Number.isFinite(value) ? Math.max(0, Math.round(value)) : 0;
    const allZero = current.every((side) => side === 0);
    if (allZero && !element.inset) return;
    recordHistory();
    if (allZero) delete element.inset;
    else element.inset = current;
  }

  function setTextStyle(
    element: TextElement,
    key: "font" | "color" | "align" | "letterSpacing",
    value: string,
  ) {
    const current = element.style
      ? (element.style as Record<string, unknown>)[key]
      : undefined;
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    const style = (element.style ??= {});
    const record = style as Record<string, unknown>;
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setTextUppercase(element: TextElement, value: boolean) {
    if ((element.style?.uppercase ?? false) === value) return;
    recordHistory();
    const style = (element.style ??= {});
    if (value) style.uppercase = true;
    else delete style.uppercase;
  }

  function setTextOpacity(element: TextElement, value: number) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.min(1, Math.max(0, value));
    if (element.style?.opacity === clamped) return;
    recordHistory();
    const style = (element.style ??= {});
    style.opacity = clamped;
  }

  function setAlternateWhen(element: ButtonElement, when: string) {
    if ((element.alternate?.when ?? "") === when) return;
    recordHistory();
    if (!when) {
      delete element.alternate;
      return;
    }
    element.alternate = { when, resource: element.alternate?.resource ?? element.resource };
  }

  function setAlternateResource(element: ButtonElement, resource: string) {
    if (!resource || !element.alternate?.when) return;
    if (element.alternate.resource === resource) return;
    recordHistory();
    element.alternate = { when: element.alternate.when, resource };
  }

  function setSliderAction(element: SliderElement, action: string) {
    if (element.action === action) return;
    recordHistory();
    element.action = action;
    if (action === "player.seek") {
      element.bind = "player.positionMs";
      element.maxBind = "player.durationMs";
    } else {
      element.bind = "player.volume";
      delete element.maxBind;
    }
  }

  function setSliderStyle(
    element: SliderElement,
    key: "trackColor" | "fillColor" | "thumbColor",
    value: string,
  ) {
    const current = element.style
      ? (element.style as Record<string, unknown>)[key]
      : undefined;
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    const style = (element.style ??= {});
    const record = style as Record<string, unknown>;
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setSliderNumber(element: SliderElement, key: "thumbSize" | "trackHeight", value: number) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.max(1, Math.min(200, value));
    if (element.style?.[key] === clamped) return;
    recordHistory();
    const style = (element.style ??= {});
    style[key] = clamped;
  }

  function setSliderResource(
    element: SliderElement,
    key: "trackResource" | "fillResource" | "thumbResource" | "capResource",
    value: string,
  ) {
    const current = element.style?.[key];
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    const style = (element.style ??= {});
    const record = style as Record<string, unknown>;
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setMeterColor(
    element: VuMeterElement,
    key: "lowColor" | "midColor" | "highColor" | "offColor" | "peakColor",
    value: string,
  ) {
    const current = element.style
      ? (element.style as Record<string, unknown>)[key]
      : undefined;
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    const style = (element.style ??= {});
    const record = style as Record<string, unknown>;
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setMeterGap(element: VuMeterElement, value: number) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.min(24, Math.max(0, value));
    if (element.style?.gap === clamped) return;
    recordHistory();
    const style = (element.style ??= {});
    style.gap = clamped;
  }

  function setMeterPeakHold(element: VuMeterElement, value: boolean) {
    if ((element.style?.peakHold ?? true) === value) return;
    recordHistory();
    const style = (element.style ??= {});
    if (value) delete style.peakHold;
    else style.peakHold = false;
  }

  function setSpectrumColor(
    element: SpectrumElement,
    key: "lowColor" | "highColor",
    value: string,
  ) {
    const current = element.style
      ? (element.style as Record<string, unknown>)[key]
      : undefined;
    const next = value.length > 0 ? value : undefined;
    if (current === next) return;
    recordHistory();
    const style = (element.style ??= {});
    const record = style as Record<string, unknown>;
    if (next !== undefined) record[key] = next;
    else delete record[key];
  }

  function setSpectrumGap(element: SpectrumElement, value: number) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.min(40, Math.max(0, value));
    if (element.style?.gap === clamped) return;
    recordHistory();
    const style = (element.style ??= {});
    style.gap = clamped;
  }

  function setAnimatorFrames(element: AnimatorElement, value: number) {
    if (!Number.isFinite(value)) return;
    const clamped = Math.min(64, Math.max(2, Math.round(value)));
    if (element.frames === clamped) return;
    recordHistory();
    element.frames = clamped;
  }

  function setAnimatorLoop(element: AnimatorElement, value: boolean) {
    if ((element.loop ?? true) === value) return;
    recordHistory();
    element.loop = value;
  }

  function toggleAnchor(element: SkinElement, edge: AnchorEdge) {
    const current = normalizeAnchor(anchorEdges(element));
    const next = normalizeAnchor(
      current.includes(edge) ? current.filter((item) => item !== edge) : [...current, edge],
    );
    if (next.length === current.length) return;
    recordHistory();
    if (isDefaultAnchor(next)) delete element.anchor;
    else element.anchor = next;
  }

  function setContainerClip(element: ContainerElement, value: boolean) {
    if ((element.clip ?? true) === value) return;
    recordHistory();
    if (value) delete element.clip;
    else element.clip = false;
  }

  // ---------------- Canvas move / resize ----------------
  function startInteraction(event: PointerEvent, id: string, mode: "move" | "resize") {
    if (!draft || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    selectedId = id;
    const ctx = findContext(draft.elements, id);
    if (!ctx) return;
    dragRecorded = false;
    dragState = {
      mode,
      id,
      startX: event.clientX,
      startY: event.clientY,
      origin: [...ctx.element.rect] as Rect,
      childrenSnapshot:
        mode === "resize" && ctx.element.type === "Container"
          ? JSON.stringify(ctx.element.children)
          : undefined,
    };
    window.addEventListener("pointermove", onDragMove);
    window.addEventListener("pointerup", endInteraction);
    window.addEventListener("pointercancel", cancelInteraction);
  }

  /** Pointer position in skin-space coordinates (the stage is CSS-zoomed). */
  function pointerSkinPoint(event: PointerEvent): { x: number; y: number } | null {
    if (!canvasEl) return null;
    const box = canvasEl.getBoundingClientRect();
    return { x: (event.clientX - box.left) / zoom, y: (event.clientY - box.top) / zoom };
  }

  /**
   * Deepest container under the pointer that the dragged element could move
   * into. The element's own subtree is excluded; when the deepest hit is the
   * element's current parent (which also covers empty root space), null is
   * returned so an ordinary drag inside a container never re-parents.
   */
  function findDropTarget(id: string, x: number, y: number): string | null {
    if (!draft) return null;
    const ctx = findContext(draft.elements, id);
    if (!ctx) return null;
    const currentParent = ctx.parent?.id ?? "";
    const excluded = new Set<string>();
    const exclude = (element: SkinElement) => {
      excluded.add(element.id);
      if (element.type === "Container") element.children.forEach(exclude);
    };
    exclude(ctx.element);
    const rects = absoluteRects(draft);
    let best: { id: string; depth: number; area: number } | null = null;
    for (const row of flattenTree(draft.elements)) {
      if (row.element.type !== "Container" || excluded.has(row.element.id)) continue;
      const rect = rects.get(row.element.id);
      if (!rect) continue;
      if (x < rect[0] || x > rect[0] + rect[2] || y < rect[1] || y > rect[1] + rect[3]) continue;
      const area = rect[2] * rect[3];
      if (!best || row.depth > best.depth || (row.depth === best.depth && area < best.area)) {
        best = { id: row.element.id, depth: row.depth, area };
      }
    }
    if (!best || best.id === currentParent) return null;
    return best.id;
  }

  function onDragMove(event: PointerEvent) {
    if (!dragState || !draft) return;
    const state = dragState;
    const ctx = findContext(draft.elements, state.id);
    if (!ctx) return;
    const element = ctx.element;
    const parentW = ctx.parent ? ctx.parent.rect[2] : draft.size.width;
    const parentH = ctx.parent ? ctx.parent.rect[3] : draft.size.height;
    if (!dragRecorded) {
      recordHistory();
      dragRecorded = true;
    }
    const dx = (event.clientX - state.startX) / zoom;
    const dy = (event.clientY - state.startY) / zoom;
    const [x, y, w, h] = state.origin;
    if (state.mode === "move") {
      element.rect = clampMove([x + dx, y + dy, w, h], parentW, parentH);
      const point = pointerSkinPoint(event);
      dropTargetId = point ? findDropTarget(state.id, point.x, point.y) : null;
    } else {
      dropTargetId = null;
      const next = clampSize(state.origin, w + dx, h + dy, parentW, parentH);
      if (element.type === "Container" && state.childrenSnapshot !== undefined) {
        // Restore children from the drag-start snapshot, then re-flow anchors
        // from the original size to the new size (no cumulative drift).
        element.children = JSON.parse(state.childrenSnapshot) as SkinElement[];
        resizeChildren(element.children, state.origin[2], state.origin[3], next[2], next[3]);
        clampTree(element.children, next[2], next[3]);
      }
      element.rect = next;
    }
  }

  function detachDragListeners() {
    window.removeEventListener("pointermove", onDragMove);
    window.removeEventListener("pointerup", endInteraction);
    window.removeEventListener("pointercancel", cancelInteraction);
  }

  function endInteraction() {
    detachDragListeners();
    const state = dragState;
    const targetId = dropTargetId;
    dragState = null;
    dropTargetId = null;
    if (state && state.mode === "move" && targetId) {
      // Dropping on another container completes the same drag gesture: reuse
      // the drag's undo snapshot (when the pointer actually moved) so a single
      // Undo restores the element to its original parent and position.
      moveSelectedTo(targetId, !dragRecorded);
    }
  }

  function cancelInteraction() {
    detachDragListeners();
    dragState = null;
    dropTargetId = null;
  }

  // ---------------- Container templates ----------------
  const CONTAINER_TEMPLATES: { id: string; label: string; hint: string }[] = [
    { id: "track-card", label: "트랙 정보 카드", hint: "커버 자리·제목·아티스트 카드 (260×76)" },
    { id: "mini-player", label: "미니 플레이어 바", hint: "커버·제목·아티스트·볼륨 슬라이더 (300×64)" },
    { id: "seek-bar", label: "진행 바 + 시간", hint: "시크 슬라이더와 현재/전체 시간 (300×40)" },
    { id: "cover-frame", label: "커버 프레임", hint: "둥근 모서리 컨테이너 + 커버 아트 (140×140)" },
  ];
  let templateId = $state("track-card");
  const customTemplates = $derived(player.state.customTemplates);
  let templateName = $state("");
  let templateSaveOpen = $state(false);
  let templateSaving = $state(false);
  let templateDeleteBusy = $state(false);
  const selectedContainer = $derived(selected?.type === "Container" ? selected : null);
  const selectedCustomTemplate = $derived.by(() => {
    if (!templateId.startsWith("custom:")) return null;
    const name = templateId.slice("custom:".length);
    return customTemplates.find((item) => item.name === name) ?? null;
  });

  /**
   * Builds a ready-to-use Container subtree from the current skin's theme
   * tokens (only token names that exist are referenced). Fresh ids are drawn
   * from `draft` so inserted templates never collide with existing elements.
   */
  function buildTemplate(template: string): { element: ContainerElement; width: number; height: number } | null {
    if (!draft) return null;
    const existing = collectIds(draft.elements);
    const id = uniqueIdFrom(existing, template);
    const childId = (suffix: string) => uniqueIdFrom(existing, `${id}-${suffix}`);
    const colorKeys = Object.keys(draft.theme.colors);
    const fontKeys = Object.keys(draft.theme.fonts);
    const color = (...preferred: string[]): string | undefined =>
      preferred.find((name) => colorKeys.includes(name)) ?? colorKeys[0];
    const font = (...preferred: string[]): string | undefined =>
      preferred.find((name) => fontKeys.includes(name)) ?? fontKeys[0];
    const panel = color("panel", "surface", "bg");
    const raised = color("raised", "surface", "panel", "bg");
    const textToken = color("text", "fg", "foreground");
    const mutedToken = color("muted", "dim", "subtext", "text");
    const accentToken = color("accent", "highlight", "primary", "text");
    const bodyFont = font("body", "regular", "base");
    const headingFont = font("title", "heading", "body") ?? bodyFont;
    const monoFont = font("mono", "body") ?? bodyFont;

    const bg = (w: number, h: number, radius: number, token: string | undefined): ImageElement => {
      const element: ImageElement = {
        type: "Image",
        id: childId("bg"),
        rect: [0, 0, w, h],
        radius,
        anchor: ["left", "top", "right", "bottom"],
      };
      if (token) element.color = token;
      return element;
    };
    const label = (
      suffix: string,
      rect: Rect,
      bind: string | undefined,
      fallback: string,
      fontToken: string | undefined,
      colorToken: string | undefined,
      extra: { anchor?: AnchorEdge[]; align?: "left" | "center" | "right" } = {},
    ): TextElement => {
      const style: TextStyle = {};
      if (fontToken) style.font = fontToken;
      if (colorToken) style.color = colorToken;
      if (extra.align) style.align = extra.align;
      const element: TextElement = { type: "Text", id: childId(suffix), rect, fallback };
      if (bind) element.bind = bind;
      if (Object.keys(style).length > 0) element.style = style;
      if (extra.anchor) element.anchor = extra.anchor;
      return element;
    };
    const slider = (
      suffix: string,
      rect: Rect,
      bind: string,
      maxBind: string | undefined,
      action: string,
      extra: { anchor?: AnchorEdge[] } = {},
    ): SliderElement => {
      const style: SliderStyle = { thumbSize: 10, trackHeight: 4 };
      const track = raised ?? panel;
      if (track) style.trackColor = track;
      if (accentToken) style.fillColor = accentToken;
      if (textToken) style.thumbColor = textToken;
      const element: SliderElement = { type: "Slider", id: childId(suffix), rect, bind, action, style };
      if (maxBind) element.maxBind = maxBind;
      if (extra.anchor) element.anchor = extra.anchor;
      return element;
    };

    switch (template) {
      case "track-card":
        return {
          width: 260,
          height: 76,
          element: {
            type: "Container",
            id,
            rect: [0, 0, 260, 76],
            radius: 10,
            children: [
              bg(260, 76, 10, panel),
              { type: "CoverArt", id: childId("cover"), rect: [10, 10, 56, 56], radius: 8 },
              label("title", [78, 14, 172, 24], "track.title", "트랙 제목", headingFont, textToken, {
                anchor: ["left", "top", "right"],
              }),
              label("artist", [78, 42, 172, 18], "track.artist", "아티스트", bodyFont, mutedToken, {
                anchor: ["left", "top", "right"],
              }),
            ],
          },
        };
      case "mini-player":
        return {
          width: 300,
          height: 64,
          element: {
            type: "Container",
            id,
            rect: [0, 0, 300, 64],
            radius: 12,
            children: [
              bg(300, 64, 12, panel),
              { type: "CoverArt", id: childId("cover"), rect: [8, 8, 48, 48], radius: 6 },
              label("title", [66, 10, 144, 20], "track.title", "트랙 제목", headingFont, textToken, {
                anchor: ["left", "top", "right"],
              }),
              label("artist", [66, 33, 144, 16], "track.artist", "아티스트", bodyFont, mutedToken, {
                anchor: ["left", "top", "right"],
              }),
              slider("volume", [220, 26, 68, 14], "player.volume", undefined, "player.setVolume", {
                anchor: ["right", "top"],
              }),
            ],
          },
        };
      case "seek-bar":
        return {
          width: 300,
          height: 40,
          element: {
            type: "Container",
            id,
            rect: [0, 0, 300, 40],
            radius: 8,
            children: [
              bg(300, 40, 8, panel),
              slider("seek", [12, 8, 276, 14], "player.positionMs", "player.durationMs", "player.seek", {
                anchor: ["left", "top", "right"],
              }),
              label("position", [12, 24, 72, 12], "player.positionText", "0:00", monoFont, mutedToken, {
                anchor: ["left", "top"],
              }),
              label("duration", [216, 24, 72, 12], "player.durationText", "0:00", monoFont, mutedToken, {
                anchor: ["right", "top"],
                align: "right",
              }),
            ],
          },
        };
      case "cover-frame":
        return {
          width: 140,
          height: 140,
          element: {
            type: "Container",
            id,
            rect: [0, 0, 140, 140],
            radius: 14,
            children: [
              bg(140, 140, 14, panel),
              {
                type: "CoverArt",
                id: childId("cover"),
                rect: [10, 10, 120, 120],
                radius: 10,
                anchor: ["left", "top", "right", "bottom"],
              },
            ],
          },
        };
      default:
        return null;
    }
  }

  /**
   * Re-maps theme token references missing from the target skin (custom
   * templates captured from another skin) to an available token, dropping
   * the reference when the target has no tokens at all.
   */
  function remapTemplateTokens(element: SkinElement, skin: Skin) {
    const colors = Object.keys(skin.theme.colors);
    const fonts = Object.keys(skin.theme.fonts);
    const setToken = (
      target: object,
      key: string,
      token: string | undefined,
      available: string[],
    ) => {
      if (token === undefined) return;
      const record = target as Record<string, unknown>;
      const next = available.includes(token) ? token : available[0];
      if (next === undefined) delete record[key];
      else record[key] = next;
    };
    switch (element.type) {
      case "Image":
        setToken(element, "color", element.color, colors);
        break;
      case "Text":
        if (element.style) {
          setToken(element.style, "color", element.style.color, colors);
          setToken(element.style, "font", element.style.font, fonts);
        }
        break;
      case "Slider":
      case "SeekBar":
      case "Knob":
        if (element.style) {
          setToken(element.style, "trackColor", element.style.trackColor, colors);
          setToken(element.style, "fillColor", element.style.fillColor, colors);
          setToken(element.style, "thumbColor", element.style.thumbColor, colors);
        }
        break;
      case "Spectrum":
        if (element.style) {
          setToken(element.style, "lowColor", element.style.lowColor, colors);
          setToken(element.style, "highColor", element.style.highColor, colors);
        }
        break;
      case "VuMeter":
        if (element.style) {
          setToken(element.style, "lowColor", element.style.lowColor, colors);
          setToken(element.style, "midColor", element.style.midColor, colors);
          setToken(element.style, "highColor", element.style.highColor, colors);
          setToken(element.style, "offColor", element.style.offColor, colors);
          setToken(element.style, "peakColor", element.style.peakColor, colors);
        }
        break;
      case "Container":
        element.children.forEach((child) => remapTemplateTokens(child, skin));
        break;
      default:
        break;
    }
  }

  /** Inserts a Container subtree into the selected container (or root), centered. */
  function insertTemplate(element: ContainerElement, builtWidth: number, builtHeight: number) {
    if (!draft) return;
    const selectedItem = selectedCtx?.element;
    const targetContainer: ContainerElement | null =
      selectedItem?.type === "Container" ? selectedItem : (selectedCtx?.parent ?? null);
    const targetList = targetContainer ? targetContainer.children : draft.elements;
    const parentW = targetContainer ? targetContainer.rect[2] : draft.size.width;
    const parentH = targetContainer ? targetContainer.rect[3] : draft.size.height;
    element.rect = clampMove(
      [
        Math.round((parentW - builtWidth) / 2),
        Math.round((parentH - builtHeight) / 2),
        builtWidth,
        builtHeight,
      ],
      parentW,
      parentH,
    );
    const clampedW = element.rect[2];
    const clampedH = element.rect[3];
    if (clampedW !== builtWidth || clampedH !== builtHeight) {
      // Parent smaller than the template: re-flow children into the clamped size.
      resizeChildren(element.children, builtWidth, builtHeight, clampedW, clampedH);
      clampTree(element.children, clampedW, clampedH);
    } else {
      clampTree(element.children, clampedW, clampedH);
    }
    recordHistory();
    targetList.push(element);
    selectedId = element.id;
    error = null;
    templateSaveOpen = false;
  }

  /** Inserts the chosen built-in template or user template ("symbol"). */
  function addTemplate() {
    if (!draft) return;
    if (templateId.startsWith("custom:")) {
      const name = templateId.slice("custom:".length);
      const custom = customTemplates.find((item) => item.name === name);
      if (!custom) {
        error = `사용자 템플릿을 찾을 수 없습니다: ${name}`;
        return;
      }
      const clone = JSON.parse(JSON.stringify(custom.element)) as SkinElement;
      if (clone.type !== "Container") {
        error = "사용자 템플릿이 컨테이너(Container)가 아닙니다";
        return;
      }
      // Fresh ids per insertion so the symbol can be reused any number of times.
      regenerateIds(clone, collectIds(draft.elements));
      remapTemplateTokens(clone, draft);
      insertTemplate(clone, clone.rect[2], clone.rect[3]);
      return;
    }
    const built = buildTemplate(templateId);
    if (!built) return;
    insertTemplate(built.element, built.width, built.height);
  }

  function openTemplateSave() {
    if (!selectedContainer) return;
    templateName = selectedContainer.id;
    templateSaveOpen = true;
    error = null;
  }

  async function saveTemplate() {
    if (!selectedContainer || templateSaving) return;
    const name = templateName.trim();
    if (!name) {
      error = "템플릿 이름을 입력하세요";
      return;
    }
    templateSaving = true;
    try {
      await api.saveCustomTemplate(name, JSON.stringify(selectedContainer));
      await player.refreshState();
      templateId = `custom:${name}`;
      templateSaveOpen = false;
      sourceNote = `사용자 템플릿 '${name}' 저장됨 — 템플릿 목록에서 다른 컨테이너에 삽입할 수 있습니다`;
      error = null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      templateSaving = false;
    }
  }

  async function deleteTemplate() {
    const custom = selectedCustomTemplate;
    if (!custom || templateDeleteBusy) return;
    templateDeleteBusy = true;
    try {
      await api.deleteCustomTemplate(custom.name);
      await player.refreshState();
      templateId = "track-card";
      templateSaveOpen = false;
      sourceNote = `사용자 템플릿 '${custom.name}' 삭제됨`;
      error = null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      templateDeleteBusy = false;
    }
  }

  // ---------------- Save ----------------
  /**
   * Saves always create a new skin when the draft id already exists (or is a
   * reserved built-in id), so the original skin is never overwritten.
   */
  function uniqueSaveId(baseId: string): string {
    const existing = new Set(player.state.skins.map((item) => item.id));
    const reserved = new Set(["default", "modern", "odyssey"]);
    const root = (baseId || "skin").replace(/-copy(?:-\d+)?$/i, "").trim() || "skin";
    let candidate = `${root}-copy`;
    let n = 2;
    while (existing.has(candidate) || reserved.has(candidate)) {
      candidate = `${root}-copy-${n++}`;
    }
    return candidate.slice(0, 64).replace(/-+$/, "");
  }

  function uniqueSaveName(sourceName: string): string {
    const existingNames = new Set(
      player.state.skins.map((item) => (item.name || "").trim().toLowerCase()),
    );
    const trimmed = sourceName.trim() || "Skin";
    const root = trimmed.replace(/\s+(?:copy|사본)(?:\s+\d+)?$/i, "").trim() || trimmed;
    let candidate = `${root} Copy`;
    let n = 2;
    while (existingNames.has(candidate.toLowerCase())) {
      candidate = `${root} Copy ${n++}`;
    }
    return candidate;
  }

  async function save() {
    if (!draft || saving) return;
    saving = true;
    error = null;
    try {
      const reserved = new Set(["default", "modern", "odyssey"]);
      const exists = player.state.skins.some((item) => item.id === draft!.id);
      if (exists || reserved.has(draft.id.trim())) {
        draft.id = uniqueSaveId(draft.id);
        draft.name = uniqueSaveName(draft.name);
        sourceNote = `기존 스킨은 그대로 두고 새 이름으로 저장합니다: '${draft.name}' (${draft.id})`;
      }
      const usedAssets: Record<string, string> = {};
      for (const resource of Object.values(draft.resources)) {
        const data = assets[resource.src];
        if (data) usedAssets[resource.src] = data;
      }
      const saved = await api.saveSkin(JSON.stringify(draft), usedAssets);
      await player.refreshState();
      await player.setSkin(saved.id);
      player.showNotice(`스킨 저장 완료: ${saved.name} (${saved.id})`);
      if (standalone) {
        // Let the main window reload the saved skin and drop the draft preview
        // only after the real (saved) palette is ready.
        await emitTo("main", "skin-editor:saved", { id: saved.id, name: saved.name }).catch(() => {});
        onsaved?.();
      }
      await closeEditor();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      saving = false;
    }
  }
</script>

<svelte:window onkeydown={onEditorKeydown} onresize={() => scheduleFitZoom()} />

{#if draft}
  {@const skin = draft}
  <div class="editor-overlay" role="dialog" aria-modal="true" aria-label="스킨 메이커">
    <header class="editor-head">
      <div class="head-title">
        <span class="head-badge">SKIN MAKER</span>
        <strong>{skin.name || "이름 없는 스킨"}</strong>
        <code>{skin.id}</code>
      </div>
      <div class="head-actions">
        <button class="hist-btn" onclick={undo} disabled={!canUndo} title="실행 취소 (Ctrl+Z)" aria-label="실행 취소">↶</button>
        <button class="hist-btn" onclick={redo} disabled={!canRedo} title="다시 실행 (Ctrl+Shift+Z)" aria-label="다시 실행">↷</button>
        <select class="open-select" onchange={onOpenSelect} aria-label="편집할 스킨 불러오기" disabled={loading || saving}>
          <option value="">스킨 불러오기…</option>
          {#each player.state.skins as item (item.id)}
            <option value={item.id}>{item.name}{item.builtIn ? " (내장)" : ""}</option>
          {/each}
        </select>
        <button
          class="ghost-btn"
          onclick={() => openModernTemplate()}
          disabled={loading || saving}
        >템플릿으로 새로 만들기</button>
        <button
          class="save-btn"
          onclick={save}
          disabled={saving || loading}
          title="스킨을 저장하고 적용한 뒤 창을 닫습니다. 이미 있는 스킨이면 원본은 그대로 두고 다른 이름(복사본)으로 저장합니다"
        >
          {saving ? "저장 중…" : "저장 후 종료"}
        </button>
        <button
          class="close-btn"
          onclick={() => void closeEditor()}
          aria-label="스킨 메이커 닫기"
          title="닫기"
        >✕</button>
      </div>
    </header>

    {#if error}
      <div class="editor-error" role="alert">
        <span>{error}</span>
        <button onclick={() => (error = null)} aria-label="오류 닫기">✕</button>
      </div>
    {/if}

    <div class="editor-body">
      <!-- Layers -->
      <aside class="layers-panel">
        <div class="panel-title">레이어 <span>{flatElements.length}</span></div>
        <div class="add-row">
          <select
            value={newType}
            onchange={(event) => (newType = (event.currentTarget as HTMLSelectElement).value as SkinElement["type"])}
            aria-label="추가할 요소 종류"
          >
            <option value="Text">Text</option>
            <option value="Image">Image</option>
            <option value="Button">Button</option>
            <option value="Slider">Slider</option>
            <option value="Knob">Knob</option>
            <option value="CoverArt">CoverArt</option>
            <option value="Spectrum">Spectrum</option>
            <option value="VuMeter">VuMeter</option>
            <option value="Animator">Animator</option>
            <option value="Container">Container</option>
          </select>
          <button onclick={addElement}>+ 추가</button>
        </div>
        <div class="add-row template-row">
          <select
            value={templateId}
            onchange={(event) => (templateId = (event.currentTarget as HTMLSelectElement).value)}
            aria-label="컨테이너 템플릿"
            title="선택한 컨테이너(없으면 최상위)에 미리 구성된 컨테이너나 사용자 템플릿(심볼)을 추가합니다"
          >
            {#each CONTAINER_TEMPLATES as template (template.id)}
              <option value={template.id}>{template.label}</option>
            {/each}
            {#if customTemplates.length > 0}
              <optgroup label="사용자 템플릿 (심볼)">
                {#each customTemplates as template (template.name)}
                  <option value={`custom:${template.name}`}>★ {template.name}</option>
                {/each}
              </optgroup>
            {/if}
          </select>
          <button
            onclick={addTemplate}
            title={templateId.startsWith("custom:")
              ? "선택한 사용자 템플릿을 선택한 컨테이너(없으면 최상위)에 삽입합니다"
              : (CONTAINER_TEMPLATES.find((item) => item.id === templateId)?.hint ?? "")}
          >+ 템플릿</button>
        </div>
        <div class="template-tools">
          <button
            type="button"
            class="tpl-save"
            onclick={openTemplateSave}
            disabled={!selectedContainer}
            title={selectedContainer
              ? "선택한 컨테이너를 사용자 템플릿(심볼)으로 저장해 다른 스킨에서도 재사용합니다"
              : "컨테이너를 선택하면 사용자 템플릿으로 저장할 수 있습니다"}
          >컨테이너를 템플릿으로 저장</button>
          {#if selectedCustomTemplate}
            <button
              type="button"
              class="tpl-delete"
              onclick={() => void deleteTemplate()}
              disabled={templateDeleteBusy}
              title="선택한 사용자 템플릿을 삭제합니다"
            >템플릿 삭제</button>
          {/if}
        </div>
        {#if templateSaveOpen && selectedContainer}
          <div class="template-save-row">
            <input
              type="text"
              bind:value={templateName}
              maxlength="40"
              placeholder="템플릿 이름"
              aria-label="사용자 템플릿 이름"
              onkeydown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void saveTemplate();
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  templateSaveOpen = false;
                }
              }}
            />
            <button
              type="button"
              class="tpl-confirm"
              onclick={() => void saveTemplate()}
              disabled={templateSaving || !templateName.trim()}
            >{templateSaving ? "저장 중…" : "저장"}</button>
            <button type="button" onclick={() => (templateSaveOpen = false)} disabled={templateSaving}>취소</button>
          </div>
        {/if}
        <div class="layer-list">
          {#each layerRows as row (row.element.id)}
            <div class="layer-row" class:selected={selectedId === row.element.id} class:nested={row.depth > 0}>
              <button
                class="layer-main"
                style={`padding-left:${6 + row.depth * 12}px`}
                onclick={() => (selectedId = row.element.id)}
                title={row.parent ? `${row.element.id} (컨테이너 ${row.parent.id} 안)` : row.element.id}
              >
                <span class="layer-type">{row.element.type}</span>
                <span class="layer-id">{row.element.id}</span>
              </button>
              <div class="layer-tools">
                <button onclick={() => moveElement(row.element.id, 1)} title="앞으로 (위로)" aria-label={`${row.element.id} 앞으로`}>▲</button>
                <button onclick={() => moveElement(row.element.id, -1)} title="뒤로 (아래로)" aria-label={`${row.element.id} 뒤로`}>▼</button>
                <button onclick={() => duplicateElement(row.element.id)} title="복제" aria-label={`${row.element.id} 복제`}>⧉</button>
                <button class="danger" onclick={() => removeElement(row.element.id)} title="삭제" aria-label={`${row.element.id} 삭제`}>✕</button>
              </div>
            </div>
          {/each}
        </div>
        <div class="panel-note">
          목록 위쪽이 앞(나중에 그려짐)입니다. 들여쓰기된 항목은 컨테이너의 자식입니다. 캔버스에서 끌어 이동하고(다른 컨테이너 위에 놓으면 그 안으로 이동), 오른쪽 아래 핸들로 크기를 조절하세요.
        </div>
      </aside>

      <!-- Canvas -->
      <section class="canvas-column">
        <div class="canvas-toolbar">
          <span class="hint">
            {#if dropTargetId}
              <span class="drop-chip">놓으면 '{dropTargetId}' 컨테이너로 이동</span>
            {:else}
              요소를 끌어 이동 · 다른 컨테이너 위에 놓으면 그 안으로 이동 · 핸들로 크기 조절
            {/if}
          </span>
          <div class="zoom-controls">
            <button
              onclick={() => (zoom = Math.max(0.5, Math.round((zoom - 0.1) * 100) / 100))}
              aria-label="축소"
            >−</button>
            <span>{Math.round(zoom * 100)}%</span>
            <button
              onclick={() => (zoom = Math.min(1.5, Math.round((zoom + 0.1) * 100) / 100))}
              aria-label="확대"
            >+</button>
          </div>
        </div>
        <div class="canvas-scroll" bind:this={canvasScrollEl}>
          <div class="canvas-zoom" style={`zoom:${zoom};`}>
            <div
              class="canvas-stage"
              bind:this={canvasEl}
              style={`width:${skin.size.width}px;height:${skin.size.height}px;`}
            >
              {#if previewBundle}
                <div class="render-layer" inert style={shapeVisualStyle(skin.shape, previewBundle)}>
                  <SkinRenderer bundle={previewBundle} />
                </div>
              {/if}
              <div
                class="edit-layer"
                role="presentation"
                onpointerdown={(event) => {
                  if (event.target === event.currentTarget) selectedId = null;
                }}
              >
                {#each editBoxes as row (row.element.id)}
                  <button
                    type="button"
                    class="edit-box"
                    class:selected={selectedId === row.element.id}
                    class:container={row.element.type === "Container"}
                    class:drop-target={dropTargetId === row.element.id}
                    style={rectStyle(row.abs)}
                    aria-label={`${row.element.id} 선택`}
                    title={row.parent ? `${row.element.id} · 컨테이너 ${row.parent.id} 안` : row.element.id}
                    onpointerdown={(event) => startInteraction(event, row.element.id, "move")}
                  >
                    {#if row.element.type === "Container"}
                      <span class="box-tag">{row.element.id}</span>
                    {/if}
                  </button>
                {/each}
                {#if selected && selectedAbs}
                  <div
                    class="resize-handle"
                    style={`left:${selectedAbs[0] + selectedAbs[2] - 6}px;top:${selectedAbs[1] + selectedAbs[3] - 6}px;`}
                    onpointerdown={(event) => startInteraction(event, selected!.id, "resize")}
                    title="크기 조절 (컨테이너는 자식 앵커에 따라 재배치)"
                    role="presentation"
                  ></div>
                {/if}
              </div>
            </div>
          </div>
        </div>
        {#if sourceNote}
          <div class="source-note">{sourceNote}</div>
        {/if}
        {#if loading}
          <div class="source-note">스킨 불러오는 중…</div>
        {/if}
      </section>

      <!-- Inspector -->
      <aside class="inspector">
        {#if selected}
          {@const el = selected}
          <section class="insp-section">
            <h3>
              선택한 요소 <span class="type-pill">{el.type}</span>
              {#if selectedCtx?.parent}
                <span class="type-pill" title="부모 컨테이너">↳ {selectedCtx.parent.id}</span>
              {/if}
            </h3>
            <label class="field">
              <span>ID</span>
              <input type="text" value={el.id} onchange={onElementIdChange} spellcheck="false" />
            </label>
            <div class="field-grid-4">
              {#each ["X", "Y", "W", "H"] as label, index (label)}
                <label class="field">
                  <span>{label}</span>
                  <input
                    type="number"
                    value={el.rect[index]}
                    onchange={(event) => updateRect(index, Number((event.currentTarget as HTMLInputElement).value))}
                  />
                </label>
              {/each}
            </div>
            <p class="rect-hint">
              {selectedCtx?.parent
                ? `컨테이너 '${selectedCtx.parent.id}' 기준 상대 좌표 (${selectedCtx.parent.rect[2]}×${selectedCtx.parent.rect[3]})`
                : `스킨 기준 좌표 (${skin.size.width}×${skin.size.height})`}
            </p>
            <label class="field" title="요소를 최상위 또는 다른 컨테이너로 이동합니다 (절대 위치 유지, 새 부모 경계 안으로 클램프)">
              <span>컨테이너로 이동</span>
              <select
                value={selectedCtx?.parent?.id ?? ""}
                onchange={(event) => moveSelectedTo((event.currentTarget as HTMLSelectElement).value)}
                aria-label="요소를 이동할 컨테이너"
              >
                <option value="">최상위 (스킨)</option>
                {#each containerTargets() as target (target.id)}
                  <option value={target.id}>{target.label}</option>
                {/each}
              </select>
            </label>
            <div class="field">
              <span>앵커 — 부모 크기가 바뀔 때 자식 고정/늘이기 (모두 끄면 가운데)</span>
              <div class="anchor-row">
                {#each ANCHOR_OPTIONS as option (option.edge)}
                  <button
                    type="button"
                    class="anchor-btn"
                    class:active={anchorEdges(el).includes(option.edge)}
                    onclick={() => toggleAnchor(el, option.edge)}
                    title={option.title}
                    aria-pressed={anchorEdges(el).includes(option.edge)}
                  >{option.label}</button>
                {/each}
              </div>
              <span class="anchor-hint">{anchorSummary(el)}</span>
            </div>

            {#if el.type === "Image"}
              <label class="field">
                <span>리소스</span>
                <select value={el.resource ?? ""} onchange={(event) => setOptionalField(el, "resource", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(없음 — 색상 사용)</option>
                  {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                </select>
              </label>
              <label class="field">
                <span>색상 토큰</span>
                <select value={el.color ?? ""} onchange={(event) => setOptionalField(el, "color", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(없음)</option>
                  {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                </select>
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>재생 중 색</span>
                  <select value={el.colorPlaying ?? ""} onchange={(event) => setOptionalField(el, "colorPlaying", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본 색)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>일시정지 색</span>
                  <select value={el.colorPaused ?? ""} onchange={(event) => setOptionalField(el, "colorPaused", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본 색)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
              <label class="field">
                <span>표시 조건 (불리언 바인딩)</span>
                <select value={el.visibleWhen ?? ""} onchange={(event) => setOptionalField(el, "visibleWhen", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(항상 표시)</option>
                  {#each BOOLEAN_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                </select>
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>불투명도</span>
                  <input type="number" min="0" max="1" step="0.05" value={el.opacity ?? 1} onchange={(event) => setOptionalNumber(el, "opacity", Number((event.currentTarget as HTMLInputElement).value), 0, 1)} />
                </label>
                <label class="field">
                  <span>라운드(px)</span>
                  <input type="number" min="0" step="1" value={el.radius ?? 0} onchange={(event) => setOptionalNumber(el, "radius", Number((event.currentTarget as HTMLInputElement).value), 0, 500)} />
                </label>
              </div>
              <div class="field">
                <span>9-slice 인셋 [L, T, R, B] px (모두 0이면 미사용)</span>
                <div class="field-grid-4">
                  {#each ["L", "T", "R", "B"] as side, sideIndex (side)}
                    <input
                      type="number"
                      min="0"
                      step="1"
                      value={el.inset?.[sideIndex] ?? 0}
                      onchange={(event) => setImageInset(el, sideIndex, Number((event.currentTarget as HTMLInputElement).value))}
                      aria-label={`9-slice ${side}`}
                    />
                  {/each}
                </div>
              </div>
            {:else if el.type === "Text"}
              <label class="field">
                <span>바인딩</span>
                <select value={el.bind ?? ""} onchange={(event) => setOptionalField(el, "bind", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(없음 — 고정 텍스트)</option>
                  {#each TEXT_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                </select>
              </label>
              <label class="field">
                <span>고정 텍스트</span>
                <input type="text" value={el.text ?? ""} onchange={(event) => setOptionalField(el, "text", (event.currentTarget as HTMLInputElement).value)} />
              </label>
              <label class="field">
                <span>빈 값일 때 표시</span>
                <input type="text" value={el.fallback ?? ""} onchange={(event) => setOptionalField(el, "fallback", (event.currentTarget as HTMLInputElement).value)} />
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>폰트 토큰</span>
                  <select value={el.style?.font ?? ""} onchange={(event) => setTextStyle(el, "font", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each fontTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>색상 토큰</span>
                  <select value={el.style?.color ?? ""} onchange={(event) => setTextStyle(el, "color", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
              <div class="field-grid-3">
                <label class="field">
                  <span>정렬</span>
                  <select value={el.style?.align ?? "left"} onchange={(event) => setTextStyle(el, "align", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="left">left</option>
                    <option value="center">center</option>
                    <option value="right">right</option>
                  </select>
                </label>
                <label class="field">
                  <span>자간</span>
                  <input type="text" placeholder="0.1em" value={el.style?.letterSpacing ?? ""} onchange={(event) => setTextStyle(el, "letterSpacing", (event.currentTarget as HTMLInputElement).value.trim())} />
                </label>
                <label class="field">
                  <span>불투명도</span>
                  <input type="number" min="0" max="1" step="0.05" value={el.style?.opacity ?? 1} onchange={(event) => setTextOpacity(el, Number((event.currentTarget as HTMLInputElement).value))} />
                </label>
              </div>
              <label class="check-field">
                <input type="checkbox" checked={el.style?.uppercase ?? false} onchange={(event) => setTextUppercase(el, (event.currentTarget as HTMLInputElement).checked)} />
                <span>대문자로 표시</span>
              </label>
            {:else if el.type === "Button"}
              <div class="field-grid">
                <label class="field">
                  <span>리소스</span>
                  <select value={el.resource} onchange={(event) => (el.resource = (event.currentTarget as HTMLSelectElement).value)}>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>동작</span>
                  <select value={el.action} onchange={(event) => (el.action = (event.currentTarget as HTMLSelectElement).value)}>
                    {#each BUTTON_ACTIONS as action (action)}<option value={action}>{action}</option>{/each}
                  </select>
                </label>
              </div>
              <label class="field">
                <span>툴팁</span>
                <input type="text" value={el.tooltip ?? ""} onchange={(event) => setOptionalField(el, "tooltip", (event.currentTarget as HTMLInputElement).value)} />
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>호버 리소스</span>
                  <select value={el.hoverResource ?? ""} onchange={(event) => setOptionalField(el, "hoverResource", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(없음)</option>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>누름 리소스</span>
                  <select value={el.pressedResource ?? ""} onchange={(event) => setOptionalField(el, "pressedResource", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(없음)</option>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
              </div>
              <label class="field">
                <span>비활성 리소스</span>
                <select value={el.disabledResource ?? ""} onchange={(event) => setOptionalField(el, "disabledResource", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(없음 — 흐리게 표시)</option>
                  {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                </select>
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>비활성 조건</span>
                  <select value={el.disabledWhen ?? ""} onchange={(event) => setOptionalField(el, "disabledWhen", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(항상 활성)</option>
                    {#each BOOLEAN_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>활성 표시 조건</span>
                  <select value={el.activeWhen ?? ""} onchange={(event) => setOptionalField(el, "activeWhen", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(없음)</option>
                    {#each BOOLEAN_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                  </select>
                </label>
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>대체 아이콘 조건</span>
                  <select value={el.alternate?.when ?? ""} onchange={(event) => setAlternateWhen(el, (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(사용 안 함)</option>
                    {#each BOOLEAN_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>대체 아이콘 리소스</span>
                  <select value={el.alternate?.resource ?? ""} onchange={(event) => setAlternateResource(el, (event.currentTarget as HTMLSelectElement).value)} disabled={!el.alternate}>
                    <option value="">(조건 먼저 선택)</option>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
              </div>
            {:else if el.type === "Slider" || el.type === "SeekBar" || el.type === "Knob"}
              <label class="field">
                <span>동작</span>
                <select value={el.action} onchange={(event) => setSliderAction(el, (event.currentTarget as HTMLSelectElement).value)}>
                  {#each SLIDER_ACTIONS as action (action)}<option value={action}>{action}</option>{/each}
                </select>
              </label>
              <div class="field-grid">
                <label class="field"><span>값 바인딩</span><input type="text" value={el.bind} disabled /></label>
                <label class="field"><span>최대 바인딩</span><input type="text" value={el.maxBind ?? "1"} disabled /></label>
              </div>
              <div class="field-grid-3">
                <label class="field">
                  <span>{el.type === "Knob" ? "링/트랙 색" : "트랙 색"}</span>
                  <select value={el.style?.trackColor ?? ""} onchange={(event) => setSliderStyle(el, "trackColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>{el.type === "Knob" ? "게이지/포인터 색" : "채움 색"}</span>
                  <select value={el.style?.fillColor ?? ""} onchange={(event) => setSliderStyle(el, "fillColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>{el.type === "Knob" ? "노브 캡 색" : "썸 색"}</span>
                  <select value={el.style?.thumbColor ?? ""} onchange={(event) => setSliderStyle(el, "thumbColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>{el.type === "Knob" ? "노브 링 두께" : "트랙 두께"}</span>
                  <input type="number" min="1" step="1" value={el.style?.trackHeight ?? (el.type === "Knob" ? 6 : 4)} onchange={(event) => setSliderNumber(el, "trackHeight", Number((event.currentTarget as HTMLInputElement).value))} />
                </label>
                {#if el.type !== "Knob"}
                  <label class="field">
                    <span>썸 크기</span>
                    <input type="number" min="1" step="1" value={el.style?.thumbSize ?? 10} onchange={(event) => setSliderNumber(el, "thumbSize", Number((event.currentTarget as HTMLInputElement).value))} />
                  </label>
                {/if}
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>{el.type === "Knob" ? "다이얼 배경 이미지" : "트랙 이미지"}</span>
                  <select value={el.style?.trackResource ?? ""} onchange={(event) => setSliderResource(el, "trackResource", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(색상/기본)</option>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
                {#if el.type === "Knob"}
                  <label class="field">
                    <span>노브 캡 이미지</span>
                    <select value={el.style?.capResource ?? ""} onchange={(event) => setSliderResource(el, "capResource", (event.currentTarget as HTMLSelectElement).value)}>
                      <option value="">(색상/기본)</option>
                      {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                    </select>
                  </label>
                {:else}
                  <label class="field">
                    <span>썸 이미지</span>
                    <select value={el.style?.thumbResource ?? ""} onchange={(event) => setSliderResource(el, "thumbResource", (event.currentTarget as HTMLSelectElement).value)}>
                      <option value="">(색상/기본)</option>
                      {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                    </select>
                  </label>
                {/if}
              </div>
              {#if el.type !== "Knob"}
                <label class="field">
                  <span>채움 이미지 (현재 값 비율까지 잘림)</span>
                  <select value={el.style?.fillResource ?? ""} onchange={(event) => setSliderResource(el, "fillResource", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(색상/기본)</option>
                    {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                  </select>
                </label>
              {/if}
            {:else if el.type === "CoverArt"}
              <label class="field">
                <span>라운드(px)</span>
                <input type="number" min="0" step="1" value={el.radius ?? 0} onchange={(event) => setOptionalNumber(el, "radius", Number((event.currentTarget as HTMLInputElement).value), 0, 500)} />
              </label>
              <label class="field">
                <span>커버 없을 때 표시</span>
                <select value={el.placeholder ?? "note"} onchange={(event) => setOptionalField(el, "placeholder", (event.currentTarget as HTMLSelectElement).value === "vinyl" ? "vinyl" : "")}>
                  <option value="note">음표 플레이스홀더</option>
                  <option value="vinyl">회전 바이닐 (Modern)</option>
                </select>
              </label>
            {:else if el.type === "Animator"}
              <label class="field">
                <span>스프라이트 스트립 (가로)</span>
                <select value={el.resource} onchange={(event) => (el.resource = (event.currentTarget as HTMLSelectElement).value)}>
                  {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
                </select>
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>프레임 수 (2~64)</span>
                  <input type="number" min="2" max="64" step="1" value={el.frames} onchange={(event) => setAnimatorFrames(el, Number((event.currentTarget as HTMLInputElement).value))} />
                </label>
                <label class="field">
                  <span>FPS (1~60)</span>
                  <input type="number" min="1" max="60" step="1" value={el.fps ?? 12} onchange={(event) => setOptionalNumber(el, "fps", Number((event.currentTarget as HTMLInputElement).value), 1, 60)} />
                </label>
              </div>
              <label class="field">
                <span>재생 조건 (불리언 바인딩)</span>
                <select value={el.playWhen ?? ""} onchange={(event) => setOptionalField(el, "playWhen", (event.currentTarget as HTMLSelectElement).value)}>
                  <option value="">(항상 재생)</option>
                  {#each BOOLEAN_BINDINGS as binding (binding)}<option value={binding}>{binding}</option>{/each}
                </select>
              </label>
              <label class="check-field">
                <input type="checkbox" checked={el.loop ?? true} onchange={(event) => setAnimatorLoop(el, (event.currentTarget as HTMLInputElement).checked)} />
                <span>반복 재생</span>
              </label>
            {:else if el.type === "Spectrum"}
              <div class="field-grid">
                <label class="field">
                  <span>바 개수 (8~64)</span>
                  <input type="number" min="8" max="64" step="1" value={el.bars ?? 24} onchange={(event) => setOptionalNumber(el, "bars", Number((event.currentTarget as HTMLInputElement).value), 8, 64)} />
                </label>
                <label class="field">
                  <span>간격(px)</span>
                  <input type="number" min="0" step="1" value={el.style?.gap ?? 2} onchange={(event) => setSpectrumGap(el, Number((event.currentTarget as HTMLInputElement).value))} />
                </label>
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>아래쪽 색</span>
                  <select value={el.style?.lowColor ?? ""} onchange={(event) => setSpectrumColor(el, "lowColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>위쪽 색</span>
                  <select value={el.style?.highColor ?? ""} onchange={(event) => setSpectrumColor(el, "highColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
            {:else if el.type === "VuMeter"}
              <div class="field-grid">
                <label class="field">
                  <span>세그먼트 수 (4~32)</span>
                  <input type="number" min="4" max="32" step="1" value={el.segments ?? 12} onchange={(event) => setOptionalNumber(el, "segments", Number((event.currentTarget as HTMLInputElement).value), 4, 32)} />
                </label>
                <label class="field">
                  <span>간격(px)</span>
                  <input type="number" min="0" max="24" step="1" value={el.style?.gap ?? 2} onchange={(event) => setMeterGap(el, Number((event.currentTarget as HTMLInputElement).value))} />
                </label>
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>채널</span>
                  <select value={el.channels ?? "stereo"} onchange={(event) => setOptionalField(el, "channels", (event.currentTarget as HTMLSelectElement).value === "stereo" ? "" : "mono")}>
                    <option value="stereo">스테레오 (L / R)</option>
                    <option value="mono">모노</option>
                  </select>
                </label>
                <label class="field">
                  <span>방향</span>
                  <select value={el.orientation ?? "horizontal"} onchange={(event) => setOptionalField(el, "orientation", (event.currentTarget as HTMLSelectElement).value === "horizontal" ? "" : "vertical")}>
                    <option value="horizontal">가로 (좌 → 우)</option>
                    <option value="vertical">세로 (아래 → 위)</option>
                  </select>
                </label>
              </div>
              <div class="field-grid-3">
                <label class="field">
                  <span>낮은 단계 색</span>
                  <select value={el.style?.lowColor ?? ""} onchange={(event) => setMeterColor(el, "lowColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>중간 단계 색</span>
                  <select value={el.style?.midColor ?? ""} onchange={(event) => setMeterColor(el, "midColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>높은 단계 색</span>
                  <select value={el.style?.highColor ?? ""} onchange={(event) => setMeterColor(el, "highColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
              <div class="field-grid">
                <label class="field">
                  <span>꺼진 세그먼트 색</span>
                  <select value={el.style?.offColor ?? ""} onchange={(event) => setMeterColor(el, "offColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(기본)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
                <label class="field">
                  <span>피크 홀드 색</span>
                  <select value={el.style?.peakColor ?? ""} onchange={(event) => setMeterColor(el, "peakColor", (event.currentTarget as HTMLSelectElement).value)}>
                    <option value="">(높은 단계 색)</option>
                    {#each colorTokens as token (token)}<option value={token}>{token}</option>{/each}
                  </select>
                </label>
              </div>
              <label class="check-field">
                <input type="checkbox" checked={el.style?.peakHold ?? true} onchange={(event) => setMeterPeakHold(el, (event.currentTarget as HTMLInputElement).checked)} />
                <span>피크 홀드 표시 (가장 높은 세그먼트를 잠시 유지)</span>
              </label>
            {:else if el.type === "Container"}
              <label class="check-field">
                <input type="checkbox" checked={el.clip ?? true} onchange={(event) => setContainerClip(el, (event.currentTarget as HTMLInputElement).checked)} />
                <span>자식 요소를 컨테이너 밖으로 넘치지 않게 자르기 (clip)</span>
              </label>
              <div class="field-grid">
                <label class="field">
                  <span>모서리 라운드(px)</span>
                  <input type="number" min="0" step="1" value={el.radius ?? 0} onchange={(event) => setOptionalNumber(el, "radius", Number((event.currentTarget as HTMLInputElement).value), 0, 500)} />
                </label>
                <label class="field">
                  <span>자식 요소 수</span>
                  <input type="text" value={`${el.children.length}개`} disabled />
                </label>
              </div>
              <p class="container-hint">
                자식 요소의 X/Y/W/H는 이 컨테이너 기준 상대 좌표입니다. 컨테이너(또는 그 자식)를 선택한 상태에서 <strong>+ 추가</strong>하면 이 컨테이너 안에 들어갑니다.
                크기를 바꾸면 자식의 앵커 설정에 따라 고정·이동·늘이기·가운데 정렬됩니다.
              </p>
            {/if}
          </section>
        {:else}
          <section class="insp-section">
            <h3>선택한 요소</h3>
            <p class="empty-hint">캔버스나 왼쪽 레이어에서 요소를 선택하면 속성을 편집할 수 있습니다.</p>
          </section>
        {/if}

        <section class="insp-section">
          <h3>스킨 정보</h3>
          <label class="field"><span>ID (폴더명)</span><input type="text" bind:value={skin.id} spellcheck="false" /></label>
          <label class="field"><span>이름</span><input type="text" bind:value={skin.name} /></label>
          <label class="field">
            <span>작성자</span>
            <input type="text" value={skin.author ?? ""} onchange={(event) => setAuthor((event.currentTarget as HTMLInputElement).value)} />
          </label>
          <label class="field">
            <span>설명</span>
            <input type="text" value={skin.description ?? ""} onchange={(event) => setDescription((event.currentTarget as HTMLInputElement).value)} />
          </label>
          <div class="field-grid">
            <label class="field">
              <span>너비</span>
              <input type="number" min="120" max="4000" value={skin.size.width} onchange={(event) => setSkinSize(Number((event.currentTarget as HTMLInputElement).value), skin.size.height)} />
            </label>
            <label class="field">
              <span>높이</span>
              <input type="number" min="60" max="4000" value={skin.size.height} onchange={(event) => setSkinSize(skin.size.width, Number((event.currentTarget as HTMLInputElement).value))} />
            </label>
          </div>
          <label class="check-field" title="기본 켜짐. 끄면 아래 가로·세로 크기로 고정됩니다.">
            <input type="checkbox" checked={skin.responsive !== false} onchange={(event) => setResponsive((event.currentTarget as HTMLInputElement).checked)} />
            <span>스테이지에 맞춰 늘리기 (기본 켜짐 · responsive)</span>
          </label>
          <p class="container-hint">
            기본 켜짐: 스테이지가 저장한 가로 크기보다 넓으면 스킨 폭을 스테이지 폭에 맞춰 늘리고 최상위 요소를 앵커 규칙(고정·늘이기·가운데)으로 재배치합니다. 세로 높이는 저장한 크기를 유지해 재생목록이 남는 높이를 가져갑니다. 끄면 저장한 가로·세로 크기로 고정됩니다. 편집 캔버스와 오프라인 미리보기는 항상 선언 크기입니다.
          </p>
          <label class="field">
            <span>창 모양 (shape · 앱 전체 창)</span>
            <select
              value={skin.shape?.type ?? "none"}
              onchange={(event) => setShapeType((event.currentTarget as HTMLSelectElement).value)}
              aria-label="창 모양"
            >
              <option value="none">(없음) 사각형 창</option>
              <option value="ellipse">원 / 타원</option>
              <option value="roundedRect">둥근 사각형</option>
              <option value="polygon">삼각형 / 다각형</option>
              <option value="mask">PNG/SVG 알파 마스크</option>
            </select>
          </label>
          {#if skin.shape?.type === "roundedRect"}
            <label class="field">
              <span>모서리 라운드(px)</span>
              <input type="number" min="0" max="500" step="1" value={skin.shape.radius} onchange={(event) => setShapeRadius(Number((event.currentTarget as HTMLInputElement).value))} />
            </label>
          {:else if skin.shape?.type === "polygon"}
            <label class="field">
              <span>다각형 점 (정규화 0~1, x,y; x,y; …)</span>
              <textarea
                rows="3"
                value={shapePointsText(skin.shape.points)}
                onchange={(event) => setShapePoints((event.currentTarget as HTMLTextAreaElement).value)}
                spellcheck="false"
              ></textarea>
            </label>
          {:else if skin.shape?.type === "mask"}
            <label class="field">
              <span>알파 마스크 리소스</span>
              <select value={skin.shape.resource} onchange={(event) => setShapeResource((event.currentTarget as HTMLSelectElement).value)}>
                {#if resourceKeys.length === 0}<option value="">(리소스를 먼저 추가하세요)</option>{/if}
                {#each resourceKeys as key (key)}<option value={key}>{key}</option>{/each}
              </select>
            </label>
          {/if}
          <p class="container-hint">
            모양은 앱 전체 창에 적용됩니다(바깥은 투명, Windows 클릭 영역도 모양대로 잘림). 마스크는 이미지의 <strong>알파 채널</strong>을 사용하며 창 크기에 맞춰 늘어납니다. 마스크를 읽지 못하면 14px 둥근 사각형으로 폴백하고, 리사이즈 그립은 모양 안쪽으로 이동합니다.
          </p>
          <label class="field">
            <span>앱 크롬 테마 (플레이어 주변 UI)</span>
            <select
              value={chromeMode}
              onchange={(event) => setChromeMode((event.currentTarget as HTMLSelectElement).value)}
              aria-label="앱 크롬 테마"
            >
              <option value="auto">자동 (스킨 색에서 유도)</option>
              <option value="default">기본 (다크)</option>
              <option value="odyssey">Odyssey (크림 페이퍼)</option>
              <option value="custom">사용자 지정 (팔레트)</option>
            </select>
          </label>
          <p class="container-hint">
            <strong>자동</strong>은 플레이어 스킨의 테마 색에서 주변 UI(라이브러리·재생목록·옵션·다이얼로그·메뉴) 팔레트를 계산해 적용합니다.
            새 스킨을 저장·적용하면 주변 UI가 자동 유도 색으로 바뀝니다. 아래 팔레트 색을 하나라도 바꾸면 <strong>사용자 지정</strong>으로 저장됩니다.
          </p>
          {#if editorPalette}
            <div class="chrome-palette-head">
              <span>주변 UI 색 팔레트</span>
              <button
                type="button"
                class="tiny"
                onclick={resetPaletteToAuto}
                title="스킨 테마 색에서 자동 유도한 값으로 되돌립니다"
              >자동 유도로 초기화</button>
            </div>
            <div class="chrome-palette-grid">
              {#each CHROME_PALETTE_FIELDS as field (field.key)}
                <label class="chrome-color" title={field.hint}>
                  <input
                    type="color"
                    value={toColorInput(editorPalette[field.key])}
                    oninput={(event) => setPaletteColor(field.key, (event.currentTarget as HTMLInputElement).value)}
                    aria-label={`주변 UI ${field.label} 색`}
                  />
                  <span class="chrome-color-name">{field.label}</span>
                  <code>{editorPalette[field.key]}</code>
                </label>
              {/each}
            </div>
            <p class="container-hint">
              현재 모드: {chromeMode === "custom" ? "사용자 지정 팔레트" : chromeMode === "auto" ? "자동 유도" : chromeMode === "odyssey" ? "Odyssey 프리셋" : "기본(다크)"} ·
              자동 유도값: 패널 {derivedPalette?.panel}, 강조 {derivedPalette?.accent}, 글자 {derivedPalette?.text}
            </p>
          {/if}
        </section>

        <section class="insp-section">
          <h3>테마 토큰</h3>
          <div class="tokens-head"><span>색상</span><button onclick={addColorToken}>+ 토큰</button></div>
          {#each Object.entries(skin.theme.colors) as [name, value] (name)}
            <div class="token-row">
              <span class="token-name" title={name}>{name}</span>
              <input
                type="color"
                value={toColorInput(value)}
                oninput={(event) => setColorValue(name, (event.currentTarget as HTMLInputElement).value)}
                aria-label={`${name} 색상 선택`}
              />
              <input
                class="token-value"
                type="text"
                value={value}
                onchange={(event) => setColorValue(name, (event.currentTarget as HTMLInputElement).value.trim())}
                aria-label={`${name} 색상 값`}
                spellcheck="false"
              />
              <button class="tiny danger" onclick={() => removeColorToken(name)} aria-label={`${name} 색상 삭제`}>✕</button>
            </div>
          {/each}

          <div class="tokens-head"><span>폰트</span><button onclick={addFontToken}>+ 토큰</button></div>
          {#each Object.entries(skin.theme.fonts) as [name, value] (name)}
            <div class="token-row">
              <span class="token-name" title={name}>{name}</span>
              <input
                class="token-value wide"
                type="text"
                value={value}
                onchange={(event) => setFontValue(name, (event.currentTarget as HTMLInputElement).value)}
                aria-label={`${name} 폰트`}
                spellcheck="false"
              />
              <button class="tiny danger" onclick={() => removeFontToken(name)} aria-label={`${name} 폰트 삭제`}>✕</button>
            </div>
          {/each}
        </section>

        <section class="insp-section">
          <h3>리소스 <span class="muted">({resourceKeys.length})</span></h3>
          {#each resourceKeys as key (key)}
            {@const resource = skin.resources[key]}
            <div class="resource-row">
              {#if assets[resource.src]}
                <img class="res-thumb" src={assets[resource.src]} alt="" title={key} draggable="false" />
              {:else}
                <span class="res-thumb missing" aria-hidden="true">?</span>
              {/if}
              <div class="res-text">
                <span class="res-key" title={key}>{key}</span>
                <span class="res-src" title={resource.src}>{resource.src}</span>
              </div>
              <button class="tiny danger" onclick={() => removeResource(key)} aria-label={`${key} 리소스 삭제`}>✕</button>
            </div>
          {/each}
          <button class="wide-btn" onclick={addResourceFromFile} disabled={loading}>
            + 이미지 파일 추가 (SVG/PNG/JPG/WebP/GIF/BMP)
          </button>
        </section>
      </aside>
    </div>
  </div>
{/if}

<style>
  .editor-overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    flex-direction: column;
    background: #070a0e;
    color: var(--text);
    font-size: 12.5px;
  }

  .editor-head {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
    background: #0d1218;
  }

  .head-title {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .head-title strong {
    font-size: 14px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .head-title code {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--dim);
    white-space: nowrap;
  }

  .head-badge {
    flex: none;
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-radius: 5px;
    padding: 3px 6px;
  }

  .head-actions {
    display: flex;
    align-items: center;
    gap: 7px;
    flex: none;
  }

  .head-actions select,
  .ghost-btn,
  .hist-btn,
  .save-btn,
  .close-btn {
    height: 30px;
    border-radius: 8px;
    font-size: 11.5px;
    font-weight: 600;
    border: 1px solid #202b37;
    background: #121922;
    color: #b7c5d6;
    padding: 0 10px;
    cursor: pointer;
    outline: none;
  }

  .head-actions select {
    max-width: 190px;
  }

  .ghost-btn:hover:not(:disabled),
  .close-btn:hover {
    color: #fff;
    background: #1a2431;
  }

  .save-btn {
    color: #1a1208;
    background: linear-gradient(135deg, #ffb43a, #ff6a00);
    border-color: transparent;
    padding: 0 14px;
  }

  .save-btn:hover:not(:disabled) {
    filter: brightness(1.07);
  }

  .close-btn {
    width: 30px;
    padding: 0;
    display: grid;
    place-items: center;
  }

  .hist-btn {
    width: 30px;
    padding: 0;
    display: grid;
    place-items: center;
    font-size: 14px;
  }

  .hist-btn:hover:not(:disabled) {
    color: #ffd08a;
    background: #1a2431;
  }

  .hist-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }

  option {
    background: #0f151c;
    color: #e6edf5;
  }

  .editor-error {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 16px;
    background: rgba(64, 20, 22, 0.95);
    border-bottom: 1px solid rgba(255, 112, 112, 0.4);
    color: #ffc9c9;
    font-size: 12px;
    line-height: 1.5;
  }

  .editor-error button {
    flex: none;
    color: #ffc9c9;
    font-size: 11px;
  }

  .editor-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 224px minmax(0, 1fr) 318px;
  }

  /* ---- Layers ---- */
  .layers-panel {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--border-soft);
    background: #0a0f14;
    padding: 12px 10px;
  }

  .panel-title {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0 4px 8px;
    font-family: var(--mono);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .panel-title span {
    color: var(--dim);
    font-weight: 500;
  }

  .add-row {
    display: flex;
    gap: 6px;
    margin-bottom: 8px;
  }

  .add-row select {
    flex: 1;
    min-width: 0;
    height: 28px;
    border-radius: 7px;
    background: #0d1217;
    border: 1px solid #202b37;
    color: #c6d2e0;
    font-size: 11.5px;
    outline: none;
  }

  .add-row button {
    flex: none;
    height: 28px;
    padding: 0 9px;
    border-radius: 7px;
    background: var(--accent-soft);
    border: 1px solid rgba(255, 164, 43, 0.4);
    color: #ffc46b;
    font-size: 11px;
    font-weight: 600;
  }

  .add-row button:hover {
    background: rgba(255, 164, 43, 0.2);
  }

  .add-row.template-row {
    margin-bottom: 10px;
    padding-top: 8px;
    border-top: 1px dashed #1a2431;
  }

  .add-row.template-row button {
    background: rgba(79, 209, 255, 0.10);
    border-color: rgba(79, 209, 255, 0.38);
    color: #9be7ff;
  }

  .add-row.template-row button:hover {
    background: rgba(79, 209, 255, 0.2);
  }

  .template-tools {
    display: flex;
    gap: 6px;
    margin: -2px 0 8px;
  }

  .template-tools button {
    flex: 1;
    min-width: 0;
    height: 24px;
    padding: 0 6px;
    border-radius: 6px;
    background: #121b24;
    border: 1px solid #223040;
    color: #9fb0c4;
    font-size: 10px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .template-tools button:hover:not(:disabled) {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.4);
  }

  .template-tools .tpl-delete:hover:not(:disabled) {
    color: #ff9b9b;
    border-color: rgba(255, 112, 112, 0.45);
  }

  .template-save-row {
    display: flex;
    gap: 4px;
    margin: -2px 0 8px;
  }

  .template-save-row input {
    flex: 1;
    min-width: 0;
    height: 26px;
    padding: 0 7px;
    border-radius: 6px;
    background: #0d1217;
    border: 1px solid #263444;
    color: #e6edf5;
    font-size: 11px;
    outline: none;
    user-select: text;
  }

  .template-save-row input:focus {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .template-save-row button {
    flex: none;
    height: 26px;
    padding: 0 8px;
    border-radius: 6px;
    background: #1a2430;
    border: 1px solid #2a3747;
    color: #c6d2e0;
    font-size: 10.5px;
    font-weight: 600;
  }

  .template-save-row .tpl-confirm {
    background: var(--accent-soft);
    border-color: rgba(255, 164, 43, 0.4);
    color: #ffc46b;
  }

  .layer-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .layer-row {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: 7px;
    background: #0e141b;
    border: 1px solid transparent;
    padding: 2px;
  }

  .layer-row:hover {
    background: #121a23;
  }

  .layer-row.selected {
    border-color: rgba(255, 164, 43, 0.5);
    background: rgba(255, 164, 43, 0.08);
  }

  .layer-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0;
    padding: 4px 6px;
    text-align: left;
  }

  .layer-type {
    font-size: 8.5px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--dim);
  }

  .layer-row.selected .layer-type {
    color: var(--accent);
  }

  .layer-id {
    max-width: 100%;
    font-size: 11.5px;
    color: #d5e0ec;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .layer-tools {
    display: flex;
    gap: 1px;
    flex: none;
  }

  .layer-tools button {
    width: 19px;
    height: 22px;
    display: grid;
    place-items: center;
    border-radius: 4px;
    font-size: 8.5px;
    color: #6d7d90;
  }

  .layer-tools button:hover {
    background: #1a2431;
    color: #fff;
  }

  .layer-tools button.danger:hover,
  .tiny.danger:hover {
    color: #ff9b9b;
    background: rgba(255, 112, 112, 0.12);
  }

  .panel-note {
    flex: none;
    padding: 10px 4px 0;
    color: var(--dim);
    font-size: 10.5px;
    line-height: 1.55;
  }

  /* ---- Canvas ---- */
  .canvas-column {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background:
      radial-gradient(600px 300px at 50% 0%, rgba(255, 164, 43, 0.06), transparent 70%),
      #090d12;
  }

  .canvas-toolbar {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 14px;
    border-bottom: 1px solid var(--border-soft);
    font-size: 11px;
    color: var(--dim);
  }

  .hint {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .zoom-controls {
    display: flex;
    align-items: center;
    gap: 5px;
    flex: none;
    font-family: var(--mono);
    font-size: 10px;
    color: var(--muted);
  }

  .zoom-controls button {
    width: 22px;
    height: 22px;
    border-radius: 6px;
    background: #121922;
    border: 1px solid #202b37;
    color: #a9b8c9;
    font-size: 12px;
    line-height: 1;
  }

  .zoom-controls button:hover {
    color: #fff;
    background: #1a2431;
  }

  .canvas-scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 26px;
    display: flex;
    align-items: flex-start;
    justify-content: center;
  }

  .canvas-zoom {
    flex: none;
  }

  .canvas-stage {
    position: relative;
    border-radius: 18px;
    box-shadow: 0 20px 50px rgba(0, 0, 0, 0.55);
    background: #0c1116;
    overflow: hidden;
  }

  .render-layer {
    position: absolute;
    inset: 0;
  }

  .edit-layer {
    position: absolute;
    inset: 0;
    z-index: 5;
  }

  .edit-box {
    position: absolute;
    padding: 0;
    background: transparent;
    border: 1px dashed transparent;
    border-radius: 2px;
    cursor: move;
    touch-action: none;
  }

  .edit-box:hover {
    border-color: rgba(255, 164, 43, 0.6);
    background: rgba(255, 164, 43, 0.05);
  }

  .edit-box.selected {
    border: 1.5px solid var(--accent);
    background: rgba(255, 164, 43, 0.08);
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.45);
  }

  .resize-handle {
    position: absolute;
    width: 12px;
    height: 12px;
    border-radius: 3px;
    background: var(--accent);
    border: 1.5px solid #10151b;
    box-shadow: 0 1px 5px rgba(0, 0, 0, 0.6);
    cursor: nwse-resize;
    touch-action: none;
    z-index: 6;
  }

  .source-note {
    flex: none;
    padding: 8px 16px;
    border-top: 1px solid var(--border-soft);
    color: #7f8fa3;
    font-size: 11px;
    text-align: center;
  }

  /* ---- Inspector ---- */
  .inspector {
    min-height: 0;
    overflow-y: auto;
    border-left: 1px solid var(--border-soft);
    background: #0b1016;
    padding: 12px 12px 18px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .insp-section {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 10px;
    border-radius: 10px;
    background: #0e141b;
    border: 1px solid #19222d;
  }

  .insp-section h3 {
    margin: 0 0 2px;
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.04em;
    color: #d4dfec;
  }

  .type-pill {
    font-family: var(--mono);
    font-size: 9px;
    font-weight: 600;
    color: var(--accent);
    background: rgba(255, 164, 43, 0.1);
    border: 1px solid rgba(255, 164, 43, 0.25);
    border-radius: 4px;
    padding: 1px 5px;
  }

  .muted {
    color: var(--dim);
    font-weight: 500;
  }

  .empty-hint {
    margin: 0;
    color: var(--dim);
    font-size: 11.5px;
    line-height: 1.55;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }

  .field > span {
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.03em;
    color: #7f90a4;
  }

  .field input,
  .field select,
  .insp-section input[type="text"],
  .insp-section input[type="number"],
  .insp-section select {
    width: 100%;
    height: 27px;
    padding: 0 7px;
    border-radius: 6px;
    background: #0a0f14;
    border: 1px solid #1e2833;
    color: #d8e2ee;
    font-size: 11.5px;
    outline: none;
    min-width: 0;
  }

  .field input:focus,
  .field select:focus {
    border-color: rgba(255, 164, 43, 0.55);
  }

  .field input:disabled {
    color: var(--dim);
    opacity: 0.75;
  }

  .field-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
  }

  .field-grid-3 {
    display: grid;
    grid-template-columns: 1fr 1fr 1fr;
    gap: 6px;
  }

  .field-grid-4 {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 5px;
  }

  .check-field {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
    color: #b7c5d6;
    cursor: pointer;
  }

  .check-field input {
    accent-color: var(--accent);
  }

  .tokens-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-top: 2px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.06em;
    color: var(--muted);
  }

  .tokens-head button,
  .wide-btn {
    border-radius: 6px;
    background: #121a23;
    border: 1px solid #202b37;
    color: #9fb0c4;
    font-size: 10.5px;
    font-weight: 600;
    padding: 3px 7px;
    cursor: pointer;
  }

  .tokens-head button:hover,
  .wide-btn:hover:not(:disabled) {
    color: #ffd08a;
    border-color: rgba(255, 164, 43, 0.4);
  }

  .wide-btn {
    height: 28px;
    width: 100%;
  }

  .token-row {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }

  .token-name {
    flex: 0 0 64px;
    font-family: var(--mono);
    font-size: 9.5px;
    color: #93a4b8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .token-row input[type="color"] {
    flex: none;
    width: 24px;
    height: 24px;
    padding: 0;
    border: 1px solid #263240;
    border-radius: 5px;
    background: transparent;
    cursor: pointer;
  }

  .token-row .token-value {
    flex: 1;
    min-width: 0;
    height: 24px;
    font-family: var(--mono);
    font-size: 10px;
  }

  .token-row .token-value.wide {
    flex: 1;
  }

  .tiny {
    flex: none;
    width: 22px;
    height: 22px;
    display: grid;
    place-items: center;
    border-radius: 5px;
    font-size: 9.5px;
    color: #5b6878;
  }

  .resource-row {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 6px;
    border-radius: 6px;
    background: #0a0f14;
    border: 1px solid #19222d;
  }

  .res-thumb {
    flex: none;
    width: 30px;
    height: 30px;
    object-fit: contain;
    border-radius: 6px;
    border: 1px solid #1b2530;
    background: repeating-conic-gradient(#141c25 0% 25%, #0c1116 0% 50%) 50% / 10px 10px;
    pointer-events: none;
  }

  .res-thumb.missing {
    display: grid;
    place-items: center;
    color: var(--dim);
    font-size: 11px;
  }

  .res-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .res-key {
    font-size: 11px;
    color: #d5e0ec;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .res-src {
    font-family: var(--mono);
    font-size: 9px;
    color: var(--dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .layer-row.nested {
    background: #0b1016;
  }

  .layer-row.nested.selected {
    background: rgba(255, 164, 43, 0.08);
  }

  .edit-box.container {
    border: 1px dashed rgba(127, 147, 169, 0.55);
  }

  .edit-box.container.selected {
    border: 1.5px solid var(--accent);
  }

  .box-tag {
    position: absolute;
    left: 0;
    top: 0;
    max-width: 100%;
    padding: 1px 4px;
    border-radius: 0 0 3px 0;
    background: rgba(13, 18, 24, 0.78);
    color: #8b9bb0;
    font-family: var(--mono);
    font-size: 8.5px;
    line-height: 1.3;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    pointer-events: none;
  }

  .edit-box.container.selected .box-tag {
    color: var(--accent);
  }

  .rect-hint,
  .anchor-hint,
  .container-hint {
    margin: -2px 0 0;
    color: var(--dim);
    font-size: 10px;
    line-height: 1.5;
  }

  .anchor-row {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 4px;
  }

  .anchor-btn {
    height: 24px;
    padding: 0 4px;
    border-radius: 6px;
    border: 1px solid #263240;
    background: #0d1218;
    color: #8a99ab;
    font-size: 10.5px;
    transition: color 0.12s, border-color 0.12s, background 0.12s;
  }

  .anchor-btn:hover {
    color: #e6edf5;
    border-color: #3a4a5d;
  }

  .anchor-btn.active {
    color: #1a1208;
    background: var(--accent);
    border-color: var(--accent);
    font-weight: 700;
  }

  .container-hint strong {
    color: #c6d2e0;
  }

  @media (max-width: 1080px) {
    .editor-body {
      grid-template-columns: 196px minmax(0, 1fr) 286px;
    }

    .hint {
      display: none;
    }

    .head-title code {
      display: none;
    }
  }

  /* Canvas drag-to-container: hovered target highlight (wins over selected). */
  .edit-box.drop-target,
  .edit-box.container.drop-target {
    border: 1.5px solid #4fd1ff;
    background: rgba(79, 209, 255, 0.1);
    box-shadow: 0 0 0 2px rgba(79, 209, 255, 0.28);
  }

  .edit-box.drop-target .box-tag {
    color: #9be7ff;
  }

  .drop-chip {
    display: inline-block;
    padding: 2px 8px;
    border-radius: 999px;
    background: rgba(79, 209, 255, 0.16);
    border: 1px solid rgba(79, 209, 255, 0.55);
    color: #9be7ff;
    font-weight: 600;
  }

  .chrome-palette-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin: 10px 0 6px;
    font-size: 11px;
    font-weight: 600;
    color: #c6d2e0;
  }

  .chrome-palette-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 6px;
  }

  .chrome-color {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
    padding: 5px 6px;
    border-radius: 7px;
    background: #0d1217;
    border: 1px solid #202b37;
  }

  .chrome-color input[type="color"] {
    width: 100%;
    height: 22px;
    padding: 0;
    border: 1px solid #24303e;
    border-radius: 5px;
    background: transparent;
    cursor: pointer;
  }

  .chrome-color-name {
    font-size: 10.5px;
    font-weight: 600;
    color: #d7e2ee;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .chrome-color code {
    font-family: var(--mono, "Cascadia Mono", Consolas, monospace);
    font-size: 9px;
    color: #7c8da2;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
