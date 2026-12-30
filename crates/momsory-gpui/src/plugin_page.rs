//! Declarative plugin pages (`tool` plugins, Glint-style `places`).
//!
//! A tool plugin's JS entry runs in a Boa worker (same runtime limits as the
//! visualizer host, no fetch/timers) and talks to the host with a small
//! message protocol:
//!
//! * Host → plugin: `{ "type": "init", "theme": { … }, "themeId": "<active
//!   theme id>", "storage": { … },
//!   "plugin": { "id", "name" }, "place": { "id", "label" }, "skin": { "id",
//!   "name", "colors": { token: "#rrggbb" }, "chromePalette": { … } | null }
//!   | null, "userThemes": ["<user theme id>", …], "bundleThemes": ["<bundle
//!   theme folder id>", …] }` once when the page opens
//!   (`skin` is a read-only color snapshot of the active player skin for the
//!   one-way theme ← skin bridge; `userThemes` lists non-built-in theme ids on
//!   disk so a page can warn before overwriting one; `bundleThemes` is the
//!   subset owned by a `<themes>/<id>/theme.json` bundle folder, which must
//!   not be `<id>.json` save targets; tool pages never get skin
//!   write APIs), `{ "type": "event", "id", "action", "value"? }` for
//!   each control interaction (`action` = `click`, `toggle`, `change`, or
//!   `cancel` when an inline input editor is dismissed without committing; a
//!   `clipboard-read` request is answered with `action = "clipboard"` and
//!   the clipboard text — or an empty string — as `value`),
//!   and — after the plugin opts in with a `tick`
//!   message — `{ "type": "tick", "now", "elapsedMs", "deltaMs" }` on the
//!   requested interval (`now` = Unix ms; elapsed since the page opened; delta
//!   since the previous tick or since ticking was armed).
//! * Plugin → host: `postMessage(message)` queues JSON messages; the host
//!   drains at most [`MAX_OUTGOING_MESSAGES`] after each call. Supported
//!   messages:
//!   - `{ "type": "ui", "tree": { "type": "page", "children": [ … ] } }`
//!     replaces the rendered page (see [`parse_page_tree`] for the node types
//!     and limits);
//!   - `{ "type": "theme-preview", "id", "theme": { … } }` (capability
//!     `looks`): validates a portable momsory theme JSON and shows it live;
//!   - `{ "type": "theme-save", "id", "theme": { … } }` (capability `looks`):
//!     validates and saves it as `<themes>/<id>.json`, reloads and keeps it;
//!   - `{ "type": "storage-set", "data": { … } }` (capability `storage`):
//!     persists a JSON object (≤ 64 KiB, depth ≤ 16) as the plugin's storage;
//!   - `{ "type": "tick", "intervalMs": 0 | 100..=5000 }`: opts into (or
//!     reschedules / turns off with `0`) host-driven tick messages; ticks need
//!     no capability and carry only clock values — the page stays script-only
//!     (no JS timers, fetch or file APIs);
//!   - `{ "type": "copy", "text": "…" }`: copies plain text (1 byte up to
//!     [`MAX_PLUGIN_COPY_BYTES`]) to the system clipboard; needs no capability
//!     and the host does not post its own notice (plugins usually pair it
//!     with a `notice`);
//!   - `{ "type": "clipboard-read", "id": "<control id>" }`: asks the host to
//!     read the system clipboard; needs no capability. The host pushes
//!     `{ "type": "event", "id", "action": "clipboard", "value": "<text>" }`
//!     back onto the request queue (empty `value` when the clipboard has no
//!     text or the text exceeds [`MAX_PLUGIN_PASTE_BYTES`]), so plugins handle
//!     the reply like any other event on a later request;
//!   - `{ "type": "notice", "text" }`: short status notice.
//!
//! Requests are run asynchronously by the UI (one in flight, queued events,
//! coalesced live inputs, at most one queued tick) with a [`PAGE_TIMEOUT`]
//! budget; Boa's loop/recursion/stack limits bound the script.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use boa_engine::{Context, Source};
use serde_json::Value;

use crate::visualizer::{LOOP_ITERATION_LIMIT, RECURSION_LIMIT, STACK_SIZE_LIMIT};

/// Script timeout per host request (init/event).
pub const PAGE_TIMEOUT: Duration = Duration::from_millis(1200);
/// Maximum messages parsed from one plugin call.
pub const MAX_OUTGOING_MESSAGES: usize = 16;
/// Declarative UI bounds.
pub const MAX_PAGE_NODES: usize = 200;
pub const MAX_PAGE_DEPTH: usize = 8;
pub const MAX_PAGE_CHILDREN: usize = 24;
pub const MAX_PAGE_TABS: usize = 8;
pub const MAX_PAGE_OPTIONS: usize = 32;
pub const MAX_PAGE_HEADING_CHARS: usize = 120;
pub const MAX_PAGE_TEXT_CHARS: usize = 400;
pub const MAX_PAGE_LABEL_CHARS: usize = 80;
pub const MAX_PAGE_VALUE_CHARS: usize = 80;
pub const MAX_PAGE_INPUT_VALUE_CHARS: usize = 200;
pub const MAX_PAGE_PLACEHOLDER_CHARS: usize = 80;
pub const MAX_PAGE_UNIT_CHARS: usize = 12;
/// Maximum clipboard text size accepted in a `copy` message (64 KiB).
pub const MAX_PLUGIN_COPY_BYTES: usize = 64 * 1024;
/// Maximum clipboard text size returned for a `clipboard-read` request (64 KiB).
pub const MAX_PLUGIN_PASTE_BYTES: usize = 64 * 1024;
/// Per-plugin persistent storage limits (`storage` capability): JSON object,
/// pretty-serialized size and nesting depth.
pub const MAX_PLUGIN_STORAGE_BYTES: usize = 64 * 1024;
pub const MAX_PLUGIN_STORAGE_DEPTH: usize = 16;
/// Host-driven page tick bounds (milliseconds): `0` turns ticking off.
pub const PAGE_TICK_MIN_MS: u64 = 100;
pub const PAGE_TICK_MAX_MS: u64 = 5000;

/// True for a host→plugin `{ "type": "tick", … }` message.
pub fn is_tick_message(message: &Value) -> bool {
    message.get("type").and_then(Value::as_str) == Some("tick")
}

/// Validates a plugin→host `{ "type": "tick", "intervalMs": … }` message:
/// `Ok(None)` = ticking off (`0`), `Ok(Some(ms))` = 100–5000 ms interval.
pub fn parse_tick_interval(message: &Value) -> Result<Option<u64>, String> {
    let Some(ms) = message.get("intervalMs").and_then(Value::as_u64) else {
        return Err(format!(
            "tick 간격은 0(끄기) 또는 {PAGE_TICK_MIN_MS}–{PAGE_TICK_MAX_MS}(ms) 정수여야 합니다"
        ));
    };
    if ms == 0 {
        Ok(None)
    } else if (PAGE_TICK_MIN_MS..=PAGE_TICK_MAX_MS).contains(&ms) {
        Ok(Some(ms))
    } else {
        Err(format!(
            "tick 간격은 0(끄기) 또는 {PAGE_TICK_MIN_MS}–{PAGE_TICK_MAX_MS}(ms) 정수여야 합니다"
        ))
    }
}

const PAGE_SHIM: &str = r#"
var console = {
  log: function () {},
  info: function () {},
  warn: function () {},
  error: function () {},
  debug: function () {}
};
var self = globalThis;
var __hostOutbox = [];
function postMessage(message) {
  __hostOutbox.push(JSON.parse(JSON.stringify(message === undefined ? null : message)));
}
function __hostDeliver(json) {
  __hostOutbox = [];
  var event = { type: "message", data: JSON.parse(json) };
  var handler = self.onmessage;
  if (typeof handler === "function") handler.call(self, event);
  return JSON.stringify(__hostOutbox);
}
"#;

/// One JSON message returned by the plugin worker.
pub type PageMessages = Vec<Value>;

/// A running tool-plugin page worker thread. Dropping it lets the thread exit
/// when its next channel receive fails.
pub struct PageWorker {
    tx: Option<Sender<Value>>,
    reply_rx: Receiver<Result<PageMessages, String>>,
    failed: Option<String>,
}

impl PageWorker {
    /// Starts the worker thread immediately (never blocks the caller): the
    /// shim + plugin script are evaluated on that thread, and any script or
    /// `onmessage` error is returned by the first request. Use [`Self::send`] +
    /// [`Self::try_recv`] for non-blocking host calls (the UI tick polls), or
    /// [`Self::request`] for a blocking test/helper call.
    pub fn spawn(source: &str) -> Result<Self, String> {
        let (tx, msg_rx) = mpsc::channel::<Value>();
        let (reply_tx, reply_rx) = mpsc::channel::<Result<PageMessages, String>>();
        let script = source.to_string();
        thread::Builder::new()
            .name("momsory-plugin-page".to_string())
            .spawn(move || {
                let mut context = Context::default();
                {
                    let limits = context.runtime_limits_mut();
                    limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
                    limits.set_recursion_limit(RECURSION_LIMIT);
                    limits.set_stack_size_limit(STACK_SIZE_LIMIT);
                }
                let init = (|| -> Result<(), String> {
                    context
                        .eval(Source::from_bytes(PAGE_SHIM.as_bytes()))
                        .map_err(|error| format!("page shim error: {error}"))?;
                    context
                        .eval(Source::from_bytes(script.as_bytes()))
                        .map_err(|error| format!("plugin script error: {error}"))?;
                    let kind = context
                        .eval(Source::from_bytes(b"typeof onmessage"))
                        .map_err(|error| format!("plugin script error: {error}"))?;
                    let ok = kind
                        .as_string()
                        .map(|text| text.to_std_string_escaped() == "function")
                        .unwrap_or(false);
                    if !ok {
                        return Err("plugin script must define onmessage(event)".to_string());
                    }
                    Ok(())
                })();
                let init_error = init.err();
                while let Ok(message) = msg_rx.recv() {
                    let result = if let Some(error) = init_error.as_ref() {
                        Err(error.clone())
                    } else {
                        (|| -> Result<PageMessages, String> {
                            let json = serde_json::to_string(&message)
                                .map_err(|error| format!("page message not JSON: {error}"))?;
                            let literal = serde_json::to_string(&json)
                                .map_err(|error| format!("page message encode error: {error}"))?;
                            let value = context
                                .eval(Source::from_bytes(
                                    format!("__hostDeliver({literal})").as_bytes(),
                                ))
                                .map_err(|error| format!("page handler failed: {error}"))?;
                            let text = value
                                .as_string()
                                .map(|text| text.to_std_string_escaped())
                                .ok_or_else(|| {
                                "page handler returned no messages".to_string()
                            })?;
                            let parsed: Value = serde_json::from_str(&text)
                                .map_err(|error| format!("page messages not JSON: {error}"))?;
                            let Value::Array(mut messages) = parsed else {
                                return Err("page messages must be an array".to_string());
                            };
                            messages.truncate(MAX_OUTGOING_MESSAGES);
                            Ok(messages)
                        })()
                    };
                    if reply_tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| format!("페이지 워커를 시작하지 못했습니다: {error}"))?;
        Ok(Self {
            tx: Some(tx),
            reply_rx,
            failed: None,
        })
    }

    pub fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Queues one host message without waiting for the worker. The matched
    /// reply is collected later with [`Self::try_recv`].
    pub fn send(&mut self, message: &Value) -> Result<(), String> {
        if let Some(error) = self.failed.as_ref() {
            return Err(error.clone());
        }
        let Some(tx) = self.tx.as_ref() else {
            return Err("페이지 워커가 종료되었습니다".to_string());
        };
        if tx.send(message.clone()).is_err() {
            let error = "페이지 워커가 종료되었습니다".to_string();
            self.failed = Some(error.clone());
            return Err(error);
        }
        Ok(())
    }

    /// Non-blocking poll for the reply of the outstanding [`Self::send`].
    /// `None` means the worker is still evaluating.
    pub fn try_recv(&mut self) -> Option<Result<PageMessages, String>> {
        match self.reply_rx.try_recv() {
            Ok(result) => {
                if let Err(error) = &result {
                    self.failed = Some(error.clone());
                }
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                let error = "페이지 워커가 종료되었습니다".to_string();
                self.failed = Some(error.clone());
                Some(Err(error))
            }
        }
    }

    /// Gives up on the worker (host-side timeout): records the error and drops
    /// the request channel so the thread exits once it yields.
    pub fn mark_failed(&mut self, message: &str) {
        self.failed = Some(message.to_string());
        self.tx = None;
    }

    /// Blocking helper: sends one host message and waits up to
    /// [`PAGE_TIMEOUT`] for the messages the plugin posted while handling it.
    #[allow(dead_code)]
    pub fn request(&mut self, message: &Value) -> Result<PageMessages, String> {
        self.send(message)?;
        match self.reply_rx.recv_timeout(PAGE_TIMEOUT) {
            Ok(result) => {
                if let Err(error) = &result {
                    self.failed = Some(error.clone());
                }
                result
            }
            Err(_) => {
                let error = "플러그인 페이지 응답 시간 초과".to_string();
                self.failed = Some(error.clone());
                self.tx = None;
                Err(error)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageOption {
    pub value: String,
    pub label: String,
}

/// Validated declarative UI node (host renders these with native GPUI
/// widgets; plugin scripts never touch GPUI directly).
#[derive(Debug, Clone, PartialEq)]
pub enum PageNode {
    Heading {
        text: String,
    },
    Text {
        text: String,
        muted: bool,
    },
    Row {
        children: Vec<PageNode>,
    },
    Column {
        children: Vec<PageNode>,
    },
    Button {
        id: String,
        label: String,
        primary: bool,
    },
    Choice {
        id: String,
        label: String,
        value: String,
        options: Vec<PageOption>,
    },
    Toggle {
        id: String,
        label: String,
        value: bool,
    },
    /// Editable text field (host keeps one active inline editor at a time;
    /// Enter or `적용` sends a `change` event with the new string). With
    /// `color: true` the host instead renders a framed color picker
    /// (`ColorSelect`: palette, HSLA sliders, hex field) and sends `change`
    /// with the chosen `#rrggbb` string (or coalesced `input` events while the
    /// popover's sliders are dragged).
    Input {
        id: String,
        label: String,
        value: String,
        placeholder: Option<String>,
        color: bool,
        max_length: Option<usize>,
    },
    /// Numeric stepper (◀/▶ by `step`, clamped to `min..=max`; sends a numeric
    /// `change` event).
    Slider {
        id: String,
        label: String,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        unit: Option<String>,
    },
    /// Horizontal rule separating groups of controls.
    Divider,
    /// Collapsible titled group. `collapsed` is only the initial hint: the
    /// host keeps the user's expand/collapse choice in
    /// [`SectionCollapseState`] and toggling never sends an event to the
    /// plugin. `id` (optional) gives the section a stable key independent of
    /// its title.
    Section {
        id: Option<String>,
        title: String,
        collapsed: bool,
        children: Vec<PageNode>,
    },
    /// Horizontal tab strip: the host renders one tab button per entry and
    /// only the active tab's children. The active tab is host-local state
    /// keyed by `<plugin-id>::<id or "tabs">` (the first tab is the default)
    /// and switching tabs never sends an event to the plugin. `id` (optional)
    /// gives the strip a stable key.
    Tabs {
        id: Option<String>,
        tabs: Vec<PageTab>,
    },
}

/// One tab of a [`PageNode::Tabs`] node.
#[derive(Debug, Clone, PartialEq)]
pub struct PageTab {
    pub id: String,
    pub label: String,
    pub children: Vec<PageNode>,
}

/// Host-side expand/collapse state for plugin page `section` nodes, keyed by
/// `<plugin-id>::<section id or title>` (session-only; never persisted and
/// never sent to the plugin).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionCollapseState {
    overrides: BTreeMap<String, bool>,
}

/// Largest number of persisted section overrides accepted from
/// `gpui-state.json` (oldest-free sorted map is truncated deterministically).
pub const MAX_SECTION_OVERRIDES: usize = 512;

impl SectionCollapseState {
    /// State key for a section of `plugin_id`: the explicit `id` wins so a
    /// plugin can rename its title without losing the user's choice;
    /// otherwise the title is used.
    pub fn key(plugin_id: &str, id: Option<&str>, title: &str) -> String {
        match id {
            Some(id) => format!("{plugin_id}::id:{id}"),
            None => format!("{plugin_id}::title:{title}"),
        }
    }

    /// Rebuilds section overrides loaded from `gpui-state.json`
    /// (`pluginPageSections`). Empty or absurdly long keys are ignored and at
    /// most [`MAX_SECTION_OVERRIDES`] entries are kept, so a hand-edited or
    /// corrupt state file can never grow the map without bound.
    pub fn from_overrides(overrides: BTreeMap<String, bool>) -> Self {
        Self {
            overrides: overrides
                .into_iter()
                .filter(|(key, _)| !key.is_empty() && key.chars().count() <= 160)
                .take(MAX_SECTION_OVERRIDES)
                .collect(),
        }
    }

    /// All explicit overrides for persistence in `gpui-state.json`.
    pub fn overrides(&self) -> &BTreeMap<String, bool> {
        &self.overrides
    }

    /// Whether the section renders collapsed right now: an explicit user
    /// choice overrides the plugin's `collapsed` hint.
    pub fn is_collapsed(&self, plugin_id: &str, id: Option<&str>, title: &str, hint: bool) -> bool {
        self.overrides
            .get(&Self::key(plugin_id, id, title))
            .copied()
            .unwrap_or(hint)
    }

    /// Flips the section and returns the new collapsed state. Toggling only
    /// records a host-local override; it does not touch the plugin tree.
    pub fn toggle(&mut self, plugin_id: &str, id: Option<&str>, title: &str, hint: bool) -> bool {
        let key = Self::key(plugin_id, id, title);
        let next = !self.overrides.get(&key).copied().unwrap_or(hint);
        // Keep the live map within the persisted cap: once
        // MAX_SECTION_OVERRIDES distinct sections are recorded, a new section
        // keeps its hint (existing overrides still toggle) instead of growing
        // past what `from_overrides` would keep after a reload.
        if self.overrides.len() < MAX_SECTION_OVERRIDES || self.overrides.contains_key(&key) {
            self.overrides.insert(key, next);
            next
        } else {
            hint
        }
    }

    /// Drops every override belonging to `plugin_id` (called when a user
    /// plugin is deleted so `gpui-state.json` does not keep stale sections).
    /// Returns how many entries were removed.
    pub fn remove_plugin(&mut self, plugin_id: &str) -> usize {
        let prefix = format!("{plugin_id}::");
        let before = self.overrides.len();
        self.overrides.retain(|key, _| !key.starts_with(&prefix));
        before - self.overrides.len()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageTree {
    pub title: Option<String>,
    pub root: PageNode,
}

/// True when `tree` contains a control node (`button`, `choice`, `toggle`,
/// `input` or `slider`) with the given control id, at any nesting depth inside
/// rows/columns/sections/tabs (including controls of inactive tabs). Used by
/// the host to drop an inline editor whose control disappeared after a tree
/// update.
pub fn page_tree_has_control(tree: &PageTree, id: &str) -> bool {
    fn walk(node: &PageNode, id: &str) -> bool {
        match node {
            PageNode::Row { children }
            | PageNode::Column { children }
            | PageNode::Section { children, .. } => children.iter().any(|child| walk(child, id)),
            PageNode::Tabs { tabs, .. } => tabs
                .iter()
                .any(|tab| tab.children.iter().any(|child| walk(child, id))),
            PageNode::Button { id: other, .. }
            | PageNode::Choice { id: other, .. }
            | PageNode::Toggle { id: other, .. }
            | PageNode::Input { id: other, .. }
            | PageNode::Slider { id: other, .. } => other == id,
            PageNode::Heading { .. } | PageNode::Text { .. } | PageNode::Divider => false,
        }
    }
    walk(&tree.root, id)
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn valid_page_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn bounded_text(value: &Value, key: &str, max_chars: usize, what: &str) -> Result<String, String> {
    let text =
        string_field(value, key).ok_or_else(|| format!("{what}: `{key}` 문자열이 필요합니다"))?;
    if text.is_empty() || text.chars().count() > max_chars {
        return Err(format!("{what}: `{key}`은 1~{max_chars}자여야 합니다"));
    }
    Ok(text)
}

/// Validates a plugin's `copy` message: `text` must be a non-empty string of
/// at most [`MAX_PLUGIN_COPY_BYTES`] UTF-8 bytes (pretty JSON of a theme is a
/// few KiB). Returns the text to place on the clipboard.
pub fn validate_plugin_copy(message: &Value) -> Result<String, String> {
    let Some(text) = message.get("text").and_then(Value::as_str) else {
        return Err("copy 메시지에 text 문자열이 필요합니다".to_string());
    };
    if text.is_empty() {
        return Err("복사할 텍스트가 비어 있습니다".to_string());
    }
    if text.len() > MAX_PLUGIN_COPY_BYTES {
        return Err(format!(
            "복사할 텍스트가 너무 큽니다 (최대 {} KiB)",
            MAX_PLUGIN_COPY_BYTES / 1024
        ));
    }
    Ok(text.to_string())
}

/// Validates a plugin's `clipboard-read` request: returns the control `id`
/// (`[A-Za-z0-9_-]{1,64}`) that the host echoes in the `clipboard` event.
pub fn parse_clipboard_request(message: &Value) -> Result<String, String> {
    let id = string_field(message, "id").unwrap_or_default();
    if !valid_page_id(&id) {
        return Err("clipboard-read: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
    }
    Ok(id)
}

/// Validates and pretty-prints a plugin's `storage-set` payload: must be a
/// JSON object, at most [`MAX_PLUGIN_STORAGE_DEPTH`] levels deep and
/// [`MAX_PLUGIN_STORAGE_BYTES`] bytes once serialized.
pub fn validate_plugin_storage(data: &Value) -> Result<String, String> {
    let Value::Object(_) = data else {
        return Err("storage는 JSON 객체여야 합니다".to_string());
    };
    fn depth(value: &Value) -> usize {
        match value {
            Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
            Value::Object(map) => 1 + map.values().map(depth).max().unwrap_or(0),
            _ => 0,
        }
    }
    if depth(data) > MAX_PLUGIN_STORAGE_DEPTH {
        return Err(format!(
            "storage 중첩이 너무 깊습니다 (최대 {MAX_PLUGIN_STORAGE_DEPTH})"
        ));
    }
    let text = serde_json::to_string_pretty(data)
        .map_err(|error| format!("storage 직렬화 실패: {error}"))?;
    if text.len() > MAX_PLUGIN_STORAGE_BYTES {
        return Err(format!(
            "storage가 너무 큽니다 (최대 {} KiB)",
            MAX_PLUGIN_STORAGE_BYTES / 1024
        ));
    }
    Ok(text)
}

/// Reads a stored plugin storage file; corrupt or non-object contents fall
/// back to an empty object so a broken file never prevents the page opening.
pub fn parse_plugin_storage(bytes: &[u8]) -> Value {
    // Tolerate a UTF-8 BOM (some Windows editors add one when the file is
    // edited by hand); serde_json rejects it as a syntax error.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Removes the stored page data file for `plugin_id` from `storage_dir`
/// (`<config>/plugin-storage/<id>.json`) when it exists; returns `Ok(true)`
/// when a file was removed and `Ok(false)` when there was nothing to remove
/// (or the id is not a valid kebab plugin id, so the path cannot escape the
/// storage folder). Called when a user plugin is uninstalled.
pub fn remove_plugin_storage(storage_dir: &Path, plugin_id: &str) -> Result<bool, String> {
    if !crate::palette::is_kebab_id(plugin_id) {
        return Ok(false);
    }
    let path = storage_dir.join(format!("{plugin_id}.json"));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

/// Parses and validates a plugin page tree. Unknown node types and
/// out-of-range sizes are rejected with a message the host shows in the page
/// error banner.
pub fn parse_page_tree(value: &Value) -> Result<PageTree, String> {
    let Value::Object(root) = value else {
        return Err("페이지 트리는 JSON 객체여야 합니다".to_string());
    };
    if root.get("type").and_then(Value::as_str) != Some("page") {
        return Err("페이지 트리 root type은 `page`여야 합니다".to_string());
    }
    let title = match string_field(value, "title") {
        Some(text) => {
            if text.chars().count() > MAX_PAGE_LABEL_CHARS {
                return Err(format!("페이지 제목은 최대 {MAX_PAGE_LABEL_CHARS}자입니다"));
            }
            Some(text)
        }
        None => None,
    };
    let children = value
        .get("children")
        .and_then(Value::as_array)
        .ok_or_else(|| "페이지에는 `children` 배열이 필요합니다".to_string())?;
    let mut count = 0usize;
    let mut nodes = Vec::with_capacity(children.len());
    for child in children {
        nodes.push(parse_node(child, 1, &mut count)?);
    }
    Ok(PageTree {
        title,
        root: PageNode::Column { children: nodes },
    })
}

fn parse_node(value: &Value, depth: usize, count: &mut usize) -> Result<PageNode, String> {
    if depth > MAX_PAGE_DEPTH {
        return Err(format!(
            "페이지 UI 중첩이 너무 깊습니다 (최대 {MAX_PAGE_DEPTH})"
        ));
    }
    *count += 1;
    if *count > MAX_PAGE_NODES {
        return Err(format!(
            "페이지 UI 노드가 너무 많습니다 (최대 {MAX_PAGE_NODES})"
        ));
    }
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "페이지 노드에는 type이 필요합니다".to_string())?;
    match kind {
        "heading" => Ok(PageNode::Heading {
            text: bounded_text(value, "text", MAX_PAGE_HEADING_CHARS, "heading")?,
        }),
        "text" => Ok(PageNode::Text {
            text: bounded_text(value, "text", MAX_PAGE_TEXT_CHARS, "text")?,
            muted: value.get("muted").and_then(Value::as_bool).unwrap_or(false),
        }),
        "row" | "column" => {
            let children = value
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{kind}: `children` 배열이 필요합니다"))?;
            if children.len() > MAX_PAGE_CHILDREN {
                return Err(format!(
                    "{kind}: 자식이 너무 많습니다 (최대 {MAX_PAGE_CHILDREN})"
                ));
            }
            let mut nodes = Vec::with_capacity(children.len());
            for child in children {
                nodes.push(parse_node(child, depth + 1, count)?);
            }
            if kind == "row" {
                Ok(PageNode::Row { children: nodes })
            } else {
                Ok(PageNode::Column { children: nodes })
            }
        }
        "button" => {
            let id = string_field(value, "id").unwrap_or_default();
            if !valid_page_id(&id) {
                return Err("button: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
            }
            Ok(PageNode::Button {
                id,
                label: bounded_text(value, "label", MAX_PAGE_LABEL_CHARS, "button")?,
                primary: value
                    .get("primary")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        }
        "choice" => {
            let id = string_field(value, "id").unwrap_or_default();
            if !valid_page_id(&id) {
                return Err("choice: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
            }
            let label = bounded_text(value, "label", MAX_PAGE_LABEL_CHARS, "choice")?;
            let current = string_field(value, "value").unwrap_or_default();
            if current.chars().count() > MAX_PAGE_VALUE_CHARS {
                return Err(format!(
                    "choice: `value`는 최대 {MAX_PAGE_VALUE_CHARS}자입니다"
                ));
            }
            let raw_options = value
                .get("options")
                .and_then(Value::as_array)
                .ok_or_else(|| "choice: `options` 배열이 필요합니다".to_string())?;
            if raw_options.is_empty() || raw_options.len() > MAX_PAGE_OPTIONS {
                return Err(format!(
                    "choice: options는 1~{MAX_PAGE_OPTIONS}개여야 합니다"
                ));
            }
            let mut options = Vec::with_capacity(raw_options.len());
            for option in raw_options {
                let (value_text, label_text) = match option {
                    Value::String(text) => (text.clone(), text.clone()),
                    Value::Object(_) => {
                        let value_text = string_field(option, "value").unwrap_or_default();
                        let label_text =
                            string_field(option, "label").unwrap_or_else(|| value_text.clone());
                        (value_text, label_text)
                    }
                    _ => {
                        return Err(
                            "choice: 각 option은 문자열 또는 {value,label} 객체여야 합니다"
                                .to_string(),
                        );
                    }
                };
                if value_text.is_empty()
                    || value_text.chars().count() > MAX_PAGE_VALUE_CHARS
                    || label_text.is_empty()
                    || label_text.chars().count() > MAX_PAGE_VALUE_CHARS
                {
                    return Err(format!(
                        "choice: option 값/라벨은 1~{MAX_PAGE_VALUE_CHARS}자여야 합니다"
                    ));
                }
                options.push(PageOption {
                    value: value_text,
                    label: label_text,
                });
            }
            Ok(PageNode::Choice {
                id,
                label,
                value: current,
                options,
            })
        }
        "toggle" => {
            let id = string_field(value, "id").unwrap_or_default();
            if !valid_page_id(&id) {
                return Err("toggle: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
            }
            let label = bounded_text(value, "label", MAX_PAGE_LABEL_CHARS, "toggle")?;
            let on = value
                .get("value")
                .and_then(Value::as_bool)
                .ok_or_else(|| "toggle: `value` 불리언이 필요합니다".to_string())?;
            Ok(PageNode::Toggle {
                id,
                label,
                value: on,
            })
        }
        "input" => {
            let id = string_field(value, "id").unwrap_or_default();
            if !valid_page_id(&id) {
                return Err("input: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
            }
            let label = bounded_text(value, "label", MAX_PAGE_LABEL_CHARS, "input")?;
            let current = string_field(value, "value").unwrap_or_default();
            if current.chars().count() > MAX_PAGE_INPUT_VALUE_CHARS {
                return Err(format!(
                    "input: `value`는 최대 {MAX_PAGE_INPUT_VALUE_CHARS}자입니다"
                ));
            }
            let placeholder = match string_field(value, "placeholder") {
                Some(text) => {
                    if text.chars().count() > MAX_PAGE_PLACEHOLDER_CHARS {
                        return Err(format!(
                            "input: `placeholder`는 최대 {MAX_PAGE_PLACEHOLDER_CHARS}자입니다"
                        ));
                    }
                    Some(text)
                }
                None => None,
            };
            let max_length = match value.get("maxLength") {
                Some(Value::Number(number)) => {
                    let length = number.as_u64().unwrap_or(0) as usize;
                    if !(1..=MAX_PAGE_INPUT_VALUE_CHARS).contains(&length) {
                        return Err(format!(
                            "input: `maxLength`는 1~{MAX_PAGE_INPUT_VALUE_CHARS} 범위여야 합니다"
                        ));
                    }
                    Some(length)
                }
                Some(_) => return Err("input: `maxLength`는 숫자여야 합니다".to_string()),
                None => None,
            };
            Ok(PageNode::Input {
                id,
                label,
                value: current,
                placeholder,
                color: value.get("color").and_then(Value::as_bool).unwrap_or(false),
                max_length,
            })
        }
        "slider" => {
            let id = string_field(value, "id").unwrap_or_default();
            if !valid_page_id(&id) {
                return Err("slider: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
            }
            let label = bounded_text(value, "label", MAX_PAGE_LABEL_CHARS, "slider")?;
            let number = |key: &str| -> Result<f64, String> {
                value
                    .get(key)
                    .and_then(Value::as_f64)
                    .filter(|number| number.is_finite() && number.abs() <= 1.0e9)
                    .ok_or_else(|| format!("slider: `{key}` 유한한 숫자가 필요합니다"))
            };
            let min = number("min")?;
            let max = number("max")?;
            let step = number("step")?;
            let current = number("value")?;
            if min >= max {
                return Err("slider: `min`은 `max`보다 작아야 합니다".to_string());
            }
            if step <= 0.0 {
                return Err("slider: `step`은 0보다 커야 합니다".to_string());
            }
            if current < min || current > max {
                return Err("slider: `value`는 min..max 범위여야 합니다".to_string());
            }
            let unit = match string_field(value, "unit") {
                Some(text) => {
                    if text.is_empty() || text.chars().count() > MAX_PAGE_UNIT_CHARS {
                        return Err(format!(
                            "slider: `unit`은 1~{MAX_PAGE_UNIT_CHARS}자여야 합니다"
                        ));
                    }
                    Some(text)
                }
                None => None,
            };
            Ok(PageNode::Slider {
                id,
                label,
                value: current,
                min,
                max,
                step,
                unit,
            })
        }
        "divider" => Ok(PageNode::Divider),
        "section" => {
            let title = bounded_text(value, "title", MAX_PAGE_LABEL_CHARS, "section")?;
            let id = match value.get("id") {
                Some(Value::Null) | None => None,
                Some(Value::String(text)) => {
                    if !valid_page_id(text) {
                        return Err("section: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
                    }
                    Some(text.clone())
                }
                Some(_) => return Err("section: `id`는 문자열이어야 합니다".to_string()),
            };
            let collapsed = value
                .get("collapsed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let children = value
                .get("children")
                .and_then(Value::as_array)
                .ok_or_else(|| "section: `children` 배열이 필요합니다".to_string())?;
            if children.len() > MAX_PAGE_CHILDREN {
                return Err(format!(
                    "section: 자식이 너무 많습니다 (최대 {MAX_PAGE_CHILDREN})"
                ));
            }
            let mut nodes = Vec::with_capacity(children.len());
            for child in children {
                nodes.push(parse_node(child, depth + 1, count)?);
            }
            Ok(PageNode::Section {
                id,
                title,
                collapsed,
                children: nodes,
            })
        }
        "tabs" => {
            let id = match value.get("id") {
                Some(Value::Null) | None => None,
                Some(Value::String(text)) => {
                    if !valid_page_id(text) {
                        return Err("tabs: `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
                    }
                    Some(text.clone())
                }
                Some(_) => return Err("tabs: `id`는 문자열이어야 합니다".to_string()),
            };
            let raw_tabs = value
                .get("tabs")
                .and_then(Value::as_array)
                .ok_or_else(|| "tabs: `tabs` 배열이 필요합니다".to_string())?;
            if raw_tabs.is_empty() || raw_tabs.len() > MAX_PAGE_TABS {
                return Err(format!("tabs: tabs는 1~{MAX_PAGE_TABS}개여야 합니다"));
            }
            let mut tabs = Vec::with_capacity(raw_tabs.len());
            let mut seen_ids = std::collections::BTreeSet::new();
            for tab in raw_tabs {
                let tab_id = string_field(tab, "id").unwrap_or_default();
                if !valid_page_id(&tab_id) {
                    return Err("tabs: 각 탭 `id`는 영문/숫자/-/_ 1~64자여야 합니다".to_string());
                }
                if !seen_ids.insert(tab_id.clone()) {
                    return Err(format!("tabs: 탭 id가 중복됩니다: {tab_id}"));
                }
                let label = bounded_text(tab, "label", MAX_PAGE_LABEL_CHARS, "tabs")?;
                let children = tab
                    .get("children")
                    .and_then(Value::as_array)
                    .ok_or_else(|| "tabs: 각 탭에 `children` 배열이 필요합니다".to_string())?;
                if children.len() > MAX_PAGE_CHILDREN {
                    return Err(format!(
                        "tabs: 자식이 너무 많습니다 (최대 {MAX_PAGE_CHILDREN})"
                    ));
                }
                let mut nodes = Vec::with_capacity(children.len());
                for child in children {
                    nodes.push(parse_node(child, depth + 1, count)?);
                }
                tabs.push(PageTab {
                    id: tab_id,
                    label,
                    children: nodes,
                });
            }
            Ok(PageNode::Tabs { id, tabs })
        }
        other => Err(format!("지원하지 않는 페이지 노드 type: `{other}`")),
    }
}

/// Next slider value after one `step` (clamped to `min..=max`, float noise
/// rounded to 6 decimals).
pub fn step_page_number(value: f64, min: f64, max: f64, step: f64, forward: bool) -> f64 {
    let raw = if forward { value + step } else { value - step };
    (raw.clamp(min, max) * 1.0e6).round() / 1.0e6
}

/// Compact display for a slider value (`10`, `0.5`, `0.05`).
pub fn format_page_number(value: f64) -> String {
    let rounded = (value * 1.0e6).round() / 1.0e6;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    if (rounded - rounded.round()).abs() < 1.0e-9 {
        format!("{rounded:.0}")
    } else {
        let text = format!("{rounded:.6}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        text.to_string()
    }
}

/// Next/previous option value for a `choice` control (wraps; unknown current
/// selects the first option forward / last backward).
pub fn choice_neighbor(options: &[PageOption], current: &str, forward: bool) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    let len = options.len();
    let next = match options.iter().position(|option| option.value == current) {
        Some(index) => {
            if forward {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            }
        }
        None => {
            if forward {
                0
            } else {
                len - 1
            }
        }
    };
    Some(options[next].value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every node below `root` (depth-first), descending through rows, columns
    /// and sections so Theme Studio controls inside sections stay reachable.
    fn page_children(root: &PageNode) -> Vec<&PageNode> {
        fn walk_children<'a>(children: &'a [PageNode], out: &mut Vec<&'a PageNode>) {
            for child in children {
                walk(child, out);
            }
        }
        fn walk<'a>(node: &'a PageNode, out: &mut Vec<&'a PageNode>) {
            out.push(node);
            match node {
                PageNode::Row { children }
                | PageNode::Column { children }
                | PageNode::Section { children, .. } => walk_children(children, out),
                PageNode::Tabs { tabs, .. } => {
                    for tab in tabs {
                        walk_children(&tab.children, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        match root {
            PageNode::Row { children }
            | PageNode::Column { children }
            | PageNode::Section { children, .. } => walk_children(children, &mut out),
            PageNode::Tabs { tabs, .. } => {
                for tab in tabs {
                    walk_children(&tab.children, &mut out);
                }
            }
            _ => {}
        }
        out
    }

    #[test]
    fn page_tree_parses_all_node_types_and_rejects_out_of_range_trees() {
        let tree = parse_page_tree(&json!({
            "type": "page",
            "title": "Theme Studio",
            "children": [
                { "type": "heading", "text": "Theme Studio" },
                { "type": "text", "text": "색을 고르세요", "muted": true },
                {
                    "type": "row",
                    "children": [
                        { "type": "button", "id": "try-on", "label": "Try on", "primary": true },
                        { "type": "toggle", "id": "auto-save", "label": "자동 저장", "value": false }
                    ]
                },
                {
                    "type": "choice",
                    "id": "preset",
                    "label": "프리셋",
                    "value": "dusk",
                    "options": [
                        "dusk",
                        { "value": "paper", "label": "Paper" }
                    ]
                },
                {
                    "type": "column",
                    "children": [
                        { "type": "button", "id": "save", "label": "저장" }
                    ]
                },
                {
                    "type": "input",
                    "id": "accent-hex",
                    "label": "강조 색 (#rrggbb)",
                    "value": "#b388ff",
                    "placeholder": "#rrggbb",
                    "color": true,
                    "maxLength": 7
                },
                {
                    "type": "slider",
                    "id": "opacity",
                    "label": "패널 불투명도",
                    "value": 90,
                    "min": 20,
                    "max": 100,
                    "step": 5,
                    "unit": "%"
                }
            ]
        }))
        .expect("valid page tree");
        assert_eq!(tree.title.as_deref(), Some("Theme Studio"));
        let PageNode::Column { children } = tree.root else {
            panic!("root column");
        };
        assert_eq!(children.len(), 7);
        assert!(matches!(&children[0], PageNode::Heading { text } if text == "Theme Studio"));
        assert!(matches!(&children[1], PageNode::Text { muted: true, .. }));
        let PageNode::Row { children: row } = &children[2] else {
            panic!("row");
        };
        assert!(matches!(&row[0], PageNode::Button { id, primary: true, .. } if id == "try-on"));
        assert!(matches!(&row[1], PageNode::Toggle { id, value: false, .. } if id == "auto-save"));
        let PageNode::Choice { options, value, .. } = &children[3] else {
            panic!("choice");
        };
        assert_eq!(value, "dusk");
        assert_eq!(options.len(), 2);
        assert_eq!(options[1].label, "Paper");
        assert!(matches!(&children[4], PageNode::Column { children } if children.len() == 1));
        assert!(matches!(
            &children[5],
            PageNode::Input {
                id,
                value,
                color: true,
                max_length: Some(7),
                placeholder: Some(placeholder),
                ..
            } if id == "accent-hex" && value == "#b388ff" && placeholder == "#rrggbb"
        ));
        assert!(matches!(
            &children[6],
            PageNode::Slider {
                id,
                value,
                min,
                max,
                step,
                unit: Some(unit),
                ..
            } if id == "opacity"
                && (*value - 90.0).abs() < 1e-9
                && (*min - 20.0).abs() < 1e-9
                && (*max - 100.0).abs() < 1e-9
                && (*step - 5.0).abs() < 1e-9
                && unit == "%"
        ));

        // Rejections: wrong root, missing fields, unknown types, limits.
        assert!(parse_page_tree(&json!([])).is_err());
        assert!(parse_page_tree(&json!({ "type": "column", "children": [] })).is_err());
        assert!(parse_page_tree(&json!({ "type": "page" })).is_err());
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "unknown" }]
            }))
            .is_err()
        );
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "button", "id": "Bad ID", "label": "x" }]
            }))
            .is_err()
        );
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "toggle", "id": "x", "label": "x" }]
            }))
            .is_err()
        );
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "choice", "id": "x", "label": "x", "options": [] }]
            }))
            .is_err()
        );
        // > MAX_PAGE_NODES nodes.
        let many: Vec<Value> = (0..=MAX_PAGE_NODES)
            .map(|index| json!({ "type": "text", "text": format!("line {index}") }))
            .collect();
        assert!(parse_page_tree(&json!({ "type": "page", "children": many })).is_err());
        // > MAX_PAGE_DEPTH nesting.
        let mut deep = json!({ "type": "text", "text": "deep" });
        for _ in 0..=MAX_PAGE_DEPTH {
            deep = json!({ "type": "column", "children": [deep] });
        }
        assert!(parse_page_tree(&json!({ "type": "page", "children": [deep] })).is_err());
        // Long text / too many row children.
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "heading", "text": "x".repeat(MAX_PAGE_HEADING_CHARS + 1) }]
            }))
            .is_err()
        );
        let row_many: Vec<Value> = (0..=MAX_PAGE_CHILDREN)
            .map(|index| json!({ "type": "button", "id": format!("b{index}"), "label": "b" }))
            .collect();
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "row", "children": row_many }]
            }))
            .is_err()
        );
        // Input and slider validation.
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "input", "id": "Bad ID", "label": "x", "value": "" }]
            }))
            .is_err()
        );
        assert!(parse_page_tree(&json!({
            "type": "page",
            "children": [{ "type": "input", "id": "hex", "label": "x", "value": "", "maxLength": 0 }]
        }))
        .is_err());
        assert!(parse_page_tree(&json!({
            "type": "page",
            "children": [{ "type": "input", "id": "hex", "label": "x", "value": "", "maxLength": "7" }]
        }))
        .is_err());
        assert!(parse_page_tree(&json!({
            "type": "page",
            "children": [{ "type": "input", "id": "hex", "label": "x", "value": "v".repeat(MAX_PAGE_INPUT_VALUE_CHARS + 1) }]
        }))
        .is_err());
        assert!(parse_page_tree(&json!({
            "type": "page",
            "children": [{ "type": "input", "id": "hex", "label": "x", "value": "", "placeholder": "p".repeat(MAX_PAGE_PLACEHOLDER_CHARS + 1) }]
        }))
        .is_err());
        for bad_slider in [
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 5, "max": 5, "step": 1 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 10, "max": 0, "step": 1 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 0, "max": 10, "step": 0 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 11, "min": 0, "max": 10, "step": 1 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 0, "max": 10, "step": -1 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 0, "max": 10 }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 0, "max": 10, "step": 1, "unit": "" }),
            json!({ "type": "slider", "id": "s", "label": "S", "value": 5, "min": 0, "max": 10, "step": 1, "unit": "u".repeat(MAX_PAGE_UNIT_CHARS + 1) }),
        ] {
            assert!(parse_page_tree(&json!({ "type": "page", "children": [bad_slider] })).is_err());
        }
    }

    #[test]
    fn page_sections_and_dividers_parse_and_collapse_state_is_host_local() {
        let tree = parse_page_tree(&json!({
            "type": "page",
            "children": [
                { "type": "divider" },
                {
                    "type": "section",
                    "id": "colors",
                    "title": "색상",
                    "collapsed": true,
                    "children": [
                        { "type": "divider" },
                        { "type": "input", "id": "accent", "label": "강조", "value": "#39d353" }
                    ]
                },
                {
                    "type": "section",
                    "title": "저장",
                    "children": [{ "type": "button", "id": "save", "label": "테마 저장" }]
                }
            ]
        }))
        .expect("sections parse");
        let PageNode::Column { children } = tree.root else {
            panic!("root column");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(children[0], PageNode::Divider));
        let PageNode::Section {
            id,
            title,
            collapsed,
            children: section_children,
        } = &children[1]
        else {
            panic!("first section");
        };
        assert_eq!(id.as_deref(), Some("colors"));
        assert_eq!(title, "색상");
        assert!(*collapsed);
        assert!(matches!(section_children[0], PageNode::Divider));
        assert!(matches!(
            &section_children[1],
            PageNode::Input { id, .. } if id == "accent"
        ));
        let PageNode::Section {
            id,
            collapsed,
            children: section_children,
            ..
        } = &children[2]
        else {
            panic!("second section");
        };
        assert_eq!(*id, None);
        assert!(!*collapsed, "sections default to expanded");
        assert_eq!(section_children.len(), 1);

        // Rejections: title, id, children array, child limit, nesting.
        for bad in [
            json!({ "type": "section", "children": [] }),
            json!({ "type": "section", "title": "", "children": [] }),
            json!({ "type": "section", "title": "x".repeat(MAX_PAGE_LABEL_CHARS + 1), "children": [] }),
            json!({ "type": "section", "title": "T", "id": "Bad ID", "children": [] }),
            json!({ "type": "section", "title": "T", "id": 5, "children": [] }),
            json!({ "type": "section", "title": "T" }),
            json!({ "type": "section", "title": "T", "children": "nope" }),
        ] {
            let error = parse_page_tree(&json!({ "type": "page", "children": [bad.clone()] }))
                .expect_err(&bad.to_string());
            assert!(error.contains("section"), "{bad}: {error}");
        }
        let many: Vec<Value> = (0..=MAX_PAGE_CHILDREN)
            .map(|index| json!({ "type": "text", "text": format!("line {index}") }))
            .collect();
        assert!(
            parse_page_tree(&json!({
                "type": "page",
                "children": [{ "type": "section", "title": "T", "children": many }]
            }))
            .is_err()
        );
        let mut deep = json!({ "type": "text", "text": "deep" });
        for _ in 0..MAX_PAGE_DEPTH {
            deep = json!({ "type": "section", "title": "S", "children": [deep] });
        }
        assert!(
            parse_page_tree(&json!({ "type": "page", "children": [deep] })).is_err(),
            "section nesting counts toward MAX_PAGE_DEPTH"
        );

        // Host-local collapse state: default hint, user override, stable keys.
        let mut state = SectionCollapseState::default();
        assert!(!state.is_collapsed("theme-studio", Some("colors"), "색상", false));
        assert!(state.is_collapsed("theme-studio", Some("colors"), "색상", true));
        assert!(
            !state.toggle("theme-studio", Some("colors"), "색상", true),
            "expands"
        );
        assert!(!state.is_collapsed("theme-studio", Some("colors"), "색상", true));
        // Renaming the title keeps the explicit-id override.
        assert!(!state.is_collapsed("theme-studio", Some("colors"), "색상 (새 이름)", true));
        assert!(
            state.toggle("theme-studio", Some("colors"), "색상", true),
            "collapses again"
        );
        assert!(state.is_collapsed("theme-studio", Some("colors"), "색상", false));
        // Sections without an id key by title, and plugins never share keys.
        assert_ne!(
            SectionCollapseState::key("theme-studio", None, "저장"),
            SectionCollapseState::key("other-plugin", None, "저장")
        );
        assert_ne!(
            SectionCollapseState::key("theme-studio", Some("colors"), "x"),
            SectionCollapseState::key("theme-studio", None, "colors")
        );
        assert!(
            state.toggle("theme-studio", None, "저장", false),
            "collapses by title"
        );
        assert!(state.is_collapsed("theme-studio", None, "저장", false));
        assert!(!state.is_collapsed("other-plugin", None, "저장", false));
        // Persistence round-trip: overrides() feeds gpui-state.json and
        // from_overrides() restores it; empty/overlong keys are dropped and
        // the map is capped at MAX_SECTION_OVERRIDES.
        let saved = state.overrides().clone();
        let restored = SectionCollapseState::from_overrides(saved.clone());
        assert_eq!(restored.overrides(), &saved);
        // The final colors override is collapsed (`true`) and survives both a
        // hint of `false` and a renamed title with an explicit id.
        assert!(restored.is_collapsed("theme-studio", Some("colors"), "색상", false));
        assert!(restored.is_collapsed("theme-studio", Some("colors"), "색상 (새 이름)", false));
        let mut messy = std::collections::BTreeMap::new();
        messy.insert(String::new(), true);
        messy.insert("x".repeat(161), true);
        messy.insert("theme-studio::id:style".to_string(), false);
        let cleaned = SectionCollapseState::from_overrides(messy);
        assert_eq!(cleaned.overrides().len(), 1);
        assert!(!cleaned.is_collapsed("theme-studio", Some("style"), "스타일", true));
        let many: std::collections::BTreeMap<String, bool> = (0..MAX_SECTION_OVERRIDES + 10)
            .map(|index| (format!("plugin::id:{index:04}"), index % 2 == 0))
            .collect();
        assert_eq!(
            SectionCollapseState::from_overrides(many).overrides().len(),
            MAX_SECTION_OVERRIDES
        );
        // Runtime toggles keep the same cap: a new section at 512 overrides
        // falls back to its hint (no growth), while existing keys still flip.
        let full_map: std::collections::BTreeMap<String, bool> = (0..MAX_SECTION_OVERRIDES)
            .map(|index| (format!("plugin::id:{index:04}"), index % 2 == 0))
            .collect();
        let mut full = SectionCollapseState::from_overrides(full_map);
        assert_eq!(full.overrides().len(), MAX_SECTION_OVERRIDES);
        assert!(!full.toggle("plugin", Some("new-section"), "새 섹션", false));
        assert_eq!(full.overrides().len(), MAX_SECTION_OVERRIDES);
        assert!(!full.is_collapsed("plugin", Some("new-section"), "새 섹션", false));
        assert!(full.toggle("plugin", Some("new-section"), "새 섹션", true));
        assert!(full.is_collapsed("plugin", Some("new-section"), "새 섹션", true));
        // Existing key "0000" was `true` (index 0 is even): it still flips.
        assert!(!full.toggle("plugin", Some("0000"), "x", false));
        assert_eq!(full.overrides().len(), MAX_SECTION_OVERRIDES);
        assert_eq!(full.overrides().get("plugin::id:0000"), Some(&false));
        // Deleting a plugin drops only its own overrides; the "<id>::" prefix
        // keeps similar ids apart (removing "other" leaves "other-plugin").
        let mut cleanup = SectionCollapseState::default();
        cleanup.toggle("theme-studio", Some("style"), "스타일", true);
        cleanup.toggle("theme-studio", Some("colors"), "색상", true);
        cleanup.toggle("other-plugin", Some("style"), "스타일", true);
        assert_eq!(cleanup.remove_plugin("theme-studio"), 2);
        assert_eq!(cleanup.overrides().len(), 1);
        assert!(cleanup.overrides().contains_key("other-plugin::id:style"));
        assert_eq!(cleanup.remove_plugin("missing-plugin"), 0);
        assert_eq!(cleanup.remove_plugin("other"), 0);
        assert_eq!(cleanup.overrides().len(), 1);
    }

    #[test]
    fn plugin_copy_message_validates_text_bounds() {
        let valid = json!({ "type": "copy", "text": "{\n  \"hello\": \"세계\"\n}" });
        assert_eq!(
            validate_plugin_copy(&valid).expect("valid copy"),
            "{\n  \"hello\": \"세계\"\n}"
        );
        // Even a tiny message is accepted (no capability check here).
        assert_eq!(
            validate_plugin_copy(&json!({ "type": "copy", "text": "x" })).unwrap(),
            "x"
        );
        // Missing, non-string or empty text is rejected.
        for (bad, needle) in [
            (json!({ "type": "copy" }), "text"),
            (json!({ "type": "copy", "text": 5 }), "text"),
            (json!({ "type": "copy", "text": null }), "text"),
            (json!({ "type": "copy", "text": "" }), "비어"),
        ] {
            let error = validate_plugin_copy(&bad).expect_err(&bad.to_string());
            assert!(error.contains(needle), "{bad}: {error}");
        }
        // Exactly 64 KiB passes; one byte more fails.
        let at_limit = "a".repeat(MAX_PLUGIN_COPY_BYTES);
        assert_eq!(
            validate_plugin_copy(&json!({ "text": at_limit }))
                .unwrap()
                .len(),
            MAX_PLUGIN_COPY_BYTES
        );
        let over_limit = "a".repeat(MAX_PLUGIN_COPY_BYTES + 1);
        let error = validate_plugin_copy(&json!({ "text": over_limit })).expect_err("too large");
        assert!(error.contains("64 KiB"), "{error}");
        // Multi-byte UTF-8 is limited by bytes, not characters.
        let multibyte = "가".repeat(MAX_PLUGIN_COPY_BYTES / 3 + 1);
        let error = validate_plugin_copy(&json!({ "text": multibyte })).expect_err("utf8 bytes");
        assert!(error.contains("너무 큽니다"), "{error}");
    }

    #[test]
    fn plugin_clipboard_read_request_validates_control_id() {
        assert_eq!(
            parse_clipboard_request(&json!({ "type": "clipboard-read", "id": "paste-json" }))
                .unwrap(),
            "paste-json"
        );
        assert_eq!(
            parse_clipboard_request(&json!({ "id": "A_b-1" })).unwrap(),
            "A_b-1"
        );
        for bad in [
            json!({ "type": "clipboard-read" }),
            json!({ "id": "" }),
            json!({ "id": "Bad ID" }),
            json!({ "id": 5 }),
            json!({ "id": "x".repeat(65) }),
        ] {
            let error = parse_clipboard_request(&bad).expect_err(&bad.to_string());
            assert!(error.contains("clipboard-read"), "{bad}: {error}");
        }
        // The clipboard reply bound is 64 KiB.
        assert_eq!(MAX_PLUGIN_PASTE_BYTES, 64 * 1024);
    }

    #[test]
    fn choice_neighbor_wraps_and_handles_unknown_values() {
        let options = vec![
            PageOption {
                value: "a".to_string(),
                label: "A".to_string(),
            },
            PageOption {
                value: "b".to_string(),
                label: "B".to_string(),
            },
            PageOption {
                value: "c".to_string(),
                label: "C".to_string(),
            },
        ];
        assert_eq!(choice_neighbor(&options, "a", true).as_deref(), Some("b"));
        assert_eq!(choice_neighbor(&options, "c", true).as_deref(), Some("a"));
        assert_eq!(choice_neighbor(&options, "a", false).as_deref(), Some("c"));
        assert_eq!(choice_neighbor(&options, "b", false).as_deref(), Some("a"));
        assert_eq!(
            choice_neighbor(&options, "missing", true).as_deref(),
            Some("a")
        );
        assert_eq!(
            choice_neighbor(&options, "missing", false).as_deref(),
            Some("c")
        );
        assert_eq!(choice_neighbor(&[], "a", true), None);
        // Numeric slider stepping clamps and rounds float noise.
        assert_eq!(step_page_number(90.0, 20.0, 100.0, 5.0, true), 95.0);
        assert_eq!(step_page_number(100.0, 20.0, 100.0, 5.0, true), 100.0);
        assert_eq!(step_page_number(20.0, 20.0, 100.0, 5.0, false), 20.0);
        assert_eq!(step_page_number(0.1, 0.0, 1.0, 0.05, true), 0.15);
        assert_eq!(step_page_number(1.0, 0.0, 1.0, 0.3, true), 1.0);
        assert_eq!(format_page_number(100.0), "100");
        assert_eq!(format_page_number(0.5), "0.5");
        assert_eq!(format_page_number(0.15000000000000002), "0.15");
        assert_eq!(format_page_number(-0.0), "0");
    }

    #[test]
    fn page_worker_accepts_a_bom_prefixed_script() {
        // A user plugin's JS entry saved with a UTF-8 BOM (Notepad/PowerShell)
        // must still evaluate; U+FEFF is ECMAScript whitespace.
        let source = "\u{feff}onmessage = function (event) { postMessage({ type: \"notice\", text: \"bom-ok\" }); };";
        let mut worker = PageWorker::spawn(source).expect("spawn BOM worker");
        let messages = worker
            .request(&json!({ "type": "init" }))
            .expect("BOM script request");
        assert_eq!(messages[0]["text"], "bom-ok");
    }

    #[test]
    fn page_tree_control_lookup_finds_nested_controls_only() {
        let tree = parse_page_tree(&json!({
            "type": "page",
            "children": [
                { "type": "heading", "text": "Title" },
                { "type": "section", "id": "info", "title": "Info", "children": [
                    { "type": "row", "children": [
                        { "type": "input", "id": "saveId", "label": "저장 id", "value": "x" },
                        { "type": "button", "id": "save", "label": "저장" }
                    ]}
                ]}
            ]
        }))
        .expect("nested tree");
        assert!(page_tree_has_control(&tree, "saveId"));
        assert!(page_tree_has_control(&tree, "save"));
        assert!(!page_tree_has_control(&tree, "missing"));
        // Non-control nodes, sections and plain text are not controls even when
        // an id/text matches.
        assert!(!page_tree_has_control(&tree, "Title"));
        assert!(!page_tree_has_control(&tree, "info"));

        let controls = parse_page_tree(&json!({
            "type": "page",
            "children": [
                { "type": "choice", "id": "mode", "label": "모드", "value": "dark", "options": [
                    { "value": "dark", "label": "다크" }
                ]},
                { "type": "toggle", "id": "stripes", "label": "줄무늬", "value": false },
                { "type": "slider", "id": "textScale", "label": "배율", "value": 1.0,
                  "min": 0.85, "max": 1.2, "step": 0.05 }
            ]
        }))
        .expect("controls tree");
        for id in ["mode", "stripes", "textScale"] {
            assert!(page_tree_has_control(&controls, id), "{id}");
        }
        // Option values, labels and a Divider are not control ids.
        assert!(!page_tree_has_control(&controls, "dark"));
        assert!(!page_tree_has_control(&controls, "모드"));
        let divider = parse_page_tree(&json!({
            "type": "page", "children": [{ "type": "divider" }]
        }))
        .expect("divider tree");
        assert!(!page_tree_has_control(&divider, "divider"));
    }

    #[test]
    fn page_tabs_parse_and_control_lookup_crosses_tabs() {
        let tree = parse_page_tree(&json!({
            "type": "page",
            "children": [
                { "type": "tabs", "id": "studio", "tabs": [
                    { "id": "presets", "label": "프리셋", "children": [
                        { "type": "button", "id": "preset-apply", "label": "적용" }
                    ]},
                    { "id": "colors", "label": "색상", "children": [
                        { "type": "input", "id": "color-bg", "label": "배경",
                          "value": "#101010", "color": true }
                    ]}
                ]}
            ]
        }))
        .expect("tabs tree");
        let PageNode::Column { children } = &tree.root else {
            panic!("root column");
        };
        let PageNode::Tabs { id, tabs } = &children[0] else {
            panic!("tabs node");
        };
        assert_eq!(id.as_deref(), Some("studio"));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].id, "presets");
        assert_eq!(tabs[0].label, "프리셋");
        assert_eq!(tabs[1].id, "colors");
        // Controls inside every tab (including inactive ones) are found by the host.
        assert!(page_tree_has_control(&tree, "preset-apply"));
        assert!(page_tree_has_control(&tree, "color-bg"));
        assert!(!page_tree_has_control(&tree, "studio"));
        assert!(!page_tree_has_control(&tree, "colors"));

        // Validation: empty/too many tabs, duplicate ids, bad ids/labels,
        // missing children and an invalid container id are rejected.
        for (case, bad) in [
            ("empty", json!({ "type": "tabs", "tabs": [] })),
            ("missing", json!({ "type": "tabs" })),
            (
                "dup",
                json!({ "type": "tabs", "tabs": [
                    { "id": "a", "label": "A", "children": [] },
                    { "id": "a", "label": "B", "children": [] }
                ]}),
            ),
            (
                "bad id",
                json!({ "type": "tabs", "tabs": [
                    { "id": "Bad ID", "label": "A", "children": [] }
                ]}),
            ),
            (
                "bad tabs id",
                json!({ "type": "tabs", "id": "bad id", "tabs": [
                    { "id": "a", "label": "A", "children": [] }
                ]}),
            ),
            (
                "empty label",
                json!({ "type": "tabs", "tabs": [
                    { "id": "a", "label": "", "children": [] }
                ]}),
            ),
            (
                "no children",
                json!({ "type": "tabs", "tabs": [
                    { "id": "a", "label": "A" }
                ]}),
            ),
            (
                "too many tabs",
                json!({ "type": "tabs", "tabs":
                    (0..=MAX_PAGE_TABS)
                        .map(|i| json!({ "id": format!("t{i}"), "label": "T", "children": [] }))
                        .collect::<Vec<_>>()
                }),
            ),
        ] {
            let page = json!({ "type": "page", "children": [bad] });
            assert!(parse_page_tree(&page).is_err(), "case {case} must fail");
        }
    }

    #[test]
    fn plugin_storage_validation_enforces_object_depth_size_and_fallback() {
        let pretty = validate_plugin_storage(&serde_json::json!({
            "accent": "violet",
            "hex": "#b388ff",
            "opacity": 90,
            "nested": { "list": [1, 2, 3] }
        }))
        .expect("valid storage");
        assert!(pretty.contains("\"hex\": \"#b388ff\""));
        // Non-object payloads are rejected.
        assert!(validate_plugin_storage(&serde_json::json!([])).is_err());
        assert!(validate_plugin_storage(&serde_json::json!("text")).is_err());
        assert!(validate_plugin_storage(&serde_json::Value::Null).is_err());
        // Too deep.
        let mut deep = serde_json::json!(1);
        for _ in 0..=MAX_PLUGIN_STORAGE_DEPTH {
            deep = serde_json::json!({ "a": deep });
        }
        assert!(validate_plugin_storage(&serde_json::json!({ "deep": deep })).is_err());
        // Too large (the serialized pretty JSON exceeds 64 KiB).
        let big = serde_json::json!({ "data": "x".repeat(MAX_PLUGIN_STORAGE_BYTES) });
        assert!(validate_plugin_storage(&big).is_err());
        // Corrupt or non-object files read as an empty object.
        assert_eq!(parse_plugin_storage(b"not json"), serde_json::json!({}));
        assert_eq!(parse_plugin_storage(b"[1,2]"), serde_json::json!({}));
        assert_eq!(
            parse_plugin_storage(b"{\"accent\":\"amber\"}"),
            serde_json::json!({ "accent": "amber" })
        );
        // A UTF-8 BOM (from hand-editing the storage file) is tolerated.
        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice(b"{\"accent\":\"amber\"}");
        assert_eq!(
            parse_plugin_storage(&with_bom),
            serde_json::json!({ "accent": "amber" })
        );
        // A BOM-only or non-object payload still falls back to an empty object.
        assert_eq!(
            parse_plugin_storage(&[0xEF, 0xBB, 0xBF]),
            serde_json::json!({})
        );
    }

    #[test]
    fn removing_plugin_storage_deletes_only_that_plugins_file() {
        let root = std::env::temp_dir().join(format!(
            "momsory-plugin-storage-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let storage_dir = root.join("plugin-storage");
        std::fs::create_dir_all(&storage_dir).unwrap();
        std::fs::write(storage_dir.join("theme-studio.json"), b"{}").unwrap();
        std::fs::write(storage_dir.join("other-tool.json"), b"{\"a\":1}").unwrap();
        std::fs::write(storage_dir.join("outside.json"), b"{}").unwrap();

        // Removing one id deletes only its file, leaving the others alone.
        assert_eq!(
            remove_plugin_storage(&storage_dir, "theme-studio"),
            Ok(true)
        );
        assert!(!storage_dir.join("theme-studio.json").exists());
        assert!(storage_dir.join("other-tool.json").is_file());
        // A missing file (second uninstall/delete) is not an error.
        assert_eq!(
            remove_plugin_storage(&storage_dir, "theme-studio"),
            Ok(false)
        );
        assert_eq!(
            remove_plugin_storage(&storage_dir, "never-stored"),
            Ok(false)
        );

        // Invalid ids never touch the filesystem (no path traversal, no
        // removal of similarly named files).
        for bad in [
            "../outside",
            "..\\outside",
            "outside.json",
            "Bad_ID",
            "",
            "a",
            "-x",
        ] {
            assert_eq!(
                remove_plugin_storage(&storage_dir, bad),
                Ok(false),
                "invalid id {bad:?}"
            );
        }
        assert!(storage_dir.join("outside.json").is_file());
        assert!(storage_dir.join("other-tool.json").is_file());

        // A missing storage directory is also a no-op.
        assert_eq!(
            remove_plugin_storage(&root.join("missing-dir"), "theme-studio"),
            Ok(false)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn page_worker_round_trips_events_and_respects_limits() {
        let worker_source = r#"
onmessage = function (event) {
  var msg = event.data;
  if (msg.type === "init") {
    postMessage({
      type: "ui",
      tree: {
        type: "page",
        title: "Demo",
        children: [
          { type: "heading", text: "Hello " + (msg.theme.name || "?") },
          { type: "button", id: "go", label: "Go" }
        ]
      }
    });
  } else if (msg.type === "event") {
    postMessage({ type: "notice", text: msg.id + ":" + msg.action });
  }
};
"#;
        let mut worker = PageWorker::spawn(worker_source).expect("spawn page worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": { "name": "Midnight" } }))
            .expect("init messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["type"], "ui");
        let tree = parse_page_tree(&messages[0]["tree"]).expect("tree");
        let PageNode::Column { children } = tree.root else {
            panic!("root column");
        };
        assert!(matches!(&children[0], PageNode::Heading { text } if text == "Hello Midnight"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "go", "action": "click" }))
            .expect("event messages");
        assert_eq!(messages[0]["text"], "go:click");
        // A script without onmessage reports the script error on its first
        // request (spawn itself no longer blocks on script evaluation).
        let mut missing = PageWorker::spawn("var x = 1;").expect("thread spawn");
        assert!(missing.request(&json!({ "type": "init" })).is_err());
        // A throwing handler marks the worker failed.
        let mut bad = PageWorker::spawn("onmessage = function () { throw new Error('boom'); };")
            .expect("spawn");
        assert!(bad.request(&json!({ "type": "init" })).is_err());
        assert!(bad.is_failed());
        // Async send + try_recv (what the UI tick uses) round-trips too.
        let mut async_worker = PageWorker::spawn(
            "onmessage = function(e){ postMessage({ type: 'notice', text: e.data.kind }); };",
        )
        .expect("spawn");
        async_worker
            .send(&json!({ "kind": "ping" }))
            .expect("send async");
        let mut reply = None;
        for _ in 0..200 {
            if let Some(result) = async_worker.try_recv() {
                reply = Some(result.expect("async reply"));
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = reply.expect("async reply arrived");
        assert_eq!(reply[0]["text"], "ping");
    }

    #[test]
    fn theme_studio_page_edits_style_and_avoids_builtin_theme_ids() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Midnight Studio",
            "author": "momsory",
            "mode": "dark",
            "style": {
                "corners": "square",
                "stripes": true,
                "density": "compact",
                "textScale": 1.05,
                "backdrop": "gradient"
            },
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui message");
        let tree = parse_page_tree(&ui["tree"]).expect("theme studio tree");
        let children = page_children(&tree.root);
        let corners = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "corners"))
            .expect("corners choice");
        let PageNode::Choice { value, .. } = corners else {
            unreachable!()
        };
        assert_eq!(value, "square");
        assert!(children.iter().any(
            |node| matches!(node, PageNode::Toggle { id, value, .. } if id == "stripes" && *value)
        ));
        let text_scale = children
            .iter()
            .find(|node| matches!(node, PageNode::Slider { id, .. } if id == "textScale"))
            .expect("textScale slider");
        let PageNode::Slider {
            value, min, max, ..
        } = text_scale
        else {
            unreachable!()
        };
        assert!((*value - 1.05).abs() < 1.0e-9, "initial textScale {value}");
        assert_eq!((*min, *max), (0.85, 1.2));
        let backdrop = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "backdrop"))
            .expect("backdrop choice");
        let PageNode::Choice { value, .. } = backdrop else {
            unreachable!()
        };
        assert_eq!(value, "gradient");
        let density = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "density"))
            .expect("density choice");
        let PageNode::Choice { value, .. } = density else {
            unreachable!()
        };
        assert_eq!(value, "compact");

        // Changing the corner choice previews the style and persists the draft.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "corners", "action": "change", "value": "round"
            }))
            .expect("corners change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("preview message");
        assert_eq!(preview["theme"]["style"]["corners"], "round");
        assert_eq!(preview["theme"]["style"]["stripes"], true);
        assert_eq!(preview["theme"]["style"]["backdrop"], "gradient");
        assert_eq!(preview["theme"]["style"]["density"], "compact");
        assert_eq!(
            preview["theme"]["colors"].as_object().map(|c| c.len()),
            Some(14)
        );
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("storage message");
        assert_eq!(storage["data"]["draft"]["corners"], "round");

        // Toggling stripes off previews false and stores it.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "stripes", "action": "toggle", "value": false
            }))
            .expect("stripes toggle");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("preview message");
        assert_eq!(preview["theme"]["style"]["stripes"], false);
        assert_eq!(preview["theme"]["style"]["corners"], "round");

        // Stepping the typography slider previews and persists the new scale.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "textScale", "action": "change", "value": 1.15
            }))
            .expect("textScale change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("textScale preview");
        assert_eq!(preview["theme"]["style"]["textScale"], 1.15);
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("textScale storage");
        assert_eq!(storage["data"]["draft"]["textScale"], 1.15);

        // Switching the backdrop choice previews and stores it too.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "backdrop", "action": "change", "value": "solid"
            }))
            .expect("backdrop change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("backdrop preview");
        assert_eq!(preview["theme"]["style"]["backdrop"], "solid");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("backdrop storage");
        assert_eq!(storage["data"]["draft"]["backdrop"], "solid");

        // Switching the density choice previews and stores it too.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "density", "action": "change", "value": "default"
            }))
            .expect("density change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("density preview");
        assert_eq!(preview["theme"]["style"]["density"], "default");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("density storage");
        assert_eq!(storage["data"]["draft"]["density"], "default");

        // Saving with the built-in theme's own name must not collide with the
        // embedded `midnight-studio` id.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save message");
        assert_eq!(save["id"], "midnight-studio-custom");
        assert_eq!(save["theme"]["style"]["corners"], "round");
        assert_eq!(save["theme"]["style"]["stripes"], false);
        assert_eq!(save["theme"]["style"]["textScale"], 1.15);
        assert_eq!(save["theme"]["style"]["backdrop"], "solid");
        assert_eq!(save["theme"]["style"]["density"], "default");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("storage message");
        assert_eq!(storage["data"]["lastSavedId"], "midnight-studio-custom");

        // Reload restores the last saved snapshot (round, stripes off) and
        // re-sends its preview even after further edits.
        let _ = worker
            .request(&json!({
                "type": "event", "id": "corners", "action": "change", "value": "default"
            }))
            .expect("corners change 2");
        let messages = worker
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload click");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("reload preview");
        assert_eq!(preview["theme"]["style"]["corners"], "round");
        assert_eq!(preview["theme"]["style"]["stripes"], false);
        assert_eq!(preview["theme"]["style"]["textScale"], 1.15);
        assert_eq!(preview["theme"]["style"]["backdrop"], "solid");
        assert_eq!(preview["theme"]["style"]["density"], "default");
        assert!(messages.iter().any(|message| message["type"] == "notice"));
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("reload storage");
        assert_eq!(storage["data"]["draft"]["corners"], "round");
        assert_eq!(storage["data"]["draft"]["textScale"], 1.15);
        assert_eq!(storage["data"]["draft"]["backdrop"], "solid");
        assert_eq!(storage["data"]["draft"]["density"], "default");
    }

    #[test]
    fn theme_studio_tabs_and_margin_style_preview_save() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Midnight Studio",
            "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui");
        let tree = parse_page_tree(&ui["tree"]).expect("tree");
        let PageNode::Column { children } = &tree.root else {
            panic!("root column");
        };
        let tabs = children
            .iter()
            .find_map(|node| match node {
                PageNode::Tabs { id, tabs } if id.as_deref() == Some("studio") => Some(tabs),
                _ => None,
            })
            .expect("theme studio tabs");
        let labels: Vec<&str> = tabs.iter().map(|tab| tab.label.as_str()).collect();
        assert_eq!(
            labels,
            ["프리셋", "기본 정보", "스타일", "색상", "미리보기 · 저장"]
        );
        assert_eq!(
            tabs.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>(),
            ["presets", "info", "style", "colors", "actions"]
        );
        let all = page_children(&tree.root);
        let margin = all.iter().find_map(|node| match node {
            PageNode::Slider {
                id,
                value,
                min,
                max,
                step,
                ..
            } if id == "margin" => Some((*value, *min, *max, *step)),
            _ => None,
        });
        assert_eq!(margin, Some((14.0, 0.0, 32.0, 1.0)));
        // Every color field is a `color: true` input: the host renders the
        // gpui-component ColorSelect picker for it.
        let color_inputs = all
            .iter()
            .filter(|node| matches!(node, PageNode::Input { color: true, .. }))
            .count();
        assert_eq!(color_inputs, 14);

        // Stepping margin to 0 previews grid mode (style.margin = 0) and stores
        // the draft.
        let messages = worker
            .request(&json!({ "type": "event", "id": "margin", "action": "change", "value": 0 }))
            .expect("margin change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("preview");
        assert_eq!(preview["theme"]["style"]["margin"], 0);
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("storage");
        assert_eq!(storage["data"]["draft"]["margin"], 0);

        // Save exports style.margin 0; reopening such a theme restores 0.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save");
        assert_eq!(save["theme"]["style"]["margin"], 0);
        let saved_theme = save["theme"].clone();
        let mut reopened = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn reopened worker");
        let messages = reopened
            .request(&json!({ "type": "init", "theme": saved_theme, "storage": {} }))
            .expect("reopen init");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("reopen ui");
        let tree = parse_page_tree(&ui["tree"]).expect("reopen tree");
        let all = page_children(&tree.root);
        assert!(all.iter().any(|node| matches!(
            node,
            PageNode::Slider { id, value, .. } if id == "margin" && value.abs() < 1e-9
        )));

        // Default 14 is omitted from the clean JSON copy; margin 0 is kept.
        let messages = worker
            .request(&json!({ "type": "event", "id": "margin", "action": "change", "value": 14 }))
            .expect("margin 14");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("preview 14");
        assert_eq!(preview["theme"]["style"]["margin"], 14);
        let messages = worker
            .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
            .expect("copy default");
        let copied: Value = serde_json::from_str(
            messages
                .iter()
                .find(|message| message["type"] == "copy")
                .expect("copy msg")["text"]
                .as_str()
                .expect("copy text"),
        )
        .expect("copy json");
        assert!(
            copied["style"].get("margin").is_none(),
            "default margin omitted from copy: {copied}"
        );
        worker
            .request(&json!({ "type": "event", "id": "margin", "action": "change", "value": 0 }))
            .expect("margin 0 again");
        let messages = worker
            .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
            .expect("copy grid");
        let copied: Value = serde_json::from_str(
            messages
                .iter()
                .find(|message| message["type"] == "copy")
                .expect("copy grid msg")["text"]
                .as_str()
                .expect("copy grid text"),
        )
        .expect("copy grid json");
        assert_eq!(copied["style"]["margin"], 0);
    }

    #[test]
    fn theme_studio_presets_apply_palette_modes_and_keep_content() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Preset Test",
            "author": "momsory",
            "about": "keep me",
            "mode": "dark",
            "fonts": { "ui": "Georgia", "mono": "Consolas" },
            "style": {
                "corners": "soft",
                "stripes": true,
                "textScale": 1.1,
                "backdrop": "gradient"
            },
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui message");
        let tree = parse_page_tree(&ui["tree"]).expect("preset tree");
        let children = page_children(&tree.root);
        let preset = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "preset"))
            .expect("preset choice");
        let PageNode::Choice { value, options, .. } = preset else {
            unreachable!()
        };
        // The fixture colors match no preset, so the choice shows the custom
        // sentinel (not in the options) instead of defaulting to Nord.
        assert_eq!(value, "사용자 지정");
        assert!(options.iter().all(|option| option.value != "사용자 지정"));
        assert_eq!(options.len(), 9);
        assert_eq!(options[1].value, "dracula");
        assert_eq!(options[8].value, "catppuccin-latte");

        // Applying Dracula replaces all 14 colors and previews/persists the
        // draft while keeping name, fonts, style and metadata untouched.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("dracula preset");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("dracula preview");
        let colors = preview["theme"]["colors"]
            .as_object()
            .expect("dracula colors");
        assert_eq!(colors.len(), 14);
        assert_eq!(colors["bg"], "#282a36");
        assert_eq!(colors["panel"], "#343746");
        assert_eq!(colors["text"], "#f8f8f2");
        assert_eq!(colors["accent"], "#bd93f9");
        assert_eq!(colors["accentAlt"], "#ff79c6");
        assert_ne!(colors["panelAlt"], colors["panel"]);
        assert_ne!(colors["muted"], colors["text"]);
        for (key, color) in colors {
            let hex = color.as_str().unwrap_or_default();
            assert!(
                hex.len() == 7
                    && hex.starts_with('#')
                    && hex[1..]
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                "{key} = {hex}"
            );
        }
        assert_eq!(preview["theme"]["mode"], "dark");
        assert_eq!(preview["theme"]["name"], "Preset Test");
        assert_eq!(preview["theme"]["about"], "keep me");
        assert_eq!(preview["theme"]["fonts"]["ui"], "Georgia");
        assert_eq!(preview["theme"]["fonts"]["mono"], "Consolas");
        assert_eq!(preview["theme"]["style"]["corners"], "soft");
        assert_eq!(preview["theme"]["style"]["stripes"], true);
        assert_eq!(preview["theme"]["style"]["textScale"], 1.1);
        assert_eq!(preview["theme"]["style"]["backdrop"], "gradient");
        let notice = messages
            .iter()
            .find(|message| message["type"] == "notice")
            .expect("preset notice");
        assert_eq!(notice["text"], "프리셋 적용: Dracula");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("preset storage");
        assert_eq!(storage["data"]["draft"]["colors"]["bg"], "#282a36");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("preset ui");
        let tree = parse_page_tree(&ui["tree"]).expect("updated preset tree");
        let children = page_children(&tree.root);
        assert!(children.iter().any(|node| matches!(
            node,
            PageNode::Choice { id, value, .. } if id == "preset" && value == "dracula"
        )));

        // The light preset switches mode and colors; saving exports them with
        // the preserved fonts/style.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "catppuccin-latte"
            }))
            .expect("latte preset");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("latte preview");
        assert_eq!(preview["theme"]["mode"], "light");
        assert_eq!(preview["theme"]["colors"]["bg"], "#eff1f5");
        assert_eq!(preview["theme"]["colors"]["panel"], "#e6e9ef");
        assert_eq!(preview["theme"]["colors"]["text"], "#4c4f69");
        assert_eq!(preview["theme"]["colors"]["accent"], "#8839ef");
        assert_eq!(preview["theme"]["colors"]["accentAlt"], "#ea76cb");
        assert_eq!(preview["theme"]["fonts"]["ui"], "Georgia");
        assert_eq!(preview["theme"]["style"]["backdrop"], "gradient");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save latte");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("latte save");
        assert_eq!(save["id"], "preset-test");
        assert_eq!(save["theme"]["mode"], "light");
        assert_eq!(save["theme"]["colors"]["bg"], "#eff1f5");
        assert_eq!(save["theme"]["fonts"]["mono"], "Consolas");
        assert_eq!(save["theme"]["style"]["corners"], "soft");
    }

    #[test]
    fn theme_studio_font_presets_apply_and_clear_fonts() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Font Preset Test",
            "author": "momsory",
            "mode": "dark",
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui message");
        let tree = parse_page_tree(&ui["tree"]).expect("font preset tree");
        let children = page_children(&tree.root);
        let font_preset = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "fontPreset"))
            .expect("fontPreset choice");
        let PageNode::Choice { value, options, .. } = font_preset else {
            unreachable!()
        };
        assert_eq!(value, "default");
        assert_eq!(options.len(), 9);
        assert_eq!(options[0].label, "기본 글꼴 (비움)");
        assert_eq!(options[3].value, "georgia");

        // Selecting Georgia + Consolas previews, stores and reports the pair.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "georgia"
            }))
            .expect("georgia font preset");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("font preview");
        assert_eq!(preview["theme"]["fonts"]["ui"], "Georgia");
        assert_eq!(preview["theme"]["fonts"]["mono"], "Consolas");
        let notice = messages
            .iter()
            .find(|message| message["type"] == "notice")
            .expect("font notice");
        assert_eq!(notice["text"], "글꼴 프리셋 적용: Georgia + Consolas");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("font storage");
        assert_eq!(storage["data"]["draft"]["uiFont"], "Georgia");
        assert_eq!(storage["data"]["draft"]["monoFont"], "Consolas");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("font ui");
        let tree = parse_page_tree(&ui["tree"]).expect("updated font tree");
        let children = page_children(&tree.root);
        assert!(children.iter().any(|node| matches!(
            node,
            PageNode::Choice { id, value, .. } if id == "fontPreset" && value == "georgia"
        )));

        // Saving carries the selected fonts into theme-save.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("font save");
        assert_eq!(save["theme"]["fonts"]["ui"], "Georgia");
        assert_eq!(save["theme"]["fonts"]["mono"], "Consolas");

        // The default font preset clears both values so themeFrom omits fonts.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "default"
            }))
            .expect("default font preset");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("default preview");
        assert!(
            preview["theme"].get("fonts").is_none(),
            "{}",
            preview["theme"]
        );
        let notice = messages
            .iter()
            .find(|message| message["type"] == "notice")
            .expect("default notice");
        assert_eq!(notice["text"], "글꼴 프리셋 적용: 기본 글꼴 (비움)");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("default storage");
        assert_eq!(storage["data"]["draft"]["uiFont"], "");
        assert_eq!(storage["data"]["draft"]["monoFont"], "");
    }

    #[test]
    fn theme_studio_font_stacks_preview_validate_save_and_reopen() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("stack tree")
        }
        fn input(messages: &[Value], id: &str) -> (String, Option<usize>) {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        max_length,
                        ..
                    } if input_id == id => Some((value.clone(), *max_length)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn font_preset(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Choice { id, value, .. } if id == "fontPreset" => Some(value.clone()),
                    _ => None,
                })
                .expect("fontPreset choice")
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Stack Test", "author": "momsory", "mode": "dark",
            "fonts": {
                "ui": ["Inter", "Segoe UI", "Malgun Gothic"],
                "mono": ["JetBrains Mono", "Consolas", "Courier New", "Arial"]
            },
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn stack worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("stack init");
        assert_eq!(
            input(&messages, "uiFont"),
            ("Inter, Segoe UI, Malgun Gothic".to_string(), Some(200))
        );
        assert_eq!(
            input(&messages, "monoFont"),
            (
                "JetBrains Mono, Consolas, Courier New, Arial".to_string(),
                Some(200)
            )
        );
        assert_eq!(font_preset(&messages), "사용자 지정");
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text.starts_with("글꼴은 쉼표로 구분해 최대 4개까지")),
            "{:?}",
            texts(&messages)
        );

        // Committed text is normalized (trim, dedupe, single comma+space) and
        // exported as a JSON array stack; the mono stack is untouched.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change",
                "value": "  Inter ,Segoe UI,Inter,  Malgun Gothic  "
            }))
            .expect("uiFont stack change");
        let preview = preview_of(&messages).expect("stack preview");
        assert_eq!(
            preview["fonts"]["ui"],
            json!(["Inter", "Segoe UI", "Malgun Gothic"])
        );
        assert_eq!(
            preview["fonts"]["mono"],
            json!(["JetBrains Mono", "Consolas", "Courier New", "Arial"])
        );
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("stack storage");
        assert_eq!(
            storage["data"]["draft"]["uiFont"],
            "Inter, Segoe UI, Malgun Gothic"
        );
        assert_eq!(
            storage["data"]["draft"]["monoFont"],
            "JetBrains Mono, Consolas, Courier New, Arial"
        );
        assert_eq!(font_preset(&messages), "사용자 지정");

        // Saving exports both stacks as arrays in theme-save.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("stack save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("stack theme-save");
        assert_eq!(
            save["theme"]["fonts"]["ui"],
            json!(["Inter", "Segoe UI", "Malgun Gothic"])
        );
        assert_eq!(
            save["theme"]["fonts"]["mono"],
            json!(["JetBrains Mono", "Consolas", "Courier New", "Arial"])
        );

        // Single families stay strings and match the Georgia + Consolas preset.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "Georgia"
            }))
            .expect("uiFont Georgia");
        let preview = preview_of(&messages).expect("Georgia preview");
        assert_eq!(preview["fonts"]["ui"], "Georgia");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change", "value": "Consolas"
            }))
            .expect("monoFont Consolas");
        let preview = preview_of(&messages).expect("Consolas preview");
        assert_eq!(preview["fonts"]["mono"], "Consolas");
        assert_eq!(font_preset(&messages), "georgia");

        // Invalid stacks block preview with an inline error: more than 4
        // families and characters outside the allowed set.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "A, B, C, D, E"
            }))
            .expect("five families");
        assert!(preview_of(&messages).is_none());
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ ")
                    && text.contains("UI 글꼴 스택이 올바르지 않습니다")),
            "{:?}",
            texts(&messages)
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "Inter; Segoe"
            }))
            .expect("bad char stack");
        assert!(preview_of(&messages).is_none());
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text.contains("UI 글꼴 스택이 올바르지 않습니다")),
            "{:?}",
            texts(&messages)
        );

        // Build a valid full-stack preview and reopen a fresh page with it
        // (the host keeps the exported theme JSON with array fonts).
        worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "Inter, Segoe UI, Malgun Gothic"
            }))
            .expect("restore ui stack");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change",
                "value": "JetBrains Mono, Consolas, Courier New, Arial"
            }))
            .expect("restore mono stack");
        let stack_theme = preview_of(&messages).expect("full stack preview");
        assert_eq!(
            stack_theme["fonts"]["ui"],
            json!(["Inter", "Segoe UI", "Malgun Gothic"])
        );
        assert_eq!(
            stack_theme["fonts"]["mono"],
            json!(["JetBrains Mono", "Consolas", "Courier New", "Arial"])
        );
        let mut reopened = PageWorker::spawn(source).expect("spawn reopened stack worker");
        let messages = reopened
            .request(&json!({ "type": "init", "theme": stack_theme, "storage": {} }))
            .expect("reopen stack init");
        assert_eq!(
            input(&messages, "uiFont"),
            ("Inter, Segoe UI, Malgun Gothic".to_string(), Some(200))
        );
        assert_eq!(
            input(&messages, "monoFont"),
            (
                "JetBrains Mono, Consolas, Courier New, Arial".to_string(),
                Some(200)
            )
        );
        assert_eq!(font_preset(&messages), "사용자 지정");

        // Clearing via the 기본 글꼴 preset empties both stack inputs and
        // omits fonts from the preview again.
        let messages = reopened
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "default"
            }))
            .expect("default font preset");
        let preview = preview_of(&messages).expect("default preview");
        assert!(preview.get("fonts").is_none(), "{preview}");
        assert_eq!(input(&messages, "uiFont").0, "");
        assert_eq!(input(&messages, "monoFont").0, "");
        assert_eq!(font_preset(&messages), "default");
    }

    #[test]
    fn theme_studio_font_stacks_accept_korean_family_names() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("korean font tree")
        }
        fn input_value(messages: &[Value], id: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        ..
                    } if input_id == id => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Korean Fonts", "author": "momsory", "mode": "dark",
            "fonts": { "ui": ["맑은 고딕", "Segoe UI"], "mono": ["나눔고딕", "Consolas"] },
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn korean font worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("korean font init");
        assert_eq!(input_value(&messages, "uiFont"), "맑은 고딕, Segoe UI");
        assert_eq!(input_value(&messages, "monoFont"), "나눔고딕, Consolas");
        assert!(
            !texts(&messages).iter().any(|text| text.starts_with("⚠ ")),
            "{:?}",
            texts(&messages)
        );
        // Try on sends the Korean stacks through as arrays (the host's
        // palette.rs accepts Unicode alphanumeric family names).
        let messages = worker
            .request(&json!({ "type": "event", "id": "try-on", "action": "click" }))
            .expect("korean try-on");
        let preview = preview_of(&messages).expect("korean preview");
        assert_eq!(preview["fonts"]["ui"], json!(["맑은 고딕", "Segoe UI"]));
        assert_eq!(preview["fonts"]["mono"], json!(["나눔고딕", "Consolas"]));

        // Editing stacks with Korean / accented family names keeps working.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "맑은 고딕, Segoe UI, 바탕"
            }))
            .expect("korean ui stack");
        let preview = preview_of(&messages).expect("korean ui preview");
        assert_eq!(
            preview["fonts"]["ui"],
            json!(["맑은 고딕", "Segoe UI", "바탕"])
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change", "value": "Consolas, Ébrima"
            }))
            .expect("accented mono stack");
        let preview = preview_of(&messages).expect("accented mono preview");
        assert_eq!(preview["fonts"]["mono"], json!(["Consolas", "Ébrima"]));
        assert!(
            !texts(&messages).iter().any(|text| text.starts_with("⚠ ")),
            "{:?}",
            texts(&messages)
        );

        // Emoji/symbols are still rejected (not alphanumeric in the host
        // either) and block the preview with the inline stack error.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change", "value": "Consolas 😀"
            }))
            .expect("emoji mono stack");
        assert!(preview_of(&messages).is_none());
        assert!(
            texts(&messages).iter().any(|text| text.starts_with("⚠ ")
                && text.contains("고정폭 글꼴 스택이 올바르지 않습니다")),
            "{:?}",
            texts(&messages)
        );
    }

    #[test]
    fn theme_studio_copy_json_copies_current_draft_without_changing_history() {
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("copy tree");
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Copy Test", "author": "momsory",
            "about": "copy pill", "mode": "dark", "tags": ["copy", "test"],
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn copy worker");
        worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("copy init");
        worker
            .request(&json!({
                "type": "event", "id": "widgetSidebar", "action": "change", "value": 1.1
            }))
            .expect("copy edit");

        // JSON 복사 copies the current draft theme as pretty JSON.
        let messages = worker
            .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
            .expect("copy click");
        let copy = messages
            .iter()
            .find(|message| message["type"] == "copy")
            .expect("copy message");
        let text = copy["text"].as_str().expect("copy text");
        let parsed: Value = serde_json::from_str(text).expect("copied JSON parses");
        assert_eq!(parsed["momsory"], "theme");
        assert_eq!(parsed["name"], "Copy Test");
        assert_eq!(parsed["author"], "momsory");
        assert_eq!(parsed["about"], "copy pill");
        assert_eq!(parsed["tags"], json!(["copy", "test"]));
        assert_eq!(parsed["colors"]["accent"], "#ffaa44");
        assert_eq!(parsed["style"]["widgetScales"]["sidebar"], 1.1);
        assert!(text.contains("\n  \"momsory\""), "pretty printed: {text}");
        // Default style fields are omitted from the copied JSON.
        let copied_style = parsed["style"].as_object().expect("copied style");
        assert_eq!(copied_style.len(), 1);
        assert!(copied_style.contains_key("widgetScales"));
        for default_key in [
            "corners",
            "stripes",
            "density",
            "backdrop",
            "motion",
            "textScale",
            "typeRoles",
        ] {
            assert!(
                !copied_style.contains_key(default_key),
                "{default_key} omitted"
            );
        }
        assert_eq!(
            notice_text(&messages),
            "현재 테마 JSON을 클립보드에 복사했습니다"
        );
        // Copy is read-only: no preview/save/storage messages and the dirty
        // indicator stays on.
        for kind in ["theme-preview", "theme-save", "storage-set"] {
            assert!(
                !messages.iter().any(|message| message["type"] == kind),
                "unexpected {kind}"
            );
        }
        assert!(
            page_texts(&messages)
                .iter()
                .any(|text| text == "● 저장되지 않은 변경 사항 있음")
        );
        // Copy did not push an undo entry: one undo reverts the only edit.
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo after copy");
        let preview = undone
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview");
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("sidebar")
                .is_none()
        );
        assert!(
            page_texts(&undone)
                .iter()
                .any(|text| text.contains("변경 사항 없음"))
        );

        // Non-default style fields are kept; only changed role multipliers
        // are included inside typeRoles, and an all-default style is omitted.
        for (id, value) in [
            ("stripes", json!(true)),
            ("corners", json!("round")),
            ("density", json!("compact")),
            ("backdrop", json!("gradient")),
            ("motion", json!("reduced")),
            ("textScale", json!(1.1)),
            ("roleHeading", json!(1.2)),
        ] {
            worker
                .request(&json!({
                    "type": "event", "id": id, "action": "change", "value": value
                }))
                .unwrap_or_else(|error| panic!("{id}: {error}"));
        }
        let messages = worker
            .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
            .expect("copy styled");
        let copy = messages
            .iter()
            .find(|message| message["type"] == "copy")
            .expect("styled copy");
        let styled: Value =
            serde_json::from_str(copy["text"].as_str().expect("styled text")).expect("styled json");
        assert_eq!(styled["style"]["corners"], "round");
        assert_eq!(styled["style"]["stripes"], true);
        assert_eq!(styled["style"]["density"], "compact");
        assert_eq!(styled["style"]["backdrop"], "gradient");
        assert_eq!(styled["style"]["motion"], "reduced");
        assert_eq!(styled["style"]["textScale"], 1.1);
        assert_eq!(styled["style"]["typeRoles"], json!({ "heading": 1.2 }));
        assert!(styled["style"].get("widgetScales").is_none());
        // The styled copy is accepted by a fresh worker's JSON paste path.
        let mut fresh = PageWorker::spawn(source).expect("spawn fresh copy worker");
        fresh
            .request(&json!({
                "type": "init", "theme": {
                    "momsory": "theme", "version": 1, "name": "Fresh", "mode": "dark",
                    "colors": { "bg": "#101010", "panel": "#161616", "text": "#eeeeee", "accent": "#ff8800" }
                }, "storage": {}
            }))
            .expect("fresh init");
        let pasted = fresh
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard",
                "value": copy["text"].as_str().expect("styled text")
            }))
            .expect("paste styled copy");
        let preview = pasted
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("styled paste preview");
        assert_eq!(preview["theme"]["name"], "Copy Test");
        assert_eq!(preview["theme"]["style"]["corners"], "round");
        assert_eq!(preview["theme"]["style"]["stripes"], true);
        assert_eq!(preview["theme"]["style"]["textScale"], 1.1);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["heading"], 1.2);
        // The original worker stays in the styled state for the invalid-copy
        // check below.

        // An invalid color blocks copying (no copy message, notice explains
        // why) and leaves the state flagged as dirty.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-bg", "action": "change", "value": "zzz"
            }))
            .expect("invalid color edit");
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "theme-preview")
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
            .expect("copy invalid");
        assert!(!messages.iter().any(|message| message["type"] == "copy"));
        let notice = notice_text(&messages);
        assert!(notice.starts_with("JSON 복사 불가: "), "{notice}");
        assert!(notice.contains("색상 형식 오류 (#rrggbb): bg"), "{notice}");
    }

    #[test]
    fn theme_studio_paste_json_from_clipboard_imports_theme() {
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("paste tree");
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Paste Base", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn paste worker");
        worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("paste init");

        // Clicking JSON 붙여넣기 only asks the host for the clipboard text; the
        // theme import happens when the host answers with action "clipboard".
        let messages = worker
            .request(&json!({ "type": "event", "id": "paste-json", "action": "click" }))
            .expect("paste click");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["type"], "clipboard-read");
        assert_eq!(messages[0]["id"], "paste-json");

        let pasted = json!({
            "momsory": "theme", "version": 1, "name": "Pasted Theme", "author": "tester",
            "about": "from clipboard", "tags": ["Paste", "test"], "mode": "light",
            "fonts": { "ui": ["Inter", "Segoe UI"], "mono": "Consolas" },
            "style": {
                "corners": "round", "textScale": 1.1,
                "widgetScales": { "sidebar": 1.15 }
            },
            "colors": {
                "bg": "#eff1f5", "panel": "#e6e9ef", "panelAlt": "#dce0e8",
                "border": "#bcc0cc", "borderSoft": "#ccd0da", "text": "#4c4f69",
                "muted": "#6c6f85", "dim": "#9ca0b0", "accent": "#8839ef",
                "accentAlt": "#ea76cb", "control": "#ccd0da", "onControl": "#4c4f69",
                "coverBg": "#dce0e8", "glow": "#8839ef"
            }
        });
        let pasted_text = serde_json::to_string_pretty(&pasted).expect("paste text");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard", "value": pasted_text
            }))
            .expect("clipboard reply");
        let preview = preview_of(&messages).expect("paste preview");
        assert_eq!(preview["name"], "Pasted Theme");
        assert_eq!(preview["author"], "tester");
        assert_eq!(preview["about"], "from clipboard");
        assert_eq!(preview["tags"], json!(["paste", "test"]));
        assert_eq!(preview["mode"], "light");
        assert_eq!(preview["colors"]["bg"], "#eff1f5");
        assert_eq!(preview["colors"]["accent"], "#8839ef");
        assert_eq!(preview["colors"]["coverBg"], "#dce0e8");
        assert_eq!(preview["fonts"]["ui"], json!(["Inter", "Segoe UI"]));
        assert_eq!(preview["fonts"]["mono"], "Consolas");
        assert_eq!(preview["style"]["corners"], "round");
        assert_eq!(preview["style"]["textScale"], 1.1);
        assert_eq!(preview["style"]["widgetScales"]["sidebar"], 1.15);
        assert_eq!(notice_text(&messages), "JSON 붙여넣기: Pasted Theme");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("paste storage");
        assert_eq!(storage["data"]["draft"]["name"], "Pasted Theme");
        assert_eq!(storage["data"]["draft"]["uiFont"], "Inter, Segoe UI");
        assert_eq!(storage["data"]["draft"]["widgetSidebar"], 1.15);
        let texts = page_texts(&messages);
        assert!(
            texts
                .iter()
                .any(|text| text == "● 저장되지 않은 변경 사항 있음"),
            "{texts:?}"
        );

        // The paste is one undoable edit; undo returns to the base theme and
        // clears the dirty state.
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo paste");
        let preview = preview_of(&undone).expect("undo preview");
        assert_eq!(preview["name"], "Paste Base");
        assert_eq!(preview["colors"]["accent"], "#ffaa44");
        assert_eq!(preview["mode"], "dark");
        assert!(
            page_texts(&undone)
                .iter()
                .any(|text| text.contains("변경 사항 없음"))
        );

        // Empty clipboard (or > 64 KiB, which the host also sends as "").
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard", "value": ""
            }))
            .expect("empty clipboard");
        assert_eq!(
            notice_text(&messages),
            "클립보드에 붙여넣을 JSON 텍스트가 없거나 너무 큽니다 (최대 64 KiB)"
        );
        assert!(preview_of(&messages).is_none());
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "storage-set")
        );

        // Invalid JSON and non-theme JSON are rejected without side effects.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard", "value": "{not json"
            }))
            .expect("bad json");
        assert_eq!(
            notice_text(&messages),
            "JSON 붙여넣기 실패: 올바른 JSON이 아닙니다"
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard", "value": "{\"foo\":1}"
            }))
            .expect("not a theme");
        assert!(
            notice_text(&messages).starts_with("JSON 붙여넣기 실패: momsory 테마 JSON이 아닙니다"),
            "{}",
            notice_text(&messages)
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard",
                "value": "{\"momsory\":\"theme\",\"colors\":{\"bg\":\"#000000\",\"panel\":\"#111111\",\"text\":\"#ffffff\"}}"
            }))
            .expect("missing core color");
        assert!(
            notice_text(&messages).contains("momsory 테마 JSON이 아닙니다"),
            "{}",
            notice_text(&messages)
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard", "value": "[1, 2, 3]"
            }))
            .expect("array json");
        assert!(
            notice_text(&messages).contains("momsory 테마 JSON이 아닙니다"),
            "{}",
            notice_text(&messages)
        );
        // Version 1 is required (the host's theme parser rejects anything
        // else), so a missing or future version is rejected before preview.
        for bad in [
            r##"{"momsory":"theme","colors":{"bg":"#101010","panel":"#1a1a1a","text":"#f5f5f5","accent":"#ff8800"}}"##,
            r##"{"momsory":"theme","version":2,"colors":{"bg":"#101010","panel":"#1a1a1a","text":"#f5f5f5","accent":"#ff8800"}}"##,
        ] {
            let messages = worker
                .request(&json!({
                    "type": "event", "id": "paste-json", "action": "clipboard", "value": bad
                }))
                .expect("bad version");
            let notice = notice_text(&messages);
            assert!(
                notice.contains("momsory 테마 JSON이 아닙니다") && notice.contains("version 1"),
                "{notice}"
            );
            assert!(preview_of(&messages).is_none());
            assert!(
                !messages
                    .iter()
                    .any(|message| message["type"] == "storage-set")
            );
        }
        // Unknown fields anywhere in the theme JSON are rejected with the
        // dotted field path (mirrors the host's deny_unknown_fields), before
        // any draft/preview side effect.
        let base_theme = json!({
            "momsory": "theme", "version": 1, "name": "Fields Test",
            "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" }
        });
        let mut cases: Vec<(Value, &str)> = Vec::new();
        let mut top = base_theme.clone();
        top["foo"] = json!(1);
        cases.push((top, "foo"));
        let mut colors = base_theme.clone();
        colors["colors"]["accent2"] = json!("#112233");
        cases.push((colors, "colors.accent2"));
        let mut fonts = base_theme.clone();
        fonts["fonts"] = json!({ "display": "Inter", "ui": "Inter" });
        cases.push((fonts, "fonts.display"));
        let mut style = base_theme.clone();
        style["style"] = json!({ "shadow": true, "corners": "round" });
        cases.push((style, "style.shadow"));
        let mut roles = base_theme.clone();
        roles["style"] = json!({ "typeRoles": { "title": 1.1 } });
        cases.push((roles, "style.typeRoles.title"));
        let mut widgets = base_theme.clone();
        widgets["style"] = json!({ "widgetScales": { "header": 1.1 } });
        cases.push((widgets, "style.widgetScales.header"));
        for (bad_theme, field) in cases {
            let messages = worker
                .request(&json!({
                    "type": "event", "id": "paste-json", "action": "clipboard",
                    "value": bad_theme.to_string()
                }))
                .expect("unknown field paste");
            assert_eq!(
                notice_text(&messages),
                format!("JSON 붙여넣기 실패: 지원하지 않는 필드: {field}")
            );
            assert!(preview_of(&messages).is_none());
            assert!(
                !messages
                    .iter()
                    .any(|message| message["type"] == "storage-set")
            );
        }

        // A pasted theme whose font stack is invalid (here 5 families) is
        // rejected before any draft/preview/undo side effect instead of being
        // applied with a "failure" notice.
        let mut bad_ui_fonts = base_theme.clone();
        bad_ui_fonts["fonts"] = json!({ "ui": ["A", "B", "C", "D", "E"] });
        let mut bad_mono_fonts = base_theme.clone();
        bad_mono_fonts["fonts"] = json!({ "mono": "Consolas, Menlo, Monaco, Hack, Courier New" });
        for (bad_theme, expected) in [
            (
                bad_ui_fonts,
                "JSON 붙여넣기 실패: UI 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)",
            ),
            (
                bad_mono_fonts,
                "JSON 붙여넣기 실패: 고정폭 글꼴 스택이 올바르지 않습니다 (쉼표로 구분, 각 1~48자, 최대 4개)",
            ),
        ] {
            let messages = worker
                .request(&json!({
                    "type": "event", "id": "paste-json", "action": "clipboard",
                    "value": bad_theme.to_string()
                }))
                .expect("bad pasted font stack");
            assert_eq!(notice_text(&messages), expected);
            assert!(preview_of(&messages).is_none());
            assert!(
                !messages
                    .iter()
                    .any(|message| message["type"] == "storage-set"),
                "rejected paste must not persist a draft"
            );
        }

        // No invalid paste produced a preview, storage write, or undo entry:
        // the undo stack is still empty after the earlier undo.
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo after invalid pastes");
        assert_eq!(notice_text(&undone), "실행 취소할 변경이 없습니다");
    }

    #[test]
    fn theme_studio_minimal_theme_derives_secondary_colors() {
        fn preview_of(messages: &[Value]) -> Value {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .expect("theme-preview")["theme"]
                .clone()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Base", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn minimal worker");
        worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("minimal init");

        // A minimal momsory theme (only bg/panel/text/accent) pasted from the
        // clipboard derives every secondary slot with the palette.rs mix ratios.
        let minimal = json!({
            "momsory": "theme", "version": 1, "name": "Minimal Paste", "author": "tester", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        worker
            .request(&json!({ "type": "event", "id": "paste-json", "action": "click" }))
            .expect("paste request");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard",
                "value": serde_json::to_string_pretty(&minimal).expect("minimal text")
            }))
            .expect("minimal clipboard reply");
        let preview = preview_of(&messages);
        assert_eq!(preview["name"], "Minimal Paste");
        for (key, expected) in [
            ("bg", "#101820"),
            ("panel", "#16222e"),
            ("panelAlt", "#25313c"),
            ("border", "#39444f"),
            ("borderSoft", "#293540"),
            ("text", "#eef4fa"),
            ("muted", "#a0a8b1"),
            ("dim", "#757e88"),
            ("accent", "#ffaa44"),
            ("accentAlt", "#e89c42"),
            ("control", "#25313c"),
            ("onControl", "#eef4fa"),
            ("coverBg", "#131d27"),
            ("glow", "#ffaa44"),
        ] {
            assert_eq!(preview["colors"][key], expected, "minimal {key}");
        }

        // Explicit secondary colors win over the derived values (and hex case
        // is normalized to lowercase); missing slots are still derived.
        let partial = json!({
            "momsory": "theme", "version": 1, "name": "Partial Theme", "mode": "dark",
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44",
                "muted": "#123456", "accentAlt": "#ABCDEF"
            }
        });
        let mut partial_worker = PageWorker::spawn(source).expect("spawn partial worker");
        partial_worker
            .request(&json!({ "type": "init", "theme": partial, "storage": {} }))
            .expect("partial init");
        let messages = partial_worker
            .request(&json!({ "type": "event", "id": "try-on", "action": "click" }))
            .expect("partial try-on");
        let preview = preview_of(&messages);
        assert_eq!(preview["name"], "Partial Theme");
        assert_eq!(preview["colors"]["muted"], "#123456");
        assert_eq!(preview["colors"]["accentAlt"], "#abcdef");
        assert_eq!(preview["colors"]["border"], "#39444f");
        assert_eq!(preview["colors"]["control"], "#25313c");
        assert_eq!(preview["colors"]["glow"], "#ffaa44");
    }

    #[test]
    fn theme_studio_preset_choices_follow_current_colors_and_fonts() {
        fn choice(messages: &[Value], id: &str) -> (String, Vec<PageOption>) {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("choice tree");
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Choice {
                        id: choice_id,
                        value,
                        options,
                        ..
                    } if choice_id == id => Some((value.clone(), options.clone())),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing choice {id}"))
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        // First page session: apply Dracula + Georgia/Consolas and capture the
        // exported theme JSON (what the host keeps after Try on / save).
        let mut first = PageWorker::spawn(source).expect("spawn first worker");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Reopen Test", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let messages = first
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("first init");
        assert_eq!(choice(&messages, "preset").0, "사용자 지정");
        assert_eq!(choice(&messages, "fontPreset").0, "default");
        let messages = first
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("apply dracula");
        let dracula_theme = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("dracula preview")["theme"]
            .clone();
        let messages = first
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "georgia"
            }))
            .expect("apply georgia");
        let kept_theme = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("georgia preview")["theme"]
            .clone();
        assert_eq!(kept_theme["colors"]["bg"], "#282a36");
        assert_eq!(kept_theme["fonts"]["ui"], "Georgia");
        assert_eq!(kept_theme["fonts"]["mono"], "Consolas");
        assert_eq!(dracula_theme["colors"]["accent"], "#bd93f9");

        // Reopening Theme Studio with that kept theme (fresh page/session, no
        // draft) must show the presets that actually match, not index 0.
        let mut worker = PageWorker::spawn(source).expect("spawn reopen worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": kept_theme, "storage": {} }))
            .expect("reopen init");
        assert_eq!(choice(&messages, "preset").0, "dracula");
        assert_eq!(choice(&messages, "fontPreset").0, "georgia");

        // Presets cover colors + mode: switching Dracula colors to light mode
        // shows 사용자 지정, and re-applying Dracula restores mode dark.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "mode", "action": "change", "value": "light"
            }))
            .expect("mode light");
        assert_eq!(choice(&messages, "preset").0, "사용자 지정");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("dracula after mode switch");
        assert_eq!(choice(&messages, "preset").0, "dracula");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("dracula after mode preview");
        assert_eq!(preview["theme"]["mode"], "dark");
        assert_eq!(preview["theme"]["colors"]["accent"], "#bd93f9");

        // Editing one color makes the color choice custom while the font
        // pair still matches Georgia + Consolas.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-accent", "action": "change", "value": "#123456"
            }))
            .expect("edit accent");
        let (value, options) = choice(&messages, "preset");
        assert_eq!(value, "사용자 지정");
        assert_eq!(options.len(), 9);
        assert!(options.iter().all(|option| option.value != value));
        // ◀/▶ from the custom sentinel jump straight to a real preset: the
        // same fallback the host's choice_neighbor uses for unknown values.
        assert_eq!(
            choice_neighbor(&options, &value, true).as_deref(),
            Some("nord")
        );
        assert_eq!(
            choice_neighbor(&options, &value, false).as_deref(),
            Some("catppuccin-latte")
        );
        assert_eq!(choice(&messages, "fontPreset").0, "georgia");

        // Applying Dracula again restores the matching preset; undo returns to
        // the edited custom color and the choice follows.
        let applied = worker
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("reapply dracula");
        assert_eq!(
            applied
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .expect("reapply preview")["theme"]["colors"]["accent"],
            "#bd93f9"
        );
        assert_eq!(choice(&applied, "preset").0, "dracula");
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo dracula");
        assert_eq!(
            undone
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .expect("undo preview")["theme"]["colors"]["accent"],
            "#123456"
        );
        assert_eq!(choice(&undone, "preset").0, "사용자 지정");

        // Font choices: default clears both, partial edits become custom, and
        // completing the Inter + JetBrains Mono pair matches that preset.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "default"
            }))
            .expect("default fonts");
        assert_eq!(choice(&messages, "fontPreset").0, "default");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "Inter"
            }))
            .expect("uiFont Inter");
        assert_eq!(choice(&messages, "fontPreset").0, "사용자 지정");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change", "value": "JetBrains Mono"
            }))
            .expect("monoFont JetBrains Mono");
        assert_eq!(choice(&messages, "fontPreset").0, "inter");

        // Font preset matching is case-insensitive (font families resolve
        // case-insensitively on Windows), so lowercase "segoe ui" +
        // "CASCADIA MONO" still shows the Segoe preset; the entered spelling
        // stays in the exported theme.
        worker
            .request(&json!({
                "type": "event", "id": "uiFont", "action": "change", "value": "segoe ui"
            }))
            .expect("uiFont lowercase segoe ui");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "monoFont", "action": "change", "value": "CASCADIA MONO"
            }))
            .expect("monoFont uppercase cascadia mono");
        assert_eq!(choice(&messages, "fontPreset").0, "segoe");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("lowercase font preview");
        assert_eq!(preview["theme"]["fonts"]["ui"], "segoe ui");
        assert_eq!(preview["theme"]["fonts"]["mono"], "CASCADIA MONO");
    }

    #[test]
    fn theme_studio_unsaved_status_tracks_edits_save_reload_and_draft() {
        fn status(messages: &[Value]) -> (String, bool) {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("status tree");
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Text { text, muted }
                        if text.contains("저장되지 않은") || text.contains("변경 사항 없음") =>
                    {
                        Some((text.clone(), *muted))
                    }
                    _ => None,
                })
                .expect("dirty status line")
        }
        let clean = ("변경 사항 없음 (현재 테마와 같음)".to_string(), true);
        let dirty = ("● 저장되지 않은 변경 사항 있음".to_string(), false);
        let source = include_str!("../../../plugins/theme-studio/main.js");
        // No `about`: saving fills the default description, yet the status
        // must stay clean (dirtySnapshot normalizes the empty-about fallback).
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Dirty Test", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn status worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("status init");
        assert_eq!(status(&messages), clean);

        // An unsaved edit turns the line into the non-muted warning; undo
        // returns to the saved snapshot and the clean muted line.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "stripes", "action": "toggle", "value": true
            }))
            .expect("stripes toggle");
        assert_eq!(status(&messages), dirty);
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo stripes");
        assert_eq!(status(&messages), clean);

        // Saving makes the state clean even though `about` was blank in the
        // state and filled by themeFrom; reloading stays clean.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "stripes", "action": "toggle", "value": true
            }))
            .expect("stripes toggle 2");
        assert_eq!(status(&messages), dirty);
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save message");
        assert_eq!(save["theme"]["about"], "Theme Studio에서 만든 테마");
        assert_eq!(save["theme"]["style"]["stripes"], true);
        assert_eq!(status(&messages), clean);
        let messages = worker
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload click");
        assert_eq!(status(&messages), clean);
        assert!(
            messages
                .iter()
                .any(|message| message["type"] == "theme-preview")
        );

        // After saving, another edit is dirty; undo back to the saved state is
        // clean again.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("dracula after save");
        assert_eq!(status(&messages), dirty);
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo dracula");
        assert_eq!(status(&messages), clean);
        let undo_preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview");
        assert_eq!(undo_preview["theme"]["colors"]["bg"], "#101820");

        // Reopening with a stored draft that differs from the active theme
        // opens dirty; 현재 테마 불러오기 discards it and returns to clean.
        let draft = messages
            .iter()
            .rev()
            .find(|message| message["type"] == "storage-set")
            .expect("draft storage")["data"]["draft"]
            .clone();
        let mut draft_draft = draft;
        draft_draft["stripes"] = json!(true);
        draft_draft["widgetSidebar"] = json!(1.15);
        let mut reopened = PageWorker::spawn(source).expect("spawn reopened worker");
        let messages = reopened
            .request(&json!({
                "type": "init",
                "theme": {
                    "momsory": "theme", "version": 1, "name": "Dirty Test", "author": "momsory", "mode": "dark",
                    "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
                },
                "storage": { "draft": draft_draft, "lastSavedId": "" }
            }))
            .expect("reopen with draft");
        assert_eq!(status(&messages), dirty);
        let messages = reopened
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload draft");
        assert_eq!(status(&messages), clean);
    }

    #[test]
    fn theme_studio_unsaved_status_detects_blank_name_and_invalid_color() {
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("dirty edge tree");
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn preview_line(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("저장 id 미리보기:"))
                .expect("save id preview")
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        // Empty colors -> editor defaults: name "My Studio Theme", author
        // "momsory", bg "#0c1117".
        let base = json!({ "momsory": "theme", "version": 1, "colors": {} });
        let mut worker = PageWorker::spawn(source).expect("spawn edge worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("edge init");
        assert!(status(&messages).starts_with("변경 사항 없음"));
        assert_eq!(preview_line(&messages), "저장 id 미리보기: my-studio-theme");

        // Clearing the name must count as dirty even though sanitizeState would
        // substitute the default name back (which equals the saved snapshot).
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": ""
            }))
            .expect("blank name");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        assert_eq!(preview_line(&messages), "저장 id 미리보기: (이름 필요)");
        // A blank name is flagged inline (the host theme schema requires
        // `name`), so Try on and JSON copy are blocked with a clear notice
        // instead of sending an unnamed theme the host would reject.
        assert!(
            page_texts(&messages)
                .iter()
                .any(|text| text == "⚠ 테마 이름을 입력하세요"),
            "{:?}",
            page_texts(&messages)
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "try-on", "action": "click"
            }))
            .expect("blank name try-on");
        assert!(
            messages
                .iter()
                .all(|message| message["type"] != "theme-preview")
        );
        assert!(
            messages.iter().any(|message| message["type"] == "notice"
                && message["text"] == "미리보기 불가: 테마 이름을 입력하세요"),
            "{:?}",
            messages
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "copy-json", "action": "click"
            }))
            .expect("blank name copy");
        assert!(messages.iter().all(|message| message["type"] != "copy"));
        assert!(
            messages.iter().any(|message| message["type"] == "notice"
                && message["text"] == "JSON 복사 불가: 테마 이름을 입력하세요"),
            "{:?}",
            messages
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo blank name");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // The author default is "momsory": clearing it is also detected.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "author", "action": "change", "value": ""
            }))
            .expect("blank author");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo blank author");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // A half-typed invalid color is dirty even though its sanitized
        // fallback (#0c1117) equals the saved default bg.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-bg", "action": "change", "value": "zzz"
            }))
            .expect("invalid color");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        assert!(
            page_texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ ") && text.contains("색상 형식 오류 (#rrggbb): bg")),
            "{:?}",
            page_texts(&messages)
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo invalid color");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // A valid edit is dirty and undoing it is clean again.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-bg", "action": "change", "value": "#123456"
            }))
            .expect("valid color");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo valid color");
        assert!(status(&messages).starts_with("변경 사항 없음"));
    }

    #[test]
    fn theme_studio_uppercase_color_input_normalizes_and_saves_clean() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("uppercase tree")
        }
        fn input_value(messages: &[Value], id: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        ..
                    } if input_id == id => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({ "momsory": "theme", "version": 1, "colors": {} });
        let mut worker = PageWorker::spawn(source).expect("spawn uppercase worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("uppercase init");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // Uppercase / padded hex input is trimmed and lowercased in state,
        // preview and draft.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-bg", "action": "change", "value": "#AABBCC"
            }))
            .expect("uppercase bg");
        assert_eq!(input_value(&messages, "color-bg"), "#aabbcc");
        let preview = preview_of(&messages).expect("uppercase bg preview");
        assert_eq!(preview["colors"]["bg"], "#aabbcc");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("uppercase bg storage");
        assert_eq!(storage["data"]["draft"]["colors"]["bg"], "#aabbcc");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-panel", "action": "change", "value": " #112233 "
            }))
            .expect("padded panel");
        assert_eq!(input_value(&messages, "color-panel"), "#112233");
        let preview = preview_of(&messages).expect("padded panel preview");
        assert_eq!(preview["colors"]["panel"], "#112233");
        worker
            .request(&json!({
                "type": "event", "id": "color-accent", "action": "change", "value": "#ABCDEF"
            }))
            .expect("uppercase accent");

        // Saving keeps the state clean (uppercase state used to differ from
        // the lowercased saved snapshot and stay dirty until reload).
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("uppercase save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("uppercase theme-save");
        assert_eq!(save["theme"]["colors"]["bg"], "#aabbcc");
        assert_eq!(save["theme"]["colors"]["panel"], "#112233");
        assert_eq!(save["theme"]["colors"]["accent"], "#abcdef");
        assert!(
            status(&messages).starts_with("변경 사항 없음"),
            "{}",
            status(&messages)
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("uppercase reload");
        assert!(status(&messages).starts_with("변경 사항 없음"));
        assert_eq!(input_value(&messages, "color-bg"), "#aabbcc");

        // Invalid hex is also normalized to lowercase for the error message
        // and still blocks the preview.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-bg", "action": "change", "value": "#GGGGGG"
            }))
            .expect("invalid uppercase");
        assert_eq!(input_value(&messages, "color-bg"), "#gggggg");
        assert!(preview_of(&messages).is_none());
        assert!(
            page_texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ ") && text.contains("색상 형식 오류 (#rrggbb): bg")),
            "{:?}",
            page_texts(&messages)
        );
    }

    #[test]
    fn theme_studio_imports_active_skin_palette() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("skin tree")
        }
        fn has_button(messages: &[Value], id: &str) -> bool {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .any(|node| matches!(node, PageNode::Button { id: bid, .. } if bid == id))
        }
        fn texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn status(messages: &[Value]) -> String {
            texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn preset_value(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Choice { id, value, .. } if id == "preset" => Some(value.clone()),
                    _ => None,
                })
                .expect("preset choice")
        }
        fn theme_preview(messages: &[Value]) -> Value {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .expect("theme-preview")["theme"]
                .clone()
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Skin Import", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });

        // 1) Modern-like skin: direct token names map onto the 14 theme slots
        // and the secondary slots are derived deterministically.
        let modern_skin = json!({
            "id": "modern", "name": "Modern",
            "colors": {
                "accent": "#FFA42B", "accent-2": "#ff7a18", "artist": "#b6c3d3",
                "border": "#222d3a", "border-soft": "#1a222c", "control": "#17202a",
                "dim": "#5c6a7b", "mode": "#121922", "muted": "#8795a7",
                "panel": "#121820", "text": "#e9eef5", "track": "#263140", "white": "#fff"
            }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn skin worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {}, "skin": modern_skin }))
            .expect("modern init");
        assert!(has_button(&messages, "import-skin"));
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text == "활성 스킨: Modern (modern) — 색상 13개"),
            "{:?}",
            texts(&messages)
        );
        assert_eq!(preset_value(&messages), "사용자 지정");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        let messages = worker
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import modern");
        let preview = theme_preview(&messages);
        for (key, expected) in [
            ("bg", "#121922"),
            ("panel", "#121820"),
            ("text", "#e9eef5"),
            ("muted", "#8795a7"),
            ("dim", "#5c6a7b"),
            ("accent", "#ffa42b"),
            ("accentAlt", "#ff7a18"),
            ("border", "#222d3a"),
            ("borderSoft", "#1a222c"),
            ("control", "#17202a"),
            ("onControl", "#e9eef5"),
            ("glow", "#ffa42b"),
        ] {
            assert_eq!(preview["colors"][key], expected, "modern {key}");
        }
        assert_eq!(preview["mode"], "dark");
        let panel_alt = preview["colors"]["panelAlt"].as_str().expect("panelAlt");
        assert!(
            panel_alt.starts_with('#') && panel_alt.len() == 7,
            "{panel_alt}"
        );
        assert_ne!(panel_alt, "#121820");
        assert_eq!(notice_text(&messages), "스킨 팔레트 적용: Modern (dark)");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("modern storage");
        assert_eq!(storage["data"]["draft"]["colors"]["accent"], "#ffa42b");
        assert_eq!(storage["data"]["draft"]["mode"], "dark");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        // Importing is one undoable action; undo restores the previous theme.
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo skin import");
        let preview = theme_preview(&undone);
        assert_eq!(preview["colors"]["accent"], "#ffaa44");
        assert_eq!(preview["colors"]["bg"], "#101820");
        assert!(status(&undone).starts_with("변경 사항 없음"));

        // 2) Odyssey-like skin with arbitrary token names: paper/ink and
        // brand-orange map to a light theme.
        let odyssey_skin = json!({
            "id": "odyssey", "name": "Odyssey",
            "colors": {
                "paper": "#e8e2d4", "paper-light": "#f2ede1", "ink": "#2b2523",
                "ink-soft": "#51463d", "muted": "#7d6f5f", "line": "#3d342e",
                "amber": "#e3a83a", "yellow": "#e6c04a", "brand-orange": "#d8692c",
                "brand-red": "#c8392b", "cream": "#fff4dc", "screen": "#161b1f",
                "strip": "#2a2423", "strip-text": "#e9dfcb"
            }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn odyssey worker");
        worker
            .request(&json!({ "type": "init", "theme": base, "storage": {}, "skin": odyssey_skin }))
            .expect("odyssey init");
        let messages = worker
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import odyssey");
        let preview = theme_preview(&messages);
        for (key, expected) in [
            ("bg", "#e8e2d4"),
            ("panel", "#f2ede1"),
            ("text", "#2b2523"),
            ("muted", "#7d6f5f"),
            ("dim", "#3d342e"),
            ("accent", "#d8692c"),
            ("accentAlt", "#e6c04a"),
            ("border", "#3d342e"),
            ("borderSoft", "#3d342e"),
            ("control", "#f2ede1"),
            ("onControl", "#2b2523"),
            ("coverBg", "#161b1f"),
            ("glow", "#d8692c"),
        ] {
            assert_eq!(preview["colors"][key], expected, "odyssey {key}");
        }
        assert_eq!(preview["mode"], "light");
        assert_eq!(notice_text(&messages), "스킨 팔레트 적용: Odyssey (light)");

        // 3) An explicit skin.chromePalette wins over token-name picks for
        // the chrome slots; missing slots (dim/coverBg) still fall back to
        // deterministic mixes.
        let chrome_skin = json!({
            "id": "custom", "name": "Custom Skin",
            "colors": { "paper": "#ffffff", "ink": "#000000", "accent": "#00ff00" },
            "chromePalette": {
                "panel": "#101010", "panelAlt": "#181818", "text": "#f0f0f0",
                "muted": "#a0a0a0", "border": "#303030", "control": "#202020",
                "onControl": "#ffffff", "accent": "#112233", "accentAlt": "#445566"
            }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn chrome worker");
        worker
            .request(&json!({ "type": "init", "theme": base, "storage": {}, "skin": chrome_skin }))
            .expect("chrome init");
        let messages = worker
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import chrome");
        let preview = theme_preview(&messages);
        for (key, expected) in [
            ("bg", "#ffffff"),
            ("panel", "#101010"),
            ("panelAlt", "#181818"),
            ("text", "#f0f0f0"),
            ("muted", "#a0a0a0"),
            ("border", "#303030"),
            ("control", "#202020"),
            ("onControl", "#ffffff"),
            ("accent", "#112233"),
            ("accentAlt", "#445566"),
            ("glow", "#112233"),
            ("coverBg", "#888888"),
        ] {
            assert_eq!(preview["colors"][key], expected, "chrome {key}");
        }
        let dim = preview["colors"]["dim"].as_str().expect("dim");
        assert!(dim.starts_with('#') && dim.len() == 7, "{dim}");
        assert_eq!(preview["mode"], "light");

        // 4) Unrecognized tokens: button exists, click shows a notice, and
        // nothing is previewed, stored, or pushed onto the undo stack.
        let blank_skin = json!({
            "id": "blank", "name": "Blank Skin",
            "colors": { "foo": "#123456", "bar": "rgb(1, 2, 3)" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn blank worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {}, "skin": blank_skin }))
            .expect("blank init");
        assert!(has_button(&messages, "import-skin"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import blank");
        assert_eq!(
            notice_text(&messages),
            "활성 스킨에서 팔레트 색상을 찾지 못했습니다"
        );
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "theme-preview")
        );
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "storage-set")
        );
        // No undo entry was pushed by the failed import.
        let undone = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo after failed import");
        assert_eq!(notice_text(&undone), "실행 취소할 변경이 없습니다");

        // 5) A skin with only non-hex theme tokens (e.g. rgba()) but an explicit
        // chromePalette can still import; bg/borderSoft/coverBg are derived.
        let chrome_only_skin = json!({
            "id": "glass", "name": "Glass",
            "colors": { "paper": "rgba(255, 255, 255, 0.8)" },
            "chromePalette": {
                "panel": "#101010", "panelAlt": "#181818", "text": "#f0f0f0",
                "muted": "#a0a0a0", "border": "#303030", "control": "#202020",
                "onControl": "#ffffff", "accent": "#112233", "accentAlt": "#445566"
            }
        });
        let mut chrome_only = PageWorker::spawn(source).expect("spawn chrome-only worker");
        chrome_only
            .request(&json!({
                "type": "init", "theme": base, "storage": {}, "skin": chrome_only_skin
            }))
            .expect("chrome-only init");
        let messages = chrome_only
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import chrome-only");
        let preview = theme_preview(&messages);
        for (key, expected) in [
            ("panel", "#101010"),
            ("panelAlt", "#181818"),
            ("text", "#f0f0f0"),
            ("muted", "#a0a0a0"),
            ("border", "#303030"),
            ("control", "#202020"),
            ("onControl", "#ffffff"),
            ("accent", "#112233"),
            ("accentAlt", "#445566"),
            ("glow", "#112233"),
        ] {
            assert_eq!(preview["colors"][key], expected, "chrome-only {key}");
        }
        let derived_bg = preview["colors"]["bg"].as_str().expect("derived bg");
        assert!(
            derived_bg.starts_with('#') && derived_bg.len() == 7,
            "{derived_bg}"
        );
        assert_ne!(derived_bg, "#101010");
        assert_eq!(preview["mode"], "dark");
        assert_eq!(notice_text(&messages), "스킨 팔레트 적용: Glass (dark)");

        // 5b) Skin id/name are trimmed; a whitespace-only name falls back to
        // the trimmed id so the active-skin line and notice never show a blank
        // name or stray padding.
        let blank_name_skin = json!({
            "id": "  glass  ", "name": "   ",
            "colors": { "paper": "#101010" }
        });
        let mut blank_worker = PageWorker::spawn(source).expect("spawn blank-name worker");
        let messages = blank_worker
            .request(&json!({
                "type": "init", "theme": base, "storage": {}, "skin": blank_name_skin
            }))
            .expect("blank-name init");
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text == "활성 스킨: glass (glass) — 색상 1개"),
            "{:?}",
            texts(&messages)
        );
        let messages = blank_worker
            .request(&json!({ "type": "event", "id": "import-skin", "action": "click" }))
            .expect("import blank-name skin");
        assert_eq!(notice_text(&messages), "스킨 팔레트 적용: glass (dark)");

        // 6) No active skin: no import button, guidance text instead.
        let mut worker = PageWorker::spawn(source).expect("spawn skinless worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("skinless init");
        assert!(!has_button(&messages, "import-skin"));
        assert!(
            texts(&messages)
                .iter()
                .any(|text| text.starts_with("활성 스킨 없음")),
            "{:?}",
            texts(&messages)
        );
    }

    #[test]
    fn theme_studio_reopening_with_different_draft_restores_preview() {
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("reopen tree");
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Preview Reopen", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });

        // First session: build an unsaved draft (Dracula + Georgia + widget
        // scale) and capture the persisted draft from storage-set.
        let mut first = PageWorker::spawn(source).expect("spawn first session");
        first
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("first init");
        first
            .request(&json!({
                "type": "event", "id": "preset", "action": "change", "value": "dracula"
            }))
            .expect("first dracula");
        first
            .request(&json!({
                "type": "event", "id": "fontPreset", "action": "change", "value": "georgia"
            }))
            .expect("first georgia");
        let messages = first
            .request(&json!({
                "type": "event", "id": "widgetSidebar", "action": "change", "value": 1.1
            }))
            .expect("first widget scale");
        let draft = messages
            .iter()
            .rev()
            .find(|message| message["type"] == "storage-set")
            .expect("draft storage")["data"]["draft"]
            .clone();
        assert_eq!(draft["colors"]["bg"], "#282a36");
        assert_eq!(draft["uiFont"], "Georgia");
        assert_eq!(draft["widgetSidebar"], 1.1);

        // Reopening on the base active theme sends the UI tree first and then a
        // draft theme-preview (so the window matches the controls/dirty line)
        // without counting as a user preview action.
        let mut reopened = PageWorker::spawn(source).expect("spawn reopened session");
        let messages = reopened
            .request(&json!({
                "type": "init", "theme": base,
                "storage": { "draft": draft, "lastSavedId": "" }
            }))
            .expect("reopen with draft");
        let ui_index = messages
            .iter()
            .position(|message| message["type"] == "ui")
            .expect("ui message");
        let preview_index = messages
            .iter()
            .position(|message| message["type"] == "theme-preview")
            .expect("restored draft preview");
        assert!(ui_index < preview_index);
        let preview = &messages[preview_index];
        assert_eq!(preview["id"], "theme-studio-preview");
        assert_eq!(preview["theme"]["colors"]["bg"], "#282a36");
        assert_eq!(preview["theme"]["colors"]["accent"], "#bd93f9");
        assert_eq!(preview["theme"]["fonts"]["ui"], "Georgia");
        assert_eq!(preview["theme"]["fonts"]["mono"], "Consolas");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["sidebar"], 1.1);
        let texts = page_texts(&messages);
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("미리보기 0회 · 색상 14개")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|text| text == "● 저장되지 않은 변경 사항 있음"),
            "{texts:?}"
        );

        // 현재 테마 불러오기 previews the base active theme again and clears
        // the dirty state.
        let messages = reopened
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload after reopen");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("reload preview");
        assert_eq!(preview["theme"]["colors"]["bg"], "#101820");
        assert_eq!(preview["theme"]["colors"]["accent"], "#ffaa44");
        let texts = page_texts(&messages);
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("미리보기 1회 · 색상 14개")),
            "{texts:?}"
        );
        assert!(
            texts.iter().any(|text| text.contains("변경 사항 없음")),
            "{texts:?}"
        );

        // A stored draft equal to the active theme (e.g. persisted after a
        // no-op edit) needs no restore preview and opens clean.
        let mut same = PageWorker::spawn(source).expect("spawn same-draft worker");
        same.request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("same init");
        let messages = same
            .request(&json!({
                "type": "event", "id": "widgetSidebar", "action": "change", "value": 1.0
            }))
            .expect("same draft persist");
        let same_draft = messages
            .iter()
            .rev()
            .find(|message| message["type"] == "storage-set")
            .expect("same draft storage")["data"]["draft"]
            .clone();
        let mut reopened_same = PageWorker::spawn(source).expect("spawn same reopen");
        let messages = reopened_same
            .request(&json!({
                "type": "init", "theme": base,
                "storage": { "draft": same_draft, "lastSavedId": "" }
            }))
            .expect("reopen same draft");
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "theme-preview"),
            "a draft equal to the active theme must not preview"
        );
        let texts = page_texts(&messages);
        assert!(
            texts.iter().any(|text| text.contains("변경 사항 없음")),
            "{texts:?}"
        );
    }

    #[test]
    fn theme_studio_undo_redo_and_cancel_restore_live_edits() {
        fn button_label(messages: &[Value], id: &str) -> Option<String> {
            fn find(node: &PageNode, id: &str) -> Option<String> {
                match node {
                    PageNode::Button {
                        id: button_id,
                        label,
                        ..
                    } if button_id == id => Some(label.clone()),
                    PageNode::Row { children }
                    | PageNode::Column { children }
                    | PageNode::Section { children, .. } => {
                        children.iter().find_map(|child| find(child, id))
                    }
                    PageNode::Tabs { tabs, .. } => tabs
                        .iter()
                        .flat_map(|tab| tab.children.iter())
                        .find_map(|child| find(child, id)),
                    _ => None,
                }
            }
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")?;
            let tree = parse_page_tree(&ui["tree"]).ok()?;
            find(&tree.root, id)
        }
        fn last_message(messages: &[Value], kind: &str) -> Value {
            messages
                .iter()
                .rev()
                .find(|message| message["type"] == kind)
                .cloned()
                .unwrap_or_else(|| panic!("missing {kind} message"))
        }
        fn last_notice(messages: &[Value]) -> String {
            last_message(messages, "notice")["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }
        fn drag(worker: &mut PageWorker, id: &str, action: &str, value: Value) -> Vec<Value> {
            worker
                .request(&json!({
                    "type": "event", "id": id, "action": action, "value": value
                }))
                .expect("event request")
        }

        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "History Test",
            "author": "momsory",
            "mode": "dark",
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let init = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        assert_eq!(button_label(&init, "undo").as_deref(), Some("실행 취소"));
        assert_eq!(button_label(&init, "redo").as_deref(), Some("다시 실행"));

        // Live input previews the edit without persisting; `cancel` restores
        // the pre-edit state, preview and draft with no history entry.
        let live = drag(&mut worker, "color-bg", "input", json!("#ff0000"));
        assert_eq!(
            last_message(&live, "theme-preview")["theme"]["colors"]["bg"],
            "#ff0000"
        );
        assert_eq!(button_label(&live, "undo").as_deref(), Some("실행 취소"));
        assert!(!live.iter().any(|message| message["type"] == "storage-set"));
        let cancel = worker
            .request(&json!({ "type": "event", "id": "color-bg", "action": "cancel" }))
            .expect("cancel event");
        assert_eq!(
            last_message(&cancel, "theme-preview")["theme"]["colors"]["bg"],
            "#101820"
        );
        assert_eq!(
            last_message(&cancel, "storage-set")["data"]["draft"]["colors"]["bg"],
            "#101820"
        );
        assert_eq!(button_label(&cancel, "undo").as_deref(), Some("실행 취소"));

        // A live input followed by `change` commits one history entry.
        let live = drag(&mut worker, "color-bg", "input", json!("#ff0000"));
        assert_eq!(
            last_message(&live, "theme-preview")["theme"]["colors"]["bg"],
            "#ff0000"
        );
        let commit = drag(&mut worker, "color-bg", "change", json!("#ff0000"));
        assert_eq!(
            last_message(&commit, "storage-set")["data"]["draft"]["colors"]["bg"],
            "#ff0000"
        );
        assert_eq!(
            button_label(&commit, "undo").as_deref(),
            Some("실행 취소 (1)")
        );
        assert_eq!(button_label(&commit, "redo").as_deref(), Some("다시 실행"));

        // Two more edits: stripes toggle and textScale change.
        let stripes = drag(&mut worker, "stripes", "toggle", json!(true));
        assert_eq!(
            last_message(&stripes, "theme-preview")["theme"]["style"]["stripes"],
            true
        );
        assert_eq!(
            button_label(&stripes, "undo").as_deref(),
            Some("실행 취소 (2)")
        );
        let scale = drag(&mut worker, "textScale", "change", json!(1.2));
        assert_eq!(
            last_message(&scale, "theme-preview")["theme"]["style"]["textScale"],
            1.2
        );
        assert_eq!(
            button_label(&scale, "undo").as_deref(),
            Some("실행 취소 (3)")
        );

        // Undo textScale -> stripes stays; undo stripes -> only bg edit left;
        // undo the bg edit -> original colors and empty undo stack.
        let undo1 = drag(&mut worker, "undo", "click", Value::Null);
        let preview = last_message(&undo1, "theme-preview");
        assert_eq!(preview["theme"]["style"]["textScale"], 1.0);
        assert_eq!(preview["theme"]["style"]["stripes"], true);
        assert_eq!(preview["theme"]["colors"]["bg"], "#ff0000");
        assert_eq!(
            last_message(&undo1, "storage-set")["data"]["draft"]["textScale"],
            1.0
        );
        assert_eq!(last_notice(&undo1), "실행 취소 (남은 2)");
        assert_eq!(
            button_label(&undo1, "undo").as_deref(),
            Some("실행 취소 (2)")
        );
        assert_eq!(
            button_label(&undo1, "redo").as_deref(),
            Some("다시 실행 (1)")
        );
        let undo2 = drag(&mut worker, "undo", "click", Value::Null);
        assert_eq!(
            last_message(&undo2, "theme-preview")["theme"]["style"]["stripes"],
            false
        );
        assert_eq!(last_notice(&undo2), "실행 취소 (남은 1)");
        let undo3 = drag(&mut worker, "undo", "click", Value::Null);
        assert_eq!(
            last_message(&undo3, "theme-preview")["theme"]["colors"]["bg"],
            "#101820"
        );
        assert_eq!(last_notice(&undo3), "실행 취소됨");
        assert_eq!(button_label(&undo3, "undo").as_deref(), Some("실행 취소"));
        assert_eq!(
            button_label(&undo3, "redo").as_deref(),
            Some("다시 실행 (3)")
        );
        let undo_none = drag(&mut worker, "undo", "click", Value::Null);
        assert_eq!(last_notice(&undo_none), "실행 취소할 변경이 없습니다");
        assert!(
            !undo_none
                .iter()
                .any(|message| message["type"] == "theme-preview")
        );

        // Redo all three steps and exhaust the redo stack.
        let redo1 = drag(&mut worker, "redo", "click", Value::Null);
        assert_eq!(
            last_message(&redo1, "theme-preview")["theme"]["colors"]["bg"],
            "#ff0000"
        );
        assert_eq!(last_notice(&redo1), "다시 실행 (남은 2)");
        assert_eq!(
            button_label(&redo1, "redo").as_deref(),
            Some("다시 실행 (2)")
        );
        let redo2 = drag(&mut worker, "redo", "click", Value::Null);
        assert_eq!(
            last_message(&redo2, "theme-preview")["theme"]["style"]["stripes"],
            true
        );
        assert_eq!(last_notice(&redo2), "다시 실행 (남은 1)");
        let redo3 = drag(&mut worker, "redo", "click", Value::Null);
        assert_eq!(
            last_message(&redo3, "theme-preview")["theme"]["style"]["textScale"],
            1.2
        );
        assert_eq!(last_notice(&redo3), "다시 실행됨");
        assert_eq!(button_label(&redo3, "redo").as_deref(), Some("다시 실행"));
        let redo_none = drag(&mut worker, "redo", "click", Value::Null);
        assert_eq!(last_notice(&redo_none), "다시 실행할 변경이 없습니다");

        // A new edit after undo clears the redo stack.
        let undo_once = drag(&mut worker, "undo", "click", Value::Null);
        assert_eq!(
            button_label(&undo_once, "redo").as_deref(),
            Some("다시 실행 (1)")
        );
        let branched = drag(&mut worker, "stripes", "toggle", json!(false));
        assert_eq!(
            last_message(&branched, "theme-preview")["theme"]["style"]["stripes"],
            false
        );
        assert_eq!(
            button_label(&branched, "redo").as_deref(),
            Some("다시 실행")
        );
    }

    #[test]
    fn theme_studio_role_sliders_preview_store_save_and_undo() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Roles Test",
            "author": "momsory",
            "mode": "dark",
            "style": { "typeRoles": { "heading": 1.1, "body": 1.0, "caption": 0.9 } },
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui message");
        let tree = parse_page_tree(&ui["tree"]).expect("roles tree");
        let children = page_children(&tree.root);
        let slider = |id: &str| {
            children
                .iter()
                .find_map(|node| match node {
                    PageNode::Slider {
                        id: slider_id,
                        value,
                        min,
                        max,
                        step,
                        ..
                    } if slider_id == id => Some((*value, *min, *max, *step)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing slider {id}"))
        };
        assert_eq!(slider("roleHeading"), (1.1, 0.8, 1.3, 0.05));
        assert_eq!(slider("roleBody"), (1.0, 0.8, 1.3, 0.05));
        assert_eq!(slider("roleCaption"), (0.9, 0.8, 1.3, 0.05));

        // Heading slider: preview + draft + one history entry.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "roleHeading", "action": "change", "value": 1.2
            }))
            .expect("roleHeading change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("roleHeading preview");
        assert_eq!(preview["theme"]["style"]["typeRoles"]["heading"], 1.2);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["body"], 1.0);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["caption"], 0.9);
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("roleHeading storage");
        assert_eq!(storage["data"]["draft"]["roleHeading"], 1.2);
        assert_eq!(storage["data"]["draft"]["roleCaption"], 0.9);

        // Caption slider 0.9 -> 0.85, then body slider 1.0 -> 1.05.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "roleCaption", "action": "change", "value": 0.85
            }))
            .expect("roleCaption change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("roleCaption preview");
        assert_eq!(preview["theme"]["style"]["typeRoles"]["caption"], 0.85);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["heading"], 1.2);
        let messages = worker
            .request(&json!({
                "type": "event", "id": "roleBody", "action": "change", "value": 1.05
            }))
            .expect("roleBody change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("roleBody preview");
        assert_eq!(preview["theme"]["style"]["typeRoles"]["body"], 1.05);
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("roleBody storage");
        assert_eq!(storage["data"]["draft"]["roleBody"], 1.05);

        // Saving exports all three role multipliers.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("roles save");
        assert_eq!(save["theme"]["style"]["typeRoles"]["heading"], 1.2);
        assert_eq!(save["theme"]["style"]["typeRoles"]["body"], 1.05);
        assert_eq!(save["theme"]["style"]["typeRoles"]["caption"], 0.85);

        // Undo restores the state before the body change (body 1.0).
        let undo = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo click");
        let preview = undo
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview");
        assert_eq!(preview["theme"]["style"]["typeRoles"]["heading"], 1.2);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["body"], 1.0);
        assert_eq!(preview["theme"]["style"]["typeRoles"]["caption"], 0.85);
        let storage = undo
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("undo storage");
        assert_eq!(storage["data"]["draft"]["roleBody"], 1.0);
    }

    #[test]
    fn theme_studio_widget_scale_sliders_preview_store_save_and_undo() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Widget Test",
            "author": "momsory",
            "mode": "dark",
            "style": { "widgetScales": { "sidebar": 1.1, "playlist": 0.9 } },
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let slider = |messages: &[Value], id: &str| -> (f64, f64, f64, f64) {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("widget tree");
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Slider {
                        id: slider_id,
                        value,
                        min,
                        max,
                        step,
                        ..
                    } if slider_id == id => Some((*value, *min, *max, *step)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing slider {id}"))
        };
        let page_texts = |messages: &[Value]| -> Vec<String> {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            let tree = parse_page_tree(&ui["tree"]).expect("widget tree");
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        // Initial values come from style.widgetScales; missing keys are 1.0.
        assert_eq!(slider(&messages, "widgetSidebar"), (1.1, 0.8, 1.3, 0.05));
        assert_eq!(slider(&messages, "widgetPlaylist"), (0.9, 0.8, 1.3, 0.05));
        assert_eq!(slider(&messages, "widgetPlayer"), (1.0, 0.8, 1.3, 0.05));
        assert_eq!(slider(&messages, "widgetPages"), (1.0, 0.8, 1.3, 0.05));
        let texts = page_texts(&messages);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("위젯 사이드바 1.1× · 재생목록 0.9×")
                    && !text.contains("플레이어")
                    && !text.contains("페이지 ")),
            "{texts:?}"
        );

        // Sidebar 1.1 -> 1.2: preview/style/draft update while playlist stays.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "widgetSidebar", "action": "change", "value": 1.2
            }))
            .expect("widgetSidebar change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("widgetSidebar preview");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["sidebar"], 1.2);
        assert_eq!(preview["theme"]["style"]["widgetScales"]["playlist"], 0.9);
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("player")
                .is_none()
        );
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("pages")
                .is_none()
        );
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("widgetSidebar storage");
        assert_eq!(storage["data"]["draft"]["widgetSidebar"], 1.2);
        assert_eq!(storage["data"]["draft"]["widgetPlaylist"], 0.9);

        // Pages 1.0 -> 0.8 and player 1.0 -> 1.3.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "widgetPages", "action": "change", "value": 0.8
            }))
            .expect("widgetPages change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("widgetPages preview");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["pages"], 0.8);
        assert_eq!(preview["theme"]["style"]["widgetScales"]["sidebar"], 1.2);
        let messages = worker
            .request(&json!({
                "type": "event", "id": "widgetPlayer", "action": "change", "value": 1.3
            }))
            .expect("widgetPlayer change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("widgetPlayer preview");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["player"], 1.3);
        assert_eq!(preview["theme"]["style"]["widgetScales"]["playlist"], 0.9);

        // Playlist back to 1.0 omits the key from preview (theme default).
        let messages = worker
            .request(&json!({
                "type": "event", "id": "widgetPlaylist", "action": "change", "value": 1.0
            }))
            .expect("widgetPlaylist change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("widgetPlaylist preview");
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("playlist")
                .is_none()
        );
        assert_eq!(preview["theme"]["style"]["widgetScales"]["pages"], 0.8);
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("widgetPlaylist storage");
        assert_eq!(storage["data"]["draft"]["widgetPlaylist"], 1.0);

        // Values are clamped to 0.8..1.3 and rounded to 0.01: playlist 1.0 -> 1.3.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "widgetPlaylist", "action": "change", "value": 5
            }))
            .expect("widgetPlaylist clamp");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("widgetPlaylist clamp preview");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["playlist"], 1.3);

        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("widget save");
        let saved_widgets = save["theme"]["style"]["widgetScales"]
            .as_object()
            .expect("saved widgetScales");
        assert_eq!(saved_widgets.len(), 4);
        assert_eq!(saved_widgets["sidebar"], 1.2);
        assert_eq!(saved_widgets["playlist"], 1.3);
        assert_eq!(saved_widgets["player"], 1.3);
        assert_eq!(saved_widgets["pages"], 0.8);

        // Undo three times: clamp (playlist back to 1.0 = omitted), playlist
        // change (0.9), then player change (1.0 = omitted).
        let first_undo = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo once");
        let preview = first_undo
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview");
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("playlist")
                .is_none()
        );
        assert_eq!(preview["theme"]["style"]["widgetScales"]["player"], 1.3);
        let second_undo = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo twice");
        let preview = second_undo
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview 2");
        assert_eq!(preview["theme"]["style"]["widgetScales"]["playlist"], 0.9);
        assert_eq!(preview["theme"]["style"]["widgetScales"]["player"], 1.3);
        let third_undo = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo thrice");
        let preview = third_undo
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview 3");
        assert!(
            preview["theme"]["style"]["widgetScales"]
                .get("player")
                .is_none()
        );
        assert_eq!(preview["theme"]["style"]["widgetScales"]["playlist"], 0.9);
        assert_eq!(preview["theme"]["style"]["widgetScales"]["pages"], 0.8);
        let texts = page_texts(&third_undo);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("위젯 사이드바 1.2× · 재생목록 0.9× · 페이지 0.8×")),
            "{texts:?}"
        );
    }

    #[test]
    fn theme_studio_motion_choice_previews_and_saves() {
        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Motion Test",
            "author": "momsory",
            "mode": "dark",
            "style": { "motion": "reduced" },
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("ui message");
        let tree = parse_page_tree(&ui["tree"]).expect("motion tree");
        let children = page_children(&tree.root);
        let motion = children
            .iter()
            .find(|node| matches!(node, PageNode::Choice { id, .. } if id == "motion"))
            .expect("motion choice");
        let PageNode::Choice { value, options, .. } = motion else {
            unreachable!()
        };
        assert_eq!(value, "reduced");
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].value, "full");

        // reduced -> full previews and stores full motion.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "motion", "action": "change", "value": "full"
            }))
            .expect("motion full");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("motion preview");
        assert_eq!(preview["theme"]["style"]["motion"], "full");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("motion storage");
        assert_eq!(storage["data"]["draft"]["motion"], "full");

        // full -> reduced again, then save carries motion: reduced.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "motion", "action": "change", "value": "reduced"
            }))
            .expect("motion reduced");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("motion preview 2");
        assert_eq!(preview["theme"]["style"]["motion"], "reduced");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("motion storage 2");
        assert_eq!(storage["data"]["draft"]["motion"], "reduced");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("motion save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("motion theme-save");
        assert_eq!(save["theme"]["style"]["motion"], "reduced");
    }

    #[test]
    fn theme_studio_contrast_check_and_fix() {
        fn page_texts(messages: &[Value]) -> Vec<String> {
            fn collect(node: &PageNode, out: &mut Vec<String>) {
                match node {
                    PageNode::Text { text, .. } => out.push(text.clone()),
                    PageNode::Row { children }
                    | PageNode::Column { children }
                    | PageNode::Section { children, .. } => {
                        for child in children {
                            collect(child, out);
                        }
                    }
                    PageNode::Tabs { tabs, .. } => {
                        for tab in tabs {
                            for child in &tab.children {
                                collect(child, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let Some(ui) = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
            else {
                return Vec::new();
            };
            let tree = parse_page_tree(&ui["tree"]).expect("contrast tree");
            let mut out = Vec::new();
            collect(&tree.root, &mut out);
            out
        }

        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Low Contrast",
            "author": "momsory",
            "mode": "dark",
            "colors": {
                "bg": "#101010", "panel": "#101010", "text": "#555555",
                "muted": "#444444", "dim": "#333333", "accent": "#333333",
                "accentAlt": "#333333", "control": "#101010", "onControl": "#101010"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let texts = page_texts(&messages);
        let warning = texts
            .iter()
            .find(|text| text.starts_with("⚠ 낮은 대비:"))
            .expect("contrast warning");
        assert!(warning.contains("글자/패널"), "{warning}");
        assert!(warning.contains("컨트롤 글자/컨트롤"), "{warning}");
        assert!(!texts.iter().any(|text| text.starts_with("대비 검사: 통과")));

        // Fixing the contrast adjusts the failing foreground colors, previews
        // and drafts them, and turns the warning into the passing summary.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "fix-contrast", "action": "click"
            }))
            .expect("fix contrast");
        let notice = messages
            .iter()
            .find(|message| message["type"] == "notice")
            .expect("fix notice");
        let notice_text = notice["text"].as_str().unwrap_or_default();
        assert!(
            notice_text.starts_with("대비 보정: ") && notice_text.contains("개 색상 조정"),
            "{notice_text}"
        );
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("fix preview");
        let colors = preview["theme"]["colors"].as_object().expect("colors");
        assert_eq!(colors.len(), 14);
        assert_ne!(colors["text"], "#555555");
        assert_ne!(colors["muted"], "#444444");
        assert_ne!(colors["dim"], "#333333");
        assert_ne!(colors["accent"], "#333333");
        assert_ne!(colors["accentAlt"], "#333333");
        assert_ne!(colors["onControl"], "#101010");
        // Light ink on the dark panel (#101010).
        let lum = |key: &str| -> f64 {
            let hex = colors[key].as_str().unwrap();
            let channel = |shift: u32| -> f64 {
                let v = u8::from_str_radix(&hex[1 + shift as usize..3 + shift as usize], 16)
                    .expect("hex") as f64
                    / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4)
        };
        let ratio = |fg: &str, bg: &str| -> f64 {
            let (a, b) = (lum(fg), lum(bg));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        assert!(ratio("text", "panel") >= 4.5, "text/panel");
        assert!(ratio("text", "bg") >= 4.5, "text/bg");
        assert!(ratio("muted", "panel") >= 3.0, "muted/panel");
        assert!(ratio("dim", "panel") >= 2.2, "dim/panel");
        assert!(ratio("accent", "panel") >= 3.0, "accent/panel");
        assert!(ratio("accentAlt", "panel") >= 3.0, "accentAlt/panel");
        assert!(ratio("onControl", "control") >= 4.5, "onControl/control");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("fix storage");
        assert_eq!(
            storage["data"]["draft"]["colors"]["text"],
            colors["text"].clone()
        );
        let texts = page_texts(&messages);
        assert!(
            texts
                .iter()
                .any(|text| text == "대비 검사: 통과 (7개 조합)")
        );

        // A second click on the already-passing theme changes nothing and adds
        // no preview/history step.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "fix-contrast", "action": "click"
            }))
            .expect("fix contrast again");
        let notice = messages
            .iter()
            .find(|message| message["type"] == "notice")
            .expect("no-op notice");
        assert_eq!(notice["text"], "대비 보정: 변경 없음");
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "theme-preview")
        );
        assert!(
            !messages
                .iter()
                .any(|message| message["type"] == "storage-set")
        );

        // Undo restores the low-contrast colors and warning.
        let undo = worker
            .request(&json!({ "type": "event", "id": "undo", "action": "click" }))
            .expect("undo fix");
        let preview = undo
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("undo preview");
        assert_eq!(preview["theme"]["colors"]["text"], "#555555");
        assert_eq!(preview["theme"]["colors"]["muted"], "#444444");
        let texts = page_texts(&undo);
        assert!(texts.iter().any(|text| text.starts_with("⚠ 낮은 대비:")));
    }

    #[test]
    fn theme_studio_tags_and_save_id_preview() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("tags tree")
        }
        fn tags_input(tree: &PageTree) -> String {
            let children = page_children(&tree.root);
            children
                .iter()
                .find_map(|node| match node {
                    PageNode::Input { id, value, .. } if id == "tags" => Some(value.clone()),
                    _ => None,
                })
                .expect("tags input")
        }
        fn save_id_preview(tree: &PageTree) -> String {
            let children = page_children(&tree.root);
            children
                .iter()
                .find_map(|node| match node {
                    PageNode::Text { text, .. } if text.starts_with("저장 id 미리보기:") => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .expect("save id preview")
        }

        let mut worker = PageWorker::spawn(include_str!("../../../plugins/theme-studio/main.js"))
            .expect("spawn theme studio worker");
        let theme = json!({
            "momsory": "theme",
            "version": 1,
            "name": "Midnight Studio",
            "author": "momsory",
            "mode": "dark",
            "tags": ["Dark", "amber", "dark"],
            "colors": {
                "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44"
            }
        });
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("init messages");
        let tree = ui_tree(&messages);
        assert_eq!(tags_input(&tree), "dark, amber");
        assert_eq!(
            save_id_preview(&tree),
            "저장 id 미리보기: midnight-studio-custom"
        );

        // Tags are trimmed, lowercased, deduplicated and stored in the draft;
        // the tags input re-renders with the normalized comma list.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "tags", "action": "change",
                "value": "Aurora, dark , aurora,  "
            }))
            .expect("tags change");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("tags storage");
        assert_eq!(storage["data"]["draft"]["tags"], json!(["aurora", "dark"]));
        assert_eq!(tags_input(&ui_tree(&messages)), "aurora, dark");

        // Renaming updates the derived save-id preview; a later preview and the
        // saved theme both carry the edited name and tags.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Aurora Nights"
            }))
            .expect("name change");
        assert_eq!(
            save_id_preview(&ui_tree(&messages)),
            "저장 id 미리보기: aurora-nights"
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "corners", "action": "change", "value": "round"
            }))
            .expect("corners change");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("preview");
        assert_eq!(preview["theme"]["name"], "Aurora Nights");
        assert_eq!(preview["theme"]["tags"], json!(["aurora", "dark"]));
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save click");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save");
        assert_eq!(save["id"], "aurora-nights");
        assert_eq!(save["theme"]["name"], "Aurora Nights");
        assert_eq!(save["theme"]["tags"], json!(["aurora", "dark"]));

        // Tag limits mirror the host theme schema (palette.rs parse_theme):
        // at most 5 tags, 16 chars each, no "http"-prefixed (link) tags.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "tags", "action": "change",
                "value": "One, two, three, four, five, six, seven"
            }))
            .expect("many tags");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("many tags storage");
        assert_eq!(
            storage["data"]["draft"]["tags"],
            json!(["one", "two", "three", "four", "five"])
        );
        assert_eq!(
            tags_input(&ui_tree(&messages)),
            "one, two, three, four, five"
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "tags", "action": "change",
                "value": " HTTP://evil.example , 12345678901234567890 , Dark , dark2 , extra1, extra2"
            }))
            .expect("long and link tags");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("long tags storage");
        assert_eq!(
            storage["data"]["draft"]["tags"],
            json!(["1234567890123456", "dark", "dark2", "extra1", "extra2"])
        );
        // The saved theme passes the host's own validator, which used to
        // reject the editor's tags (previously up to 12 tags of 24 chars and
        // http-prefixed tags). Tags edits do not post a live preview by
        // themselves, so the save result is what the host validates.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save tags");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("tags theme-save");
        let parsed =
            crate::palette::validate_theme_file(&save["theme"].to_string(), "aurora-nights")
                .expect("host accepts the editor's tags");
        assert_eq!(
            parsed.tags,
            ["1234567890123456", "dark", "dark2", "extra1", "extra2"]
        );
        // A pasted theme with over-limit tags is sanitized to the same rules.
        let pasted = json!({
            "momsory": "theme", "version": 1, "name": "Tag Paste", "author": "tester",
            "tags": ["A", "B", "C", "D", "E", "F", "http://x", "0123456789abcdefghij"],
            "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" }
        });
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard",
                "value": pasted.to_string()
            }))
            .expect("paste long tags");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("paste tags preview");
        assert_eq!(preview["theme"]["tags"], json!(["a", "b", "c", "d", "e"]));

        // Clearing the tags input keeps an explicit empty tag list.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "tags", "action": "change", "value": "  ,  "
            }))
            .expect("empty tags");
        let storage = messages
            .iter()
            .find(|message| message["type"] == "storage-set")
            .expect("empty tags storage");
        assert_eq!(storage["data"]["draft"]["tags"], json!([]));
        assert_eq!(tags_input(&ui_tree(&messages)), "");
    }

    #[test]
    fn theme_studio_emoji_text_uses_code_point_limits() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("emoji tree")
        }
        fn input_value(messages: &[Value], id: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        ..
                    } if input_id == id => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let base = json!({
            "momsory": "theme", "version": 1, "name": "Base", "author": "tester", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn emoji worker");
        worker
            .request(&json!({ "type": "init", "theme": base, "storage": {} }))
            .expect("emoji init");

        // "a" + 21 emoji is 22 code points but 43 UTF-16 units: the old
        // .slice(0, 40) cut an emoji in half, produced a lone surrogate and
        // made the whole worker message batch unparseable JSON on the host.
        let emoji_name = format!("a{}", "😀".repeat(21));
        let emoji_tag = "🌙".repeat(20);
        let pasted = json!({
            "momsory": "theme", "version": 1, "name": emoji_name, "author": "tester",
            "tags": [emoji_tag],
            "colors": { "bg": "#101010", "panel": "#1a1a1a", "text": "#f5f5f5", "accent": "#ff8800" }
        });
        let messages = worker
            .request(&json!({
                "type": "event", "id": "paste-json", "action": "clipboard",
                "value": pasted.to_string()
            }))
            .expect("emoji paste must produce valid JSON messages");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("emoji preview");
        assert_eq!(preview["theme"]["name"].as_str(), Some(emoji_name.as_str()));
        assert_eq!(
            preview["theme"]["name"].as_str().unwrap().chars().count(),
            22
        );
        // Tags count code points too: 20 emoji are cut to 16 whole emoji, not 8.
        assert_eq!(preview["theme"]["tags"], json!(["🌙".repeat(16)]));
        assert_eq!(
            notice_text(&messages),
            format!("JSON 붙여넣기: {emoji_name}")
        );

        // 45 emoji are cut to 40 whole emoji (80 UTF-16 units, 40 chars), which
        // is exactly the host's 40-character name limit.
        let long_emoji_name = "😀".repeat(45);
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": long_emoji_name
            }))
            .expect("emoji name change");
        assert_eq!(input_value(&messages, "name"), "😀".repeat(40));
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("emoji save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("emoji theme-save");
        assert_eq!(
            save["theme"]["name"].as_str(),
            Some("😀".repeat(40).as_str())
        );
        let save_id = save["id"].as_str().expect("save id");
        let parsed = crate::palette::validate_theme_file(&save["theme"].to_string(), save_id)
            .expect("host accepts 40-emoji name and 16-emoji tag");
        assert_eq!(parsed.name.chars().count(), 40);
        assert_eq!(parsed.tags, ["🌙".repeat(16).as_str()]);
    }

    #[test]
    fn theme_studio_custom_save_id_overrides_slug_and_validates() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("custom id tree")
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn preview_line(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("저장 id 미리보기:"))
                .expect("save id preview")
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        fn save_id_input(messages: &[Value]) -> (String, Option<usize>) {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id,
                        value,
                        max_length,
                        ..
                    } if id == "saveId" => Some((value.clone(), *max_length)),
                    _ => None,
                })
                .expect("saveId input")
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Midnight Studio", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn custom id worker");
        let messages = worker
            .request(&json!({
                "type": "init", "theme": theme, "storage": {},
                "userThemes": ["my-theme"]
            }))
            .expect("custom id init");
        assert_eq!(save_id_input(&messages), (String::new(), Some(64)));
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: midnight-studio-custom"
        );
        assert_eq!(save_label(&messages), "테마 저장");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // " My Theme " normalizes to "my-theme", which already exists on disk
        // (init.userThemes) so the overwrite preview/label switch on.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": " My Theme "
            }))
            .expect("custom id change");
        assert_eq!(save_id_input(&messages).0, "my-theme");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: my-theme (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));

        // Saving uses the manual id and keeps it in the saved snapshot.
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("custom id save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("custom theme-save");
        assert_eq!(save["id"], "my-theme");
        assert_eq!(save["theme"]["name"], "Midnight Studio");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: my-theme (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // 현재 테마 불러오기 restores the theme but keeps the saved manual id.
        let messages = worker
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload custom id");
        let preview = messages
            .iter()
            .find(|message| message["type"] == "theme-preview")
            .expect("reload preview");
        assert_eq!(preview["theme"]["name"], "Midnight Studio");
        assert_eq!(save_id_input(&messages).0, "my-theme");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: my-theme (기존 테마 덮어쓰기)"
        );
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // Invalid manual ids show the inline error and block saving.
        for (bad, needle) in [
            ("-bad", "앞뒤/연속 - 불가"),
            ("bad-", "앞뒤/연속 - 불가"),
            ("bad--id", "앞뒤/연속 - 불가"),
            ("a", "2~64자"),
            ("midnight-studio", "내장 테마 id를 사용할 수 없습니다"),
        ] {
            let messages = worker
                .request(&json!({
                    "type": "event", "id": "saveId", "action": "change", "value": bad
                }))
                .expect("bad custom id");
            assert!(
                page_texts(&messages)
                    .iter()
                    .any(|text| text.starts_with("⚠ ") && text.contains(needle)),
                "{bad}: {:?}",
                page_texts(&messages)
            );
            let blocked = worker
                .request(&json!({ "type": "event", "id": "save", "action": "click" }))
                .expect("blocked save");
            assert!(
                !blocked
                    .iter()
                    .any(|message| message["type"] == "theme-save"),
                "{bad} must not save"
            );
            let notice = notice_text(&blocked);
            assert!(notice.starts_with("저장 불가: "), "{bad}: {notice}");
            assert!(notice.contains(needle), "{bad}: {notice}");

            // The saveId only names the target file: Try on (fixed preview
            // id) and JSON 복사 (no id in the JSON) still work while the
            // banner keeps flagging the invalid save id.
            let previewed = worker
                .request(&json!({ "type": "event", "id": "try-on", "action": "click" }))
                .expect("try on with bad save id");
            assert!(
                previewed
                    .iter()
                    .any(|message| message["type"] == "theme-preview"),
                "{bad}: a saveId-only error must not block Try on"
            );
            assert!(
                previewed.iter().any(|message| message["type"] == "notice"
                    && message["text"]
                        .as_str()
                        .is_some_and(|text| text.starts_with("Theme Studio 미리보기:"))),
                "{bad}: {:?}",
                previewed
            );
            let copied = worker
                .request(&json!({ "type": "event", "id": "copy-json", "action": "click" }))
                .expect("copy with bad save id");
            assert!(
                copied.iter().any(|message| message["type"] == "copy"),
                "{bad}: a saveId-only error must not block JSON copy"
            );
            assert!(
                page_texts(&copied)
                    .iter()
                    .any(|text| text.starts_with("⚠ ") && text.contains(needle)),
                "{bad}: banner still shows the save id error"
            );
        }

        // Unsupported characters are stripped live; clearing the field goes
        // back to the derived slug.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": " A_B.C! "
            }))
            .expect("normalized id");
        assert_eq!(save_id_input(&messages).0, "a-b-c");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: a-b-c");
        assert_eq!(save_label(&messages), "테마 저장");
        assert!(
            !page_texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ "))
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": ""
            }))
            .expect("cleared id");
        assert_eq!(save_id_input(&messages).0, "");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: midnight-studio-custom"
        );
        assert_eq!(save_label(&messages), "테마 저장");
    }

    #[test]
    fn theme_studio_non_ascii_name_uses_deterministic_save_id() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("slug tree")
        }
        fn preview_line(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Text { text, .. } if text.starts_with("저장 id 미리보기:") => {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .expect("save id preview")
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let korean = json!({
            "momsory": "theme", "version": 1, "name": "봄날 테마", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn slug worker");
        let messages = worker
            .request(&json!({ "type": "init", "theme": korean, "storage": {} }))
            .expect("slug init");
        let line = preview_line(&messages);
        let slug = line
            .strip_prefix("저장 id 미리보기: ")
            .expect("preview prefix")
            .to_string();
        assert!(slug.starts_with("studio-theme-"), "{slug}");
        assert!(
            slug["studio-theme-".len()..]
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit()),
            "{slug}"
        );
        assert!(!line.contains("기존 테마"), "{line}");
        assert_eq!(save_label(&messages), "테마 저장");

        // Saving uses that id; the post-save tree recomputes the same id and
        // therefore shows the overwrite warning + label (a time-based suffix
        // used to change the id on every render and hide both).
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("slug save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save");
        assert_eq!(save["id"], slug);
        assert_eq!(save["theme"]["name"], "봄날 테마");
        assert_eq!(
            preview_line(&messages),
            format!("저장 id 미리보기: {slug} (기존 테마 덮어쓰기)")
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("slug save again");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("second theme-save");
        assert_eq!(save["id"], slug);

        // A fresh session with the same Korean name derives the same id; a
        // different name derives a different one. Single-letter names are
        // deterministic too ("A" twice equals "A", differs from "B").
        let mut other = PageWorker::spawn(source).expect("spawn other slug worker");
        let messages = other
            .request(&json!({ "type": "init", "theme": korean, "storage": {} }))
            .expect("other init");
        assert_eq!(preview_line(&messages), format!("저장 id 미리보기: {slug}"));
        let messages = other
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "겨울 테마"
            }))
            .expect("winter name");
        let winter = preview_line(&messages);
        assert!(
            winter.starts_with("저장 id 미리보기: studio-theme-"),
            "{winter}"
        );
        assert_ne!(winter, format!("저장 id 미리보기: {slug}"));
        let messages = other
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "A"
            }))
            .expect("name A");
        let a_first = preview_line(&messages);
        let messages = other
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "B"
            }))
            .expect("name B");
        let b_line = preview_line(&messages);
        let messages = other
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "A"
            }))
            .expect("name A again");
        assert_eq!(a_first, preview_line(&messages));
        assert_ne!(a_first, b_line);
        assert!(a_first.starts_with("저장 id 미리보기: studio-theme-"));
    }

    #[test]
    fn theme_studio_prototype_named_save_ids_are_not_builtin() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("proto tree")
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn preview_line(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("저장 id 미리보기:"))
                .expect("save id preview")
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Constructor", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn proto worker");

        // A name that slugs to "constructor" is a normal id, not a built-in
        // theme: Object.prototype lookups used to see the inherited
        // constructor function and rewrite the slug to "constructor-custom".
        let messages = worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("proto init");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: constructor");
        assert_eq!(save_label(&messages), "테마 저장");
        assert!(
            !page_texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ ")),
            "{:?}",
            page_texts(&messages)
        );

        // A manual save id "constructor" passes validation (previously
        // rejected as a built-in id) and a mixed-case prototype-like id is
        // normalized to lowercase before lookup ("toString" -> "tostring",
        // which is not an Object.prototype member anyway).
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "Constructor"
            }))
            .expect("proto manual id");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: constructor");
        assert!(
            !page_texts(&messages)
                .iter()
                .any(|text| text.starts_with("⚠ ")),
            "{:?}",
            page_texts(&messages)
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("proto save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("constructor theme-save");
        assert_eq!(save["id"], "constructor");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: constructor (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");

        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "toString"
            }))
            .expect("toString manual id");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: tostring");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("tostring save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("tostring theme-save");
        assert_eq!(save["id"], "tostring");

        // Real built-in ids are still blocked for manual save ids and save.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "Midnight-Studio"
            }))
            .expect("builtin manual id");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: midnight-studio");
        assert!(
            page_texts(&messages)
                .iter()
                .any(|text| text == "⚠ 저장 id로 내장 테마 id를 사용할 수 없습니다"),
            "{:?}",
            page_texts(&messages)
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("builtin save blocked");
        assert!(
            messages
                .iter()
                .all(|message| message["type"] != "theme-save")
        );
        assert_eq!(
            notice_text(&messages),
            "저장 불가: 저장 id로 내장 테마 id를 사용할 수 없습니다"
        );
    }

    #[test]
    fn theme_studio_active_theme_id_restores_manual_save_id_across_reopen() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("active id tree")
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn input_value(messages: &[Value], id: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        ..
                    } if input_id == id => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn preview_line(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("저장 id 미리보기:"))
                .expect("save id preview")
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        fn storage_of(messages: &[Value]) -> Value {
            messages
                .iter()
                .rev()
                .find(|message| message["type"] == "storage-set")
                .expect("storage-set")
                .get("data")
                .cloned()
                .expect("storage data")
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Midnight Studio", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });

        // 1) Built-in active theme id: no manual id, the derived "<id>-custom"
        // slug stays in the preview and the state is clean.
        let mut first = PageWorker::spawn(source).expect("spawn first worker");
        let messages = first
            .request(&json!({
                "type": "init", "theme": theme, "themeId": "midnight-studio", "storage": {}
            }))
            .expect("builtin init");
        assert_eq!(input_value(&messages, "saveId"), "");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: midnight-studio-custom"
        );
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // Save under a manual id.
        let messages = first
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "my-theme"
            }))
            .expect("manual id");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = first
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("manual save");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("theme-save");
        assert_eq!(save["id"], "my-theme");
        let saved_theme = save["theme"].clone();
        let saved_storage = storage_of(&messages);
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // 2) Fresh worker = reopening Theme Studio on that saved theme (the
        // host now sends themeId = the active theme's id). The stored draft
        // equals the active theme, so the page opens clean with the manual id
        // still prefilled as the save target (no draft-restore preview, no
        // mistaken "unsaved changes"), and saving again overwrites the same id.
        let mut reopened = PageWorker::spawn(source).expect("spawn reopened worker");
        let messages = reopened
            .request(&json!({
                "type": "init", "theme": saved_theme, "themeId": "my-theme",
                "storage": saved_storage, "userThemes": ["my-theme"]
            }))
            .expect("reopen init");
        assert_eq!(input_value(&messages, "saveId"), "my-theme");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: my-theme (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        assert!(
            status(&messages).starts_with("변경 사항 없음"),
            "{}",
            status(&messages)
        );
        assert!(
            preview_of(&messages).is_none(),
            "clean reopen must not restore a draft preview"
        );
        let messages = reopened
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("resave");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("resave theme-save");
        assert_eq!(save["id"], "my-theme");

        // 3) Fresh init with empty storage: the active theme's manual id is
        // prefilled and comes back after editing + 현재 테마 불러오기.
        let mut fresh = PageWorker::spawn(source).expect("spawn fresh worker");
        let messages = fresh
            .request(&json!({
                "type": "init", "theme": theme, "themeId": "my-theme",
                "storage": {}, "userThemes": ["my-theme"]
            }))
            .expect("fresh init");
        assert_eq!(input_value(&messages, "saveId"), "my-theme");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: my-theme (기존 테마 덮어쓰기)"
        );
        assert!(status(&messages).starts_with("변경 사항 없음"));
        let messages = fresh
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Renamed"
            }))
            .expect("rename");
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = fresh
            .request(&json!({ "type": "event", "id": "reload", "action": "click" }))
            .expect("reload");
        assert_eq!(input_value(&messages, "saveId"), "my-theme");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // 4) A name-derived active theme id (slugFor(name)) keeps saveId
        // empty and clean.
        let mut derived = PageWorker::spawn(source).expect("spawn derived worker");
        let messages = derived
            .request(&json!({
                "type": "init", "theme": theme, "themeId": "midnight-studio-custom",
                "storage": {}
            }))
            .expect("derived init");
        assert_eq!(input_value(&messages, "saveId"), "");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: midnight-studio-custom"
        );
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // 5) Saved with manual "my-theme", then the saveId field cleared
        // without saving: the draft (saveId "") differs from the active
        // theme's manual id → dirty with a restored draft preview.
        let mut clear_storage = saved_storage.clone();
        clear_storage["draft"]["saveId"] = json!("");
        let mut cleared = PageWorker::spawn(source).expect("spawn cleared worker");
        let messages = cleared
            .request(&json!({
                "type": "init", "theme": saved_theme, "themeId": "my-theme",
                "storage": clear_storage
            }))
            .expect("cleared init");
        assert_eq!(input_value(&messages, "saveId"), "");
        assert!(
            status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"),
            "{}",
            status(&messages)
        );
        assert!(preview_of(&messages).is_some());

        // 6) Missing or invalid themeId keeps the legacy behavior: no manual
        // id is inferred and the state opens clean.
        for extra in [
            json!({}),
            json!({ "themeId": "Bad_ID" }),
            json!({ "themeId": 5 }),
        ] {
            let mut legacy = PageWorker::spawn(source).expect("spawn legacy worker");
            let mut init = json!({ "type": "init", "theme": theme, "storage": {} });
            if let Some(object) = init.as_object_mut() {
                if let Some(extra) = extra.as_object() {
                    for (key, value) in extra {
                        object.insert(key.clone(), value.clone());
                    }
                }
            }
            let messages = legacy.request(&init).expect("legacy init");
            assert_eq!(input_value(&messages, "saveId"), "", "{extra}");
            assert!(status(&messages).starts_with("변경 사항 없음"), "{extra}");
        }
    }

    #[test]
    fn theme_studio_existing_theme_ids_mark_overwrite() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("overwrite tree")
        }
        fn text_with_prefix(messages: &[Value], prefix: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Text { text, .. } if text.starts_with(prefix) => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing text {prefix}"))
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        fn preview_line(messages: &[Value]) -> String {
            text_with_prefix(messages, "저장 id 미리보기:")
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Overwrite Test", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });
        let mut worker = PageWorker::spawn(source).expect("spawn overwrite worker");
        // Invalid ids (uppercase, too short, non-string) are ignored.
        let messages = worker
            .request(&json!({
                "type": "init", "theme": theme, "storage": {},
                "userThemes": ["overwrite-test", "midnight-studio-custom", "Bad_ID", "x", 5, null]
            }))
            .expect("overwrite init");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: overwrite-test (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");

        // Renaming to a fresh id removes the warning and restores the plain
        // save label; renaming back brings both back.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Fresh Theme"
            }))
            .expect("fresh name");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: fresh-theme");
        assert_eq!(save_label(&messages), "테마 저장");
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Overwrite Test"
            }))
            .expect("overwrite name again");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: overwrite-test (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");

        // A built-in name still derives the `-custom` id; when that custom id
        // already exists the warning shows for it instead of the built-in.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Midnight Studio"
            }))
            .expect("builtin-like name");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: midnight-studio-custom (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");

        // Saving a brand-new id marks it as existing for the rest of the
        // session (label/preview switch to overwrite), and saving again still
        // sends theme-save for the same id.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "New Theme"
            }))
            .expect("new name");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: new-theme");
        assert_eq!(save_label(&messages), "테마 저장");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save new theme");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("new theme-save");
        assert_eq!(save["id"], "new-theme");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: new-theme (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save again");
        let save = messages
            .iter()
            .find(|message| message["type"] == "theme-save")
            .expect("second theme-save");
        assert_eq!(save["id"], "new-theme");

        // Without `userThemes` (older host / fresh disk) there is no warning.
        let mut plain_worker = PageWorker::spawn(source).expect("spawn plain worker");
        let messages = plain_worker
            .request(&json!({ "type": "init", "theme": theme, "storage": {} }))
            .expect("plain init");
        assert_eq!(preview_line(&messages), "저장 id 미리보기: overwrite-test");
        assert_eq!(save_label(&messages), "테마 저장");
    }

    #[test]
    fn theme_studio_bundle_folder_ids_cannot_be_save_targets() {
        fn ui_tree(messages: &[Value]) -> PageTree {
            let ui = messages
                .iter()
                .rev()
                .find(|message| message["type"] == "ui")
                .expect("ui message");
            parse_page_tree(&ui["tree"]).expect("bundle id tree")
        }
        fn page_texts(messages: &[Value]) -> Vec<String> {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .filter_map(|node| match node {
                    PageNode::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        }
        fn input_value(messages: &[Value], id: &str) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Input {
                        id: input_id,
                        value,
                        ..
                    } if input_id == id => Some(value.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing input {id}"))
        }
        fn preview_line(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("저장 id 미리보기:"))
                .expect("save id preview")
        }
        fn save_label(messages: &[Value]) -> String {
            let tree = ui_tree(messages);
            page_children(&tree.root)
                .into_iter()
                .find_map(|node| match node {
                    PageNode::Button { id, label, .. } if id == "save" => Some(label.clone()),
                    _ => None,
                })
                .expect("save button")
        }
        fn error_banner(messages: &[Value]) -> Option<String> {
            page_texts(messages)
                .into_iter()
                .find(|text| text.starts_with("⚠ "))
        }
        fn status(messages: &[Value]) -> String {
            page_texts(messages)
                .into_iter()
                .find(|text| text.contains("저장되지 않은") || text.contains("변경 사항 없음"))
                .expect("dirty status")
        }
        fn notice_text(messages: &[Value]) -> String {
            messages
                .iter()
                .find(|message| message["type"] == "notice")
                .and_then(|message| message["text"].as_str())
                .unwrap_or_default()
                .to_string()
        }
        fn preview_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-preview")
                .map(|message| message["theme"].clone())
        }
        fn theme_save_of(messages: &[Value]) -> Option<Value> {
            messages
                .iter()
                .find(|message| message["type"] == "theme-save")
                .cloned()
        }
        let source = include_str!("../../../plugins/theme-studio/main.js");
        let theme = json!({
            "momsory": "theme", "version": 1, "name": "Hand Bundle", "author": "momsory", "mode": "dark",
            "colors": { "bg": "#101820", "panel": "#16222e", "text": "#eef4fa", "accent": "#ffaa44" }
        });

        // 1) The name slug "hand-bundle" hits a bundle folder id: the preview
        // line explains the conflict (not the overwrite marker), no inline
        // error is raised (so live previews keep working) and save is blocked
        // without posting theme-save or recording lastSavedId.
        let mut worker = PageWorker::spawn(source).expect("spawn bundle-id worker");
        let messages = worker
            .request(&json!({
                "type": "init", "theme": theme, "storage": {},
                "userThemes": ["hand-bundle", "other-theme"],
                "bundleThemes": ["hand-bundle", "Bad_ID", 5, ""]
            }))
            .expect("bundle-id init");
        assert_eq!(input_value(&messages, "saveId"), "");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: hand-bundle (번들 테마 폴더 id — 저장 불가)"
        );
        assert_eq!(save_label(&messages), "테마 저장");
        assert_eq!(error_banner(&messages), None);
        assert!(status(&messages).starts_with("변경 사항 없음"));
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-accent", "action": "change", "value": "#1188ff"
            }))
            .expect("bundle-id color");
        assert_eq!(
            preview_of(&messages).expect("preview still works")["colors"]["accent"],
            "#1188ff"
        );
        assert!(status(&messages).starts_with("● 저장되지 않은 변경 사항 있음"));
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("bundle-id save");
        assert!(theme_save_of(&messages).is_none());
        assert_eq!(
            notice_text(&messages),
            "저장 불가: 번들 테마 폴더 id에는 저장할 수 없습니다: hand-bundle (다른 이름을 사용하세요)"
        );
        // The rejected save must not be recorded as the last saved id.
        assert!(
            !page_texts(&messages)
                .iter()
                .any(|text| text.contains("마지막 저장 id")),
            "{:?}",
            page_texts(&messages)
        );

        // 2) A manual saveId naming a bundle folder shows the inline error
        // (built-in style), blocks previews and blocks save.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "hand-bundle"
            }))
            .expect("manual bundle id");
        assert_eq!(input_value(&messages, "saveId"), "hand-bundle");
        assert_eq!(
            error_banner(&messages).as_deref(),
            Some("⚠ 저장 id로 번들 테마 폴더 id를 사용할 수 없습니다")
        );
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: hand-bundle (번들 테마 폴더 id — 저장 불가)"
        );
        let messages = worker
            .request(&json!({
                "type": "event", "id": "color-accent", "action": "change", "value": "#22aa88"
            }))
            .expect("preview with manual bundle id");
        // A saveId-only error no longer blocks previews: the color edit still
        // previews (Try on uses the fixed preview id), while the banner keeps
        // flagging the bundle id and saving stays blocked.
        assert_eq!(
            preview_of(&messages).expect("preview still works")["colors"]["accent"],
            "#22aa88"
        );
        assert_eq!(
            error_banner(&messages).as_deref(),
            Some("⚠ 저장 id로 번들 테마 폴더 id를 사용할 수 없습니다")
        );
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("manual bundle save");
        assert!(theme_save_of(&messages).is_none());
        assert_eq!(
            notice_text(&messages),
            "저장 불가: 저장 id로 번들 테마 폴더 id를 사용할 수 없습니다"
        );

        // 3) Another manual id clears the error and saves normally.
        let messages = worker
            .request(&json!({
                "type": "event", "id": "saveId", "action": "change", "value": "my-theme"
            }))
            .expect("free manual id");
        assert_eq!(error_banner(&messages), None);
        assert_eq!(preview_line(&messages), "저장 id 미리보기: my-theme");
        assert_eq!(save_label(&messages), "테마 저장");
        let messages = worker
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("free manual save");
        let save = theme_save_of(&messages).expect("theme-save");
        assert_eq!(save["id"], "my-theme");
        assert_eq!(save["theme"]["colors"]["accent"], "#22aa88");
        assert!(status(&messages).starts_with("변경 사항 없음"));

        // 4) Active theme is the bundle folder theme itself (themeId =
        // bundle id): the saveId field stays empty (not inferred as a manual
        // id), the conflict hint shows, and saving is blocked until the theme
        // is renamed to a free id.
        let mut active_bundle = PageWorker::spawn(source).expect("spawn active bundle worker");
        let messages = active_bundle
            .request(&json!({
                "type": "init", "theme": theme, "themeId": "hand-bundle", "storage": {},
                "userThemes": ["hand-bundle"], "bundleThemes": ["hand-bundle"]
            }))
            .expect("active bundle init");
        assert_eq!(input_value(&messages, "saveId"), "");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: hand-bundle (번들 테마 폴더 id — 저장 불가)"
        );
        assert_eq!(error_banner(&messages), None);
        assert!(status(&messages).starts_with("변경 사항 없음"));
        let messages = active_bundle
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("active bundle save");
        assert!(theme_save_of(&messages).is_none());
        assert_eq!(
            notice_text(&messages),
            "저장 불가: 번들 테마 폴더 id에는 저장할 수 없습니다: hand-bundle (다른 이름을 사용하세요)"
        );
        let messages = active_bundle
            .request(&json!({
                "type": "event", "id": "name", "action": "change", "value": "Hand Bundle Copy"
            }))
            .expect("rename copy");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: hand-bundle-copy"
        );
        let messages = active_bundle
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("save copy");
        let save = theme_save_of(&messages).expect("copy theme-save");
        assert_eq!(save["id"], "hand-bundle-copy");

        // 5) Without `bundleThemes` (older host) the bundle id behaves like
        // any existing user theme: overwrite preview/label, save allowed (the
        // host still has the final say).
        let mut legacy = PageWorker::spawn(source).expect("spawn legacy worker");
        let messages = legacy
            .request(&json!({
                "type": "init", "theme": theme, "storage": {},
                "userThemes": ["hand-bundle"]
            }))
            .expect("legacy init");
        assert_eq!(
            preview_line(&messages),
            "저장 id 미리보기: hand-bundle (기존 테마 덮어쓰기)"
        );
        assert_eq!(save_label(&messages), "덮어쓰기 저장");
        let messages = legacy
            .request(&json!({ "type": "event", "id": "save", "action": "click" }))
            .expect("legacy save");
        assert_eq!(
            theme_save_of(&messages).expect("legacy save")["id"],
            "hand-bundle"
        );
    }

    #[test]
    fn tick_interval_validation_accepts_zero_and_bounded_integers() {
        assert_eq!(
            parse_tick_interval(&json!({ "type": "tick", "intervalMs": 0 })),
            Ok(None)
        );
        assert_eq!(
            parse_tick_interval(&json!({ "type": "tick", "intervalMs": PAGE_TICK_MIN_MS })),
            Ok(Some(PAGE_TICK_MIN_MS))
        );
        assert_eq!(
            parse_tick_interval(&json!({ "type": "tick", "intervalMs": PAGE_TICK_MAX_MS })),
            Ok(Some(PAGE_TICK_MAX_MS))
        );
        for bad in [
            json!({ "type": "tick" }),
            json!({ "type": "tick", "intervalMs": null }),
            json!({ "type": "tick", "intervalMs": 99 }),
            json!({ "type": "tick", "intervalMs": 5001 }),
            json!({ "type": "tick", "intervalMs": -100 }),
            json!({ "type": "tick", "intervalMs": 250.5 }),
            json!({ "type": "tick", "intervalMs": "500" }),
        ] {
            assert!(parse_tick_interval(&bad).is_err(), "{bad}");
        }
        assert!(is_tick_message(&json!({ "type": "tick" })));
        assert!(!is_tick_message(&json!({ "type": "event" })));
        assert!(!is_tick_message(&json!({ "type": "notice" })));
    }

    #[test]
    fn page_worker_opts_into_ticks_and_answers_tick_messages() {
        let source = r#"
onmessage = function (event) {
  var msg = event.data;
  if (msg.type === "init") {
    postMessage({ type: "tick", intervalMs: 200 });
    postMessage({
      type: "ui",
      tree: { type: "page", children: [{ type: "heading", text: "ticks" }] }
    });
  } else if (msg.type === "tick") {
    postMessage({
      type: "ui",
      tree: {
        type: "page",
        children: [{
          type: "text",
          text: "e:" + msg.elapsedMs + " d:" + msg.deltaMs + " n:" + (typeof msg.now)
        }]
      }
    });
  }
};
"#;
        let mut worker = PageWorker::spawn(source).expect("spawn tick worker");
        let init = worker
            .request(&json!({ "type": "init" }))
            .expect("init messages");
        assert!(
            init.iter()
                .any(|message| { message["type"] == "tick" && message["intervalMs"] == 200 })
        );
        assert!(init.iter().any(|message| message["type"] == "ui"));
        let messages = worker
            .request(&json!({
                "type": "tick", "now": 1_800_000_000_000u64, "elapsedMs": 200, "deltaMs": 200
            }))
            .expect("tick messages");
        let ui = messages
            .iter()
            .find(|message| message["type"] == "ui")
            .expect("tick ui");
        let text = ui["tree"]["children"][0]["text"]
            .as_str()
            .expect("tick text");
        assert!(text.contains("e:200 d:200 n:number"), "{text}");
        // Event replies after opting in still come back normally.
        let messages = worker
            .request(&json!({ "type": "event", "id": "off", "action": "click" }))
            .expect("event reply");
        assert!(messages.is_empty());
    }
}
