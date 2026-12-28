//! Background library scans for the GPUI host (port of the Tauri host's
//! `momsory-scan` / `momsory-add-scan` threads).
//!
//! GPUI owns `AppCore` on the UI thread, so the scan threads never touch the
//! core: they open their own SQLite index connection through
//! `app_core::run_background_scan` / `app_core::run_add_paths_scan`, stream
//! throttled progress plus one final outcome through a channel, and the UI
//! tick applies them with `AppCore::finish_background_scan` /
//! `AppCore::finish_add_paths_scan`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use app_core::{
    AddScanOutcome, AddScanRequest, BackgroundScan, ScanRequest, run_add_paths_scan,
    run_background_scan,
};

/// Progress reports are coalesced to ~10 Hz except for the first and last tick.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(90);

/// Message sent from a scan thread to the UI tick.
pub enum ScanEvent {
    Progress {
        scanned: usize,
        total: usize,
    },
    Initial {
        request: ScanRequest,
        outcome: BackgroundScan,
    },
    Add {
        request: AddScanRequest,
        outcome: AddScanOutcome,
    },
}

/// UI-side handle of a running scan: cooperative cancel flag + event channel.
pub struct ScanHandle {
    pub cancel: Arc<AtomicBool>,
    pub events: Receiver<ScanEvent>,
}

/// Progress callback shared by both scan kinds: always reports the `0/total`
/// edge and the final `scanned >= total` edge, otherwise at most every
/// [`PROGRESS_INTERVAL`].
fn throttled_reporter(tx: Sender<ScanEvent>) -> impl FnMut(usize, usize) {
    let mut last_report: Option<Instant> = None;
    move |scanned: usize, total: usize| {
        let edge = scanned == 0 || scanned >= total;
        if !edge && last_report.is_some_and(|at| at.elapsed() < PROGRESS_INTERVAL) {
            return;
        }
        last_report = Some(Instant::now());
        let _ = tx.send(ScanEvent::Progress { scanned, total });
    }
}

/// Runs the initial full scan on a `momsory-scan` thread. If the thread cannot
/// be spawned, the scan runs synchronously on the calling thread as a fallback
/// and the finished outcome is still delivered through the event channel.
pub fn spawn_initial(request: ScanRequest) -> ScanHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, events) = mpsc::channel();
    let worker_request = request.clone();
    let worker_cancel = cancel.clone();
    let worker_tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("momsory-scan".into())
        .spawn(move || {
            worker_cancel.store(false, Ordering::SeqCst);
            let mut report = throttled_reporter(worker_tx.clone());
            let outcome = run_background_scan(worker_request.clone(), &worker_cancel, &mut report);
            drop(report);
            let _ = worker_tx.send(ScanEvent::Initial {
                request: worker_request,
                outcome,
            });
        });
    if let Err(error) = spawned {
        eprintln!("[scan] 백그라운드 스캔 스레드 시작 실패, 동기 스캔으로 전환: {error}");
        cancel.store(false, Ordering::SeqCst);
        let mut report = throttled_reporter(tx.clone());
        let outcome = run_background_scan(request.clone(), &cancel, &mut report);
        drop(report);
        let _ = tx.send(ScanEvent::Initial { request, outcome });
    }
    ScanHandle { cancel, events }
}

/// Runs an incremental add-paths scan on a `momsory-add-scan` thread (same
/// synchronous fallback on spawn failure as [`spawn_initial`]).
pub fn spawn_add(request: AddScanRequest) -> ScanHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, events) = mpsc::channel();
    let worker_request = request.clone();
    let worker_cancel = cancel.clone();
    let worker_tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("momsory-add-scan".into())
        .spawn(move || {
            worker_cancel.store(false, Ordering::SeqCst);
            let mut report = throttled_reporter(worker_tx.clone());
            let outcome = run_add_paths_scan(worker_request.clone(), &worker_cancel, &mut report);
            drop(report);
            let _ = worker_tx.send(ScanEvent::Add {
                request: worker_request,
                outcome,
            });
        });
    if let Err(error) = spawned {
        eprintln!("[scan] 추가 스캔 스레드 시작 실패, 동기 스캔으로 전환: {error}");
        cancel.store(false, Ordering::SeqCst);
        let mut report = throttled_reporter(tx.clone());
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut report);
        drop(report);
        let _ = tx.send(ScanEvent::Add { request, outcome });
    }
    ScanHandle { cancel, events }
}

#[cfg(test)]
mod tests {
    use super::{ScanEvent, spawn_add, spawn_initial};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn write_wav(path: &Path) {
        let sample_rate: u32 = 8000;
        let samples: u32 = 400;
        let data_len = samples * 2;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(44 + data_len as usize, 0);
        fs::write(path, bytes).expect("write wav");
    }

    fn wait_event(handle: &super::ScanHandle, timeout: Duration) -> Option<ScanEvent> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            if let Ok(event) = handle.events.recv_timeout(remaining) {
                return Some(event);
            }
        }
    }

    #[test]
    fn scan_workers_run_initial_and_add_scans_and_stream_progress() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("momsory-scan-test-{}-{nanos}", std::process::id()));
        let config = root.join("config");
        let data = config.join("data");
        let library = root.join("library");
        let extra = root.join("extra");
        let playlist = root.join("playlist");
        fs::create_dir_all(&config).expect("config dir");
        fs::create_dir_all(&library).expect("library dir");
        fs::create_dir_all(&extra).expect("extra dir");
        fs::create_dir_all(&playlist).expect("playlist dir");
        write_wav(&library.join("one.wav"));
        write_wav(&extra.join("two.wav"));
        write_wav(&playlist.join("three.wav"));
        fs::write(
            config.join("settings.json"),
            serde_json::json!({ "sources": [library.to_string_lossy()] }).to_string(),
        )
        .expect("settings");

        let mut core = app_core::AppCore::new_deferred_with_storage(
            Some(config.join("settings.json")),
            Some(data),
            false,
        )
        .expect("deferred core");
        assert!(
            core.state().scanning,
            "deferred core starts in scanning state"
        );

        // Initial scan: progress edges + finished outcome.
        let request = core.begin_scan();
        let handle = spawn_initial(request);
        let mut progress = Vec::new();
        let mut finished = None;
        for _ in 0..20 {
            match wait_event(&handle, Duration::from_secs(5)).expect("initial scan event") {
                ScanEvent::Progress { scanned, total } => progress.push((scanned, total)),
                ScanEvent::Initial { request, outcome } => {
                    finished = Some((request, outcome));
                    break;
                }
                ScanEvent::Add { .. } => panic!("unexpected add event"),
            }
        }
        let (request, outcome) = finished.expect("initial scan finished");
        assert_eq!(outcome.scanned, 1);
        assert_eq!(outcome.total, 1);
        assert!(!outcome.cancelled);
        assert_eq!(progress.first(), Some(&(0, 1)));
        assert_eq!(progress.last(), Some(&(1, 1)));
        let summary = core.finish_background_scan(&request, outcome);
        assert_eq!(summary.added, 1);
        assert!(!core.state().scanning);
        assert_eq!(core.state().library_tracks.len(), 1);

        // Library-only add scan (Options / sidebar drop): scan a second folder
        // off-thread; registers the source + library track, never the playlist.
        let request = core
            .begin_library_scan(&[extra.to_string_lossy().to_string()])
            .expect("begin library scan");
        let handle = spawn_add(request);
        let mut finished = None;
        for _ in 0..20 {
            match wait_event(&handle, Duration::from_secs(5)).expect("add scan event") {
                ScanEvent::Progress { .. } => {}
                ScanEvent::Add { request, outcome } => {
                    finished = Some((request, outcome));
                    break;
                }
                ScanEvent::Initial { .. } => panic!("unexpected initial event"),
            }
        }
        let (request, outcome) = finished.expect("library scan finished");
        assert!(!outcome.cancelled);
        let added = core.finish_add_paths_scan(&request, outcome);
        assert_eq!(added, 1);
        assert!(!core.state().scanning);
        assert_eq!(core.state().library_tracks.len(), 2);
        assert_eq!(
            core.state().queue.len(),
            1,
            "library scan must not touch the queue"
        );
        assert!(
            core.state()
                .sources
                .iter()
                .any(|source| source.ends_with("extra"))
        );

        // Playlist-only add scan (queue drop): adds to the queue only, never
        // registers the folder as a library source or adds library tracks.
        let request = core
            .begin_playlist_scan(&[playlist.to_string_lossy().to_string()])
            .expect("begin playlist scan");
        let handle = spawn_add(request);
        let mut finished = None;
        for _ in 0..20 {
            match wait_event(&handle, Duration::from_secs(5)).expect("playlist scan event") {
                ScanEvent::Progress { .. } => {}
                ScanEvent::Add { request, outcome } => {
                    finished = Some((request, outcome));
                    break;
                }
                ScanEvent::Initial { .. } => panic!("unexpected initial event"),
            }
        }
        let (request, outcome) = finished.expect("playlist scan finished");
        assert!(!outcome.cancelled);
        let added = core.finish_add_paths_scan(&request, outcome);
        assert_eq!(added, 1);
        assert!(!core.state().scanning);
        assert_eq!(core.state().library_tracks.len(), 2);
        assert_eq!(core.state().queue.len(), 2);
        assert!(
            !core
                .state()
                .sources
                .iter()
                .any(|source| source.ends_with("playlist")),
            "playlist scan must not register a library source"
        );

        drop(core);
        let _ = fs::remove_dir_all(PathBuf::from(root));
    }
}
