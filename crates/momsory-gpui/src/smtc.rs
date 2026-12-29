//! OS media controls bridge (Windows SMTC) for the GPUI prototype.
//!
//! Ported from `src-tauri/src/smtc.rs`: registers a System Media Transport
//! Controls session for the GPUI window through WinRT
//! (`ISystemMediaTransportControlsInterop::GetForWindow`), pushes track
//! metadata, artwork (folder cover or bundled fallback icon), playback status
//! and timeline position, and turns hardware media keys / the OS overlay into
//! [`SmtcAction`]s that the GPUI tick applies to `AppCore`.
//!
//! WinRT calls run on the GPUI main thread (where the session is created);
//! event handlers only push actions into a shared queue, which the 30 Hz tick
//! drains — the same split the Tauri app uses with `run_on_main_thread`.

#[cfg(windows)]
mod imp {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, UNIX_EPOCH};

    use app_core::{PlaybackStatus, PlayerState, RepeatMode};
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
    use windows::core::{HSTRING, Ref, factory};

    /// Artwork shown by the OS when the current track has no folder cover.
    const FALLBACK_COVER: &[u8] = include_bytes!("../../../src-tauri/icons/128x128.png");
    const FALLBACK_COVER_FILE: &str = "momsory-gpui-smtc-cover.png";
    /// Step used by the overlay's plain seek/fast-forward buttons.
    const SEEK_STEP_MS: i64 = 10_000;

    /// Player command requested from the OS media overlay or a media key.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SmtcAction {
        /// Play button: resume only when not already playing.
        ResumeIfNotPlaying,
        /// Pause button: pause only when playing.
        PauseIfPlaying,
        Stop,
        Next,
        Previous,
        SeekRelative(i64),
        SeekTo(u64),
    }

    /// Writes the bundled app icon to the temp folder so SMTC can load it as a
    /// local file thumbnail for tracks without artwork.
    pub fn prepare_fallback_cover() -> Option<PathBuf> {
        let dir = std::env::temp_dir();
        let path = dir.join(FALLBACK_COVER_FILE);
        if std::fs::read(&path).ok().as_deref() != Some(FALLBACK_COVER) {
            std::fs::write(&path, FALLBACK_COVER).ok()?;
        }
        Some(path)
    }

    /// Removes the fallback cover temp file written by [`prepare_fallback_cover`]
    /// when it still holds our bundled icon bytes (called on quit so `%TEMP%`
    /// does not keep the icon behind). A missing file or a different file at
    /// the same path is left alone.
    pub fn remove_fallback_cover() {
        let path = std::env::temp_dir().join(FALLBACK_COVER_FILE);
        if std::fs::read(&path).ok().as_deref() == Some(FALLBACK_COVER) {
            let _ = std::fs::remove_file(&path);
        }
    }

    /// Creates and attaches the SMTC session for `hwnd`. Must be called on the
    /// main thread with the window's raw handle.
    pub fn create(hwnd: isize, fallback_cover: Option<PathBuf>) -> Option<SmtcBridge> {
        if hwnd == 0 {
            return None;
        }
        let controls = match create_controls(hwnd as *mut std::ffi::c_void) {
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
        let actions = Arc::new(Mutex::new(VecDeque::new()));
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
            actions,
        };
        if let Err(error) = bridge.attach_events() {
            eprintln!("[smtc] 이벤트 연결 실패: {error}");
            return None;
        }
        eprintln!("[smtc] 세션 생성됨");
        Some(bridge)
    }

    fn create_controls(
        hwnd: *mut std::ffi::c_void,
    ) -> windows::core::Result<SystemMediaTransportControls> {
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

    fn button_state(
        update_status: PlaybackStatus,
        queue_len: usize,
        repeat: RepeatMode,
    ) -> ButtonState {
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
        let loader = windows::Storage::StorageFile::GetFileFromPathAsync(&HSTRING::from(
            normalized.as_str(),
        ))?;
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
        actions: Arc<Mutex<VecDeque<SmtcAction>>>,
    }

    impl SmtcBridge {
        /// Drains OS commands (media keys / overlay buttons / seek requests)
        /// collected since the last tick.
        pub fn take_actions(&self) -> Vec<SmtcAction> {
            self.actions
                .lock()
                .map(|mut queue| queue.drain(..).collect())
                .unwrap_or_default()
        }

        fn attach_events(&mut self) -> windows::core::Result<()> {
            let button_actions = self.actions.clone();
            let button_handler = TypedEventHandler::new(
                move |_, args: Ref<'_, SystemMediaTransportControlsButtonPressedEventArgs>| {
                    let args = args.ok()?;
                    let button = args.Button()?;
                    let action = match button {
                        SystemMediaTransportControlsButton::Play => {
                            Some(SmtcAction::ResumeIfNotPlaying)
                        }
                        SystemMediaTransportControlsButton::Pause => {
                            Some(SmtcAction::PauseIfPlaying)
                        }
                        SystemMediaTransportControlsButton::Stop => Some(SmtcAction::Stop),
                        SystemMediaTransportControlsButton::Next => Some(SmtcAction::Next),
                        SystemMediaTransportControlsButton::Previous => Some(SmtcAction::Previous),
                        SystemMediaTransportControlsButton::FastForward => {
                            Some(SmtcAction::SeekRelative(SEEK_STEP_MS))
                        }
                        SystemMediaTransportControlsButton::Rewind => {
                            Some(SmtcAction::SeekRelative(-SEEK_STEP_MS))
                        }
                        _ => None,
                    };
                    if let Some(action) = action {
                        if let Ok(mut queue) = button_actions.lock() {
                            if queue.len() < 32 {
                                queue.push_back(action);
                            }
                        }
                    }
                    Ok(())
                },
            );
            self.controls.ButtonPressed(&button_handler)?;

            let position_actions = self.actions.clone();
            let position_handler = TypedEventHandler::new(
                move |_, args: Ref<'_, PlaybackPositionChangeRequestedEventArgs>| {
                    let args = args.ok()?;
                    let position = Duration::from(args.RequestedPlaybackPosition()?);
                    if let Ok(mut queue) = position_actions.lock() {
                        if queue.len() < 32 {
                            queue.push_back(SmtcAction::SeekTo(position.as_millis() as u64));
                        }
                    }
                    Ok(())
                },
            );
            self.controls
                .PlaybackPositionChangeRequested(&position_handler)?;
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
                            track
                                .artist
                                .as_deref()
                                .filter(|value| !value.trim().is_empty())
                                .unwrap_or("알 수 없음")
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

        fn push_metadata(
            &mut self,
            track: Option<&SmtcTrack>,
            thumb_key: &str,
            thumb_changed: bool,
        ) {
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
                Some((key, path)) => {
                    self.apply_metadata(track, Some((key.as_str(), path.as_path())), false)
                }
                None => self.apply_metadata(track, None, reuse_cached),
            };
            if let Err(error) = result {
                self.report(format!("메타데이터 설정 실패: {error}"));
                // Broken/unreadable artwork must not block the text metadata:
                // retry with the bundled icon, then without artwork.
                self.cached_thumb = None;
                let fallback = self.fallback_cover.clone().filter(|path| path.is_file());
                if let Some(path) = fallback {
                    let retry =
                        self.apply_metadata(track, Some(("fallback", path.as_path())), false);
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

    impl Drop for SmtcBridge {
        fn drop(&mut self) {
            let _ = self.controls.SetIsEnabled(false);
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
            let empty = button_state(PlaybackStatus::Stopped, 0, RepeatMode::Off);
            assert!(!empty.can_play && !empty.can_pause && !empty.can_stop && !empty.can_step);
            let stopped = button_state(PlaybackStatus::Stopped, 1, RepeatMode::Off);
            assert!(
                stopped.can_play && !stopped.can_pause && !stopped.can_stop && !stopped.can_step
            );
            let paused = button_state(PlaybackStatus::Paused, 2, RepeatMode::Off);
            assert!(paused.can_play && !paused.can_pause && paused.can_stop && paused.can_step);
            let playing = button_state(PlaybackStatus::Playing, 1, RepeatMode::All);
            assert!(!playing.can_play && playing.can_pause && playing.can_stop && playing.can_step);
        }

        #[test]
        fn winrt_paths_strip_verbatim_prefix() {
            assert_eq!(
                normalize_winrt_path(r"\\?\C:\Music\a.flac"),
                r"C:\Music\a.flac"
            );
            assert_eq!(
                normalize_winrt_path(r"\\?\UNC\server\share\a.mp3"),
                r"\\server\share\a.mp3"
            );
            assert_eq!(normalize_winrt_path(r"C:\Music\a.mp3"), r"C:\Music\a.mp3");
        }

        #[test]
        fn thumbnail_key_tracks_cover_identity() {
            let track = SmtcTrack {
                path: r"C:\Music\a.flac".to_string(),
                title: "A".to_string(),
                artist: None,
                album: None,
                duration_ms: 1000,
                cover_path: Some(r"C:\Music\cover-does-not-exist.png".to_string()),
            };
            let fallback = std::env::temp_dir().join("momsory-smtc-test-cover.png");
            std::fs::write(&fallback, b"icon").unwrap();
            let with_fallback = thumb_key_for(Some(&track), Some(&fallback));
            assert!(with_fallback.starts_with("fallback:"), "{with_fallback}");
            let none = thumb_key_for(None, Some(&fallback));
            assert_eq!(none, "none");
            let _ = std::fs::remove_file(&fallback);
            assert_eq!(thumb_key_for(Some(&track), None), "none");
            assert!(track_text_key(Some(&track)).unwrap().contains("A"));
            assert!(track_text_key(None).is_none());
        }

        #[test]
        fn fallback_cover_is_written_and_removed_only_when_ours() {
            let path = prepare_fallback_cover().expect("fallback cover written");
            assert!(path.ends_with(FALLBACK_COVER_FILE));
            assert_eq!(std::fs::read(&path).unwrap(), FALLBACK_COVER);

            // A different file at the same path is not ours: leave it alone.
            std::fs::write(&path, b"someone else").unwrap();
            remove_fallback_cover();
            assert_eq!(std::fs::read(&path).unwrap(), b"someone else");
            let _ = std::fs::remove_file(&path);

            // Our icon is rewritten by prepare_fallback_cover and removed on
            // quit; removing again is a harmless no-op.
            let path = prepare_fallback_cover().expect("fallback cover rewritten");
            remove_fallback_cover();
            assert!(!path.exists());
            remove_fallback_cover();
            assert!(!path.exists());
        }
    }
}

#[cfg(windows)]
pub use imp::{
    SmtcAction, SmtcBridge, SmtcUpdate, create, prepare_fallback_cover, remove_fallback_cover,
};

#[cfg(not(windows))]
mod stub {
    use app_core::{PlaybackStatus, PlayerState};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SmtcAction {}

    #[derive(Clone)]
    pub struct SmtcUpdate;

    impl SmtcUpdate {
        pub fn from_state(_state: &PlayerState, _position_ms: u64) -> Self {
            Self
        }
    }

    pub struct SmtcBridge;

    impl SmtcBridge {
        pub fn take_actions(&self) -> Vec<SmtcAction> {
            Vec::new()
        }
        pub fn apply_update(&mut self, _update: SmtcUpdate) {}
    }

    pub fn prepare_fallback_cover() -> Option<std::path::PathBuf> {
        None
    }
    pub fn remove_fallback_cover() {}
    pub fn create(_hwnd: isize, _fallback_cover: Option<std::path::PathBuf>) -> Option<SmtcBridge> {
        None
    }
    #[allow(dead_code)]
    fn _unused(_: PlaybackStatus) {}
}

#[cfg(not(windows))]
pub use stub::{
    SmtcAction, SmtcBridge, SmtcUpdate, create, prepare_fallback_cover, remove_fallback_cover,
};
