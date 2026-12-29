//! Native visualizer plugin host.
//!
//! The web build runs visualizer plugins inside a dedicated Web Worker: the
//! worker calls `onFrame(data)` and returns a list of canvas draw commands
//! which the main thread replays on a 2D canvas. The native GPUI build has no
//! WebView, so this module hosts the same plugin contract natively:
//!
//! * [`VisualizerHost`] evaluates the plugin source in Boa (a pure-Rust JS
//!   engine, no C toolchain, no browser) with tight loop/recursion/stack limits
//!   and a no-op `console`, then calls `JSON.stringify(onFrame(data))` once per
//!   frame. The plugin's return value never touches the host outside the JSON
//!   string, which is parsed into a bounded [`VisualizerCommand`] list.
//!   A small JS shim provides Web Worker timer APIs (`setTimeout`,
//!   `setInterval`, `clearTimeout`, `clearInterval`, `queueMicrotask`) and
//!   `performance.now()`: due callbacks run in the worker thread right before
//!   each `onFrame` using the frame clock (`data.time`), with bounded timers
//!   ([`MAX_TIMERS`] active) and callbacks ([`MAX_TIMER_CALLBACKS_PER_FRAME`]
//!   per frame, intervals clamped to ≥ 4 ms), a `self` alias for `globalThis`,
//!   `atob`/`btoa` (Latin-1), UTF-8 `TextEncoder`/`TextDecoder` (`fatal`,
//!   `ignoreBOM`, BOM stripping), `structuredClone` (primitives, arrays,
//!   plain objects, Date/RegExp/Map/Set, ArrayBuffer and typed arrays) and a
//!   Web Worker message channel: `self.postMessage(message)` queues a
//!   `structuredClone`d message for the host, while host→worker messages sit
//!   in a bounded inbox and are delivered to `self.onmessage` /
//!   `addEventListener("message", fn)` handlers as `{ type: "message", data }`
//!   events (up to [`MAX_MESSAGE_CALLBACKS_PER_FRAME`] per frame/wake-up, FIFO,
//!   `removeEventListener` supported). A throwing timer callback or message
//!   handler fails the frame like a throwing `onFrame`. The GPUI UI tick
//!   drains worker→host messages and consumes `{ "type": "notice", "text" }`
//!   ([`parse_visualizer_notice`], trimmed 1–[`MAX_VISUALIZER_NOTICE_CHARS`]
//!   chars; the last valid notice in a tick becomes the bottom notice, a
//!   worker failure notice still wins); all other messages are ignored.
//!   `fetch(input, init)` returns a Promise for a Response-like object with
//!   `text()` / `json()` / `arrayBuffer()` / `bytes()` / `clone()`:
//!   `data:` URLs resolve immediately; `http(s)://` GETs are executed on
//!   background `momsory-viz-fetch` threads ([`remote_themes::http_get_response`],
//!   [`MAX_FETCH_BYTES`] cap, up to [`MAX_PENDING_FETCHES`] in flight) and
//!   resolved between frames, and are rejected unless
//!   [`VISUALIZER_FETCH_ENV`] is `1|true|yes|on`. Promise jobs run after every
//!   frame/timer/message evaluation, so `.then` chains take effect on the next
//!   `onFrame`.
//!   There is still no storage or DOM/Canvas surface (`onFrame` draws by
//!   returning commands).
//! * [`paint_visualizer`] replays those commands with GPUI painting primitives
//!   (quads, paths, shaped text) inside the rect of the skin's `Spectrum`
//!   element, so activating a visualizer plugin in the Plugin Market replaces
//!   the built-in spectrum bars with the plugin output (and falls back to the
//!   built-in bars when the plugin fails to load or throws).
//!
//! Supported commands match `src/components/VisualizerCanvas.svelte`:
//! `rect`, `vgradient`, `circle`, `ring`, `line`, `polyline`, `text`.

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use boa_engine::{Context, Source};
use gpui_kit::*;
use serde_json::Value;

use crate::skin_render::{lerp_color, parse_css_color};

/// Maximum number of draw commands executed per frame (same as the web host).
pub const MAX_COMMANDS: usize = 512;
/// Maximum number of coordinate pairs in a `polyline` command.
pub const MAX_POLYLINE_POINTS: usize = 64;
/// Maximum number of characters painted by a `text` command.
pub const MAX_TEXT_CHARS: usize = 200;
/// Maximum characters of a `{ "type": "notice", "text" }` worker→host message.
pub const MAX_VISUALIZER_NOTICE_CHARS: usize = 200;

/// Parses a visualizer plugin `self.postMessage` notice:
/// `{ "type": "notice", "text": "<trimmed 1..=200 chars>" }`. Other message
/// types, non-string/blank text and overlong text return `None` (ignored).
pub fn parse_visualizer_notice(message: &Value) -> Option<String> {
    if message.get("type").and_then(Value::as_str) != Some("notice") {
        return None;
    }
    let text = message.get("text").and_then(Value::as_str)?.trim();
    if text.is_empty() || text.chars().count() > MAX_VISUALIZER_NOTICE_CHARS {
        return None;
    }
    Some(text.to_string())
}
/// Loop iterations allowed per JS call frame and frame evaluation.
pub const LOOP_ITERATION_LIMIT: u64 = 1_000_000;
/// JS recursion limit for plugin code.
pub const RECURSION_LIMIT: usize = 64;
/// JS value stack limit for plugin code (bytes).
pub const STACK_SIZE_LIMIT: usize = 256 * 1024;
/// Maximum simultaneously active JS timers (`setTimeout` / `setInterval`).
pub const MAX_TIMERS: usize = 64;
/// Maximum timer callbacks executed before one `onFrame` call.
pub const MAX_TIMER_CALLBACKS_PER_FRAME: usize = 32;
/// Shortest interval accepted by `setInterval` (and the reschedule delay of
/// repeating timers), in milliseconds.
pub const MIN_INTERVAL_MS: u64 = 4;
/// Maximum host→worker messages waiting for a handler (`enqueue_message` /
/// `VisualizerWorker::send_message`; further messages are rejected).
pub const MAX_INBOX_MESSAGES: usize = 64;
/// Maximum worker→host messages queued by `self.postMessage` between host
/// drains; extra messages are dropped.
pub const MAX_OUTGOING_MESSAGES: usize = 64;
/// Maximum message events dispatched before one `onFrame` call (and per
/// worker wake-up); the rest stay queued for the next frame.
pub const MAX_MESSAGE_CALLBACKS_PER_FRAME: usize = 32;
/// Maximum response body accepted by the visualizer `fetch` shim, in bytes.
pub const MAX_FETCH_BYTES: usize = 2 * 1024 * 1024;
/// Maximum simultaneously pending `fetch()` promises per plugin.
pub const MAX_PENDING_FETCHES: usize = 16;
/// Environment flag enabling HTTP(S) `fetch` from visualizer plugins
/// (`1|true|yes|on`); `data:` URLs work regardless.
pub const VISUALIZER_FETCH_ENV: &str = "MOMSORY_GPUI_VISUALIZER_FETCH";
/// While HTTP fetches are in flight the worker polls their result channel at
/// least this often.
pub const FETCH_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// JS shim evaluated before the plugin source: a no-op `console`, the Web
/// Worker timer functions and `performance.now()`. Timer callbacks are queued
/// in JS and only run when [`TIMER_ADVANCE_CALL`] advances the frame clock
/// from Rust; they never spawn threads or touch the host UI.
const VISUALIZER_SHIM: &str = r#"
var console = { log: function(){}, info: function(){}, warn: function(){}, error: function(){}, debug: function(){} };
var __momsoryTimers = [];
var __momsoryTimerSeq = 1;
var __momsoryTimerNow = 0;
var performance = { now: function () { return __momsoryTimerNow; } };
function __momsoryCompact() {
  var kept = [];
  for (var i = 0; i < __momsoryTimers.length; i++) {
    if (__momsoryTimers[i].active) kept.push(__momsoryTimers[i]);
  }
  __momsoryTimers = kept;
  return __momsoryTimers.length;
}
function setTimeout(fn, delay) {
  if (typeof fn !== "function") return 0;
  if (__momsoryTimers.length >= __MAX_TIMERS__ && __momsoryCompact() >= __MAX_TIMERS__) return 0;
  var wait = Number(delay);
  if (!isFinite(wait) || wait < 0) wait = 0;
  var args = Array.prototype.slice.call(arguments, 2);
  var id = __momsoryTimerSeq++;
  __momsoryTimers.push({ id: id, fn: fn, args: args, delay: wait, due: __momsoryTimerNow + wait, repeat: false, active: true });
  return id;
}
function setInterval(fn, delay) {
  if (typeof fn !== "function") return 0;
  if (__momsoryTimers.length >= __MAX_TIMERS__ && __momsoryCompact() >= __MAX_TIMERS__) return 0;
  var wait = Number(delay);
  if (!isFinite(wait) || wait < __MIN_INTERVAL_MS__) wait = __MIN_INTERVAL_MS__;
  var args = Array.prototype.slice.call(arguments, 2);
  var id = __momsoryTimerSeq++;
  __momsoryTimers.push({ id: id, fn: fn, args: args, delay: wait, due: __momsoryTimerNow + wait, repeat: true, active: true });
  return id;
}
function clearTimeout(id) {
  for (var i = 0; i < __momsoryTimers.length; i++) {
    if (__momsoryTimers[i].id === id) __momsoryTimers[i].active = false;
  }
}
function clearInterval(id) { clearTimeout(id); }
function queueMicrotask(fn) { if (typeof fn === "function") setTimeout(fn, 0); }
function __momsoryNextDue() {
  var best = -1;
  for (var i = 0; i < __momsoryTimers.length; i++) {
    var timer = __momsoryTimers[i];
    if (timer.active && (best < 0 || timer.due < best)) best = timer.due;
  }
  return best;
}
function __momsoryAdvance(nowMs) {
  if (nowMs > __momsoryTimerNow) __momsoryTimerNow = nowMs;
  var due = [];
  for (var i = 0; i < __momsoryTimers.length; i++) {
    var timer = __momsoryTimers[i];
    if (timer.active && timer.due <= __momsoryTimerNow) due.push(timer);
  }
  if (due.length > 1) {
    due.sort(function (a, b) { return a.due - b.due || a.id - b.id; });
  }
  var fired = 0;
  for (var j = 0; j < due.length && fired < __MAX_CALLBACKS__; j++) {
    var current = due[j];
    if (!current.active) continue;
    fired++;
    if (current.repeat) {
      current.due = __momsoryTimerNow + current.delay;
    } else {
      current.active = false;
    }
    current.fn.apply(undefined, current.args);
  }
  __momsoryCompact();
}
var self = globalThis;
var __b64chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
function btoa(input) {
  var text = String(input);
  var out = "";
  for (var i = 0; i < text.length; i += 3) {
    var c0 = text.charCodeAt(i);
    var c1 = i + 1 < text.length ? text.charCodeAt(i + 1) : -1;
    var c2 = i + 2 < text.length ? text.charCodeAt(i + 2) : -1;
    if (c0 > 255 || c1 > 255 || c2 > 255) {
      throw new Error("InvalidCharacterError: btoa input must be Latin-1");
    }
    var triple = (c0 << 16) | ((c1 < 0 ? 0 : c1) << 8) | (c2 < 0 ? 0 : c2);
    out += __b64chars.charAt((triple >> 18) & 63);
    out += __b64chars.charAt((triple >> 12) & 63);
    out += c1 < 0 ? "=" : __b64chars.charAt((triple >> 6) & 63);
    out += c2 < 0 ? "=" : __b64chars.charAt(triple & 63);
  }
  return out;
}
function atob(input) {
  var text = String(input).replace(/[\t\n\f\r ]+/g, "");
  if (text.length % 4 === 1) throw new Error("InvalidCharacterError: invalid base64 length");
  var pad = 0;
  if (text.length >= 2 && text.charAt(text.length - 2) === "=") pad = 2;
  else if (text.length >= 1 && text.charAt(text.length - 1) === "=") pad = 1;
  var out = "";
  var buffer = 0;
  var bits = 0;
  for (var i = 0; i < text.length; i++) {
    var ch = text.charAt(i);
    if (ch === "=") {
      if (i < text.length - pad) throw new Error("InvalidCharacterError: unexpected padding");
      continue;
    }
    var value = __b64chars.indexOf(ch);
    if (value < 0) throw new Error("InvalidCharacterError: invalid base64 character");
    buffer = (buffer << 6) | value;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += String.fromCharCode((buffer >> bits) & 255);
    }
  }
  return out;
}
function __utf8Encode(text) {
  var bytes = [];
  for (var i = 0; i < text.length; i++) {
    var code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      if (i + 1 < text.length) {
        var next = text.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
          i++;
        } else {
          code = 0xfffd;
        }
      } else {
        code = 0xfffd;
      }
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      code = 0xfffd;
    }
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    else if (code < 0x10000) bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    else bytes.push(0xf0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
  }
  return new Uint8Array(bytes);
}
function TextEncoder() {}
TextEncoder.prototype.encoding = "utf-8";
TextEncoder.prototype.encode = function (input) {
  return __utf8Encode(input === undefined ? "" : String(input));
};
function TextDecoder(label, options) {
  var normalized = String(label === undefined ? "utf-8" : label).trim().toLowerCase();
  if (normalized !== "utf-8" && normalized !== "utf8" && normalized !== "unicode-1-1-utf-8") {
    throw new RangeError("Unsupported encoding: " + label);
  }
  this.encoding = "utf-8";
  this.fatal = !!(options && options.fatal);
  this.ignoreBOM = !!(options && options.ignoreBOM);
}
TextDecoder.prototype.decode = function (input) {
  if (input === undefined) return "";
  var bytes = input instanceof Uint8Array
    ? input
    : input instanceof ArrayBuffer
      ? new Uint8Array(input)
      : new Uint8Array(input.buffer, input.byteOffset || 0, input.byteLength);
  var out = "";
  var i = 0;
  if (!this.ignoreBOM && bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) i = 3;
  while (i < bytes.length) {
    var b0 = bytes[i];
    var cp = 0xfffd;
    var need = 0;
    var ok = true;
    if (b0 < 0x80) cp = b0;
    else if (b0 >= 0xc2 && b0 <= 0xdf) { cp = b0 & 31; need = 1; }
    else if (b0 >= 0xe0 && b0 <= 0xef) { cp = b0 & 15; need = 2; }
    else if (b0 >= 0xf0 && b0 <= 0xf4) { cp = b0 & 7; need = 3; }
    else ok = false;
    if (ok && need > 0) {
      if (i + need >= bytes.length) ok = false;
      for (var k = 1; ok && k <= need; k++) {
        var bk = bytes[i + k];
        if ((bk & 0xc0) !== 0x80) { ok = false; break; }
        cp = (cp << 6) | (bk & 63);
      }
    }
    var consumed = 1;
    if (ok && need > 0) {
      if ((need === 2 && cp < 0x800) || (need === 3 && (cp < 0x10000 || cp > 0x10ffff)) ||
          (cp >= 0xd800 && cp <= 0xdfff)) ok = false;
      if (ok) consumed = need + 1;
    }
    if (!ok) {
      if (this.fatal) throw new TypeError("Invalid UTF-8 sequence");
      cp = 0xfffd;
      consumed = 1;
    }
    if (cp > 0xffff) {
      cp -= 0x10000;
      out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 1023));
    } else {
      out += String.fromCharCode(cp);
    }
    i += consumed;
  }
  return out;
};
function structuredClone(value) {
  if (value === null) return null;
  var kind = typeof value;
  if (kind === "function") throw new Error("DataCloneError: function cannot be cloned");
  if (kind !== "object") return value;
  if (value instanceof ArrayBuffer) return value.slice(0);
  if (ArrayBuffer.isView(value)) {
    if (value instanceof Uint8Array) return new Uint8Array(value);
    if (value instanceof Uint16Array) return new Uint16Array(value);
    if (value instanceof Uint32Array) return new Uint32Array(value);
    if (value instanceof Int8Array) return new Int8Array(value);
    if (value instanceof Int16Array) return new Int16Array(value);
    if (value instanceof Int32Array) return new Int32Array(value);
    if (value instanceof Float32Array) return new Float32Array(value);
    if (value instanceof Float64Array) return new Float64Array(value);
    return new DataView(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
  }
  if (value instanceof Date) return new Date(value.getTime());
  if (value instanceof RegExp) return new RegExp(value.source, value.flags);
  if (value instanceof Map) {
    var map = new Map();
    value.forEach(function (v, k) { map.set(structuredClone(k), structuredClone(v)); });
    return map;
  }
  if (value instanceof Set) {
    var set = new Set();
    value.forEach(function (v) { set.add(structuredClone(v)); });
    return set;
  }
  if (Array.isArray(value)) {
    var arr = [];
    for (var a = 0; a < value.length; a++) arr.push(structuredClone(value[a]));
    arr.length = value.length;
    return arr;
  }
  var proto = Object.getPrototypeOf(value);
  if (proto !== Object.prototype && proto !== null) throw new Error("DataCloneError: unsupported object");
  var out = {};
  var keys = Object.keys(value);
  for (var j = 0; j < keys.length; j++) out[keys[j]] = structuredClone(value[keys[j]]);
  return out;
}
var __momsoryInbox = [];
var __momsoryOutbox = [];
var __momsoryMessageListeners = [];
function addEventListener(type, listener) {
  if (type !== "message" || typeof listener !== "function") return;
  if (__momsoryMessageListeners.indexOf(listener) < 0) __momsoryMessageListeners.push(listener);
}
function removeEventListener(type, listener) {
  if (type !== "message") return;
  for (var i = __momsoryMessageListeners.length - 1; i >= 0; i--) {
    if (__momsoryMessageListeners[i] === listener) __momsoryMessageListeners.splice(i, 1);
  }
}
function postMessage(message) {
  if (__momsoryOutbox.length >= __MAX_OUTBOX__) return;
  // Snapshot at post time like the structured clone in a real Worker: later
  // mutation of the object must not change the queued message.
  __momsoryOutbox.push(structuredClone(message));
}
function __momsoryDeliver(messageJson) {
  if (__momsoryInbox.length >= __MAX_INBOX__) return false;
  __momsoryInbox.push(JSON.parse(messageJson));
  return true;
}
function __momsoryPendingMessages() { return __momsoryInbox.length; }
function __momsoryTakeOutbox() {
  var messages = __momsoryOutbox;
  __momsoryOutbox = [];
  return JSON.stringify(messages);
}
function __momsoryDispatch() {
  var delivered = 0;
  while (__momsoryInbox.length > 0 && delivered < __MAX_MESSAGES__) {
    var data = __momsoryInbox.shift();
    delivered++;
    var event = { type: "message", data: data, target: self, currentTarget: self, origin: "", lastEventId: "", source: null, ports: [] };
    var handler = self.onmessage;
    if (typeof handler === "function") handler.call(self, event);
    var listeners = __momsoryMessageListeners.slice();
    for (var i = 0; i < listeners.length; i++) listeners[i].call(self, event);
  }
  return delivered;
}
var __momsoryFetchSeq = 1;
var __momsoryFetchPending = {};
var __momsoryFetchQueue = [];
function __bytesFromBase64(text) {
  var raw = atob(text);
  var bytes = new Uint8Array(raw.length);
  for (var i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i) & 255;
  return bytes;
}
function __momsoryResponse(url, status, statusText, bytes) {
  var used = false;
  function consume(reader) {
    return new Promise(function (resolve, reject) {
      if (used) {
        reject(new TypeError("Failed to execute body reader: body already consumed"));
        return;
      }
      used = true;
      try {
        resolve(reader());
      } catch (error) {
        reject(error);
      }
    });
  }
  function decodeText() { return new TextDecoder("utf-8").decode(bytes); }
  return {
    url: url,
    status: status,
    ok: status >= 200 && status < 300,
    statusText: statusText || "",
    get bodyUsed() { return used; },
    text: function () { return consume(decodeText); },
    json: function () { return consume(function () { return JSON.parse(decodeText()); }); },
    arrayBuffer: function () { return consume(function () { return bytes.slice().buffer; }); },
    bytes: function () { return consume(function () { return bytes.slice(); }); },
    clone: function () {
      if (used) throw new TypeError("Failed to execute 'clone': body already consumed");
      return __momsoryResponse(url, status, statusText, bytes.slice());
    }
  };
}
function fetch(input, init) {
  var url = typeof input === "string" ? input : (input && typeof input.url === "string" ? input.url : String(input));
  if (init && init.method !== undefined && String(init.method).toUpperCase() !== "GET") {
    return Promise.reject(new TypeError("visualizer fetch supports GET only"));
  }
  if (/^data:/i.test(url)) {
    try {
      var comma = url.indexOf(",");
      if (comma < 0) throw new TypeError("invalid data URL");
      var meta = url.slice(5, comma);
      var payload = url.slice(comma + 1);
      var bytes = /;base64$/i.test(meta)
        ? __bytesFromBase64(payload)
        : new TextEncoder().encode(decodeURIComponent(payload));
      return Promise.resolve(__momsoryResponse(url, 200, "OK", bytes));
    } catch (error) {
      return Promise.reject(error);
    }
  }
  if (!/^https?:\/\//i.test(url)) {
    return Promise.reject(new TypeError("visualizer fetch: unsupported URL scheme"));
  }
  if (Object.keys(__momsoryFetchPending).length >= __MAX_FETCHES__) {
    return Promise.reject(new TypeError("visualizer fetch: too many pending requests"));
  }
  return new Promise(function (resolve, reject) {
    var id = __momsoryFetchSeq++;
    __momsoryFetchPending[id] = { resolve: resolve, reject: reject, url: url };
    __momsoryFetchQueue.push(id);
  });
}
function __momsoryTakeFetchQueue() {
  var out = [];
  while (__momsoryFetchQueue.length > 0) {
    var id = __momsoryFetchQueue.shift();
    if (__momsoryFetchPending[id]) out.push({ id: id, url: __momsoryFetchPending[id].url });
  }
  return JSON.stringify(out);
}
function __momsoryFetchPendingCount() { return Object.keys(__momsoryFetchPending).length; }
function __momsoryResolveFetch(id, payloadJson) {
  var entry = __momsoryFetchPending[id];
  if (!entry) return false;
  delete __momsoryFetchPending[id];
  var payload = JSON.parse(payloadJson);
  if (payload.error) {
    entry.reject(new TypeError("fetch failed: " + payload.error));
    return true;
  }
  entry.resolve(__momsoryResponse(
    entry.url,
    payload.status,
    payload.statusText,
    __bytesFromBase64(payload.body || "")
  ));
  return true;
}
"#;

/// The shim with the Rust-side timer limits substituted.
fn visualizer_shim() -> String {
    VISUALIZER_SHIM
        .replace("__MAX_TIMERS__", &MAX_TIMERS.to_string())
        .replace("__MIN_INTERVAL_MS__", &MIN_INTERVAL_MS.to_string())
        .replace(
            "__MAX_CALLBACKS__",
            &MAX_TIMER_CALLBACKS_PER_FRAME.to_string(),
        )
        .replace("__MAX_INBOX__", &MAX_INBOX_MESSAGES.to_string())
        .replace("__MAX_OUTBOX__", &MAX_OUTGOING_MESSAGES.to_string())
        .replace(
            "__MAX_MESSAGES__",
            &MAX_MESSAGE_CALLBACKS_PER_FRAME.to_string(),
        )
        .replace("__MAX_FETCHES__", &MAX_PENDING_FETCHES.to_string())
}

/// Prefix of the per-frame evaluation: advances the JS timer clock to the
/// frame time (milliseconds) so due timer callbacks run before `onFrame`.
const TIMER_ADVANCE_CALL: &str = "__momsoryAdvance(";
/// Reference size the plugin draws against (the skin `Spectrum` host size).
pub const DESIGN_WIDTH: f32 = 200.0;
pub const DESIGN_HEIGHT: f32 = 78.0;
/// How long [`VisualizerWorker::start`] waits for the plugin script to load.
pub const WORKER_INIT_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a single `onFrame` call may take before the host abandons the
/// worker and falls back to the built-in spectrum bars.
pub const WORKER_FRAME_TIMEOUT: Duration = Duration::from_millis(1200);

/// One parsed draw command returned by a visualizer plugin.
#[derive(Clone, Debug, PartialEq)]
pub enum VisualizerCommand {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        fill: String,
        radius: f32,
    },
    VGradient {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        top: String,
        bottom: String,
        radius: f32,
    },
    Circle {
        x: f32,
        y: f32,
        radius: f32,
        fill: String,
    },
    Ring {
        x: f32,
        y: f32,
        radius: f32,
        stroke: String,
        line_width: f32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: String,
        line_width: f32,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        stroke: String,
        line_width: f32,
    },
    Text {
        text: String,
        x: f32,
        y: f32,
        font: String,
        fill: String,
        align: TextCommandAlign,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextCommandAlign {
    Left,
    Center,
    Right,
}

/// Per-frame input handed to the plugin's `onFrame(data)`.
#[derive(Clone, Debug)]
pub struct VisualizerFrame {
    pub bars: [f32; 32],
    pub width: f32,
    pub height: f32,
    pub dpr: f32,
    pub playing: bool,
    pub time: f64,
}

impl VisualizerFrame {
    /// Serializes the frame data as the JS object literal passed to `onFrame`.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(320);
        out.push_str("{\"bars\":[");
        for (index, value) in self.bars.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let value = if value.is_finite() { *value } else { 0.0 };
            out.push_str(&format!("{value:.5}"));
        }
        let time = if self.time.is_finite() {
            self.time
        } else {
            0.0
        };
        out.push_str(&format!(
            "],\"width\":{:.2},\"height\":{:.2},\"dpr\":{:.2},\"playing\":{},\"time\":{time:.4}}}",
            self.width, self.height, self.dpr, self.playing
        ));
        out
    }
}

/// A Boa-backed visualizer plugin instance.
pub struct VisualizerHost {
    context: Context,
    fetch_tx: Sender<(u32, String)>,
    fetch_rx: Receiver<(u32, String)>,
    fetch_enabled: bool,
}

impl VisualizerHost {
    /// Creates a fresh JS context, installs a no-op `console`, evaluates the
    /// plugin source, and verifies that it defined `onFrame`. HTTP(S) `fetch`
    /// is enabled only when [`VISUALIZER_FETCH_ENV`] is truthy.
    #[allow(dead_code)]
    pub fn new(script: &str) -> Result<Self, String> {
        let allow_network = fetch_env_enabled(std::env::var(VISUALIZER_FETCH_ENV).ok().as_deref());
        Self::new_with_fetch(script, allow_network)
    }

    /// Like [`VisualizerHost::new`], with an explicit policy for HTTP(S)
    /// `fetch` (`data:` URLs always work; network requests are rejected when
    /// `allow_network` is false).
    pub fn new_with_fetch(script: &str, allow_network: bool) -> Result<Self, String> {
        let mut context = Context::default();
        {
            let limits = context.runtime_limits_mut();
            limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
            limits.set_recursion_limit(RECURSION_LIMIT);
            limits.set_stack_size_limit(STACK_SIZE_LIMIT);
        }
        // Web Workers have a console, timers and performance.now(); give
        // plugins the same sandboxed surface so logging/timers never fail on
        // an undefined global.
        context
            .eval(Source::from_bytes(visualizer_shim().as_bytes()))
            .map_err(|error| format!("visualizer shim error: {error}"))?;
        context
            .eval(Source::from_bytes(script.as_bytes()))
            .map_err(|error| format!("visualizer script error: {error}"))?;
        let kind = context
            .eval(Source::from_bytes("typeof onFrame"))
            .map_err(|error| format!("visualizer script error: {error}"))?;
        let is_function = kind
            .as_string()
            .map(|text| text.to_std_string_escaped() == "function")
            .unwrap_or(false);
        if !is_function {
            return Err("visualizer script must define onFrame(data)".to_string());
        }
        let (fetch_tx, fetch_rx) = mpsc::channel();
        Ok(Self {
            context,
            fetch_tx,
            fetch_rx,
            fetch_enabled: allow_network,
        })
    }

    /// Evaluates one `__momsoryAdvance(now_ms)` call: runs due timer
    /// callbacks (and `queueMicrotask` callbacks) up to the per-frame cap.
    pub fn advance_timers(&mut self, now_ms: f64) -> Result<(), String> {
        let now_ms = if now_ms.is_finite() {
            now_ms.clamp(0.0, 1.0e12)
        } else {
            0.0
        };
        self.context
            .eval(Source::from_bytes(
                format!("{TIMER_ADVANCE_CALL}{now_ms:.3});").as_bytes(),
            ))
            .map_err(|error| format!("timer callback failed: {error}"))?;
        self.run_pending_jobs()
    }

    /// Runs queued promise jobs (`.then`/`.catch`/`await` continuations) until
    /// the job queue is empty.
    fn run_pending_jobs(&mut self) -> Result<(), String> {
        self.context
            .run_jobs()
            .map_err(|error| format!("promise job failed: {error}"))
    }

    /// Time until the earliest active timer is due (`None` when no timers are
    /// scheduled); 0 when one is already due.
    pub fn next_timer_wait(&mut self, now_ms: f64) -> Option<Duration> {
        let due = self
            .context
            .eval(Source::from_bytes(b"__momsoryNextDue()"))
            .ok()?
            .as_number()?;
        if !due.is_finite() || due < 0.0 {
            return None;
        }
        let wait_ms = due - now_ms;
        if wait_ms <= 0.0 {
            Some(Duration::ZERO)
        } else {
            Some(Duration::from_secs_f64(wait_ms / 1000.0))
        }
    }

    /// Runs pending timer callbacks for `frame.time` (clock is monotonic, so
    /// real-time worker ticks that already advanced the clock are kept),
    /// dispatches up to [`MAX_MESSAGE_CALLBACKS_PER_FRAME`] queued host→worker
    /// messages and then calls `onFrame(data)` in the plugin context, parsing
    /// its command list.
    pub fn frame(&mut self, frame: &VisualizerFrame) -> Result<Vec<VisualizerCommand>, String> {
        let now_ms = if frame.time.is_finite() {
            frame.time.clamp(0.0, 1.0e9) * 1000.0
        } else {
            0.0
        };
        self.advance_timers(now_ms)?;
        self.dispatch_messages()?;
        let code = format!(
            "JSON.stringify(typeof onFrame === 'function' ? onFrame({}) : [])",
            frame.to_json()
        );
        let value = self
            .context
            .eval(Source::from_bytes(code.as_bytes()))
            .map_err(|error| format!("onFrame failed: {error}"))?;
        let Some(text) = value.as_string().map(|text| text.to_std_string_escaped()) else {
            return Err("onFrame must return an array of commands".to_string());
        };
        let parsed: Value = serde_json::from_str(&text)
            .map_err(|error| format!("onFrame returned non-JSON commands: {error}"))?;
        let commands = parse_commands(&parsed);
        // Promise continuations scheduled by onFrame (data: fetches, then
        // handlers) finish before the next frame so their state is visible.
        self.run_pending_jobs()?;
        Ok(commands)
    }

    /// Queues one host→worker message for the plugin's `self.onmessage` /
    /// `addEventListener("message", ...)` handlers. Returns an error when the
    /// inbox is full ([`MAX_INBOX_MESSAGES`]) or the value cannot be
    /// serialized; the message stays queued until [`Self::dispatch_messages`]
    /// (or [`Self::frame`]) runs.
    pub fn enqueue_message(&mut self, message: &Value) -> Result<(), String> {
        let json = serde_json::to_string(message)
            .map_err(|error| format!("visualizer message is not JSON: {error}"))?;
        let literal = serde_json::to_string(&json)
            .map_err(|error| format!("visualizer message is not JSON: {error}"))?;
        let accepted = self
            .context
            .eval(Source::from_bytes(
                format!("__momsoryDeliver({literal})").as_bytes(),
            ))
            .map_err(|error| format!("message queue failed: {error}"))?
            .as_boolean()
            .unwrap_or(false);
        if accepted {
            Ok(())
        } else {
            Err(format!(
                "visualizer message inbox is full ({MAX_INBOX_MESSAGES} queued)"
            ))
        }
    }

    /// Delivers up to [`MAX_MESSAGE_CALLBACKS_PER_FRAME`] queued messages in
    /// FIFO order (calling `self.onmessage` and then registered `message`
    /// listeners with `{ type: "message", data }`), returning how many were
    /// dispatched. A throwing handler fails with `message handler failed`.
    pub fn dispatch_messages(&mut self) -> Result<usize, String> {
        let delivered = self
            .context
            .eval(Source::from_bytes(b"__momsoryDispatch()"))
            .map_err(|error| format!("message handler failed: {error}"))?;
        self.run_pending_jobs()?;
        Ok(delivered
            .as_number()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as usize)
            .unwrap_or(0))
    }

    /// Number of queued host→worker messages not yet dispatched.
    #[allow(dead_code)]
    pub fn pending_messages(&mut self) -> usize {
        self.context
            .eval(Source::from_bytes(b"__momsoryPendingMessages()"))
            .ok()
            .and_then(|value| value.as_number())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as usize)
            .unwrap_or(0)
    }

    /// Drains the messages the plugin posted with `self.postMessage(...)`
    /// since the previous call (up to [`MAX_OUTGOING_MESSAGES`] are kept
    /// between drains; messages are `structuredClone`d snapshots at post time).
    pub fn take_outgoing_messages(&mut self) -> Vec<Value> {
        self.context
            .eval(Source::from_bytes(b"__momsoryTakeOutbox()"))
            .ok()
            .and_then(|value| value.as_string())
            .and_then(|text| serde_json::from_str(&text.to_std_string_escaped()).ok())
            .unwrap_or_default()
    }

    /// Number of `fetch()` promises still pending (queued, in flight on a
    /// background thread, or waiting for their `.then` jobs).
    pub fn pending_fetches(&mut self) -> usize {
        self.context
            .eval(Source::from_bytes(b"__momsoryFetchPendingCount()"))
            .ok()
            .and_then(|value| value.as_number())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value as usize)
            .unwrap_or(0)
    }

    /// Moves queued `fetch()` requests out of JS: HTTP(S) URLs spawn a
    /// `momsory-viz-fetch` thread (or reject immediately when network fetch is
    /// disabled) and `data:` URLs were already resolved by the shim. Returns
    /// how many promises were rejected synchronously.
    fn start_pending_fetches(&mut self) -> Result<usize, String> {
        let queued = self
            .context
            .eval(Source::from_bytes(b"__momsoryTakeFetchQueue()"))
            .map_err(|error| format!("fetch queue failed: {error}"))?;
        let Some(text) = queued.as_string().map(|text| text.to_std_string_escaped()) else {
            return Ok(0);
        };
        let requests: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        let mut rejected = 0;
        for request in requests {
            let Some(id) = request
                .get("id")
                .and_then(Value::as_u64)
                .map(|id| id as u32)
            else {
                continue;
            };
            let url = request
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !self.fetch_enabled {
                self.resolve_fetch_payload(
                    id,
                    &json_error("network fetch is disabled (set MOMSORY_GPUI_VISUALIZER_FETCH=1)"),
                )?;
                rejected += 1;
                continue;
            }
            let tx = self.fetch_tx.clone();
            let spawned = std::thread::Builder::new()
                .name("momsory-viz-fetch".to_string())
                .spawn(move || {
                    let payload = fetch_payload(&url);
                    let _ = tx.send((id, payload));
                });
            if let Err(error) = spawned {
                self.resolve_fetch_payload(
                    id,
                    &json_error(&format!("fetch thread failed: {error}")),
                )?;
                rejected += 1;
            }
        }
        Ok(rejected)
    }

    fn resolve_fetch_payload(&mut self, id: u32, payload: &str) -> Result<(), String> {
        let literal = serde_json::to_string(payload)
            .map_err(|error| format!("fetch payload failed: {error}"))?;
        self.context
            .eval(Source::from_bytes(
                format!("__momsoryResolveFetch({id}, {literal})").as_bytes(),
            ))
            .map_err(|error| format!("fetch resolve failed: {error}"))?;
        Ok(())
    }

    /// Starts queued fetches, settles completed background results, runs the
    /// resulting promise jobs (whose continuations may queue further fetches)
    /// and returns how many fetch promises were settled by this call. Never
    /// blocks on the network.
    pub fn pump_fetches(&mut self) -> Result<usize, String> {
        let mut settled = self.start_pending_fetches()?;
        loop {
            match self.fetch_rx.try_recv() {
                Ok((id, payload)) => {
                    self.resolve_fetch_payload(id, &payload)?;
                    settled += 1;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        if settled > 0 {
            self.run_pending_jobs()?;
            // `.then` handlers may have called fetch() again; start those so
            // the next pump only has to poll background threads.
            let more = self.start_pending_fetches()?;
            if more > 0 {
                settled += more;
                self.run_pending_jobs()?;
            }
        }
        Ok(settled)
    }
}

fn fetch_env_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn json_error(message: &str) -> String {
    format!("{{\"error\":{}}}", json_string(message))
}

/// Blocking HTTP(S) GET run on a `momsory-viz-fetch` thread; returns the JSON
/// payload handed to `__momsoryResolveFetch` (status, reason phrase and
/// base64 body, or an error message).
fn fetch_payload(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return json_error("only http(s) URLs are supported");
    }
    match crate::remote_themes::http_get_response(url, MAX_FETCH_BYTES) {
        Ok(response) => {
            use base64::Engine as _;
            let body = base64::engine::general_purpose::STANDARD.encode(&response.body);
            format!(
                "{{\"status\":{},\"statusText\":{},\"body\":{}}}",
                response.status,
                json_string(&response.status_text),
                json_string(&body),
            )
        }
        Err(error) => json_error(&error),
    }
}

/// One message for the worker thread: a frame to render or a host→worker
/// `postMessage` payload. Both wake the worker's `recv_timeout` wait.
enum WorkerInput {
    Frame(VisualizerFrame),
    // No GPUI control posts messages to the visualizer yet; the variant is
    // driven by tests and available to embedders (`VisualizerWorker::send_message`).
    #[allow(dead_code)]
    Message(Value),
}

/// Forwards the plugin's `self.postMessage` queue to the host side.
fn drain_outgoing_messages(host: &mut VisualizerHost, tx: &Sender<Value>) {
    for message in host.take_outgoing_messages() {
        if tx.send(message).is_err() {
            break;
        }
    }
}

/// Off-UI-thread plugin executor: a dedicated `momsory-visualizer` thread owns
/// the Boa context and evaluates `onFrame` for each frame sent to it (and
/// dispatches host→worker messages), mirroring the web build's Web Worker.
/// The GPUI tick keeps at most one frame in flight and enforces
/// [`WORKER_FRAME_TIMEOUT`], so a plugin that hangs only costs its own worker
/// thread (which is abandoned) and the built-in bars return.
pub struct VisualizerWorker {
    input_tx: Option<Sender<WorkerInput>>,
    result_rx: Receiver<Result<Vec<VisualizerCommand>, String>>,
    outgoing_rx: Receiver<Value>,
}

impl VisualizerWorker {
    /// Spawns the worker thread, evaluates `script` there and waits up to
    /// [`WORKER_INIT_TIMEOUT`] for it to define `onFrame`.
    pub fn start(script: String) -> Result<Self, String> {
        Self::start_with_timeout(script, WORKER_INIT_TIMEOUT)
    }

    /// Same as [`VisualizerWorker::start`] with an explicit init timeout.
    pub fn start_with_timeout(script: String, init_timeout: Duration) -> Result<Self, String> {
        let allow_network = fetch_env_enabled(std::env::var(VISUALIZER_FETCH_ENV).ok().as_deref());
        Self::start_with_options(script, init_timeout, allow_network)
    }

    /// Worker constructor with an explicit HTTP(S) `fetch` policy (tests and
    /// embedders; [`VisualizerWorker::start`] reads [`VISUALIZER_FETCH_ENV`]).
    fn start_with_options(
        script: String,
        init_timeout: Duration,
        allow_network: bool,
    ) -> Result<Self, String> {
        let (input_tx, input_rx) = mpsc::channel::<WorkerInput>();
        let (result_tx, result_rx) = mpsc::channel::<Result<Vec<VisualizerCommand>, String>>();
        let (outgoing_tx, outgoing_rx) = mpsc::channel::<Value>();
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("momsory-visualizer".to_string())
            .spawn(move || {
                let mut host = match VisualizerHost::new_with_fetch(&script, allow_network) {
                    Ok(host) => {
                        let _ = init_tx.send(Ok(()));
                        host
                    }
                    Err(error) => {
                        let _ = init_tx.send(Err(error));
                        return;
                    }
                };
                // Timers and messages run on the worker thread in real time
                // between frames (`recv_timeout` to the next due timer, waking
                // early for a frame, a host→worker message or a completed
                // background fetch), like a Web Worker's event loop; each
                // frame also advances the clock to its time.
                let started = std::time::Instant::now();
                loop {
                    let now_ms = started.elapsed().as_secs_f64() * 1000.0;
                    let mut wait = host.next_timer_wait(now_ms);
                    if host.pending_fetches() > 0 {
                        wait = Some(
                            wait.map_or(FETCH_POLL_INTERVAL, |wait| wait.min(FETCH_POLL_INTERVAL)),
                        );
                    }
                    let input = match wait {
                        Some(wait) => match input_rx.recv_timeout(wait) {
                            Ok(input) => input,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                let now_ms = started.elapsed().as_secs_f64() * 1000.0;
                                let outcome = host
                                    .advance_timers(now_ms)
                                    .and_then(|()| host.pump_fetches().map(|_| ()));
                                drain_outgoing_messages(&mut host, &outgoing_tx);
                                if let Err(error) = outcome {
                                    let _ = result_tx.send(Err(error));
                                    break;
                                }
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        },
                        None => match input_rx.recv() {
                            Ok(input) => input,
                            Err(_) => break,
                        },
                    };
                    match input {
                        WorkerInput::Message(message) => {
                            let outcome = host
                                .enqueue_message(&message)
                                .and_then(|()| host.dispatch_messages().map(|_| ()))
                                .and_then(|()| host.pump_fetches().map(|_| ()));
                            drain_outgoing_messages(&mut host, &outgoing_tx);
                            if let Err(error) = outcome {
                                let _ = result_tx.send(Err(error));
                                break;
                            }
                        }
                        WorkerInput::Frame(frame) => {
                            let result = host.frame(&frame);
                            // Send the frame result before pumping fetch
                            // threads so a slow network never delays the
                            // current frame.
                            let sent = result_tx.send(result);
                            let pumped = host.pump_fetches().map(|_| ());
                            // Keep outgoing messages flowing even if onFrame
                            // (or a timer/message handler it dispatched) threw.
                            drain_outgoing_messages(&mut host, &outgoing_tx);
                            if let Err(error) = pumped {
                                let _ = result_tx.send(Err(error));
                                break;
                            }
                            if sent.is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("visualizer worker thread: {error}"))?;
        match init_rx.recv_timeout(init_timeout) {
            Ok(Ok(())) => Ok(Self {
                input_tx: Some(input_tx),
                result_rx,
                outgoing_rx,
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("visualizer plugin load timed out".to_string()),
        }
    }

    /// Queues one frame (the caller keeps at most one frame in flight). Returns
    /// false when the worker thread is no longer running.
    pub fn send_frame(&mut self, frame: VisualizerFrame) -> bool {
        let Some(tx) = self.input_tx.as_ref() else {
            return false;
        };
        tx.send(WorkerInput::Frame(frame)).is_ok()
    }

    /// Queues one host→worker `postMessage` payload; the worker delivers it to
    /// the plugin's `onmessage` / `message` listeners as soon as it wakes.
    /// Returns false when the worker thread is no longer running.
    #[allow(dead_code)]
    pub fn send_message(&mut self, message: Value) -> bool {
        let Some(tx) = self.input_tx.as_ref() else {
            return false;
        };
        tx.send(WorkerInput::Message(message)).is_ok()
    }

    /// Non-blocking poll for the in-flight frame result.
    pub fn poll(&mut self) -> Option<Result<Vec<VisualizerCommand>, String>> {
        match self.result_rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("visualizer worker stopped".to_string())),
        }
    }

    /// Non-blocking drain of the messages the plugin posted with
    /// `self.postMessage(...)` since the last call.
    pub fn poll_messages(&mut self) -> Vec<Value> {
        let mut messages = Vec::new();
        loop {
            match self.outgoing_rx.try_recv() {
                Ok(message) => messages.push(message),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        messages
    }
}

impl Drop for VisualizerWorker {
    fn drop(&mut self) {
        // Closing the input channel lets the worker thread exit after the
        // frame (or message) it is currently evaluating.
        self.input_tx.take();
    }
}

fn finite(value: Option<&Value>, fallback: f32) -> f32 {
    match value {
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| value as f32)
            .unwrap_or(fallback),
        _ => fallback,
    }
}

fn color_text(value: Option<&Value>, fallback: &str) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        _ => fallback.to_string(),
    }
}

fn text_arg(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(MAX_TEXT_CHARS)
            .collect(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// Parses the JSON command array returned by `onFrame` with the same limits
/// and defaults as the web host (`VisualizerCanvas.svelte`).
pub fn parse_commands(value: &Value) -> Vec<VisualizerCommand> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut commands = Vec::new();
    for item in items.iter().take(MAX_COMMANDS) {
        let Some(command) = item.as_array() else {
            continue;
        };
        let Some(op) = command.first().and_then(Value::as_str) else {
            continue;
        };
        match op {
            "rect" | "vgradient" => {
                let x = finite(command.get(1), 0.0);
                let y = finite(command.get(2), 0.0);
                let width = finite(command.get(3), 0.0);
                let height = finite(command.get(4), 0.0);
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                let radius_index = if op == "rect" { 6 } else { 7 };
                let radius = finite(command.get(radius_index), 0.0)
                    .max(0.0)
                    .min(width.min(height) / 2.0);
                if op == "rect" {
                    commands.push(VisualizerCommand::Rect {
                        x,
                        y,
                        width,
                        height,
                        fill: color_text(command.get(5), "#ffffff"),
                        radius,
                    });
                } else {
                    commands.push(VisualizerCommand::VGradient {
                        x,
                        y,
                        width,
                        height,
                        top: color_text(command.get(5), "#ffffff"),
                        bottom: color_text(command.get(6), "#000000"),
                        radius,
                    });
                }
            }
            "circle" => commands.push(VisualizerCommand::Circle {
                x: finite(command.get(1), 0.0),
                y: finite(command.get(2), 0.0),
                radius: finite(command.get(3), 0.0).max(0.0),
                fill: color_text(command.get(4), "#ffffff"),
            }),
            "ring" => commands.push(VisualizerCommand::Ring {
                x: finite(command.get(1), 0.0),
                y: finite(command.get(2), 0.0),
                radius: finite(command.get(3), 0.0).max(0.0),
                stroke: color_text(command.get(4), "#ffffff"),
                line_width: finite(command.get(5), 1.0).max(0.1),
            }),
            "line" => commands.push(VisualizerCommand::Line {
                x1: finite(command.get(1), 0.0),
                y1: finite(command.get(2), 0.0),
                x2: finite(command.get(3), 0.0),
                y2: finite(command.get(4), 0.0),
                stroke: color_text(command.get(5), "#ffffff"),
                line_width: finite(command.get(6), 1.0).max(0.1),
            }),
            "polyline" => {
                let Some(points) = command.get(1).and_then(Value::as_array) else {
                    continue;
                };
                if points.len() < 4 {
                    continue;
                }
                let mut parsed = Vec::new();
                let mut index = 0;
                while index + 1 < points.len() && parsed.len() < MAX_POLYLINE_POINTS {
                    parsed.push([
                        finite(points.get(index), 0.0),
                        finite(points.get(index + 1), 0.0),
                    ]);
                    index += 2;
                }
                if parsed.len() < 2 {
                    continue;
                }
                commands.push(VisualizerCommand::Polyline {
                    points: parsed,
                    stroke: color_text(command.get(2), "#ffffff"),
                    line_width: finite(command.get(3), 1.0).max(0.1),
                });
            }
            "text" => {
                let text = text_arg(command.get(1));
                if text.is_empty() {
                    continue;
                }
                let align = match command.get(6).and_then(Value::as_str) {
                    Some("center") => TextCommandAlign::Center,
                    Some("right") => TextCommandAlign::Right,
                    _ => TextCommandAlign::Left,
                };
                commands.push(VisualizerCommand::Text {
                    text,
                    x: finite(command.get(2), 0.0),
                    y: finite(command.get(3), 0.0),
                    font: color_text(command.get(4), "12px sans-serif"),
                    fill: color_text(command.get(5), "#ffffff"),
                    align,
                });
            }
            _ => {}
        }
    }
    commands
}

fn css_color(value: &str, fallback: Hsla) -> Hsla {
    if let Some(color) = parse_css_color(value) {
        return color;
    }
    let named = match value.trim().to_ascii_lowercase().as_str() {
        "transparent" => Some(hsla(0.0, 0.0, 0.0, 0.0)),
        "white" => Some(hsla(0.0, 0.0, 1.0, 1.0)),
        "black" => Some(hsla(0.0, 0.0, 0.0, 1.0)),
        "red" => Some(hsla(0.0, 1.0, 0.5, 1.0)),
        "green" => Some(hsla(120.0 / 360.0, 1.0, 0.25, 1.0)),
        "blue" => Some(hsla(240.0 / 360.0, 1.0, 0.5, 1.0)),
        "orange" => Some(hsla(39.0 / 360.0, 1.0, 0.5, 1.0)),
        "yellow" => Some(hsla(60.0 / 360.0, 1.0, 0.5, 1.0)),
        "cyan" | "aqua" => Some(hsla(180.0 / 360.0, 1.0, 0.5, 1.0)),
        "magenta" | "fuchsia" => Some(hsla(300.0 / 360.0, 1.0, 0.5, 1.0)),
        "gray" | "grey" => Some(hsla(0.0, 0.0, 0.5, 1.0)),
        _ => None,
    };
    named.unwrap_or(fallback)
}

fn circle_points(cx: f32, cy: f32, radius: f32, segments: usize) -> Vec<Point<Pixels>> {
    let segments = segments.max(8);
    (0..segments)
        .map(|index| {
            let angle = index as f32 / segments as f32 * std::f32::consts::TAU;
            point(px(cx + angle.cos() * radius), px(cy + angle.sin() * radius))
        })
        .collect()
}

fn parse_font_spec(spec: &str) -> (f32, bool, String) {
    let mut size = 12.0_f32;
    let mut bold = false;
    let mut family_tokens: Vec<&str> = Vec::new();
    let mut seen_size = false;
    for token in spec.split_whitespace() {
        if !seen_size {
            if let Some(raw) = token
                .strip_suffix("px")
                .or_else(|| token.strip_suffix("PX"))
            {
                if let Ok(parsed) = raw.parse::<f32>() {
                    if parsed.is_finite() && parsed > 0.0 {
                        size = parsed.clamp(4.0, 96.0);
                        seen_size = true;
                        continue;
                    }
                }
            }
            let lower = token.to_ascii_lowercase();
            if lower == "bold" || lower == "bolder" {
                bold = true;
                continue;
            }
            if lower == "italic" || lower == "oblique" || lower == "normal" {
                continue;
            }
            if let Ok(weight) = lower.parse::<u32>() {
                if weight >= 600 {
                    bold = true;
                }
                continue;
            }
        }
        family_tokens.push(token);
    }
    // Canvas font lists can name several fallback families; GPUI takes one.
    let joined = family_tokens.join(" ");
    let first = joined
        .split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .trim();
    let family = if first.is_empty() {
        "sans-serif".to_string()
    } else {
        first.to_string()
    };
    (size, bold, family)
}

/// Replays plugin draw commands inside `bounds`, scaling from the design size
/// (`DESIGN_WIDTH` × `DESIGN_HEIGHT`) to the host rect.
pub fn paint_visualizer(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    commands: &[VisualizerCommand],
    design_size: [f32; 2],
    fallback: Hsla,
) {
    let origin_x = bounds.origin.x.as_f32();
    let origin_y = bounds.origin.y.as_f32();
    let sx = bounds.size.width.as_f32() / design_size[0].max(1.0);
    let sy = bounds.size.height.as_f32() / design_size[1].max(1.0);
    let map_x = |x: f32| origin_x + x * sx;
    let map_y = |y: f32| origin_y + y * sy;

    for command in commands.iter().take(MAX_COMMANDS) {
        match command {
            VisualizerCommand::Rect {
                x,
                y,
                width,
                height,
                fill: fill_color,
                radius,
            } => {
                let x0 = map_x(*x);
                let y0 = map_y(*y);
                let w = (*width * sx).max(0.0);
                let h = (*height * sy).max(0.0);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let radius = (*radius * sx.min(sy)).max(0.0).min(w.min(h) / 2.0);
                let quad = fill(
                    Bounds {
                        origin: point(px(x0), px(y0)),
                        size: size(px(w), px(h)),
                    },
                    css_color(fill_color, fallback),
                )
                .corner_radii(Corners::all(px(radius)));
                window.paint_quad(quad);
            }
            VisualizerCommand::VGradient {
                x,
                y,
                width,
                height,
                top,
                bottom,
                radius,
            } => {
                let x0 = map_x(*x);
                let y0 = map_y(*y);
                let w = (*width * sx).max(0.0);
                let h = (*height * sy).max(0.0);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let radius = (*radius * sx.min(sy)).max(0.0).min(w.min(h) / 2.0);
                let top_color = css_color(top, fallback);
                let bottom_color = css_color(bottom, fallback);
                // GPUI quads are solid fills, so approximate the vertical
                // gradient with horizontal bands (outer bands keep the radius).
                const BANDS: usize = 16;
                let band_h = h / BANDS as f32;
                for band in 0..BANDS {
                    let amount = (band as f32 + 0.5) / BANDS as f32;
                    let color = lerp_color(top_color, bottom_color, amount);
                    let top_round = if band == 0 { radius } else { 0.0 };
                    let bottom_round = if band == BANDS - 1 { radius } else { 0.0 };
                    let quad = fill(
                        Bounds {
                            origin: point(px(x0), px(y0 + band as f32 * band_h)),
                            size: size(px(w), px(band_h + 0.5)),
                        },
                        color,
                    )
                    .corner_radii(Corners {
                        top_left: px(top_round),
                        top_right: px(top_round),
                        bottom_right: px(bottom_round),
                        bottom_left: px(bottom_round),
                    });
                    window.paint_quad(quad);
                }
            }
            VisualizerCommand::Circle { x, y, radius, fill } => {
                if *radius <= 0.0 {
                    continue;
                }
                let points = circle_points(map_x(*x), map_y(*y), *radius * sx.min(sy), 40);
                let mut builder = PathBuilder::fill();
                builder.add_polygon(&points, true);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(fill, fallback));
                }
            }
            VisualizerCommand::Ring {
                x,
                y,
                radius,
                stroke,
                line_width,
            } => {
                if *radius <= 0.0 {
                    continue;
                }
                let points = circle_points(map_x(*x), map_y(*y), *radius * sx.min(sy), 40);
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                builder.add_polygon(&points, true);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Line {
                x1,
                y1,
                x2,
                y2,
                stroke,
                line_width,
            } => {
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                builder.move_to(point(px(map_x(*x1)), px(map_y(*y1))));
                builder.line_to(point(px(map_x(*x2)), px(map_y(*y2))));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Polyline {
                points,
                stroke,
                line_width,
            } => {
                if points.len() < 2 {
                    continue;
                }
                let mut builder = PathBuilder::stroke(px(*line_width * sx.min(sy)));
                for (index, [x, y]) in points.iter().enumerate() {
                    let target = point(px(map_x(*x)), px(map_y(*y)));
                    if index == 0 {
                        builder.move_to(target);
                    } else {
                        builder.line_to(target);
                    }
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, css_color(stroke, fallback));
                }
            }
            VisualizerCommand::Text {
                text,
                x,
                y,
                font,
                fill,
                align,
            } => {
                let (font_size, bold, family) = parse_font_spec(font);
                let scaled_size = (font_size * sy).clamp(4.0, 96.0);
                let base_font = window.text_style().font();
                let mut text_font = base_font;
                text_font.family = family.into();
                if bold {
                    text_font.weight = FontWeight::BOLD;
                }
                let color = css_color(fill, fallback);
                let run = TextRun {
                    len: text.len(),
                    font: text_font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    px(scaled_size),
                    &[run],
                    None,
                );
                let width = line.width().as_f32();
                let aligned_x = match align {
                    TextCommandAlign::Left => map_x(*x),
                    TextCommandAlign::Center => map_x(*x) - width / 2.0,
                    TextCommandAlign::Right => map_x(*x) - width,
                };
                // Canvas fillText uses the baseline as `y`; shaped lines are
                // painted from the top-left, so lift by the ascent estimate.
                let aligned_y = map_y(*y) - scaled_size * 0.8;
                let _ = line.paint(
                    point(px(aligned_x), px(aligned_y)),
                    px(scaled_size),
                    gpui_kit::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DESIGN_HEIGHT, DESIGN_WIDTH, MAX_COMMANDS, MAX_FETCH_BYTES, MAX_INBOX_MESSAGES,
        MAX_MESSAGE_CALLBACKS_PER_FRAME, MAX_OUTGOING_MESSAGES, MAX_PENDING_FETCHES,
        MAX_POLYLINE_POINTS, MAX_TEXT_CHARS, MAX_VISUALIZER_NOTICE_CHARS, TextCommandAlign,
        VisualizerCommand, VisualizerFrame, VisualizerHost, VisualizerWorker, WORKER_INIT_TIMEOUT,
        css_color, fetch_env_enabled, parse_commands, parse_font_spec, parse_visualizer_notice,
    };
    use crate::skin_render::parse_css_color;
    use gpui_kit::hsla;
    use serde_json::{Value, json};

    #[test]
    fn frame_json_has_all_plugin_fields() {
        let frame = VisualizerFrame {
            bars: [0.25; 32],
            width: 200.0,
            height: 78.0,
            dpr: 1.0,
            playing: true,
            time: 1.5,
        };
        let json = frame.to_json();
        assert!(json.contains("\"bars\":[0.25000,0.25000"));
        assert!(json.contains("\"width\":200.00"));
        assert!(json.contains("\"height\":78.00"));
        assert!(json.contains("\"dpr\":1.00"));
        assert!(json.contains("\"playing\":true"));
        assert!(json.contains("\"time\":1.5000"));
    }

    #[test]
    fn parse_commands_matches_web_host_defaults_and_limits() {
        let value = json!([
            ["rect", 1, 2, 10, 20, "#ff0000", 99],
            ["rect", 0, 0, 0, 20, "#ff0000"],
            ["vgradient", 0, 0, 10, 10, "#111111", "#222222", 4],
            ["circle", 5, 6, -3, "rgba(1,2,3,0.5)"],
            ["ring", 5, 6, 7, "orange", 0],
            ["line", 0, 0, 10, 10, "#fff", 2],
            ["polyline", [0, 0, 1, 1, 2, 2], "#fff", 1.5],
            ["polyline", [0, 0], "#fff", 1.5],
            [
                "text",
                "hi\u{0007}there",
                10,
                20,
                "bold 14px Inter",
                "#fff",
                "center"
            ],
            ["text", "", 0, 0, "12px sans-serif", "#fff"],
            ["unknown", 1, 2, 3],
            "not-an-array",
            [42],
        ]);
        let commands = parse_commands(&value);
        assert_eq!(commands.len(), 7);
        assert_eq!(
            commands[0],
            VisualizerCommand::Rect {
                x: 1.0,
                y: 2.0,
                width: 10.0,
                height: 20.0,
                fill: "#ff0000".into(),
                radius: 5.0,
            }
        );
        assert!(
            matches!(commands[1], VisualizerCommand::VGradient { radius, .. } if radius == 4.0)
        );
        assert!(matches!(commands[2], VisualizerCommand::Circle { radius, .. } if radius == 0.0));
        assert!(
            matches!(&commands[3], VisualizerCommand::Ring { stroke, line_width, .. } if stroke == "orange" && *line_width == 0.1)
        );
        assert!(
            matches!(commands[4], VisualizerCommand::Line { line_width, .. } if line_width == 2.0)
        );
        match &commands[5] {
            VisualizerCommand::Polyline { points, .. } => {
                assert_eq!(points, &vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]);
            }
            other => panic!("expected polyline, got {other:?}"),
        }
        match &commands[6] {
            VisualizerCommand::Text {
                text, font, align, ..
            } => {
                assert_eq!(text, "hi there");
                assert_eq!(font, "bold 14px Inter");
                assert_eq!(*align, TextCommandAlign::Center);
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn parse_commands_ignores_non_arrays_and_caps_command_count() {
        assert!(parse_commands(&json!({"not": "an array"})).is_empty());
        let many: Vec<Value> = (0..(MAX_COMMANDS + 40))
            .map(|index| json!(["circle", index, 0, 1, "#fff"]))
            .collect();
        assert_eq!(parse_commands(&Value::Array(many)).len(), MAX_COMMANDS);
        let long_text = "x".repeat(MAX_TEXT_CHARS + 50);
        let commands = parse_commands(&json!([["text", long_text, 0, 0]]));
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => {
                assert_eq!(text.chars().count(), MAX_TEXT_CHARS)
            }
            other => panic!("expected text, got {other:?}"),
        }
        let long_polyline: Vec<f32> = (0..(MAX_POLYLINE_POINTS * 4))
            .map(|value| value as f32)
            .collect();
        let commands = parse_commands(&json!([["polyline", long_polyline, "#fff", 1]]));
        match &commands[0] {
            VisualizerCommand::Polyline { points, .. } => {
                assert_eq!(points.len(), MAX_POLYLINE_POINTS);
            }
            other => panic!("expected polyline, got {other:?}"),
        }
    }

    #[test]
    fn font_spec_parser_reads_size_weight_and_family() {
        assert_eq!(
            parse_font_spec("bold 14px Inter"),
            (14.0, true, "Inter".to_string())
        );
        assert_eq!(
            parse_font_spec("12px \"Segoe UI\", sans-serif"),
            (12.0, false, "Segoe UI".to_string())
        );
        assert_eq!(
            parse_font_spec("600 9px sans-serif"),
            (9.0, true, "sans-serif".to_string())
        );
        assert_eq!(parse_font_spec(""), (12.0, false, "sans-serif".to_string()));
    }

    #[test]
    fn host_runs_example_visualizer_plugin() {
        let script = include_str!("../../../plugins/example-visualizer/visualizer.js");
        let mut host = VisualizerHost::new(script).expect("example plugin loads");
        let mut frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        };
        frame.bars[0..6].fill(0.8);
        frame.bars[16..32].fill(0.4);
        let commands = host.frame(&frame).expect("frame renders");
        assert_eq!(commands.len(), 6);
        assert!(matches!(
            &commands[0],
            VisualizerCommand::Ring { x, y, radius, stroke, line_width }
                if (*x - 100.0).abs() < 1e-3
                    && (*y - 39.0).abs() < 1e-3
                    && *radius > 24.0
                    && stroke == "rgba(255,164,43,0.9)"
                    && *line_width == 2.5
        ));
        assert!(matches!(&commands[2], VisualizerCommand::Circle { radius, .. } if *radius > 5.0));
        assert!(matches!(&commands[3], VisualizerCommand::Circle { .. }));
    }

    #[test]
    fn host_reports_script_and_runtime_errors_and_restricts_loops() {
        assert!(VisualizerHost::new("var x = 1;").is_err());
        assert!(VisualizerHost::new("function onFrame( {").is_err());

        let mut throwing = VisualizerHost::new("function onFrame() { throw new Error('boom'); }")
            .expect("plugin loads");
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: false,
            time: 0.0,
        };
        let error = throwing.frame(&frame).unwrap_err();
        assert!(error.contains("boom"), "unexpected error: {error}");

        let mut looping =
            VisualizerHost::new("function onFrame() { while (true) {} }").expect("plugin loads");
        assert!(looping.frame(&frame).is_err());

        let mut bad_return = VisualizerHost::new("function onFrame() { return function() {}; }")
            .expect("plugin loads");
        assert!(bad_return.frame(&frame).is_err());

        let mut empty =
            VisualizerHost::new("function onFrame() { return 7; }").expect("plugin loads");
        assert!(empty.frame(&frame).unwrap().is_empty());

        let mut console_ok = VisualizerHost::new(
            "console.log('x'); function onFrame() { console.warn('y'); return [['circle', 1, 2, 3, '#fff']]; }",
        )
        .expect("console shim works");
        assert_eq!(console_ok.frame(&frame).unwrap().len(), 1);
    }

    #[test]
    fn timers_advance_with_frame_clock_and_support_clear_and_args() {
        let script = r##"
            var timeoutFired = 0;
            var intervalTicks = 0;
            var clearedFired = 0;
            var cancelled = setTimeout(function () { clearedFired = 1; }, 5);
            clearTimeout(cancelled);
            setTimeout(function (a, b) { timeoutFired = a + b; }, 50, 2, 5);
            var intervalId = setInterval(function () {
                intervalTicks++;
                if (intervalTicks >= 3) clearInterval(intervalId);
            }, 20);
            function onFrame(data) {
                return [["circle", intervalTicks, timeoutFired, performance.now() / 1000, "#fff"],
                        ["circle", clearedFired, 0, 0, "#000"]];
            }
        "##;
        let mut host = VisualizerHost::new(script).expect("timer plugin loads");
        let frame_at = |time: f64| VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time,
        };
        let circle = |host: &mut VisualizerHost, time: f64| -> (f32, f32, f32) {
            let commands = host.frame(&frame_at(time)).expect("frame renders");
            match (&commands[0], &commands[1]) {
                (
                    VisualizerCommand::Circle { x, y, radius, .. },
                    VisualizerCommand::Circle { x: cleared_x, .. },
                ) => {
                    assert_eq!(*cleared_x, 0.0, "clearTimeout prevented the callback");
                    (*x, *y, *radius)
                }
                other => panic!("unexpected commands: {other:?}"),
            }
        };
        // Nothing is due at t=0 (the 5 ms timeout was cleared); the 20 ms
        // interval fires at 20/40/60 ms and clears itself on the third tick.
        assert_eq!(circle(&mut host, 0.0), (0.0, 0.0, 0.0));
        assert_eq!(circle(&mut host, 0.019), (0.0, 0.0, 0.019));
        assert_eq!(circle(&mut host, 0.020), (1.0, 0.0, 0.020));
        // At 50 ms the interval (due at 40 ms) and the 50 ms timeout (args
        // 2 + 5 = 7) both run before onFrame; performance.now() matches time.
        let (ticks, fired, now_seconds) = circle(&mut host, 0.050);
        assert_eq!((ticks, fired), (2.0, 7.0));
        assert!((now_seconds - 0.050).abs() < 0.0005);
        assert_eq!(circle(&mut host, 0.071).0, 3.0);
        // Cleared interval no longer fires; one-shot timeout stays consumed.
        assert_eq!(circle(&mut host, 0.500), (3.0, 7.0, 0.500));
        // The shim exposes the next due time to the worker loop.
        let due = host.next_timer_wait(500.0);
        assert!(due.is_none(), "all timers finished: {due:?}");

        // setInterval clamps delays below 4 ms (one callback per frame) and a
        // single frame executes at most MAX_TIMER_CALLBACKS_PER_FRAME due
        // callbacks; the rest stay queued for the next frame.
        let interval = r##"
            var n = 0;
            setInterval(function () { n++; }, 0);
            function onFrame() { return [["circle", n, 0, 1, "#fff"]]; }
        "##;
        let mut host = VisualizerHost::new(interval).expect("interval plugin loads");
        assert_eq!(
            host.next_timer_wait(0.0),
            Some(std::time::Duration::from_millis(super::MIN_INTERVAL_MS))
        );
        let count = |host: &mut VisualizerHost, time: f64| -> f32 {
            match &host.frame(&frame_at(time)).expect("frame")[0] {
                VisualizerCommand::Circle { x, .. } => *x,
                other => panic!("unexpected command: {other:?}"),
            }
        };
        assert_eq!(count(&mut host, 0.004), 1.0);
        assert_eq!(count(&mut host, 0.008), 2.0);

        let burst = r##"
            var n = 0;
            for (var i = 0; i < 50; i++) setTimeout(function () { n++; }, 10);
            function onFrame() { return [["circle", n, 0, 1, "#fff"]]; }
        "##;
        let mut host = VisualizerHost::new(burst).expect("burst plugin loads");
        assert_eq!(
            count(&mut host, 0.020),
            super::MAX_TIMER_CALLBACKS_PER_FRAME as f32
        );
        assert_eq!(count(&mut host, 0.021), 50.0);

        // At most MAX_TIMERS timers can be active at once.
        let many = r##"
            var accepted = 0;
            for (var i = 0; i < 100; i++) { if (setTimeout(function () {}, 1000) > 0) accepted++; }
            function onFrame() { return [["circle", accepted, 0, 1, "#fff"]]; }
        "##;
        let mut host = VisualizerHost::new(many).expect("many timers load");
        let commands = host.frame(&frame_at(0.0)).expect("frame");
        match &commands[0] {
            VisualizerCommand::Circle { x, .. } => assert_eq!(*x, super::MAX_TIMERS as f32),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn worker_web_api_shims_cover_base64_utf8_and_structured_clone() {
        let script = r##"
            var encoded = btoa("hello\u00ff");
            var decoded = atob(encoded);
            var utf8 = new TextEncoder().encode("\ud55c\uae00\ud83d\ude00");
            var byteStr = "";
            for (var bi = 0; bi < utf8.length; bi++) byteStr += (bi ? "," : "") + utf8[bi];
            var decodedUtf8 = new TextDecoder().decode(utf8);
            var withBom = new Uint8Array([0xef, 0xbb, 0xbf, 0x41]);
            var roundtrip = new TextDecoder("utf-8").decode(withBom);
            var ignoreBom = new TextDecoder("utf-8", { ignoreBOM: true }).decode(withBom);
            var cloned = structuredClone({ a: 1, list: [2, { b: "x" }], bytes: new Uint8Array([7, 8]) });
            cloned.list[1].b = "changed";
            var selfOk = self === globalThis;
            function onFrame() {
                return [
                    ["text", encoded, 0, 0, "10px monospace", "#fff"],
                    ["text", decoded, 0, 0, "10px monospace", "#fff"],
                    ["text", byteStr, 0, 0, "10px monospace", "#fff"],
                    ["circle", utf8.length, 0, 1, "#fff"],
                    ["text", decodedUtf8, 0, 0, "10px monospace", "#fff"],
                    ["text", roundtrip + "|" + ignoreBom, 0, 0, "10px monospace", "#fff"],
                    ["text", cloned.a + ":" + cloned.list[1].b + ":" + cloned.bytes[1], 0, 0, "10px monospace", "#fff"],
                    ["circle", selfOk ? 1 : 0, 0, 1, "#fff"]
                ];
            }
        "##;
        let mut host = VisualizerHost::new(script).expect("web API shim plugin loads");
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        };
        let commands = host.frame(&frame).expect("web API frame renders");
        let text_at = |index: usize| match &commands[index] {
            VisualizerCommand::Text { text, .. } => text.clone(),
            other => panic!("expected text at {index}, got {other:?}"),
        };
        let base64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            [b'h', b'e', b'l', b'l', b'o', 0xff],
        );
        assert_eq!(text_at(0), base64);
        assert_eq!(text_at(1), "hello\u{ff}");
        // Uint8Array of "한글😀": 3 + 3 + 4 bytes.
        assert_eq!(text_at(2), "237,149,156,234,184,128,240,159,152,128");
        match &commands[3] {
            VisualizerCommand::Circle { x, .. } => assert_eq!(*x, 10.0),
            other => panic!("expected circle, got {other:?}"),
        }
        assert_eq!(text_at(4), "한글😀");
        assert_eq!(text_at(5), "A|\u{feff}A");
        assert_eq!(text_at(6), "1:changed:8");
        match &commands[7] {
            VisualizerCommand::Circle { x, .. } => assert_eq!(*x, 1.0),
            other => panic!("expected circle, got {other:?}"),
        }

        // Errors surface as script/frame errors instead of panicking.
        let error =
            VisualizerHost::new("new TextDecoder('utf-16'); function onFrame() { return []; }")
                .err()
                .expect("unsupported decoder label rejected");
        assert!(error.contains("Unsupported encoding"), "{error}");
        let mut invalid_atob =
            VisualizerHost::new("function onFrame() { atob('!!!'); return []; }").expect("loads");
        let error = invalid_atob.frame(&frame).unwrap_err();
        assert!(error.contains("InvalidCharacterError"), "{error}");
        let mut invalid_btoa =
            VisualizerHost::new("function onFrame() { btoa('\\u0100'); return []; }")
                .expect("loads");
        let error = invalid_btoa.frame(&frame).unwrap_err();
        assert!(error.contains("InvalidCharacterError"), "{error}");
        let mut fatal_utf8 = VisualizerHost::new(
            "function onFrame() { new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xff])); return []; }",
        )
        .expect("loads");
        let error = fatal_utf8.frame(&frame).unwrap_err();
        assert!(error.contains("Invalid UTF-8"), "{error}");
    }

    #[test]
    fn timer_callback_errors_fail_the_frame_and_worker_timers_run_between_frames() {
        let frame_at = |time: f64| VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time,
        };
        let mut throwing = VisualizerHost::new(
            "setTimeout(function () { throw new Error('timer boom'); }, 10); function onFrame() { return []; }",
        )
        .expect("plugin loads");
        let error = throwing.frame(&frame_at(0.02)).unwrap_err();
        assert!(error.contains("timer boom"), "unexpected error: {error}");

        // In the worker thread, timers run on their own real-time schedule
        // while waiting for frames (not only when a frame arrives).
        let script = r##"
            var ticks = 0;
            setInterval(function () { ticks++; }, 15);
            function onFrame() { return [["circle", ticks, 0, 1, "#fff"]]; }
        "##;
        let mut worker = VisualizerWorker::start(script.to_string()).expect("worker starts");
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(worker.send_frame(frame_at(0.08)));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("frame result arrives")
            .expect("frame renders");
        match &commands[0] {
            VisualizerCommand::Circle { x, .. } => {
                assert!(*x >= 1.0, "real-time interval fired while idle: {x}");
            }
            other => panic!("unexpected command: {other:?}"),
        }
        drop(worker);
    }

    fn wait_worker(
        worker: &mut VisualizerWorker,
        timeout: std::time::Duration,
    ) -> Option<Result<Vec<VisualizerCommand>, String>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(result) = worker.poll() {
                return Some(result);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    fn test_frame() -> VisualizerFrame {
        VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        }
    }

    /// Minimal HTTP/1.1 fixture: answers one connection per route (matched by
    /// request path) with the route's status line and body.
    fn spawn_http_routes(
        routes: Vec<(&'static str, &'static str, Vec<u8>)>,
    ) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind HTTP fixture");
        let addr = listener.local_addr().expect("HTTP fixture address");
        let expected = routes.len();
        let handle = std::thread::spawn(move || {
            for _ in 0..expected {
                let (mut stream, _) = listener.accept().expect("accept HTTP fixture");
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let read = stream.read(&mut chunk).unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buffer);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status_line, body) = routes
                    .iter()
                    .find(|(route, _, _)| *route == path)
                    .map(|(_, status, body)| (*status, body.clone()))
                    .unwrap_or(("404 Not Found", b"no fixture route".to_vec()));
                let head = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), handle)
    }

    /// Pumps background fetch results until no fetch promise is pending (or
    /// the deadline passes) and returns how many were settled.
    fn pump_until_fetched(host: &mut VisualizerHost, timeout: std::time::Duration) -> usize {
        let deadline = std::time::Instant::now() + timeout;
        let mut settled = 0;
        loop {
            settled += host.pump_fetches().expect("fetch pump");
            if host.pending_fetches() == 0 || std::time::Instant::now() >= deadline {
                return settled;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    fn frame_text(host: &mut VisualizerHost, frame: &VisualizerFrame) -> String {
        let commands = host.frame(frame).expect("frame renders");
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => text.clone(),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn fetch_shim_resolves_data_urls_and_validates_input() {
        let script = r##"
            var state = "pending";
            var decoded = "";
            var jsonValue = "";
            var bytesInfo = "";
            var reuses = "none";
            var rejections = [];
            fetch("data:text/plain;base64,aGVsbG8=").then(function (r) {
                state = r.status + ":" + r.ok + ":" + r.statusText + ":" + r.bodyUsed + ":" + (r.url === "data:text/plain;base64,aGVsbG8=");
                return r.text().then(function (text) {
                    decoded = text;
                    return r.text();
                }).then(function () {
                    reuses = "none";
                }, function (error) {
                    reuses = error.message.indexOf("already consumed") >= 0 ? "reused" : error.message;
                });
            });
            fetch("data:application/json,%7B%22a%22%3A1%2C%22b%22%3A%22%ED%95%9C%22%7D").then(function (r) {
                return r.json();
            }).then(function (value) {
                jsonValue = value.a + ":" + value.b;
            });
            fetch("data:application/octet-stream;base64,AAEC/w==").then(function (r) {
                var copy = r.clone();
                return r.arrayBuffer().then(function (buffer) {
                    var view = new Uint8Array(buffer);
                    bytesInfo = view.length + ":" + view[0] + ":" + view[3] + ":" + r.bodyUsed + ":" + copy.bodyUsed;
                    return copy.bytes();
                }).then(function (bytes) {
                    bytesInfo += ":" + bytes.length + ":" + bytes[2];
                });
            });
            fetch("ftp://example.invalid/x").catch(function () { rejections.push("scheme"); });
            fetch("data:text/plain,ok", { method: "POST" }).catch(function () { rejections.push("method"); });
            fetch("data:text/plain,ok", { method: "GET" }).then(function (r) { return r.text(); }).then(function (text) {
                rejections.push("get:" + text);
            });
            fetch("data:no-comma-here").catch(function () { rejections.push("data"); });
            function onFrame() {
                return [["text", [state, decoded, jsonValue, bytesInfo, reuses, rejections.slice().sort().join(",")].join("|"), 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut host = VisualizerHost::new_with_fetch(script, false).expect("data plugin loads");
        let frame = test_frame();
        // Promise jobs run when the frame's timer clock advances, so the data
        // URL chains are already settled before onFrame runs.
        assert_eq!(
            frame_text(&mut host, &frame),
            "200:true:OK:false:true|hello|1:한|4:0:255:true:false:4:2|reused|data,get:ok,method,scheme"
        );
        assert_eq!(host.pending_fetches(), 0);
    }

    #[test]
    fn network_fetch_uses_background_threads_and_respects_the_gate() {
        let base = spawn_http_routes(vec![
            ("/ok", "200 OK", b"hello".to_vec()),
            ("/missing", "404 Not Found", b"missing body".to_vec()),
            ("/big", "200 OK", vec![b'x'; MAX_FETCH_BYTES + 1]),
        ])
        .0;
        let script = format!(
            r##"
            var okOut = "";
            var missingOut = "";
            var bigOut = "none";
            fetch("{base}/ok").then(function (r) {{
                var meta = r.status + ":" + r.ok + ":" + r.statusText + ":";
                return r.text().then(function (text) {{ okOut = meta + text; }});
            }});
            fetch("{base}/missing").then(function (r) {{
                var meta = r.status + ":" + r.ok + ":" + r.statusText + ":";
                return r.text().then(function (text) {{ missingOut = meta + text; }});
            }});
            fetch("{base}/big").then(function () {{
                bigOut = "unexpected success";
            }}, function (error) {{
                bigOut = error.message.indexOf("fetch failed") >= 0 ? "rejected" : error.message;
            }});
            function onFrame() {{
                return [["text", okOut + "|" + missingOut + "|" + bigOut, 0, 0, "10px monospace", "#fff"]];
            }}
        "##
        );
        let mut host = VisualizerHost::new_with_fetch(&script, true).expect("http plugin loads");
        let frame = test_frame();
        assert_eq!(frame_text(&mut host, &frame), "||none");
        assert_eq!(host.pending_fetches(), 3);
        pump_until_fetched(&mut host, std::time::Duration::from_secs(10));
        assert_eq!(host.pending_fetches(), 0);
        assert_eq!(
            frame_text(&mut host, &frame),
            "200:true:OK:hello|404:false:Not Found:missing body|rejected"
        );

        // Network fetch is rejected without spawning HTTP when the gate is off.
        let gated_script = r##"
            var result = "pending";
            fetch("http://127.0.0.1:1/never").then(function () {
                result = "resolved";
            }, function (error) {
                result = error.message;
            });
            function onFrame() {
                return [["text", result, 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut gated = VisualizerHost::new_with_fetch(gated_script, false).expect("gated loads");
        assert_eq!(frame_text(&mut gated, &frame), "pending");
        assert_eq!(gated.pending_fetches(), 1);
        assert!(gated.pump_fetches().expect("gated pump") >= 1);
        assert_eq!(gated.pending_fetches(), 0);
        let message = frame_text(&mut gated, &frame);
        assert!(message.contains("network fetch is disabled"), "{message}");

        // Connection failures reject the promise instead of failing the frame.
        let unreachable = r##"
            var result = "pending";
            fetch("http://127.0.0.1:1/never").then(function () {
                result = "resolved";
            }, function (error) {
                result = error.message;
            });
            function onFrame() {
                return [["text", result, 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut failing =
            VisualizerHost::new_with_fetch(unreachable, true).expect("unreachable loads");
        assert_eq!(frame_text(&mut failing, &frame), "pending");
        pump_until_fetched(&mut failing, std::time::Duration::from_secs(10));
        let message = frame_text(&mut failing, &frame);
        assert!(message.contains("fetch failed"), "{message}");

        // Only MAX_PENDING_FETCHES fetches may be pending at once.
        let overflow_script = r##"
            var overflow = "none";
            for (var i = 0; i < 17; i++) {
                fetch("http://127.0.0.1:1/x").catch(function (error) {
                    if (error.message.indexOf("too many") >= 0) overflow = error.message;
                });
            }
            function onFrame() {
                return [["text", overflow, 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut overflow =
            VisualizerHost::new_with_fetch(overflow_script, false).expect("overflow loads");
        // The 17th fetch rejects synchronously; its catch job runs before
        // onFrame when the frame's timer clock advances.
        let message = frame_text(&mut overflow, &frame);
        assert!(message.contains("too many pending"), "{message}");
        assert_eq!(overflow.pending_fetches(), MAX_PENDING_FETCHES);
        pump_until_fetched(&mut overflow, std::time::Duration::from_secs(2));
        assert_eq!(overflow.pending_fetches(), 0);
    }

    #[test]
    fn worker_thread_fetches_between_frames() {
        let base = spawn_http_routes(vec![("/data", "200 OK", b"from server".to_vec())]).0;
        let script = format!(
            r##"
            var shown = "loading";
            fetch("{base}/data").then(function (r) {{
                return r.text();
            }}).then(function (text) {{
                shown = text;
            }});
            function onFrame() {{
                return [["text", shown, 0, 0, "10px monospace", "#fff"]];
            }}
        "##
        );
        let mut worker = VisualizerWorker::start_with_options(script, WORKER_INIT_TIMEOUT, true)
            .expect("fetch worker starts");
        let frame = test_frame();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
        let mut seen = String::new();
        while std::time::Instant::now() < deadline {
            assert!(worker.send_frame(frame.clone()));
            let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
                .expect("frame result")
                .expect("fetch frame renders");
            match &commands[0] {
                VisualizerCommand::Text { text, .. } => seen = text.clone(),
                other => panic!("expected text, got {other:?}"),
            }
            if seen == "from server" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert_eq!(seen, "from server");
    }

    #[test]
    fn fetch_env_flag_accepts_truthy_values_only() {
        for value in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(fetch_env_enabled(Some(value)), "{value:?}");
        }
        for value in ["", "0", "false", "no", "off", "enabled"] {
            assert!(!fetch_env_enabled(Some(value)), "{value:?}");
        }
        assert!(!fetch_env_enabled(None));
    }

    #[test]
    fn worker_message_channel_dispatches_inbox_and_collects_outbox() {
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.1,
        };
        let script = r##"
            var log = [];
            function listener(event) { log.push("listener:" + event.data.n); }
            addEventListener("message", listener);
            addEventListener("message", listener);
            self.onmessage = function (event) {
                if (event.type !== "message" || event.target !== self || event.currentTarget !== self) {
                    throw new Error("bad event shape");
                }
                log.push("prop:" + event.data.n + ":" + event.data.text);
                postMessage({ n: event.data.n, seen: log.length });
            };
            function onFrame() {
                return [["text", log.join("|"), 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut host = VisualizerHost::new(script).expect("message plugin loads");
        host.enqueue_message(&json!({"n": 1, "text": "가"}))
            .unwrap();
        host.enqueue_message(&json!({"n": 2, "text": "나"}))
            .unwrap();
        assert_eq!(host.pending_messages(), 2);
        assert_eq!(host.dispatch_messages().unwrap(), 2);
        assert_eq!(host.pending_messages(), 0);
        let outgoing = host.take_outgoing_messages();
        assert_eq!(outgoing.len(), 2);
        // onmessage runs first (posting while the log holds only its own
        // entry), then the deduplicated registered listener.
        assert_eq!(outgoing[0]["n"].as_i64(), Some(1));
        assert_eq!(outgoing[0]["seen"].as_i64(), Some(1));
        assert_eq!(outgoing[1]["n"].as_i64(), Some(2));
        assert_eq!(outgoing[1]["seen"].as_i64(), Some(3));
        assert!(host.take_outgoing_messages().is_empty());
        // A message queued before frame() is delivered before onFrame.
        host.enqueue_message(&json!({"n": 3, "text": "다"}))
            .unwrap();
        let commands = host.frame(&frame).expect("frame with message");
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => assert_eq!(
                text,
                "prop:1:가|listener:1|prop:2:나|listener:2|prop:3:다|listener:3"
            ),
            other => panic!("expected text, got {other:?}"),
        }
        let outgoing = host.take_outgoing_messages();
        assert_eq!(outgoing.len(), 1);
        assert_eq!(outgoing[0]["n"].as_i64(), Some(3));
        assert_eq!(outgoing[0]["seen"].as_i64(), Some(5));
        assert_eq!(host.dispatch_messages().unwrap(), 0);

        // removeEventListener stops delivery; other event types are ignored.
        let mut removed = VisualizerHost::new(
            r##"
                var calls = [];
                function first(e) { calls.push("first:" + e.data); }
                function second(e) { calls.push("second:" + e.data); }
                addEventListener("message", first);
                addEventListener("message", second);
                addEventListener("click", first);
                removeEventListener("message", first);
                removeEventListener("click", second);
                function onFrame() {
                    return [["text", calls.join("|"), 0, 0, "10px monospace", "#fff"]];
                }
            "##,
        )
        .expect("listener plugin loads");
        removed.enqueue_message(&json!("x")).unwrap();
        assert_eq!(removed.dispatch_messages().unwrap(), 1);
        let commands = removed.frame(&frame).expect("listener frame");
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => assert_eq!(text, "second:x"),
            other => panic!("expected text, got {other:?}"),
        }

        // The inbox holds at most MAX_INBOX_MESSAGES and each dispatch
        // delivers at most MAX_MESSAGE_CALLBACKS_PER_FRAME messages.
        let mut limited = VisualizerHost::new(
            "var count = 0; self.onmessage = function () { count++; }; function onFrame() { count += 0; return []; }",
        )
        .expect("limited plugin loads");
        for index in 0..MAX_INBOX_MESSAGES {
            limited.enqueue_message(&json!(index)).unwrap();
        }
        let error = limited.enqueue_message(&json!("overflow")).unwrap_err();
        assert!(error.contains("inbox is full"), "{error}");
        assert_eq!(limited.pending_messages(), MAX_INBOX_MESSAGES);
        assert_eq!(
            limited.dispatch_messages().unwrap(),
            MAX_MESSAGE_CALLBACKS_PER_FRAME
        );
        assert_eq!(
            limited.pending_messages(),
            MAX_INBOX_MESSAGES - MAX_MESSAGE_CALLBACKS_PER_FRAME
        );
        assert_eq!(
            limited.dispatch_messages().unwrap(),
            MAX_INBOX_MESSAGES - MAX_MESSAGE_CALLBACKS_PER_FRAME
        );
        assert_eq!(limited.dispatch_messages().unwrap(), 0);

        // Outgoing messages are cloned at post time and capped.
        let mut outbox = VisualizerHost::new(
            r##"
                function onFrame() {
                    var payload = { n: 0 };
                    for (var i = 0; i < 70; i++) { payload.n = i; postMessage(payload); }
                    payload.n = 999;
                    return [];
                }
            "##,
        )
        .expect("outbox plugin loads");
        outbox.frame(&frame).expect("outbox frame");
        let posted = outbox.take_outgoing_messages();
        assert_eq!(posted.len(), MAX_OUTGOING_MESSAGES);
        assert_eq!(posted[0]["n"].as_i64(), Some(0));
        assert_eq!(
            posted[MAX_OUTGOING_MESSAGES - 1]["n"].as_i64(),
            Some(MAX_OUTGOING_MESSAGES as i64 - 1)
        );

        // Handler exceptions fail the dispatch/frame; uncopyable messages
        // throw DataCloneError like a real Worker.
        let mut failing = VisualizerHost::new(
            "self.onmessage = function () { throw new Error('bad message'); }; function onFrame() { return []; }",
        )
        .expect("failing plugin loads");
        failing.enqueue_message(&json!({"x": 1})).unwrap();
        let error = failing.dispatch_messages().unwrap_err();
        assert!(
            error.contains("message handler failed") && error.contains("bad message"),
            "{error}"
        );
        assert_eq!(failing.pending_messages(), 0);
        failing.enqueue_message(&json!({"x": 2})).unwrap();
        let error = failing.frame(&frame).unwrap_err();
        assert!(
            error.contains("message handler failed") && error.contains("bad message"),
            "{error}"
        );
        let mut clone_error = VisualizerHost::new(
            "function onFrame() { self.postMessage(function () {}); return []; }",
        )
        .expect("clone error plugin loads");
        let error = clone_error.frame(&frame).unwrap_err();
        assert!(error.contains("DataCloneError"), "{error}");
    }

    #[test]
    fn worker_thread_exchanges_messages_with_the_plugin() {
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        };
        let script = r##"
            var last = "none";
            self.onmessage = function (event) {
                if (event.data.type === "ping") {
                    last = "pong:" + event.data.n;
                    postMessage({ type: "pong", n: event.data.n });
                }
            };
            function onFrame() {
                return [["text", last, 0, 0, "10px monospace", "#fff"]];
            }
        "##;
        let mut worker = VisualizerWorker::start(script.to_string()).expect("worker starts");
        assert!(worker.send_frame(frame.clone()));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("frame result")
            .expect("frame renders");
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => assert_eq!(text, "none"),
            other => panic!("expected text, got {other:?}"),
        }
        assert!(worker.poll_messages().is_empty());
        assert!(worker.send_message(json!({"type": "ping", "n": 7})));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut received = Vec::new();
        while received.is_empty() && std::time::Instant::now() < deadline {
            received.extend(worker.poll_messages());
            if received.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        }
        assert_eq!(received.len(), 1);
        assert_eq!(received[0]["type"].as_str(), Some("pong"));
        assert_eq!(received[0]["n"].as_i64(), Some(7));
        assert!(worker.poll().is_none());
        assert!(worker.send_frame(frame.clone()));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("second frame result")
            .expect("second frame renders");
        match &commands[0] {
            VisualizerCommand::Text { text, .. } => assert_eq!(text, "pong:7"),
            other => panic!("expected text, got {other:?}"),
        }

        // Timers can call postMessage too; the worker loop forwards the
        // outbox after a timer tick.
        let mut ticking = VisualizerWorker::start(
            "setInterval(function () { postMessage({ tick: 1 }); }, 5); function onFrame() { return []; }"
                .to_string(),
        )
        .expect("ticking worker starts");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut ticks = Vec::new();
        while ticks.is_empty() && std::time::Instant::now() < deadline {
            ticks.extend(ticking.poll_messages());
            if ticks.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        }
        assert!(!ticks.is_empty(), "timer never posted a message");
        assert_eq!(ticks[0]["tick"].as_i64(), Some(1));

        // A throwing message handler is reported through the result channel
        // so the host can fall back to the built-in spectrum.
        let mut handler_error = VisualizerWorker::start(
            "self.onmessage = function () { throw new Error('bad handler'); }; function onFrame() { return []; }"
                .to_string(),
        )
        .expect("handler error worker starts");
        assert!(handler_error.send_message(json!({"x": 1})));
        let error = wait_worker(&mut handler_error, std::time::Duration::from_secs(2))
            .expect("handler error result")
            .unwrap_err();
        assert!(
            error.contains("message handler failed") && error.contains("bad handler"),
            "{error}"
        );
    }

    #[test]
    fn worker_accepts_a_bom_prefixed_script() {
        // A user visualizer saved with a UTF-8 BOM (Notepad/PowerShell) still
        // evaluates; U+FEFF is ECMAScript whitespace.
        let script = "\u{feff}function onFrame(data) { return [[\"circle\", 1, 1, 1, \"#fff\"]]; }";
        let mut worker = VisualizerWorker::start(script.to_string()).expect("BOM worker starts");
        let frame = VisualizerFrame {
            bars: [0.0; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.0,
        };
        assert!(worker.send_frame(frame));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("BOM frame result")
            .expect("BOM frame renders");
        assert!(matches!(commands[0], VisualizerCommand::Circle { .. }));
    }

    #[test]
    fn worker_thread_evaluates_plugin_frames_and_reports_errors() {
        let frame = VisualizerFrame {
            bars: [0.5; 32],
            width: DESIGN_WIDTH,
            height: DESIGN_HEIGHT,
            dpr: 1.0,
            playing: true,
            time: 0.25,
        };
        let script = include_str!("../../../plugins/example-visualizer/visualizer.js");
        let mut worker = VisualizerWorker::start(script.to_string()).expect("worker starts");
        assert!(worker.poll().is_none());
        assert!(worker.send_frame(frame.clone()));
        let commands = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("frame result arrives")
            .expect("frame renders");
        assert_eq!(commands.len(), 6);
        // A second frame reuses the same worker/context.
        assert!(worker.send_frame(frame.clone()));
        let second = wait_worker(&mut worker, std::time::Duration::from_secs(2))
            .expect("second frame")
            .expect("second frame renders");
        assert_eq!(second.len(), 6);
        drop(worker);

        // Scripts that fail to load never reach the worker loop.
        assert!(VisualizerWorker::start("var x = 1;".to_string()).is_err());
        assert!(VisualizerWorker::start("function onFrame( {".to_string()).is_err());

        // Throws inside onFrame surface as frame errors, not init errors.
        let mut throwing =
            VisualizerWorker::start("function onFrame() { throw new Error('boom'); }".to_string())
                .expect("throwing plugin starts");
        assert!(throwing.send_frame(frame.clone()));
        let error = wait_worker(&mut throwing, std::time::Duration::from_secs(2))
            .expect("error result")
            .unwrap_err();
        assert!(error.contains("boom"), "unexpected error: {error}");

        // Infinite loops are stopped by Boa's per-call loop limit.
        let mut looping =
            VisualizerWorker::start("function onFrame() { while (true) {} }".to_string())
                .expect("looping plugin starts");
        assert!(looping.send_frame(frame.clone()));
        assert!(
            wait_worker(&mut looping, std::time::Duration::from_secs(2))
                .expect("loop error result")
                .is_err()
        );

        // A top-level infinite loop is stopped by the loop limit at load time.
        assert!(VisualizerWorker::start("while (true) {}".to_string()).is_err());

        // A slow script that exceeds the init timeout is abandoned instead of
        // blocking the caller; the worker thread finishes on its own.
        let slow = "let acc = 0; for (let i = 0; i < 999999; i++) { acc += Math.sin(i); } function onFrame() { return []; }";
        let start = std::time::Instant::now();
        let timed_out = VisualizerWorker::start_with_timeout(
            slow.to_string(),
            std::time::Duration::from_millis(1),
        );
        match timed_out {
            Err(error) => assert!(error.contains("timed out"), "unexpected error: {error}"),
            Ok(_) => panic!("slow script should exceed a 1 ms init timeout"),
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn named_css_colors_are_supported() {
        assert_eq!(css_color("transparent", hsla(0.0, 0.0, 0.0, 1.0)).a, 0.0);
        assert_eq!(css_color("white", hsla(0.0, 0.0, 0.5, 1.0)).l, 1.0);
        let fallback = hsla(0.5, 0.5, 0.5, 1.0);
        assert_eq!(css_color("not-a-color", fallback), fallback);
        assert!(parse_css_color("rgba(255,164,43,0.9)").is_some());
    }

    #[test]
    fn outgoing_notice_messages_are_parsed_and_bounded() {
        assert_eq!(
            parse_visualizer_notice(&json!({ "type": "notice", "text": "  시각화 준비됨  " }))
                .as_deref(),
            Some("시각화 준비됨")
        );
        let max = "가".repeat(MAX_VISUALIZER_NOTICE_CHARS);
        assert_eq!(
            parse_visualizer_notice(&json!({ "type": "notice", "text": max }))
                .map(|text| text.chars().count()),
            Some(MAX_VISUALIZER_NOTICE_CHARS)
        );
        for ignored in [
            json!({ "type": "notice" }),
            json!({ "type": "notice", "text": "" }),
            json!({ "type": "notice", "text": "   " }),
            json!({ "type": "notice", "text": 5 }),
            json!({ "type": "notice", "text": "x".repeat(MAX_VISUALIZER_NOTICE_CHARS + 1) }),
            json!({ "type": "state", "text": "not a notice" }),
            json!("notice"),
        ] {
            assert_eq!(
                parse_visualizer_notice(&ignored),
                None,
                "{ignored} must be ignored"
            );
        }
    }
}
