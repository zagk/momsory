// Runtime glue between the declarative skin format and the player store:
// token resolution, binding evaluation and action dispatch.
import { formatTime } from "../format";
import { player } from "../player.svelte";
import type { SkinBundle } from "./types";

export function resolveColor(
  bundle: SkinBundle,
  token: string | undefined,
  fallback = "#ffffff",
): string {
  if (!token) return fallback;
  return bundle.skin.theme.colors[token] ?? fallback;
}

export function resolveFont(bundle: SkinBundle, token: string | undefined): string | undefined {
  if (!token) return undefined;
  return bundle.skin.theme.fonts[token];
}

export function resolveAsset(bundle: SkinBundle, key: string | undefined): string | undefined {
  if (!key) return undefined;
  const resource = bundle.skin.resources[key];
  return resource ? bundle.assets[resource.src] : undefined;
}

export function rectStyle(rect: [number, number, number, number]): string {
  return `left:${rect[0]}px;top:${rect[1]}px;width:${rect[2]}px;height:${rect[3]}px;`;
}

export function evalTextBinding(name: string): string {
  const state = player.state;
  const track = state.currentTrack;
  switch (name) {
    case "track.title":
      return track?.title ?? "";
    case "track.artist":
      return track?.artist ?? "";
    case "track.album":
      return track?.album ?? "";
    case "track.fileName":
      return track?.fileName ?? "";
    case "track.path":
      return track?.path ?? "";
    case "player.status":
      return state.status;
    case "player.positionText":
      return formatTime(player.positionMs);
    case "player.durationText":
      return formatTime(player.durationMs);
    default:
      return "";
  }
}

export function evalNumberBinding(name: string): number {
  const state = player.state;
  switch (name) {
    case "player.positionMs":
      return player.positionMs;
    case "player.durationMs":
      return player.durationMs;
    case "player.volume":
      return state.volume;
    case "player.queueLength":
      return state.queue.length;
    default:
      return 0;
  }
}

export function evalBooleanBinding(name: string): boolean {
  const state = player.state;
  switch (name) {
    case "player.playing":
      return state.status === "playing";
    case "player.paused":
      return state.status === "paused";
    case "player.stopped":
      return state.status === "stopped";
    case "player.queueEmpty":
      return state.queue.length === 0;
    case "player.shuffle":
      return state.shuffle;
    case "player.eqEnabled":
      return state.eqEnabled;
    case "player.repeatActive":
      return state.repeatMode !== "off";
    case "player.repeatOne":
      return state.repeatMode === "one";
    case "player.libraryHidden":
      return state.libraryHidden;
    case "player.playlistHidden":
      return state.playlistHidden;
    default:
      return false;
  }
}

export function runAction(name: string, value?: number, point?: { x: number; y: number }) {
  switch (name) {
    case "player.togglePlay":
      void player.togglePlay();
      break;
    case "player.play":
      if (player.state.status !== "playing") void player.togglePlay();
      break;
    case "player.pause":
      if (player.state.status === "playing") void player.togglePlay();
      break;
    case "player.next":
      void player.next();
      break;
    case "player.previous":
      void player.prev();
      break;
    case "player.stop":
      void player.stop();
      break;
    case "player.toggleShuffle":
      void player.toggleShuffle();
      break;
    case "player.cycleRepeat":
      void player.cycleRepeat();
      break;
    case "player.toggleEq":
      player.toggleEqPanel();
      break;
    case "ui.toggleLibrary":
      void player.setLibraryHidden(!player.state.libraryHidden);
      break;
    case "ui.togglePlaylist":
      void player.setPlaylistHidden(!player.state.playlistHidden);
      break;
    case "ui.openLayout":
      player.requestLayoutMenu(
        point ? point.x + 12 : window.innerWidth - 48,
        point ? point.y + 8 : 44,
      );
      break;
    case "player.seek":
      if (value !== undefined) void player.seek(value);
      break;
    case "player.setVolume":
      if (value !== undefined) player.setVolume(value);
      break;
    default:
      break;
  }
}
