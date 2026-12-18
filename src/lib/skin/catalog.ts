// Mirrors skin-core's binding/action catalog (crates/skin-core/src/lib.rs).
// Used for the dropdowns in the skin maker.

export const TEXT_BINDINGS = [
  "track.title",
  "track.artist",
  "track.album",
  "track.fileName",
  "track.path",
  "player.status",
  "player.positionText",
  "player.durationText",
] as const;

export const BOOLEAN_BINDINGS = [
  "player.playing",
  "player.paused",
  "player.stopped",
  "player.queueEmpty",
  "player.shuffle",
  "player.eqEnabled",
  "player.repeatActive",
  "player.repeatOne",
  "player.libraryHidden",
  "player.playlistHidden",
] as const;

export const BUTTON_ACTIONS = [
  "player.togglePlay",
  "player.play",
  "player.pause",
  "player.next",
  "player.previous",
  "player.stop",
  "player.toggleShuffle",
  "player.cycleRepeat",
  "player.toggleEq",
  "ui.toggleLibrary",
  "ui.togglePlaylist",
  "ui.openLayout",
] as const;

export const SLIDER_ACTIONS = ["player.seek", "player.setVolume"] as const;
