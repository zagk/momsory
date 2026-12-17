//! OS media controls bridge (Windows SMTC).
//!
//! Registers a System Media Transport Controls session for the main window
//! through WinRT: the OS media overlay (Win+G, volume/lock screen, quick
//! settings) shows track metadata, artwork and progress, and hardware media
//! keys are routed to the player.
//!
//! Compared to a minimal SMTC wrapper this bridge:
//! - enables/disables the transport buttons from player state (play/pause/
//!   stop/next/previous/fast-forward/rewind are only active when they can do
//!   something, e.g. no next/previous for a single-track queue);
//! - caches the artwork: the cover file is loaded only when the cover identity
//!   (path + mtime + size) changes and the stream reference is reused for
//!   every subsequent track sharing the same folder cover;
//! - clears the OS metadata once playback has no current track.
//!
//! WinRT calls run on the main thread (where the session is created); the
//! host loop only hands compact [`SmtcUpdate`] payloads over via
//! `AppHandle::run_on_main_thread`.

#[cfg(target_os = "windows")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    use app_core::{PlaybackStatus, PlayerState, RepeatMode};
    use tauri::{AppHandle, Manager};
    use windows::core::{factory, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsDisplayUpdater, SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

    use crate::with_core;

    /// Artwork shown by the OS when the current track has no folder cover.
    const FALLBACK_COVER: &[u8] = include_bytes!("../icons/128x128.png");
    const FALLBACK_COVER_FILE: &str = "smtc-cover.png";
    /// Step used by the overlay's plain seek/fast-forward buttons.
    const SEEK_STEP_MS: i64 = 10_000;

    fn toggle_if_playing(app: &AppHandle) {
        with_core(app, |core| {
            if core.playback_status() == PlaybackStatus::Playing {
                let _ = core.toggle_pause();
            }
        });
    }

    fn toggle_if_not_playing(app: &AppHandle) {
        with_core(app, |core| {
            if core.playback_status() != PlaybackStatus::Playing {
                let _ = core.toggle_pause();
            }
        });
    }

    fn nudge(app: &AppHandle, forward: bool) {
        with_core(app, |core| {
            let Some(position) = core.current_position_ms() else {
                return;
            };
            let delta = if forward { SEEK_STEP_MS } else { -SEEK_STEP_MS };
            let target = (position as i64).saturating_add(delta).max(0) as u64;
            let _ = core.seek(target);
        });
    }

    /// Copies the bundled app icon into the cache dir so SMTC can load it as a
    /// local file thumbnail for tracks without artwork.
    pub fn prepare_fallback_cover(app: &tauri::App) -> Option<PathBuf> {
        let dir = app.path().app_cache_dir().ok()?;
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(FALLBACK_COVER_FILE);
        if std::fs::read(&path).ok().as_deref() != Some(FALLBACK_COVER) {
            std::fs::write(&path, FALLBACK_COVER).ok()?;
        }
        Some(path)
    }

    /// Creates and attaches the SMTC session. Must be called on the main thread
    /// during setup (needs the window's HWND).
    pub fn create(app: &tauri::App, fallback_cover: Option<PathBuf>) -> Option<SmtcBridge> {
        let window = app.get_webview_window("main")?;
        let hwnd = match window.hwnd() {
            Ok(handle) => handle.0 as *mut std::ffi::c_void,
            Err(error) => {
                eprintln!("[smtc] HWND 조회 실패: {error}");
                return None;
            }
        };
        let controls = match create_controls(hwnd) {
            Ok(controls) => controls,
            Err(error) => {
                eprintln!("[smtc] 초기화 실패: {error}");
                return None;
            }
        };
        let display_updater = match controls.DisplayUpdater() {
            Ok(updater) => updater,
            Err(error) => {
                eprintln!("[smtc] DisplayUpdater 초기화 실패: {error}");
                return None;
            }
        };
        if let Err(error) = display_updater.SetType(MediaPlaybackType::Music) {
            eprintln!("[smtc] DisplayUpdater 타입 설정 실패: {error}");
        }
        let timeline = match SystemMediaTransportControlsTimelineProperties::new() {
            Ok(timeline) => timeline,
            Err(error) => {
                eprintln!("[smtc] 타임라인 초기화 실패: {error}");
                return None;
            }
        };

        let mut bridge = SmtcBridge {
            controls,
            display_updater,
            timeline,
            fallback_cover,
            text_key: None,
            thumbnail_key: None,
            cached_thumb: None,
            buttons: None,
            status: None,
            last_error: None,
        };
        if let Err(error) = bridge.attach_events(app.handle().clone()) {
            eprintln!("[smtc] 이벤트 연결 실패: {error}");
            return None;
        }
        Some(bridge)
    }

    fn create_controls(hwnd: *mut std::ffi::c_void) -> windows::core::Result<SystemMediaTransportControls> {
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(HWND(hwnd)) }?;
        controls.SetIsEnabled(true)?;
        Ok(controls)
    }

    /// Track fields needed by the OS overlay (no queue clone).
    #[derive(Clone)]
    pub struct SmtcTrack {
        path: String,
        title: String,
        artist: Option<String>,
        album: Option<String>,
        duration_ms: u64,
        cover_path: Option<String>,
    }

    /// Compact snapshot of what the OS media overlay needs.
    #[derive(Clone)]
    pub struct SmtcUpdate {
        status: PlaybackStatus,
        position_ms: u64,
        track: Option<SmtcTrack>,
        queue_len: usize,
        repeat_mode: RepeatMode,
    }

    impl SmtcUpdate {
        pub fn from_state(state: &PlayerState, position_ms: u64) -> Self {
            Self {
                status: state.status,
                position_ms,
                track: state.current_track.as_ref().map(|track| SmtcTrack {
                    path: track.path.clone(),
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    album: track.album.clone(),
                    duration_ms: track.duration_ms,
                    cover_path: track.cover_path.clone(),
                }),
                queue_len: state.queue.len(),
                repeat_mode: state.repeat_mode,
            }
        }
    }

    /// Which transport buttons the OS may show as active.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ButtonState {
        can_play: bool,
        can_pause: bool,
        can_stop: bool,
        can_step: bool,
        can_seek: bool,
    }

    fn button_state(update_status: PlaybackStatus, queue_len: usize, repeat: RepeatMode) -> ButtonState {
        let has_queue = queue_len > 0;
        // Next/previous can do something with more than one track, or with
        // repeat enabled (repeat-one/loop re-plays or wraps the same queue).
        let can_step = has_queue && (queue_len > 1 || repeat != RepeatMode::Off);
        ButtonState {
            can_play: has_queue && update_status != PlaybackStatus::Playing,
            can_pause: has_queue && update_status == PlaybackStatus::Playing,
            // Stop is only meaningful while playing or paused.
            can_stop: has_queue && update_status != PlaybackStatus::Stopped,
            can_step,
            can_seek: false, // refined in `SmtcBridge::apply_update` (needs a track with duration)
        }
    }

    /// Identity of the artwork: changes only when the cover file (path, mtime,
    /// size) or the fallback icon changes, so tracks sharing a folder cover do
    /// not reload the image.
    fn thumb_key_for(track: Option<&SmtcTrack>, fallback: Option<&Path>) -> String {
        if let Some(track) = track {
            if let Some(path) = track
                .cover_path
                .as_deref()
                .map(Path::new)
                .filter(|path| path.is_file())
            {
                let meta = std::fs::metadata(path).ok();
                let stamp = meta
                    .as_ref()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0);
                let length = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
                return format!("file:{}:{stamp}:{length}", path.display());
            }
            if let Some(fallback) = fallback.filter(|path| path.is_file()) {
                return format!("fallback:{}", fallback.display());
            }
        }
        "none".to_string()
    }

    fn cover_file_for(
        track: &SmtcTrack,
        thumb_key: &str,
        fallback: Option<&Path>,
    ) -> Option<(String, PathBuf)> {
        if thumb_key.starts_with("file:") {
            if let Some(path) = track.cover_path.as_deref().map(PathBuf::from) {
                if path.is_file() {
                    return Some((thumb_key.to_string(), path));
                }
            }
        }
        fallback
            .filter(|path| path.is_file())
            .map(|path| (format!("fallback:{}", path.display()), path.to_path_buf()))
    }

    /// Strips the Windows verbatim prefix (`\\?\`, `\\?\UNC\`): WinRT storage
    /// APIs reject verbatim paths (UNABLE_TO_MASK_PATH / path too long).
    fn normalize_winrt_path(raw: &str) -> String {
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            raw.to_string()
        }
    }

    fn stream_from_file(path: &Path) -> Result<RandomAccessStreamReference, windows::core::Error> {
        let raw = path.to_string_lossy();
        let normalized = normalize_winrt_path(&raw);
        let loader =
            windows::Storage::StorageFile::GetFileFromPathAsync(&HSTRING::from(normalized.as_str()))?;
        let file = loader.join()?;
        let _ = loader.Close();
        RandomAccessStreamReference::CreateFromFile(&file)
    }

    pub struct SmtcBridge {
        controls: SystemMediaTransportControls,
        display_updater: SystemMediaTransportControlsDisplayUpdater,
        timeline: SystemMediaTransportControlsTimelineProperties,
        fallback_cover: Option<PathBuf>,
        /// Identity of the text metadata currently shown by the OS.
        text_key: Option<String>,
        /// Identity of the artwork currently pushed (`file:…`, `fallback:…`, `none`).
        thumbnail_key: Option<String>,
        /// Last loaded thumbnail stream, reused while the cover identity is unchanged.
        cached_thumb: Option<(String, RandomAccessStreamReference)>,
        buttons: Option<ButtonState>,
        status: Option<PlaybackStatus>,
        last_error: Option<String>,
    }

    impl SmtcBridge {
        fn attach_events(&mut self, handle: AppHandle) -> windows::core::Result<()> {
            let button_handle = handle.clone();
            let button_handler = TypedEventHandler::new(move |_, args: windows::core::Ref<'_, SystemMediaTransportControlsButtonPressedEventArgs>| {
                let args = args.ok()?;
                let button = args.Button()?;
                match button {
                    SystemMediaTransportControlsButton::Play => toggle_if_not_playing(&button_handle),
                    SystemMediaTransportControlsButton::Pause => toggle_if_playing(&button_handle),
                    SystemMediaTransportControlsButton::Stop => with_core(&button_handle, |core| {
                        let _ = core.stop();
                    }),
                    SystemMediaTransportControlsButton::Next => with_core(&button_handle, |core| {
                        let _ = core.next_track();
                    }),
                    SystemMediaTransportControlsButton::Previous => with_core(&button_handle, |core| {
                        let _ = core.prev_track();
                    }),
                    SystemMediaTransportControlsButton::FastForward => nudge(&button_handle, true),
                    SystemMediaTransportControlsButton::Rewind => nudge(&button_handle, false),
                    _ => {}
                }
                Ok(())
            });
            self.controls.ButtonPressed(&button_handler)?;

            let position_handler = TypedEventHandler::new(move |_, args: windows::core::Ref<'_, PlaybackPositionChangeRequestedEventArgs>| {
                let args = args.ok()?;
                let position = Duration::from(args.RequestedPlaybackPosition()?);
                with_core(&handle, |core| {
                    let _ = core.seek(position.as_millis() as u64);
                });
                Ok(())
            });
            self.controls.PlaybackPositionChangeRequested(&position_handler)?;
            Ok(())
        }

        /// Pushes metadata (when the track or artwork changed) and playback state.
        /// Must run on the main thread.
        pub fn apply_update(&mut self, update: SmtcUpdate) {
            let text_key = track_text_key(update.track.as_ref());
            let thumbnail_key =
                thumb_key_for(update.track.as_ref(), self.fallback_cover.as_deref());
            let thumb_changed = self.thumbnail_key.as_deref() != Some(thumbnail_key.as_str());
            if self.text_key != text_key {
                let had_track = self.text_key.is_some();
                self.push_metadata(update.track.as_ref(), &thumbnail_key, thumb_changed);
                self.text_key = text_key;
                self.thumbnail_key = Some(thumbnail_key.clone());
                match update.track.as_ref() {
                    Some(track) => {
                        if !thumb_changed && self.cached_thumb.is_some() {
                            eprintln!("[smtc] 커버 캐시 재사용");
                        }
                        let cover = if thumbnail_key.starts_with("file:") {
                            "파일 커버"
                        } else if thumbnail_key.starts_with("fallback:") {
                            "대체 아이콘"
                        } else {
                            "없음"
                        };
                        eprintln!(
                            "[smtc] 트랙: {} — {} | 커버: {cover}",
                            track.title,
                            track.artist.as_deref().filter(|value| !value.trim().is_empty()).unwrap_or("알 수 없음")
                        );
                    }
                    None if had_track => eprintln!("[smtc] 트랙 없음 (메타데이터 지움)"),
                    None => {}
                }
            } else if thumb_changed {
                // Same text metadata but the cover file changed on disk.
                self.push_metadata(update.track.as_ref(), &thumbnail_key, true);
                self.thumbnail_key = Some(thumbnail_key);
            }
            self.push_buttons(&update);
            self.push_playback(update.status, update.position_ms, update.track.is_some());
        }

        /// Refreshes the OS timeline while playing so seeks done in the app are
        /// reflected in the system overlay. Must run on the main thread.
        pub fn refresh_position(&mut self, position_ms: u64) {
            if self.status != Some(PlaybackStatus::Playing) {
                return;
            }
            self.push_playback(PlaybackStatus::Playing, position_ms, self.text_key.is_some());
        }

        fn push_metadata(&mut self, track: Option<&SmtcTrack>, thumb_key: &str, thumb_changed: bool) {
            let Some(track) = track else {
                if self.text_key.is_some() {
                    // Nothing selected: clear the overlay metadata.
                    let _ = self.display_updater.ClearAll();
                    let _ = self.display_updater.SetType(MediaPlaybackType::Music);
                    if let Err(error) = self.display_updater.Update() {
                        self.report(format!("메타데이터 지우기 실패: {error}"));
                    }
                    self.cached_thumb = None;
                }
                return;
            };

            let new_thumbnail = if thumb_changed {
                // Drop the cached stream so a modified/deleted cover is re-resolved.
                self.cached_thumb = None;
                cover_file_for(track, thumb_key, self.fallback_cover.as_deref())
            } else {
                None
            };
            let reuse_cached = !thumb_changed;
            let result = match new_thumbnail.as_ref() {
                Some((key, path)) => self.apply_metadata(track, Some((key.as_str(), path.as_path())), false),
                None => self.apply_metadata(track, None, reuse_cached),
            };
            if let Err(error) = result {
                self.report(format!("메타데이터 설정 실패: {error}"));
                // Broken/unreadable artwork must not block the text metadata:
                // retry with the bundled icon, then without artwork.
                self.cached_thumb = None;
                let fallback = self.fallback_cover.clone().filter(|path| path.is_file());
                if let Some(path) = fallback {
                    let retry = self.apply_metadata(
                        track,
                        Some(("fallback", path.as_path())),
                        false,
                    );
                    if retry.is_err() {
                        self.cached_thumb = None;
                        let _ = self.apply_metadata(track, None, false);
                    }
                } else {
                    let _ = self.apply_metadata(track, None, false);
                }
            }
        }

        fn apply_metadata(
            &mut self,
            track: &SmtcTrack,
            new_thumbnail: Option<(&str, &Path)>,
            reuse_cached: bool,
        ) -> windows::core::Result<()> {
            let properties = self.display_updater.MusicProperties()?;
            properties.SetTitle(&HSTRING::from(track.title.as_str()))?;
            properties.SetArtist(&HSTRING::from(track.artist.as_deref().unwrap_or("")))?;
            properties.SetAlbumTitle(&HSTRING::from(track.album.as_deref().unwrap_or("")))?;
            if let Some((key, path)) = new_thumbnail {
                let stream = stream_from_file(path)?;
                self.display_updater.SetThumbnail(&stream)?;
                self.cached_thumb = Some((key.to_string(), stream));
                eprintln!("[smtc] 커버 로드: {}", path.display());
            } else if reuse_cached {
                if let Some((_, stream)) = &self.cached_thumb {
                    // Reuse the already loaded stream reference: no disk IO.
                    self.display_updater.SetThumbnail(stream)?;
                }
            }
            let duration = Duration::from_millis(track.duration_ms);
            self.timeline.SetStartTime(TimeSpan::default())?;
            self.timeline.SetMinSeekTime(TimeSpan::default())?;
            self.timeline.SetEndTime(TimeSpan::from(duration))?;
            self.timeline.SetMaxSeekTime(TimeSpan::from(duration))?;
            self.controls.UpdateTimelineProperties(&self.timeline)?;
            self.display_updater.Update()?;
            Ok(())
        }

        fn push_buttons(&mut self, update: &SmtcUpdate) {
            let mut state = button_state(update.status, update.queue_len, update.repeat_mode);
            // Seeking makes sense when a track with a known duration is loaded.
            state.can_seek = update
                .track
                .as_ref()
                .is_some_and(|track| track.duration_ms > 0)
                && update.status != PlaybackStatus::Stopped;
            if self.buttons == Some(state) {
                return;
            }
            let results = [
                self.controls.SetIsPlayEnabled(state.can_play),
                self.controls.SetIsPauseEnabled(state.can_pause),
                self.controls.SetIsStopEnabled(state.can_stop),
                self.controls.SetIsNextEnabled(state.can_step),
                self.controls.SetIsPreviousEnabled(state.can_step),
                self.controls.SetIsFastForwardEnabled(state.can_seek),
                self.controls.SetIsRewindEnabled(state.can_seek),
            ];
            for result in results {
                if let Err(error) = result {
                    self.report(format!("버튼 상태 설정 실패: {error}"));
                    break;
                }
            }
            self.buttons = Some(state);
            eprintln!(
                "[smtc] 버튼 play={} pause={} stop={} next/prev={} seek={}",
                state.can_play as u8,
                state.can_pause as u8,
                state.can_stop as u8,
                state.can_step as u8,
                state.can_seek as u8
            );
        }

        fn push_playback(&mut self, status: PlaybackStatus, position_ms: u64, has_track: bool) {
            let code = match status {
                PlaybackStatus::Stopped => 2,
                PlaybackStatus::Playing => 3,
                PlaybackStatus::Paused => 4,
            };
            if let Err(error) = self.controls.SetPlaybackStatus(MediaPlaybackStatus(code)) {
                self.report(format!("재생 상태 설정 실패: {error}"));
            }
            if has_track || status != PlaybackStatus::Stopped {
                let position = TimeSpan::from(Duration::from_millis(position_ms));
                // Keep the end/max values set by the metadata push; only the
                // position is refreshed here.
                if let Err(error) = self.timeline.SetPosition(position) {
                    self.report(format!("타임라인 위치 설정 실패: {error}"));
                } else if let Err(error) = self.controls.UpdateTimelineProperties(&self.timeline) {
                    self.report(format!("타임라인 갱신 실패: {error}"));
                }
            }
            self.status = Some(status);
        }

        fn report(&mut self, message: String) {
            if self.last_error.as_deref() != Some(message.as_str()) {
                eprintln!("[smtc] {message}");
                self.last_error = Some(message);
            }
        }
    }

    /// Identity of the text metadata (title/artist/album/duration). The cover
    /// identity is tracked separately so sharing a folder cover does not reload
    /// the image.
    fn track_text_key(track: Option<&SmtcTrack>) -> Option<String> {
        track.map(|track| {
            format!(
                "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
                track.path,
                track.duration_ms,
                track.title,
                track.artist.as_deref().unwrap_or(""),
                track.album.as_deref().unwrap_or(""),
            )
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn button_state_follows_queue_and_playback() {
            // Empty queue: nothing actionable.
            let empty = button_state(PlaybackStatus::Stopped, 0, RepeatMode::Off);
            assert!(!empty.can_play && !empty.can_pause && !empty.can_stop && !empty.can_step);

            // Stopped with one track: only play (next/prev need repeat or more tracks).
            let stopped = button_state(PlaybackStatus::Stopped, 1, RepeatMode::Off);
            assert!(stopped.can_play && !stopped.can_pause && !stopped.can_stop && !stopped.can_step);

            // Playing with one track: pause + stop; repeat enables stepping.
            let single = button_state(PlaybackStatus::Playing, 1, RepeatMode::Off);
            assert!(!single.can_play && single.can_pause && single.can_stop && !single.can_step);
            let repeat_one = button_state(PlaybackStatus::Playing, 1, RepeatMode::One);
            assert!(repeat_one.can_step, "repeat-one keeps next/previous active");
            let repeat_all = button_state(PlaybackStatus::Paused, 3, RepeatMode::All);
            assert!(repeat_all.can_play && !repeat_all.can_pause && repeat_all.can_stop);
            assert!(repeat_all.can_step);
        }

        #[test]
        fn winrt_paths_strip_verbatim_prefix() {
            assert_eq!(
                normalize_winrt_path(r"\\?\C:\Music\cover.png"),
                r"C:\Music\cover.png"
            );
            assert_eq!(
                normalize_winrt_path(r"\\?\UNC\server\share\cover.png"),
                r"\\server\share\cover.png"
            );
            assert_eq!(normalize_winrt_path(r"C:\Music\cover.png"), r"C:\Music\cover.png");
        }

        #[test]
        fn thumbnail_key_tracks_cover_identity() {
            let dir = std::env::temp_dir().join(format!("momsory-smtc-thumb-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("temp dir");
            let cover = dir.join("cover.png");
            let fallback = dir.join("fallback.png");
            std::fs::write(&fallback, b"png-fallback").expect("write fallback");
            let track_with = |cover_path: Option<String>| SmtcTrack {
                path: "C:/Music/song.mp3".to_string(),
                title: "Song".to_string(),
                artist: None,
                album: None,
                duration_ms: 30_000,
                cover_path,
            };

            // No track / no cover / missing cover fall back to the app icon.
            assert_eq!(thumb_key_for(None, Some(&fallback)), "none");
            let no_cover = thumb_key_for(Some(&track_with(None)), Some(&fallback));
            assert!(no_cover.starts_with("fallback:"), "no cover uses fallback: {no_cover}");
            let missing = track_with(Some(dir.join("missing.png").to_string_lossy().to_string()));
            assert!(thumb_key_for(Some(&missing), Some(&fallback)).starts_with("fallback:"));
            assert_eq!(thumb_key_for(Some(&missing), None), "none");

            // Existing cover: key includes path + mtime + size and changes when the file changes.
            std::fs::write(&cover, b"cover-v1").expect("write cover");
            let with_cover = track_with(Some(cover.to_string_lossy().to_string()));
            let first = thumb_key_for(Some(&with_cover), Some(&fallback));
            assert!(first.starts_with("file:"), "cover key: {first}");
            assert_eq!(first, thumb_key_for(Some(&with_cover), Some(&fallback)), "stable for same cover");
            let resolved = cover_file_for(&with_cover, &first, Some(&fallback)).expect("cover file");
            assert_eq!(resolved.0, first);
            assert_eq!(resolved.1, cover);
            // Another track sharing the same folder cover reuses the same key (cache hit).
            let mut other = track_with(Some(cover.to_string_lossy().to_string()));
            other.path = "C:/Music/other.mp3".to_string();
            other.title = "Other".to_string();
            assert_eq!(thumb_key_for(Some(&other), Some(&fallback)), first);
            // Changing the cover file size changes the identity.
            std::fs::write(&cover, b"cover-v2-longer").expect("rewrite cover");
            let second = thumb_key_for(Some(&with_cover), Some(&fallback));
            assert_ne!(first, second, "modified cover invalidates the thumbnail identity");

            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::path::PathBuf;

    use app_core::PlayerState;

    pub fn prepare_fallback_cover(_app: &tauri::App) -> Option<PathBuf> {
        None
    }

    pub fn create(_app: &tauri::App, _fallback_cover: Option<PathBuf>) -> Option<SmtcBridge> {
        None
    }

    #[derive(Clone)]
    pub struct SmtcUpdate;

    impl SmtcUpdate {
        pub fn from_state(_state: &PlayerState, _position_ms: u64) -> Self {
            Self
        }
    }

    pub struct SmtcBridge;

    impl SmtcBridge {
        pub fn apply_update(&mut self, _update: SmtcUpdate) {}
        pub fn refresh_position(&mut self, _position_ms: u64) {}
    }
}

pub use imp::{create, prepare_fallback_cover, SmtcBridge, SmtcUpdate};
