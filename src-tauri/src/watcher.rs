//! Folder watcher.
//!
//! Watches the configured library sources (recursively for folders, the parent
//! folder for single-file sources) and reports filesystem changes to the core
//! in batches. A short debounce coalesces bursts of events (copying an album,
//! unzipping, cover art sidecars) into one batch:
//!
//! - regular events are forwarded as paths to `AppCore::apply_fs_changes`,
//!   which only re-scans the affected files/folders (incremental scan);
//! - when watching is (re)configured, or the backend flags an overflow
//!   (`need_rescan`), a full `AppCore::rescan_sources` runs instead so nothing
//!   missed while unwatched/overflowed lingers.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::AppHandle;

use crate::with_core;

/// Quiet period after the last filesystem event before flushing the batch.
const DEBOUNCE: Duration = Duration::from_millis(900);
/// How often the watcher thread wakes up to check the debounce deadline.
const POLL: Duration = Duration::from_millis(200);

enum Message {
    /// Replace the watched source list (empty = watch nothing). `rescan`
    /// schedules a full library rescan shortly after watching starts (needed
    /// when watching is reconfigured, not for the initial scan).
    Sync { sources: Vec<String>, rescan: bool },
    /// Raw backend event forwarded from a `notify` watcher.
    Fs(notify::Result<Event>),
}

/// Handle used by the host loop to tell the watcher which sources to watch.
#[derive(Clone)]
pub struct FolderWatcher {
    tx: Sender<Message>,
}

impl FolderWatcher {
    /// Starts the watcher thread. It lives until the app exits (or until the
    /// host loop drops the last handle, which disconnects the channel).
    pub fn spawn(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let event_tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("momsory-watch".into())
            .spawn(move || run(app, rx, event_tx));
        if let Err(error) = spawned {
            eprintln!("[watch] 감시 스레드 시작 실패: {error}");
        }
        Self { tx }
    }

    /// Replaces the watched source list (empty = watch nothing) and schedules a
    /// full rescan after the debounce (catches changes made while unwatched).
    pub fn sync(&self, sources: Vec<String>) {
        let _ = self.tx.send(Message::Sync { sources, rescan: true });
    }

    /// Starts watching without scheduling a full rescan: used at startup right
    /// after the background initial scan, so nothing is scanned twice while
    /// events that arrive during the scan are still queued and flushed.
    pub fn watch_initial(&self, sources: Vec<String>) {
        let _ = self.tx.send(Message::Sync { sources, rescan: false });
    }
}

fn run(app: AppHandle, rx: mpsc::Receiver<Message>, event_tx: Sender<Message>) {
    let mut watcher: Option<RecommendedWatcher> = None;
    let mut pending_since: Option<Instant> = None;
    let mut pending_paths: HashSet<PathBuf> = HashSet::new();
    let mut pending_full = false;

    loop {
        match rx.recv_timeout(POLL) {
            Ok(Message::Sync { sources, rescan }) => {
                pending_since = None;
                pending_paths.clear();
                pending_full = false;
                // Dropping the old watcher releases its OS handles.
                watcher = None;
                if sources.is_empty() {
                    continue;
                }
                let tx = event_tx.clone();
                let mut next = match notify::recommended_watcher(move |event| {
                    let _ = tx.send(Message::Fs(event));
                }) {
                    Ok(watcher) => watcher,
                    Err(error) => {
                        eprintln!("[watch] 감시자 생성 실패: {error}");
                        continue;
                    }
                };
                let mut watched_any = false;
                for source in &sources {
                    let Ok(canonical) = std::fs::canonicalize(source) else {
                        continue;
                    };
                    let (path, mode) = if canonical.is_dir() {
                        (canonical, RecursiveMode::Recursive)
                    } else {
                        match canonical.parent() {
                            Some(parent) => (parent.to_path_buf(), RecursiveMode::NonRecursive),
                            None => continue,
                        }
                    };
                    match next.watch(&path, mode) {
                        Ok(()) => watched_any = true,
                        Err(error) => eprintln!("[watch] 감시 실패 {}: {error}", path.display()),
                    }
                }
                if watched_any {
                    watcher = Some(next);
                    // A reconfigured watcher schedules a full rescan to catch
                    // changes made while watching was off. The initial startup
                    // watch skips it: the background scan already covers it.
                    if rescan {
                        pending_full = true;
                        pending_since = Some(Instant::now());
                    }
                }
            }
            Ok(Message::Fs(Ok(event))) => {
                if !is_relevant(&event) {
                    continue;
                }
                if event.need_rescan() {
                    // The backend dropped events (queue overflow): fall back to a full scan.
                    pending_full = true;
                    pending_paths.clear();
                } else if !pending_full {
                    pending_paths.extend(event.paths.iter().cloned());
                }
                pending_since = Some(Instant::now());
            }
            Ok(Message::Fs(Err(error))) => {
                eprintln!("[watch] 이벤트 오류: {error}");
                // Errors can hide changes; make the next flush a full rescan.
                pending_full = true;
                pending_since = Some(Instant::now());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if pending_since.is_some_and(|since| since.elapsed() >= DEBOUNCE) {
            pending_since = None;
            let full = pending_full;
            pending_full = false;
            let paths: Vec<PathBuf> = pending_paths.drain().collect();
            let mut outcome = None;
            with_core(&app, |core| {
                outcome = Some(if full || paths.is_empty() {
                    core.rescan_sources()
                } else {
                    core.apply_fs_changes(&paths)
                });
            });
            if let Some(summary) = outcome {
                if summary.changed {
                    eprintln!(
                        "[watch] 재생목록 갱신: +{} -{} ~{}",
                        summary.added, summary.removed, summary.updated
                    );
                }
            }
        }
    }

    // Keep the watcher alive for the whole loop above; dropping here is explicit.
    drop(watcher);
}

/// Access events (opens/reads/closes) are caused by our own scans and players;
/// only creations, modifications, removals and renames indicate library changes.
fn is_relevant(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
}
