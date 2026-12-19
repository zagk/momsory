<script lang="ts">
  import { onMount } from "svelte";
  import { player } from "../lib/player.svelte";
  import { api } from "../lib/ipc/api";
  import type { VuPanelBundle, VuPanelConfig } from "../lib/ipc/types";

  /** `slot` = fit inside a declarative skin's Spectrum/VuMeter rectangle. */
  let { slot = false }: { slot?: boolean } = $props();

  let rootEl: HTMLDivElement | undefined = $state();
  let leftNeedle: HTMLImageElement | undefined = $state();
  let rightNeedle: HTMLImageElement | undefined = $state();
  let menuEl: HTMLDivElement | undefined = $state();
  let menu = $state<{ x: number; y: number } | null>(null);
  /** Aspect-preserving pixel size of the meter stage when fitted into a skin slot. */
  let slotStage = $state<{ width: number; height: number } | null>(null);

  const bundle = $derived(player.vumeter?.bundle ?? null);
  const skins = $derived(player.vumeter?.skins ?? []);
  const activeSkin = $derived(player.vumeter?.activeSkin ?? "");

  $effect(() => {
    if (!slot) {
      slotStage = null;
      return;
    }
    const el = rootEl;
    const current = bundle;
    if (!el || !current) return;
    const aspectWidth = current.single ? Math.max(1, current.left.width) : 1280;
    const aspectHeight = current.single ? Math.max(1, current.left.height) : 405;
    const measure = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width < 1 || rect.height < 1) return;
      const scale = Math.min(rect.width / aspectWidth, rect.height / aspectHeight);
      const width = Math.max(1, Math.floor(aspectWidth * scale));
      const height = Math.max(1, Math.floor(aspectHeight * scale));
      if (slotStage?.width !== width || slotStage?.height !== height) {
        slotStage = { width, height };
      }
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  });

  /** Pivot as a percentage of the panel image so rotation scales with CSS layout. */
  function pivotOrigin(panel: VuPanelBundle): string {
    const x = panel.width > 0 ? (panel.config.pivotPointX / panel.width) * 100 : 50;
    const y = panel.height > 0 ? (panel.config.pivotPointY / panel.height) * 100 : 100;
    return `${x}% ${y}%`;
  }

  /**
   * Piecewise-linear AIMP angle mapping: dB level -> needle angle (0° = up,
   * positive = clockwise). Levels outside [MinLevel, MaxLevel] clamp to the ends.
   */
  function targetAngle(db: number, config: VuPanelConfig): number {
    if (db <= config.zeroLevel) {
      const span = config.zeroLevel - config.minLevel;
      if (config.zeroLevel > config.minLevel && span > 0) {
        const t = Math.min(1, Math.max(0, (db - config.minLevel) / span));
        return config.minAngle + t * (config.zeroAngle - config.minAngle);
      }
      return config.minAngle;
    }
    const span = config.maxLevel - config.zeroLevel;
    if (span > 0) {
      const t = Math.min(1, Math.max(0, (db - config.zeroLevel) / span));
      return config.zeroAngle + t * (config.maxAngle - config.zeroAngle);
    }
    return config.maxAngle;
  }

  /** Engine RMS levels are normalized to -48 dB (0) .. 0 dB (1). */
  function levelToDb(level: number): number {
    const clamped = Math.min(1, Math.max(0, level));
    return clamped <= 1e-5 ? Number.NEGATIVE_INFINITY : clamped * 48 - 48;
  }

  function openMenu(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    const width = 218;
    const height = 82 + Math.min(skins.length, 8) * 30;
    menu = {
      x: Math.max(8, Math.min(event.clientX, window.innerWidth - width - 8)),
      y: Math.max(8, Math.min(event.clientY, window.innerHeight - height - 8)),
    };
    // Pick up skins dropped into plugins/vumeter while the app is running.
    void player.refreshVuMeterSkins();
  }

  function closeMenu() {
    menu = null;
  }

  function selectSkin(skinId: string) {
    closeMenu();
    void player.setVuMeterSkin(skinId);
  }

  function onWindowPointerDown(event: PointerEvent) {
    if (!menu) return;
    const target = event.target as Node | null;
    if (target && menuEl?.contains(target)) return;
    closeMenu();
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && menu) {
      event.preventDefault();
      closeMenu();
    }
  }

  onMount(() => {
    let raf = 0;
    let disposed = false;
    let lastTime = performance.now();
    let angles = { left: Number.NaN, right: Number.NaN, key: "" };

    const draw = (now: number) => {
      if (disposed) return;
      raf = requestAnimationFrame(draw);
      const dt = Math.min(80, Math.max(4, now - lastTime));
      lastTime = now;

      const current = player.vumeter?.bundle;
      if (!current) return;
      const frame = dt / 16.667;
      const playing = player.state.status === "playing";
      const levels = player.levels;
      const key = `${current.id}:${current.left.needle.length}:${current.right?.needle.length ?? 0}`;
      if (angles.key !== key) {
        // Snap to the minimum on skin change / first frame.
        angles = {
          left: current.left.config.minAngle,
          right: current.right?.config.minAngle ?? 0,
          key,
        };
      }

      const step = (panel: VuPanelBundle, level: number, side: "left" | "right") => {
        const db = playing ? levelToDb(level) : Number.NEGATIVE_INFINITY;
        const target = targetAngle(db, panel.config);
        const raising = target > angles[side];
        const mobility = raising
          ? panel.config.mobilityPositive || 0.08
          : panel.config.mobilityNegative || 0.03;
        // AIMP-style attack/release smoothing, normalized to 60 fps frames.
        const factor = Math.min(0.6, Math.max(0.01, mobility * frame));
        angles[side] += (target - angles[side]) * factor;
        return angles[side];
      };

      const leftAngle = step(current.left, levels[0], "left");
      if (leftNeedle) leftNeedle.style.transform = `rotate(${leftAngle.toFixed(2)}deg)`;
      if (current.right) {
        const rightAngle = step(current.right, levels[1], "right");
        if (rightNeedle) rightNeedle.style.transform = `rotate(${rightAngle.toFixed(2)}deg)`;
      }
    };

    void api.setSpectrumActive(true).catch(() => {});
    raf = requestAnimationFrame(draw);
    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      void api.setSpectrumActive(false).catch(() => {});
    };
  });
</script>

<svelte:window onpointerdown={onWindowPointerDown} onkeydown={onWindowKeydown} />

{#if bundle}
  {@const bgStyle = bundle.background
    ? `background-image:url('${bundle.background}');background-size:100% auto;background-position:center 50%;background-repeat:no-repeat;`
    : ""}
  <div
    class="vu-analog"
    class:single={bundle.single}
    class:slot={slot}
    bind:this={rootEl}
    style={!slot && bundle.single ? `aspect-ratio:${bundle.left.width} / ${bundle.left.height};` : ""}
    role="group"
    aria-label="아날로그 VU 미터 (우클릭으로 스킨 변경)"
    title="우클릭: VU 미터 스킨 변경"
    oncontextmenu={openMenu}
  >
    <div
      class="vu-stage"
      style={`${bgStyle}${slot && slotStage ? `width:${slotStage.width}px;height:${slotStage.height}px;` : ""}`}
    >
      <div class="vu-panels">
        <div class="vu-panel">
          <img class="vu-layer" src={bundle.left.face} alt="" draggable="false" />
          <img
            class="vu-layer vu-needle"
            bind:this={leftNeedle}
            src={bundle.left.needle}
            alt=""
            draggable="false"
            style={`transform-origin:${pivotOrigin(bundle.left)};`}
          />
          {#if bundle.left.glass}
            <img class="vu-layer" src={bundle.left.glass} alt="" draggable="false" />
          {/if}
        </div>
        {#if bundle.right}
          {@const right = bundle.right}
          <div class="vu-panel">
            <img class="vu-layer" src={right.face} alt="" draggable="false" />
            <img
              class="vu-layer vu-needle"
              bind:this={rightNeedle}
              src={right.needle}
              alt=""
              draggable="false"
              style={`transform-origin:${pivotOrigin(right)};`}
            />
            {#if right.glass}
              <img class="vu-layer" src={right.glass} alt="" draggable="false" />
            {/if}
          </div>
        {/if}
      </div>
      {#if bundle.single}
        <div class="vu-caption">{activeSkin}</div>
      {/if}
    </div>
  </div>
{/if}

{#if menu}
  <div
    class="vu-menu"
    bind:this={menuEl}
    style={`left:${menu.x}px;top:${menu.y}px;`}
    role="menu"
    aria-label="VU 미터 스킨"
    tabindex="-1"
    oncontextmenu={(event) => event.preventDefault()}
  >
    <div class="vu-menu-head">
      <span class="vu-menu-title">VU 미터 스킨</span>
      <span class="vu-menu-hint">plugins\vumeter</span>
    </div>
    <div class="vu-menu-list">
      {#each skins as skin (skin.id)}
        <button
          type="button"
          class="vu-menu-item"
          class:active={skin.id === activeSkin}
          role="menuitemradio"
          aria-checked={skin.id === activeSkin}
          onclick={() => selectSkin(skin.id)}
        >
          <span class="vu-check">{skin.id === activeSkin ? "✓" : ""}</span>
          <span class="vu-skin-name">{skin.name}</span>
          {#if skin.builtIn}<span class="vu-skin-badge">내장</span>{/if}
        </button>
      {/each}
    </div>
    <div class="vu-menu-foot">.zip 추가 후 우클릭하면 목록이 갱신됩니다</div>
  </div>
{/if}

<style>
  .vu-analog {
    width: clamp(200px, 26vw, 344px);
    aspect-ratio: 1280 / 405;
    border-radius: 8px;
    overflow: hidden;
    cursor: context-menu;
    user-select: none;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.45);
    outline: 1px solid rgba(255, 255, 255, 0.06);
  }

  /* Single-panel skins (square/round/etc.) size by height so they never
     stretch the Now Playing bar taller than its artwork row. */
  .vu-analog.single {
    width: auto;
    height: clamp(72px, 7.5vw, 112px);
  }

  .vu-analog.slot {
    width: 100%;
    height: 100%;
    aspect-ratio: auto;
    display: flex;
    align-items: center;
    justify-content: center;
    border-radius: 0;
    box-shadow: none;
    outline: none;
    background: transparent;
  }

  .vu-analog.slot .vu-stage {
    flex: none;
    border-radius: 3px;
  }

  .vu-stage {
    position: relative;
    width: 100%;
    height: 100%;
    background-color: #0b0d11;
    overflow: hidden;
  }

  .vu-panels {
    position: absolute;
    inset: 0;
    display: flex;
  }

  .vu-panel {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    height: 100%;
    overflow: hidden;
  }

  .vu-layer {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
    object-fit: fill;
    pointer-events: none;
    user-select: none;
    -webkit-user-drag: none;
  }

  .vu-needle {
    will-change: transform;
  }

  .vu-caption {
    position: absolute;
    right: 6px;
    bottom: 4px;
    font-family: var(--mono);
    font-size: 8px;
    color: rgba(255, 255, 255, 0.5);
    pointer-events: none;
  }

  .vu-menu {
    position: fixed;
    z-index: 300;
    width: 218px;
    padding: 5px;
    border-radius: 10px;
    background: #121922;
    border: 1px solid #2a394b;
    box-shadow: 0 14px 38px rgba(0, 0, 0, 0.65);
    color: #dbe5ef;
    font-size: 12px;
  }

  .vu-menu-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 8px 7px;
    border-bottom: 1px solid #1e2a38;
    margin-bottom: 4px;
  }

  .vu-menu-title {
    font-weight: 700;
    font-size: 11.5px;
    color: #f0f5fb;
  }

  .vu-menu-hint {
    font-family: var(--mono);
    font-size: 9px;
    color: #72839a;
    white-space: nowrap;
  }

  .vu-menu-list {
    max-height: 240px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .vu-menu-item {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 6px 8px;
    border-radius: 6px;
    color: #c7d4e2;
    text-align: left;
    font-size: 12px;
  }

  .vu-menu-item:hover {
    background: #1b2633;
    color: #fff;
  }

  .vu-menu-item.active {
    background: rgba(255, 164, 43, 0.14);
    color: #ffd08a;
  }

  .vu-check {
    width: 11px;
    flex: none;
    font-size: 11px;
    text-align: center;
    color: #ffb43a;
  }

  .vu-skin-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .vu-skin-badge {
    flex: none;
    font-family: var(--mono);
    font-size: 8.5px;
    color: #ffc46b;
    border: 1px solid rgba(255, 164, 43, 0.3);
    background: rgba(255, 164, 43, 0.08);
    border-radius: 4px;
    padding: 1px 4px;
  }

  .vu-menu-foot {
    margin-top: 4px;
    padding: 6px 8px 4px;
    border-top: 1px solid #1e2a38;
    font-size: 9.5px;
    color: #72839a;
    line-height: 1.4;
  }
</style>
