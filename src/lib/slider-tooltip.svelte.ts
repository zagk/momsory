import { formatTime } from "./format";

export type TooltipPlacement = "above" | "below" | "left" | "right";

/** Shared floating value bubble for every numeric adjustment control. */
class SliderTooltipState {
  visible = $state(false);
  text = $state("");
  x = $state(0);
  y = $state(0);
  placement = $state<TooltipPlacement>("above");
  private timer: ReturnType<typeof setTimeout> | undefined;

  show(text: string, x: number, y: number, placement: TooltipPlacement = "above") {
    if (this.timer !== undefined) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }
    this.text = text;
    this.x = x;
    this.y = y;
    this.placement = placement;
    this.visible = true;
  }

  hide(delay = 0) {
    if (this.timer !== undefined) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }
    if (delay <= 0) {
      this.visible = false;
      return;
    }
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.visible = false;
    }, delay);
  }
}

export const sliderTooltip = new SliderTooltipState();

function anchoredX(x: number): number {
  const margin = 42;
  return Math.min(window.innerWidth - margin, Math.max(margin, x));
}

/** Shows the bubble next to a pointer (drag/wheel/click). */
export function showPointerTooltip(text: string, clientX: number, clientY: number) {
  if (clientY < 76) {
    sliderTooltip.show(text, anchoredX(clientX), clientY + 18, "below");
  } else {
    sliderTooltip.show(text, anchoredX(clientX), clientY - 18, "above");
  }
}

/** Shows the bubble above/beside a thumb for a value ratio on a horizontal bar. */
export function showThumbTooltip(rect: DOMRect, ratio: number, text: string) {
  const clamped = Math.min(1, Math.max(0, ratio));
  const pad = Math.min(10, rect.width / 2);
  const thumbX = rect.left + pad + clamped * Math.max(0, rect.width - pad * 2);
  if (rect.height > rect.width * 1.2) {
    const thumbY = rect.top + pad + (1 - clamped) * Math.max(0, rect.height - pad * 2);
    if (rect.right + 160 < window.innerWidth) {
      sliderTooltip.show(text, rect.right + 10, thumbY, "right");
    } else {
      sliderTooltip.show(text, rect.left - 10, thumbY, "left");
    }
    return;
  }
  if (rect.top < 76) {
    sliderTooltip.show(text, anchoredX(thumbX), rect.bottom + 10, "below");
  } else {
    sliderTooltip.show(text, anchoredX(thumbX), rect.top - 10, "above");
  }
}

/** Shows the bubble for a native <input type="range"> at its current value. */
export function showRangeTooltip(
  input: HTMLInputElement | null | undefined,
  text: string,
  pointer?: { x: number; y: number },
) {
  if (!input) {
    if (pointer) showPointerTooltip(text, pointer.x, pointer.y);
    return;
  }
  if (pointer) {
    showPointerTooltip(text, pointer.x, pointer.y);
    return;
  }
  const rect = input.getBoundingClientRect();
  if (rect.width === 0 && rect.height === 0) return;
  const min = Number(input.min || 0);
  const max = Number(input.max || 100);
  const value = Number(input.value);
  const ratio = max > min ? (value - min) / (max - min) : 0;
  showThumbTooltip(rect, ratio, text);
}

/** Shows the bubble above/below a custom control (knob etc.). */
export function showElementTooltip(element: HTMLElement | null | undefined, text: string) {
  if (!element) return;
  const rect = element.getBoundingClientRect();
  const x = anchoredX(rect.left + rect.width / 2);
  if (rect.top < 76) {
    sliderTooltip.show(text, x, rect.bottom + 10, "below");
  } else {
    sliderTooltip.show(text, x, rect.top - 10, "above");
  }
}

/** Volume is a 0..1 ratio shown as 0-100; seek controls show m:ss. */
export function formatControlTooltip(isSeek: boolean, value: number, maxValue = 1): string {
  if (isSeek) {
    const duration = Number.isFinite(maxValue) && maxValue > 0 ? maxValue : undefined;
    return formatTime(duration !== undefined ? Math.min(value, duration) : value);
  }
  return String(Math.round(value * 100));
}
