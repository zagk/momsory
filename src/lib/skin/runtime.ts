// Runtime glue between the declarative skin format and the player store:
// token resolution, binding evaluation and action dispatch.
import { formatTime } from "../format";
import { canHidePlaylist } from "../layout";
import { player } from "../player.svelte";
import type { SkinBundle } from "./types";

export function resolveColor(
  bundle: SkinBundle,
  token: string | undefined,
  fallback = "#ffffff",
): string {
  if (!token) return fallback;
  return (
    bundle.skin.theme.colors[token] ??
    (isCssColorLiteral(token) ? token.trim() : fallback)
  );
}

function isCssColorLiteral(value: string): boolean {
  const trimmed = value.trim();
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    return [3, 4, 6, 8].includes(hex.length) && /^[0-9a-f]+$/i.test(hex);
  }
  return (
    (trimmed.startsWith("rgb(") || trimmed.startsWith("rgba(")) &&
    trimmed.endsWith(")")
  );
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
    case "player.statusLabel":
      if (state.status === "playing") return "재생 중";
      if (state.status === "paused") return "일시정지";
      return track ? "정지" : "대기";
    case "player.positionText":
      return formatTime(player.positionMs);
    case "player.durationText":
      return formatTime(player.durationMs);
    case "player.volumeText":
      return String(Math.round(state.volume * 100));
    case "track.artistAlbum": {
      if (!track) return "";
      const artist = track.artist ?? "알 수 없는 아티스트";
      return track.album ? `${artist} • ${track.album}` : artist;
    }
    case "track.location": {
      if (!track) return "";
      const parts = track.relativePath.split("/");
      const file = parts.pop() ?? track.fileName;
      return parts.length > 0 ? `${parts.join(" / ")}/${file}` : file;
    }
    case "track.format": {
      if (!track) return "";
      const dot = track.fileName.lastIndexOf(".");
      return dot >= 0 ? track.fileName.slice(dot + 1).toUpperCase() : "";
    }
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
    case "player.eqOpen":
      return player.eqOpen;
    case "player.replayGainActive":
      return state.replayGain !== "off";
    case "player.hasTrack":
      return state.currentTrack !== null;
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
    case "player.toggleMute":
      player.toggleMute();
      break;
    case "player.cycleReplayGain":
      void player.cycleReplayGain();
      break;
    case "ui.toggleLibrary":
      void player.setLibraryHidden(!player.state.libraryHidden);
      break;
    case "ui.togglePlaylist":
      if (!canHidePlaylist(player.state.layout)) break;
      void player.setPlaylistHidden(!player.state.playlistHidden);
      break;
    case "ui.openLayout":
      if (player.layoutMenuRequest) {
        player.closeLayoutMenu();
        break;
      }
      player.requestLayoutMenu(
        point ? point.x : window.innerWidth - 48,
        point ? point.y : 44,
      );
      break;
    case "ui.openOptions":
      player.openOptions();
      break;
    case "window.minimize":
      void player.minimizeWindow();
      break;
    case "window.close":
      void player.closeWindow();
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
