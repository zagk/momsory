//! Folder watcher (GPUI port of `src-tauri/src/watcher.rs`).
//!
//! Watches the configured library sources (recursively for folders, the parent
//! folder for single-file sources) on a dedicated `momsory-watch` thread and
//! reports filesystem changes as debounced [`WatchUpdate`] batches:
//!
//! * regular events are forwarded as paths; the UI tick calls
//!   `AppCore::apply_fs_changes(&paths)` (incremental scan of only the affected
//!   files/folders);
//! * when watching is (re)configured, or the backend flags an overflow
//!   (`need_rescan`), a full update (`full = true`) is sent instead so the tick
//!   runs `AppCore::rescan_sources` (nothing missed while unwatched lingers).
//!
//! Unlike the Tauri version the watcher thread never touches `AppCore` (the
//! GPUI app owns the core on the UI thread); it only sends batches over a
//! channel which the tick drains non-blockingly (`drain_updates`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Quiet period after the last filesystem event before flushing the batch.
pub const DEBOUNCE: Duration = Duration::from_millis(900);
/// How often the watcher thread wakes up to check the debounce deadline.
pub const POLL: Duration = Duration::from_millis(200);

/// One debounced batch of filesystem changes for the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchUpdate {
    /// True when the core should run a full `rescan_sources` instead of an
    /// incremental `apply_fs_changes(&paths)` (watching was reconfigured,
    /// notify overflowed, or no individual paths were collected).
    pub full: bool,
    pub paths: Vec<PathBuf>,
}

enum Message {
    /// Replace the watched source list (empty = watch nothing). `rescan`
    /// schedules a full library rescan shortly after watching starts (needed
    /// when watching is reconfigured, not for the initial scan).
    Sync { sources: Vec<String>, rescan: bool },
    /// Raw backend event forwarded from a `notify` watcher.
    Fs(notify::Result<Event>),
}

/// Handle used by the GPUI tick to tell the watcher which sources to watch and
/// to drain debounced batches.
pub struct FolderWatcher {
    tx: Sender<Message>,
    updates: Receiver<WatchUpdate>,
}

impl FolderWatcher {
    /// Starts the `momsory-watch` thread with an idle watcher (no sources).
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let (update_tx, updates) = mpsc::channel::<WatchUpdate>();
        let event_tx = tx.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("momsory-watch".into())
            .spawn(move || run(rx, event_tx, update_tx))
        {
            eprintln!("[watch] 감시 스레드 시작 실패: {error}");
        }
        Self { tx, updates }
    }

    /// Replaces the watched source list (empty = watch nothing) and schedules a
    /// full rescan after the debounce (catches changes made while unwatched).
    pub fn sync(&self, sources: Vec<String>) {
        let _ = self.tx.send(Message::Sync {
            sources,
            rescan: true,
        });
    }

    /// Starts watching without scheduling a full rescan: used at startup right
    /// after the initial scan so nothing is scanned twice while events that
    /// arrive during the scan are still queued and flushed.
    pub fn watch_initial(&self, sources: Vec<String>) {
        let _ = self.tx.send(Message::Sync {
            sources,
            rescan: false,
        });
    }

    /// Non-blocking drain of debounced batches produced since the last call.
    pub fn drain_updates(&self) -> Vec<WatchUpdate> {
        let mut updates = Vec::new();
        while let Ok(update) = self.updates.try_recv() {
            updates.push(update);
        }
        updates
    }
}

fn run(rx: Receiver<Message>, event_tx: Sender<Message>, update_tx: Sender<WatchUpdate>) {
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
                        eprintln!("[watch] 감시 생성 실패: {error}");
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
                    // watch skips it: the initial scan already covers it.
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
            let mut paths: Vec<PathBuf> = pending_paths.drain().collect();
            paths.sort();
            let update = WatchUpdate {
                full: full || paths.is_empty(),
                paths: if full { Vec::new() } else { paths },
            };
            if update_tx.send(update).is_err() {
                break;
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

#[cfg(test)]
mod tests {
    use super::{DEBOUNCE, FolderWatcher, WatchUpdate};
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn wait_update(
        watcher: &FolderWatcher,
        timeout: Duration,
        mut predicate: impl FnMut(&WatchUpdate) -> bool,
    ) -> Option<WatchUpdate> {
        let deadline = Instant::now() + timeout;
        let mut seen = Vec::new();
        loop {
            for update in watcher.drain_updates() {
                if predicate(&update) {
                    return Some(update);
                }
                seen.push(update);
            }
            if Instant::now() >= deadline {
                eprintln!("updates seen while waiting: {seen:?}");
                return None;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn watcher_reports_file_changes_and_full_rescan_on_reconfigure() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "momsory-watcher-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create watcher fixture");
        let source = root.to_string_lossy().to_string();
        let watcher = FolderWatcher::spawn();
        // Initial watch does not schedule a full rescan (the startup scan covers it).
        watcher.watch_initial(vec![source.clone()]);
        std::thread::sleep(Duration::from_millis(700));
        assert!(watcher.drain_updates().is_empty());

        // Creating a file produces an incremental batch (after the debounce).
        let created = root.join("new-song.wav");
        std::fs::write(&created, b"not really audio").expect("create file");
        let update = wait_update(&watcher, Duration::from_secs(5), |update| {
            !update.full && !update.paths.is_empty()
        })
        .expect("create batch");
        assert!(!update.full);
        assert!(
            update
                .paths
                .iter()
                .any(|path| path.ends_with("new-song.wav") || path == &root),
            "unexpected paths: {:?}",
            update.paths
        );

        // Removing it produces another incremental batch.
        std::fs::remove_file(&created).expect("remove file");
        let removed = wait_update(&watcher, Duration::from_secs(5), |update| {
            !update.full && !update.paths.is_empty()
        })
        .expect("remove batch");
        assert!(
            removed
                .paths
                .iter()
                .any(|path| path.ends_with("new-song.wav") || path == &root)
        );

        // Reconfiguring (re-enabling / changing sources) schedules a full rescan
        // after the same debounce instead of an incremental batch.
        let started = Instant::now();
        watcher.sync(vec![source.clone()]);
        let full = wait_update(&watcher, Duration::from_secs(5), |update| update.full)
            .expect("full rescan batch");
        assert!(full.full);
        assert!(full.paths.is_empty());
        assert!(
            started.elapsed() >= DEBOUNCE - Duration::from_millis(50),
            "full rescan fired before the debounce: {:?}",
            started.elapsed()
        );

        // Watching no sources stops the watcher: file changes are ignored.
        watcher.sync(Vec::new());
        std::thread::sleep(Duration::from_millis(500));
        let ignored = root.join("ignored.wav");
        std::fs::write(&ignored, b"x").expect("create ignored file");
        assert!(
            wait_update(&watcher, Duration::from_millis(1400), |_| true).is_none(),
            "disabled watcher must not report changes"
        );

        drop(watcher);
        let _ = std::fs::remove_dir_all(PathBuf::from(&root));
    }
}
