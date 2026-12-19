<script lang="ts">
  import {
    evalBooleanBinding,
    rectStyle,
    resolveAsset,
    runAction,
  } from "../../lib/skin/runtime";
  import { canHidePlaylist } from "../../lib/layout";
  import { player } from "../../lib/player.svelte";
  import type { ButtonElement, SkinBundle } from "../../lib/skin/types";

  let { element, bundle }: { element: ButtonElement; bundle: SkinBundle } = $props();

  let hovered = $state(false);
  let pressed = $state(false);

  /** 기본 / 라이브러리 오른쪽: hiding playlist would stretch the fixed-height player. */
  const actionLocked = $derived(
    element.action === "ui.togglePlaylist" && !canHidePlaylist(player.state.layout),
  );
  const disabled = $derived(
    actionLocked ||
      (element.disabledWhen ? evalBooleanBinding(element.disabledWhen) : false),
  );
  const buttonTitle = $derived(
    actionLocked
      ? "이 레이아웃에서는 재생목록 숨기기 비활성화 (플레이어 높이/스킨 찌그러짐 방지)"
      : (element.tooltip ?? ""),
  );
  const active = $derived(
    element.activeWhen ? evalBooleanBinding(element.activeWhen) : false,
  );

  const resourceKey = $derived.by(() => {
    if (disabled && element.disabledResource) return element.disabledResource;
    if (pressed && element.pressedResource) return element.pressedResource;
    if (hovered && element.hoverResource) return element.hoverResource;
    if (element.alternate && evalBooleanBinding(element.alternate.when)) {
      return element.alternate.resource;
    }
    return element.resource;
  });
  const src = $derived(resolveAsset(bundle, resourceKey));
  const style = $derived(rectStyle(element.rect));

  function onClick(event: MouseEvent) {
    if (disabled) return;
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    runAction(element.action, undefined, { x: rect.right, y: rect.bottom });
  }
</script>

<button
  class="sk-button"
  class:active
  style={style}
  {disabled}
  title={buttonTitle}
  aria-label={buttonTitle || element.id}
  aria-pressed={element.activeWhen ? active : undefined}
  onpointerenter={() => (hovered = true)}
  onpointerleave={() => {
    hovered = false;
    pressed = false;
  }}
  onpointerdown={() => (pressed = true)}
  onpointerup={() => (pressed = false)}
  onpointercancel={() => (pressed = false)}
  onclick={onClick}
>
  {#if src}
    <img src={src} alt="" draggable="false" />
  {/if}
</button>

<style>
  .sk-button {
    position: absolute;
    display: grid;
    place-items: center;
    padding: 0;
    margin: 0;
    background: none;
    border: none;
    border-radius: 8px;
    cursor: pointer;
    outline: none;
    transition: filter 0.12s, transform 0.08s;
    -webkit-tap-highlight-color: transparent;
  }

  .sk-button img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
    pointer-events: none;
    -webkit-user-drag: none;
  }

  .sk-button:hover:not(:disabled) {
    filter: brightness(1.14);
  }

  .sk-button:active:not(:disabled) {
    transform: scale(0.95);
  }

  .sk-button:focus-visible {
    box-shadow: 0 0 0 2px rgba(255, 164, 43, 0.55);
  }

  .sk-button.active {
    filter: drop-shadow(0 0 6px rgba(255, 164, 43, 0.65));
  }

  .sk-button:disabled {
    opacity: 0.32;
    cursor: default;
  }
</style>
