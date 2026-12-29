use std::f32::consts::TAU;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use std::sync::atomic::{AtomicBool, Ordering};

use app_core::{
    read_cover_bytes, read_cover_thumb_bytes, run_add_paths_scan, AppCore, AppearanceScope, AppearanceSettings,
    LayoutConfig, LayoutDirection, LayoutNode, LayoutSize, LibraryView, PanelId, PlaybackStatus,
    PlaylistView, RepeatMode, ReplayGainMode, ScanProgress, SmartPlaylist, SortKey,
    DEFAULT_THUMBNAIL_SCALE, DEFAULT_TITLE_COLOR, DEFAULT_TITLE_SIZE, DEFAULT_TRACK_COLOR,
    DEFAULT_TRACK_SIZE, LAYOUT_VERSION, MAX_THUMBNAIL_SCALE, MAX_TITLE_SIZE, MIN_THUMBNAIL_SCALE,
    MIN_TRACK_SIZE,
};

fn write_wav(path: &Path, sample_rate: u32, duration_ms: u32, freq: f32) {
    let frames = sample_rate * duration_ms / 1000;
    let mut data = Vec::with_capacity(frames as usize * 2);
    for i in 0..frames {
        let t = i as f32 / sample_rate as f32;
        let sample = (t * freq * TAU).sin() * 0.2;
        let value = (sample * i16::MAX as f32) as i16;
        data.extend_from_slice(&value.to_le_bytes());
    }

    let data_len = data.len() as u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&data);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, wav).expect("write wav");
}

#[test]
fn add_folders_with_covers_and_auto_advance_through_queue() {
    let root = std::env::temp_dir().join(format!("momsory-app-core-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let music = root.join("music");
    let extra = root.join("extra");
    write_wav(&music.join("a-first.wav"), 44_100, 400, 440.0);
    write_wav(&music.join("sub").join("b-second.wav"), 44_100, 400, 550.0);
    write_wav(&extra.join("c-third.wav"), 44_100, 400, 660.0);
    fs::write(music.join("cover.png"), b"\x89PNG\r\n\x1a\nfake-cover").expect("write cover");
    fs::write(extra.join("folder.jpg"), b"fake-jpg").expect("write folder image");
    fs::write(music.join("notes.txt"), b"not audio").expect("write non-audio file");

    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");

    // First source: recursive scan, relative paths, auto-detected folder cover.
    let added = core
        .add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music folder");
    assert_eq!(added.len(), 2, "only audio files should be queued");
    assert_eq!(added[0].relative_path, "a-first.wav");
    assert_eq!(added[0].folder_label, ".");
    assert!(added[0].duration_ms >= 300, "duration: {}", added[0].duration_ms);
    assert_eq!(added[1].relative_path, "sub/b-second.wav");
    assert_eq!(added[1].folder_label, "sub");
    let cover = added[0]
        .cover_path
        .as_ref()
        .expect("cover.png should be detected");
    assert!(cover.ends_with("cover.png"), "cover path: {cover}");
    assert_eq!(
        added[1].cover_path.as_deref(),
        Some(cover.as_str()),
        "nested folder without its own image inherits the ancestor cover"
    );

    // Duplicate add is a no-op.
    let again = core
        .add_paths(&[music.to_string_lossy().to_string()])
        .expect("re-add same folder");
    assert!(again.is_empty());
    assert_eq!(core.state().queue.len(), 2);

    // Second source is appended, keeping existing tracks; its own cover is used.
    let added_extra = core
        .add_paths(&[extra.to_string_lossy().to_string()])
        .expect("add extra folder");
    assert_eq!(added_extra.len(), 1);
    assert_eq!(added_extra[0].folder_label, ".");
    assert!(added_extra[0]
        .cover_path
        .as_deref()
        .is_some_and(|path| path.ends_with("folder.jpg")));
    let state = core.state();
    assert_eq!(state.queue.len(), 3);
    assert_eq!(state.sources.len(), 2);
    assert_eq!(state.status, PlaybackStatus::Stopped);
    assert!(config.exists(), "settings should be persisted");
    let saved = fs::read_to_string(&config).expect("read settings");
    assert!(saved.contains("sources"), "settings content: {saved}");

    // Cover bytes endpoint validation.
    let bytes = read_cover_bytes(added[0].cover_path.as_ref().unwrap()).expect("read cover");
    assert_eq!(bytes, b"\x89PNG\r\n\x1a\nfake-cover");
    assert!(read_cover_bytes(music.join("notes.txt").to_str().unwrap()).is_err());

    // Playback: all three tracks auto-advance and stop after the last one.
    core.play_index(0).expect("play first track");
    let start = Instant::now();
    let mut seen = [false; 3];
    let mut finished = false;
    while start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(30));
        let tick = core.tick();
        if let Some(error) = &core.state().error {
            panic!("unexpected core error: {error}");
        }
        if let Some(update) = tick.state {
            if update.status == PlaybackStatus::Playing {
                if let Some(index) = update.current_index {
                    seen[index] = true;
                }
            }
            if update.current_index == Some(2) && update.status == PlaybackStatus::Stopped {
                finished = true;
                break;
            }
        }
    }
    assert!(seen[0], "first track never reported as playing");
    assert!(seen[1], "queue did not auto-advance to second track");
    assert!(seen[2], "queue did not auto-advance to third track");
    assert!(finished, "queue did not stop after the last track");

    // ---- Playlist management: reorder, remove track, remove folder, M3U ----
    core.move_track(2, 0).expect("move to front");
    let reordered = core.state();
    assert_eq!(reordered.queue[0].file_name, "c-third.wav");
    assert_eq!(
        reordered.current_index,
        Some(0),
        "current index follows the moved track"
    );
    core.move_track(0, 2).expect("move back");
    assert_eq!(core.state().queue[1].relative_path, "sub/b-second.wav");
    assert_eq!(core.state().current_index, Some(2));

    // M3U export.
    let m3u_path = root.join("lists").join("export.m3u");
    let exported = core
        .export_m3u(m3u_path.to_str().unwrap())
        .expect("export m3u");
    assert_eq!(exported, 3);
    let m3u_text = fs::read_to_string(&m3u_path).expect("read exported m3u");
    assert!(m3u_text.starts_with("#EXTM3U\n"), "{m3u_text}");
    assert!(m3u_text.contains("a-first.wav") && m3u_text.contains("#EXTINF:"));

    // Remove one track: the current index shifts; removal is remembered.
    core.remove_track(1).expect("remove second track");
    let after_remove = core.state();
    assert_eq!(after_remove.queue.len(), 2);
    assert_eq!(after_remove.queue[0].file_name, "a-first.wav");
    assert_eq!(after_remove.queue[1].file_name, "c-third.wav");
    assert_eq!(after_remove.current_index, Some(1));

    // Explicitly re-adding the folder restores the removed track (appended at the end).
    let restored = core
        .add_paths(&[music.to_string_lossy().to_string()])
        .expect("re-add music");
    assert_eq!(restored.len(), 1, "only the previously removed track comes back");
    assert_eq!(core.state().queue.len(), 3);
    assert_eq!(core.state().queue[2].relative_path, "sub/b-second.wav");

    // Remove the whole "extra" folder (its direct tracks); it held the current track.
    let extra_key = added_extra[0].folder_key.clone();
    core.remove_folder(&extra_key).expect("remove folder");
    let after_folder_remove = core.state();
    assert_eq!(after_folder_remove.queue.len(), 2);
    assert!(after_folder_remove
        .queue
        .iter()
        .all(|track| track.file_name != "c-third.wav"));
    assert_eq!(after_folder_remove.current_index, None);
    assert_eq!(after_folder_remove.status, PlaybackStatus::Stopped);

    // Reopening restores the filtered queue in the saved manual order.
    drop(core);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    let restored_state = reopened.state();
    assert_eq!(
        restored_state.queue.len(),
        2,
        "removed tracks stay removed after restart"
    );
    assert_eq!(restored_state.queue[0].file_name, "a-first.wav");
    assert_eq!(restored_state.queue[1].file_name, "b-second.wav");

    // M3U import with a relative entry brings the removed extra track back.
    let import_path = root.join("lists").join("import.m3u");
    fs::write(
        &import_path,
        "#EXTM3U\r\n#EXTINF:1,Third\r\n..\\extra\\c-third.wav\r\n",
    )
    .expect("write import m3u");
    let imported = reopened
        .import_m3u(import_path.to_str().unwrap())
        .expect("import m3u");
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].file_name, "c-third.wav");
    assert_eq!(reopened.state().queue.len(), 3);
    core = reopened;

    // Mode / EQ / view toggles are reflected in state and persisted.
    core.set_repeat_mode(RepeatMode::All).expect("repeat");
    core.set_shuffle(true).expect("shuffle");
    core.set_eq_enabled(true).expect("eq on");
    let mut gains = [0.0f32; 10];
    gains[0] = 6.0;
    gains[9] = -3.0;
    core.set_eq_gains(gains).expect("eq gains");
    core.set_playlist_view(PlaylistView::Gallery).expect("view");
    let state = core.state();
    assert_eq!(state.repeat_mode, RepeatMode::All);
    assert!(state.shuffle);
    assert!(state.eq_enabled);
    assert_eq!(state.eq_gains[0], 6.0);
    assert_eq!(state.eq_gains[9], -3.0);
    assert_eq!(state.playlist_view, PlaylistView::Gallery);
    core.set_replay_gain_mode(ReplayGainMode::Track).expect("replaygain mode");
    let saved = fs::read_to_string(&config).expect("read settings after toggles");
    assert!(saved.contains("\"playlistView\": \"gallery\""), "{saved}");
    assert!(saved.contains("\"replayGain\": \"track\""), "{saved}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn replay_gain_mode_persists_across_restart() {
    let root = std::env::temp_dir().join(format!(
        "momsory-replaygain-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let mut core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert_eq!(core.state().replay_gain, ReplayGainMode::Off);
    core.set_replay_gain_mode(ReplayGainMode::Album).expect("set album mode");
    assert_eq!(core.state().replay_gain, ReplayGainMode::Album);
    drop(core);

    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen with replaygain mode");
    assert_eq!(reopened.state().replay_gain, ReplayGainMode::Album);
    // Switching modes while stopped is allowed and persists.
    reopened
        .set_replay_gain_mode(ReplayGainMode::Off)
        .expect("set off mode");
    let saved = fs::read_to_string(&config).expect("read settings");
    assert!(saved.contains("\"replayGain\": \"off\""), "{saved}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn builtin_and_user_skin_loading() {
    let root = std::env::temp_dir().join(format!(
        "momsory-skin-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");

    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    let state = core.state();
    assert_eq!(state.active_skin, "default");
    assert!(state.skins.iter().any(|skin| skin.id == "default" && skin.built_in));
    assert!(state
        .skins
        .iter()
        .any(|skin| skin.id == "odyssey" && skin.built_in));
    assert!(
        !state.skins.iter().any(|skin| skin.id == "modern" || skin.id == "classic-demo"),
        "hidden Modern template and removed Classic skin must not be listed"
    );
    assert!(core.get_skin_bundle().expect("bundle query").is_none());

    // Unknown skin ids are rejected and leave the active skin untouched.
    assert!(core.set_skin("does-not-exist").is_err());
    assert_eq!(core.state().active_skin, "default");
    assert!(core.set_skin("classic-demo").is_err(), "Classic built-in was removed");

    // Built-in Odyssey loads with every asset embedded as a data URL.
    core.set_skin("odyssey").expect("activate builtin skin");
    let bundle = core
        .get_skin_bundle()
        .expect("builtin bundle")
        .expect("odyssey present");
    assert_eq!(bundle.id, "odyssey");
    assert!(bundle.skin.responsive, "responsive defaults to true for every skin");
    assert_eq!(bundle.skin.chrome.as_deref(), Some("odyssey"));
    assert_eq!(bundle.skin.name, "Odyssey Synth");
    assert_eq!(bundle.skin.elements.len(), 41);
    assert_eq!(bundle.assets.len(), 16);
    assert!(bundle.assets.contains_key("assets/panel-bg.svg"));
    assert!(bundle.assets.values().all(|value| value.starts_with("data:")));
    assert!(bundle.assets["assets/panel-bg.svg"].starts_with("data:image/svg+xml;base64,"));
    assert_eq!(core.state().active_skin, "odyssey");

    // Active skin persists across restart.
    drop(core);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen with builtin skin");
    assert_eq!(reopened.state().active_skin, "odyssey");

    // Hidden Modern template loads for the Skin Maker but stays out of the list.
    let template = reopened
        .get_skin_bundle_for("modern")
        .expect("modern template bundle")
        .expect("modern template present");
    assert_eq!(template.id, "modern");
    assert_eq!(template.skin.name, "Modern");
    assert_eq!(template.skin.elements.len(), 20);
    assert_eq!(template.assets.len(), 22);
    assert!(template.assets.contains_key("assets/card-bg.svg"));
    assert!(template.assets.values().all(|value| value.starts_with("data:")));
    assert!(reopened.get_skin_bundle_for("classic-demo").is_err());

    // User skin in <config>/skins/<id>/ is discovered and selectable.
    let user_dir = root.join("config").join("skins").join("my-skin");
    fs::create_dir_all(user_dir.join("assets")).expect("create user skin dir");
    let skin_json = include_str!("../../../skins/modern/skin.json")
        .replace("\"id\": \"modern\"", "\"id\": \"my-skin\"")
        .replace("\"name\": \"Modern\"", "\"name\": \"My Skin\"");
    fs::write(user_dir.join("skin.json"), skin_json).expect("write user skin.json");
    for (src, _) in skin_core::builtin::modern_template_assets() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skins/modern")
            .join(src);
        fs::copy(source, user_dir.join(src)).expect("copy skin asset");
    }

    let skins = reopened.state().skins;
    let user_info = skins
        .iter()
        .find(|skin| skin.id == "my-skin")
        .expect("user skin should be listed");
    assert_eq!(user_info.name, "My Skin");
    assert!(!user_info.built_in);

    reopened.set_skin("my-skin").expect("activate user skin");
    let user_bundle = reopened
        .get_skin_bundle()
        .expect("user bundle")
        .expect("my-skin present");
    assert_eq!(user_bundle.id, "my-skin");
    assert!(user_bundle.assets["assets/card-bg.svg"].starts_with("data:image/svg+xml;base64,"));
    drop(reopened);

    // If the stored skin folder disappears, startup falls back to the Modern UI.
    fs::remove_dir_all(&user_dir).expect("remove user skin dir");
    let fallback = AppCore::new(Some(config)).expect("reopen with removed skin");
    assert_eq!(fallback.state().active_skin, "default");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cover_finder_plugin_saves_cover_and_updates_queue() {
    let root = std::env::temp_dir().join(format!(
        "momsory-cover-finder-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let album = root.join("music").join("Test Album");
    write_wav(&album.join("01-first.wav"), 44_100, 300, 440.0);
    write_wav(&album.join("02-second.wav"), 44_100, 300, 550.0);
    let config = root.join("config").join("settings.json");
    let mut core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[root.join("music").to_string_lossy().to_string()])
        .expect("add music folder");
    let tracks = core.state().queue;
    assert_eq!(tracks.len(), 2);
    let track_id = tracks[0].id.clone();
    assert!(tracks.iter().all(|track| track.cover_path.is_none()));

    // Disabled action plugin: command-side query is rejected.
    assert!(core.cover_query_for_track(&track_id).is_err());
    core.set_plugin_enabled("album-cover-finder", true)
        .expect("enable cover finder plugin");

    let query = core
        .cover_query_for_track(&track_id)
        .expect("query for queued track");
    assert_eq!(query.folder_name, "Test Album");
    let previous_cover = album.join("cover.jpg");
    fs::write(&previous_cover, b"old-cover-bytes").expect("write existing cover");
    let downloaded = app_core::DownloadedCover {
        bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x11, 0x22, 0x33],
        source_url: "https://example.test/cover.jpg".to_string(),
        matched_album: "Test Album".to_string(),
        matched_artist: "Test Artist".to_string(),
        provider: "iTunes".to_string(),
    };
    let result = core
        .apply_downloaded_cover(&query, downloaded.clone())
        .expect("apply downloaded cover");
    assert_eq!(result.matched_album, "Test Album");
    assert_eq!(result.matched_artist, "Test Artist");
    assert_eq!(result.updated_tracks, 2, "both album tracks share the cover");
    let saved_cover = Path::new(&result.cover_path);
    assert!(saved_cover.is_file(), "cover file written: {}", result.cover_path);
    assert_eq!(
        fs::read(saved_cover).expect("read saved cover"),
        downloaded.bytes
    );
    let (year, month, day) = {
        // Derive the expected local date prefix from the generated file itself.
        let name = saved_cover
            .file_name()
            .and_then(|name| name.to_str())
            .expect("cover file name");
        let prefix = name
            .strip_prefix("cover-")
            .and_then(|rest| rest.strip_suffix("-1.jpg"))
            .expect("dated numbered cover filename");
        let mut parts = prefix.split('-');
        (
            parts.next().unwrap().to_string(),
            parts.next().unwrap().to_string(),
            parts.next().unwrap().to_string(),
        )
    };
    assert_eq!(
        saved_cover.file_name().and_then(|name| name.to_str()),
        Some(format!("cover-{year}-{month}-{day}-1.jpg").as_str())
    );
    assert_eq!(
        fs::read(&previous_cover).expect("existing cover preserved"),
        b"old-cover-bytes",
        "same-name existing cover must not be overwritten"
    );
    let state = core.state();
    for track in &state.queue {
        assert_eq!(
            track.cover_path.as_deref(),
            Some(result.cover_path.as_str()),
            "queue track {} should use the found cover",
            track.id
        );
    }
    assert!(core.tick().state.is_some(), "cover update marks state dirty");

    // Disabling the plugin removes the action; applying afterwards is rejected.
    core.set_plugin_enabled("album-cover-finder", false)
        .expect("disable cover finder plugin");
    assert!(!core.cover_finder_enabled());
    assert!(core.cover_query_for_track(&track_id).is_err());
    assert!(core.apply_downloaded_cover(&query, downloaded).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_listing_toggling_and_user_plugins() {
    let root = std::env::temp_dir().join(format!(
        "momsory-plugin-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");

    // A valid user plugin reusing the built-in WASM blob, plus a broken folder that must be ignored.
    let user_plugin_dir = root.join("config").join("plugins").join("my-plugin");
    fs::create_dir_all(&user_plugin_dir).expect("create user plugin dir");
    fs::write(
        user_plugin_dir.join("plugin.json"),
        r#"{
          "abiVersion": 1,
          "id": "my-plugin",
          "name": "My Plugin",
          "version": "1.0.0",
          "author": "tester",
          "description": "test plugin",
          "kind": "dsp",
          "wasm": "plugin.wasm"
        }"#,
    )
    .expect("write plugin.json");
    fs::write(user_plugin_dir.join("plugin.wasm"), plugin_host::BUILTIN_EXAMPLE_WASM)
        .expect("write plugin.wasm");
    let broken_dir = root.join("config").join("plugins").join("broken-plugin");
    fs::create_dir_all(&broken_dir).expect("create broken plugin dir");
    fs::write(broken_dir.join("plugin.json"), "{ not valid json").expect("write broken manifest");

    let mut core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    let plugins = core.state().plugins;
    let builtin = plugins
        .iter()
        .find(|plugin| plugin.id == "example-warmth")
        .expect("builtin plugin listed");
    assert!(builtin.built_in);
    assert!(!builtin.enabled);
    assert_eq!(builtin.kind, "dsp");
    let cover_plugin = plugins
        .iter()
        .find(|plugin| plugin.id == "album-cover-finder")
        .expect("builtin action plugin listed");
    assert!(cover_plugin.built_in);
    assert_eq!(cover_plugin.kind, "action");
    assert_eq!(cover_plugin.action.as_deref(), Some("cover-finder"));
    assert_eq!(cover_plugin.menu_label.as_deref(), Some("커버 찾기"));
    assert!(!cover_plugin.enabled);
    assert!(!core.cover_finder_enabled());
    assert!(core.cover_query_for_track("missing-track").is_err());
    let user = plugins
        .iter()
        .find(|plugin| plugin.id == "my-plugin")
        .expect("user plugin listed");
    assert!(!user.built_in);
    assert_eq!(user.name, "My Plugin");
    assert!(!plugins.iter().any(|plugin| plugin.id == "broken-plugin"));

    // Unknown ids are rejected.
    assert!(core.set_plugin_enabled("no-such-plugin", true).is_err());

    // Enabling validates the module through wasmtime and records it in settings.
    core.set_plugin_enabled("my-plugin", true).expect("enable user plugin");
    let state = core.state();
    assert!(state
        .plugins
        .iter()
        .find(|plugin| plugin.id == "my-plugin")
        .is_some_and(|plugin| plugin.enabled));
    let saved = fs::read_to_string(&config).expect("read settings");
    assert!(saved.contains("my-plugin"), "settings: {saved}");

    // Enable the action plugin independently of the DSP chain; state persists.
    core.set_plugin_enabled("album-cover-finder", true)
        .expect("enable builtin action plugin");
    assert!(core.cover_finder_enabled());
    assert!(core
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "album-cover-finder")
        .is_some_and(|plugin| plugin.enabled));
    let saved = fs::read_to_string(&config).expect("read settings after action enable");
    assert!(saved.contains("actionPluginsEnabled"), "settings: {saved}");
    assert!(saved.contains("album-cover-finder"), "settings: {saved}");
    // An action plugin must not be treated as a WASM DSP instance.
    assert!(!core
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "album-cover-finder")
        .is_some_and(|plugin| !plugin.params.is_empty()));

    // Enabled state survives a restart.
    drop(core);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen with plugin");
    assert!(reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "my-plugin")
        .is_some_and(|plugin| plugin.enabled));
    assert!(reopened.cover_finder_enabled());

    // ---- DSP parameters: defaults, clamping, live update, persistence ----
    let dsp = reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-warmth")
        .cloned()
        .expect("builtin dsp listed");
    assert_eq!(dsp.params.len(), 2);
    assert_eq!(dsp.params[0].id, "drive");
    assert_eq!(dsp.params[0].value, 1.8);
    assert_eq!(dsp.params[1].id, "mix");

    // Out-of-range values are clamped to the manifest range and stored.
    reopened
        .set_plugin_param("example-warmth", "drive", 99.0)
        .expect("clamp drive param");
    let clamped = reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-warmth")
        .and_then(|plugin| plugin.params.iter().find(|param| param.id == "drive"))
        .map(|param| param.value)
        .expect("drive param");
    assert_eq!(clamped, 4.0, "drive clamped to max");

    // Unknown param/plugin ids are rejected; visualizers have no params.
    assert!(reopened.set_plugin_param("example-warmth", "nope", 1.0).is_err());
    assert!(reopened.set_plugin_param("missing-plugin", "drive", 1.0).is_err());
    assert!(reopened.set_plugin_param("example-rings", "drive", 1.0).is_err());

    // Enable the builtin DSP and push a live parameter update into the chain.
    reopened
        .set_plugin_enabled("example-warmth", true)
        .expect("enable builtin dsp");
    reopened
        .set_plugin_param("example-warmth", "mix", 0.25)
        .expect("live param update");
    let stereo = reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-warmth")
        .cloned()
        .expect("builtin dsp");
    let mix = stereo
        .params
        .iter()
        .find(|param| param.id == "mix")
        .map(|param| param.value)
        .unwrap_or(-1.0);
    assert_eq!(mix, 0.25);
    let saved = fs::read_to_string(&config).expect("read settings with params");
    assert!(saved.contains("pluginParams"), "settings: {saved}");
    assert!(saved.contains("\"example-warmth\""), "settings: {saved}");

    // ---- Visualizer plugins: builtin + user, single active, script loading ----
    let rings = reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-rings")
        .cloned()
        .expect("builtin visualizer listed");
    assert_eq!(rings.kind, "visualizer");
    assert!(!rings.enabled);

    reopened
        .set_plugin_enabled("example-rings", true)
        .expect("activate builtin visualizer");
    assert_eq!(
        reopened.state().active_visualizer.as_deref(),
        Some("example-rings")
    );
    assert!(reopened
        .get_visualizer_script("example-rings")
        .expect("visualizer script")
        .contains("onFrame"));

    let viz_dir = root.join("config").join("plugins").join("my-viz");
    fs::create_dir_all(&viz_dir).expect("create user visualizer dir");
    fs::write(
        viz_dir.join("plugin.json"),
        r#"{ "abiVersion": 1, "id": "my-viz", "name": "My Viz", "version": "1.0.0", "kind": "visualizer", "entry": "visualizer.js" }"#,
    )
    .expect("write visualizer manifest");
    fs::write(
        viz_dir.join("visualizer.js"),
        "function onFrame(data) { return []; }",
    )
    .expect("write visualizer.js");

    assert!(reopened
        .state()
        .plugins
        .iter()
        .any(|plugin| plugin.id == "my-viz" && plugin.kind == "visualizer"));
    reopened
        .set_plugin_enabled("my-viz", true)
        .expect("activate user visualizer");
    let state = reopened.state();
    assert_eq!(state.active_visualizer.as_deref(), Some("my-viz"));
    assert!(!state
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-rings")
        .is_some_and(|plugin| plugin.enabled));
    assert_eq!(
        reopened.get_visualizer_script("my-viz").expect("user script"),
        "function onFrame(data) { return []; }"
    );
    reopened
        .set_plugin_enabled("my-viz", false)
        .expect("deactivate visualizer");
    assert_eq!(reopened.state().active_visualizer, None);
    // DSP chain is untouched by visualizer toggling and still enabled.
    assert!(reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "example-warmth")
        .is_some_and(|plugin| plugin.enabled));

    // Disabling removes it from the chain and persists.
    reopened
        .set_plugin_enabled("my-plugin", false)
        .expect("disable user plugin");
    assert!(!reopened
        .state()
        .plugins
        .iter()
        .find(|plugin| plugin.id == "my-plugin")
        .is_some_and(|plugin| plugin.enabled));
    let saved = fs::read_to_string(&config).expect("read settings after disable");
    assert!(!saved.contains("my-plugin"), "settings: {saved}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn save_user_skin_roundtrip_and_validation() {
    let root = std::env::temp_dir().join(format!(
        "momsory-skin-save-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let mut core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");

    // Start from the hidden Modern template, give it a fresh id, and save via the skin maker API.
    let bundle = core
        .get_skin_bundle_for("modern")
        .expect("modern template bundle")
        .expect("modern template present");
    let assets: std::collections::HashMap<String, String> = bundle.assets.into_iter().collect();
    let mut value: serde_json::Value =
        serde_json::from_str(skin_core::builtin::MODERN_TEMPLATE_JSON).expect("template json");
    value["id"] = serde_json::json!("made-skin");
    value["name"] = serde_json::json!("Made In Editor");
    value["chrome"] = serde_json::json!("odyssey");
    let skin_json = serde_json::to_string_pretty(&value).expect("serialize draft");

    let saved = core
        .save_user_skin(&skin_json, &assets)
        .expect("save user skin");
    assert_eq!(saved.id, "made-skin");
    assert_eq!(saved.name, "Made In Editor");
    assert!(!saved.built_in);

    // Files landed in <config>/skins/made-skin/.
    let dir = root.join("config").join("skins").join("made-skin");
    assert!(dir.join("skin.json").is_file());
    assert!(dir.join("assets").join("card-bg.svg").is_file());

    // Listed, loadable and activatable.
    let state = core.state();
    assert!(state
        .skins
        .iter()
        .any(|skin| skin.id == "made-skin" && !skin.built_in));
    core.set_skin("made-skin").expect("activate saved skin");
    let loaded = core
        .get_skin_bundle()
        .expect("bundle query")
        .expect("saved bundle");
    assert_eq!(loaded.id, "made-skin");
    assert_eq!(loaded.skin.name, "Made In Editor");
    assert!(loaded.skin.responsive, "responsive defaults to true through save/load");
    assert_eq!(loaded.skin.chrome.as_deref(), Some("odyssey"), "chrome preset survives save/load");

    // Reserved ids and unknown chrome presets are rejected.
    let reserved = skin_json.replace("\"made-skin\"", "\"modern\"");
    assert!(core.save_user_skin(&reserved, &assets).is_err());
    let default_id = skin_json.replace("\"made-skin\"", "\"default\"");
    assert!(core.save_user_skin(&default_id, &assets).is_err());
    let bad_chrome = skin_json
        .replace("\"made-skin\"", "\"bad-chrome-skin\"")
        .replace("\"odyssey\"", "\"neon\"");
    assert!(core.save_user_skin(&bad_chrome, &assets).is_err());
    assert!(!root.join("config").join("skins").join("bad-chrome-skin").exists());

    // Missing asset data is rejected before writing anything.
    let missing_json = skin_json.replace("made-skin", "missing-asset-skin");
    let empty_assets = std::collections::HashMap::new();
    assert!(core.save_user_skin(&missing_json, &empty_assets).is_err());
    assert!(!root
        .join("config")
        .join("skins")
        .join("missing-asset-skin")
        .exists());

    // Invalid manifest (unknown binding) is rejected without creating files.
    let bad_json = skin_json
        .replace("made-skin", "bad-skin")
        .replace("track.title", "track.nope");
    assert!(core.save_user_skin(&bad_json, &assets).is_err());
    assert!(!root.join("config").join("skins").join("bad-skin").exists());

    // Overwriting an existing user skin updates it.
    let renamed = skin_json.replace("Made In Editor", "Made In Editor v2");
    let saved_again = core
        .save_user_skin(&renamed, &assets)
        .expect("overwrite user skin");
    assert_eq!(saved_again.name, "Made In Editor v2");
    assert_eq!(
        core.get_skin_bundle_for("made-skin")
            .expect("query")
            .expect("present")
            .skin
            .name,
        "Made In Editor v2"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn skins_dir_override_and_delete_user_skin_to_recycle_bin() {
    let root = std::env::temp_dir().join(format!(
        "momsory-skin-delete-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let appdata = root.join("appdata");
    let exe_dir = root.join("exe");
    let skins_dir = exe_dir.join("skins");
    let config = appdata.join("settings.json");
    let mut core = AppCore::new_deferred_with_storage_and_skins(
        Some(config.clone()),
        Some(appdata.clone()),
        false,
        Some(skins_dir.clone()),
    )
    .expect("core with explicit skins dir");

    let bundle = core
        .get_skin_bundle_for("modern")
        .expect("modern template bundle")
        .expect("modern template present");
    let assets: std::collections::HashMap<String, String> = bundle.assets.into_iter().collect();
    let mut value: serde_json::Value =
        serde_json::from_str(skin_core::builtin::MODERN_TEMPLATE_JSON).expect("template json");
    value["id"] = serde_json::json!("exe-side-skin");
    value["name"] = serde_json::json!("Exe Side Skin");
    let skin_json = serde_json::to_string_pretty(&value).expect("serialize draft");
    let saved = core
        .save_user_skin(&skin_json, &assets)
        .expect("save user skin next to exe");
    assert_eq!(saved.id, "exe-side-skin");
    assert!(skins_dir.join("exe-side-skin").join("skin.json").is_file());
    assert!(
        !appdata.join("skins").join("exe-side-skin").exists(),
        "user skin must not be written under the app-data folder"
    );
    core.set_skin("exe-side-skin").expect("activate user skin");
    assert_eq!(core.state().active_skin, "exe-side-skin");

    // Built-in / unsafe / missing ids are rejected without touching anything.
    assert!(core.delete_user_skin("modern").is_err());
    assert!(core.delete_user_skin("classic-demo").is_err(), "removed Classic is not a user skin");
    assert!(core.delete_user_skin("odyssey").is_err());
    assert!(core.delete_user_skin("default").is_err());
    assert!(core.delete_user_skin("../escape").is_err());
    assert!(core.delete_user_skin("no-such-skin").is_err());
    assert!(skins_dir.join("exe-side-skin").is_dir());

    // Deleting a user skin moves its folder to the Recycle Bin, drops it from
    // the list, and falls back to Modern when it was the active skin.
    assert!(core.delete_user_skin("exe-side-skin").expect("delete user skin"));
    assert!(!skins_dir.join("exe-side-skin").exists());
    let state = core.state();
    assert_eq!(state.active_skin, "default");
    assert!(!state.skins.iter().any(|skin| skin.id == "exe-side-skin"));

    let reopened = AppCore::new_deferred_with_storage_and_skins(
        Some(config.clone()),
        Some(appdata.clone()),
        false,
        Some(skins_dir),
    )
    .expect("reopen core");
    assert_eq!(reopened.state().active_skin, "default");
    let saved_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved_json["skin"], serde_json::json!("default"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn host_accessors_reflect_playback_status_and_position() {
    let root = std::env::temp_dir().join(format!(
        "momsory-host-accessors-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    write_wav(&music.join("long.wav"), 44_100, 2500, 440.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config)).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");

    // Every snapshot gets a strictly increasing sequence number (stale-snapshot guard).
    let first_snapshot = core.state();
    let second_snapshot = core.state();
    assert!(second_snapshot.state_seq > first_snapshot.state_seq);
    assert!(first_snapshot.state_seq > 0);

    // Idle core: stopped and no position.
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);
    assert!(core.current_position_ms().is_none());

    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);
    assert!(
        core.current_position_ms().is_none(),
        "a queued but stopped track has no position"
    );

    core.play_index(0).expect("play");
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);
    let started = Instant::now();
    let mut progressed = false;
    while started.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(40));
        let _ = core.tick();
        if core.current_position_ms().is_some_and(|position| position > 0) {
            progressed = true;
            break;
        }
    }
    assert!(progressed, "position should advance while playing");

    // Paused: status flips and the position stops advancing.
    core.toggle_pause().expect("pause");
    assert_eq!(core.playback_status(), PlaybackStatus::Paused);
    let paused_at = core
        .current_position_ms()
        .expect("paused core keeps its position");
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        core.current_position_ms(),
        Some(paused_at),
        "position should stay frozen while paused"
    );

    core.stop().expect("stop");
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);
    assert!(core.current_position_ms().is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rescan_sources_reconciles_files_and_playback() {
    let root = std::env::temp_dir().join(format!(
        "momsory-rescan-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    write_wav(&music.join("keep.wav"), 44_100, 3000, 440.0);
    write_wav(&music.join("gone.wav"), 44_100, 500, 550.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config)).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    let initial = core.state();
    assert_eq!(initial.queue.len(), 2);
    assert_eq!(initial.queue[0].file_name, "gone.wav");
    assert_eq!(initial.queue[1].file_name, "keep.wav");
    assert!(initial.queue[1].cover_path.is_none());

    // Play "keep.wav" (index 1); an unchanged folder is a no-op.
    core.play_index(1).expect("play keep.wav");
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);
    let unchanged = core.rescan_sources();
    assert!(!unchanged.changed);
    assert_eq!(unchanged.added, 0);
    assert_eq!(unchanged.removed, 0);
    assert_eq!(unchanged.updated, 0);
    assert_eq!(core.state().current_index, Some(1));

    // Remove "gone.wav", add "new.wav" and a folder cover while playing.
    fs::remove_file(music.join("gone.wav")).expect("remove gone.wav");
    write_wav(&music.join("new.wav"), 44_100, 400, 660.0);
    fs::write(music.join("cover.png"), b"\x89PNG\r\n\x1a\nfake-cover").expect("write cover");
    let summary = core.rescan_sources();
    assert!(summary.changed);
    assert_eq!(summary.added, 1);
    assert_eq!(summary.removed, 1);
    assert_eq!(summary.updated, 1, "keep.wav picked up the new folder cover");
    let after = core.state();
    assert_eq!(after.queue.len(), 2);
    // Existing track keeps its slot, the new file is appended, order is saved.
    assert_eq!(after.queue[0].file_name, "keep.wav");
    assert_eq!(after.queue[1].file_name, "new.wav");
    assert!(after.queue[0]
        .cover_path
        .as_deref()
        .is_some_and(|path| path.ends_with("cover.png")));
    assert_eq!(after.current_index, Some(0));
    assert_eq!(
        after.current_track.as_ref().map(|track| track.file_name.as_str()),
        Some("keep.wav")
    );
    assert_eq!(
        after.status,
        PlaybackStatus::Playing,
        "playback continues across the rescan"
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("config").join("settings.json")).expect("read settings"))
            .expect("settings json");
    let order = saved["trackOrder"].as_array().expect("trackOrder saved");
    assert_eq!(order.len(), 2);
    assert!(order[1].as_str().expect("path").ends_with("new.wav"));

    // Removing the currently playing file stops playback and drops the track.
    fs::remove_file(music.join("keep.wav")).expect("remove playing file");
    let summary = core.rescan_sources();
    assert!(summary.changed);
    assert_eq!(summary.removed, 1);
    let after = core.state();
    assert_eq!(after.queue.len(), 1);
    assert_eq!(after.queue[0].file_name, "new.wav");
    assert_eq!(after.status, PlaybackStatus::Stopped);
    assert!(after.current_index.is_none());
    assert!(after.current_track.is_none());
    let _ = core.tick();
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);
    assert!(core.current_position_ms().is_none());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_folders_setting_defaults_on_and_persists() {
    let root = std::env::temp_dir().join(format!(
        "momsory-watch-setting-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");

    // Older settings files without `watchFolders` default to watching enabled.
    fs::create_dir_all(root.join("config")).expect("create config dir");
    fs::write(&config, r#"{"volume":0.5,"skin":"default"}"#).expect("write legacy settings");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().watch_folders);

    core.set_watch_folders(false).expect("disable watching");
    assert!(!core.state().watch_folders);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings"))
            .expect("settings json");
    assert_eq!(saved["watchFolders"], serde_json::json!(false));

    let reopened = AppCore::new(Some(config)).expect("reopen core");
    assert!(!reopened.state().watch_folders, "setting persists across restart");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bom_prefixed_settings_json_loads_instead_of_defaults() {
    let root = std::env::temp_dir().join(format!(
        "momsory-bom-settings-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    // A UTF-8 BOM (Notepad / PowerShell -Encoding UTF8) must not make the
    // whole settings file fall back to defaults.
    fs::write(
        &config,
        "\u{feff}{\"volume\":0.5,\"closeToTray\":false,\"watchFolders\":false,\"confirmDelete\":false}",
    )
    .expect("write BOM settings");
    let core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    let state = core.state();
    assert!(!state.close_to_tray, "closeToTray loaded from BOM settings");
    assert!(!state.watch_folders, "watchFolders loaded from BOM settings");
    assert!(!state.confirm_delete, "confirmDelete loaded from BOM settings");
    assert!((state.volume - 0.5).abs() < 1e-3, "volume {}", state.volume);
    drop(core);

    // Saving rewrites the file without a BOM and keeps the loaded values.
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    reopened.set_watch_folders(true).expect("save settings");
    let saved = fs::read_to_string(&config).expect("read settings");
    assert!(!saved.starts_with('\u{feff}'), "saved settings have no BOM");
    let again = AppCore::new(Some(config)).expect("reopen again");
    let state = again.state();
    assert!(state.watch_folders);
    assert!(!state.close_to_tray);
    assert!(!state.confirm_delete);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sqlite_index_caches_metadata_and_invalidates_on_change() {
    let root = std::env::temp_dir().join(format!(
        "momsory-index-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    write_wav(&music.join("alpha.wav"), 44_100, 1000, 440.0);
    write_wav(&music.join("beta.wav"), 44_100, 1200, 550.0);
    let config = root.join("config").join("settings.json");
    let index_path = root.join("config").join("library-index.sqlite3");

    // First run: scans tags and fills the SQLite index.
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    assert!(index_path.is_file(), "index database should be created next to settings.json");
    let state = core.state();
    assert_eq!(state.queue.len(), 2);
    let alpha = state
        .queue
        .iter()
        .find(|track| track.file_name == "alpha.wav")
        .expect("alpha")
        .clone();
    let original_title = alpha.title.clone();
    let original_duration = alpha.duration_ms;
    assert!(original_duration > 800, "duration: {original_duration}");
    let alpha_key = alpha.path.to_lowercase();
    drop(core);

    // Tamper with the cached row (mtime/size untouched): the next start must be
    // served from SQLite instead of re-reading tags.
    {
        let conn = rusqlite::Connection::open(&index_path).expect("open index");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .expect("count rows");
        assert_eq!(count, 2, "one cache row per scanned track");
        let meta_json: String = conn
            .query_row(
                "SELECT meta_json FROM tracks WHERE path_key = ?1",
                [&alpha_key],
                |row| row.get(0),
            )
            .expect("cached alpha row");
        let mut meta: serde_json::Value = serde_json::from_str(&meta_json).expect("meta json");
        assert_eq!(meta["title"], serde_json::json!(original_title));
        meta["title"] = serde_json::json!("Cached Alpha");
        conn.execute(
            "UPDATE tracks SET meta_json = ?1 WHERE path_key = ?2",
            rusqlite::params![meta.to_string(), &alpha_key],
        )
        .expect("tamper cache");
    }
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    let cached = reopened
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "alpha.wav")
        .expect("alpha restored from sources")
        .clone();
    assert_eq!(cached.title, "Cached Alpha", "unchanged file must come from the SQLite cache");
    assert_eq!(cached.duration_ms, original_duration);

    // Rewriting the file changes size and mtime -> cache miss -> tags re-read.
    std::thread::sleep(Duration::from_millis(25));
    write_wav(&music.join("alpha.wav"), 44_100, 1800, 440.0);
    let mut refreshed = AppCore::new(Some(config.clone())).expect("reopen core");
    let fresh = refreshed
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "alpha.wav")
        .expect("alpha restored")
        .clone();
    assert_eq!(fresh.title, original_title, "changed file must be re-read from tags");
    assert!(
        fresh.duration_ms > original_duration + 500,
        "duration should grow after rewrite: {} vs {}",
        fresh.duration_ms,
        original_duration
    );
    {
        let conn = rusqlite::Connection::open(&index_path).expect("open index");
        let cached_title: String = conn
            .query_row(
                "SELECT meta_json FROM tracks WHERE path_key = ?1",
                [&alpha_key],
                |row| {
                    let json: String = row.get(0)?;
                    let meta: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
                    Ok(meta["title"].as_str().unwrap_or_default().to_string())
                },
            )
            .expect("refreshed alpha row");
        assert_eq!(cached_title, original_title, "cache row should be refreshed");
    }

    // A full rescan prunes rows for files that disappeared.
    fs::remove_file(music.join("beta.wav")).expect("remove beta");
    let summary = refreshed.rescan_sources();
    assert!(summary.changed);
    assert_eq!(summary.removed, 1);
    assert_eq!(refreshed.state().queue.len(), 1);
    let conn = rusqlite::Connection::open(&index_path).expect("open index");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
        .expect("count rows");
    assert_eq!(count, 1, "stale index row should be pruned by rescan");
    drop(conn);
    drop(refreshed);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn apply_fs_changes_handles_add_modify_delete_covers() {
    let root = std::env::temp_dir().join(format!(
        "momsory-incremental-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    let album = music.join("album");
    write_wav(&music.join("alpha.wav"), 44_100, 20_000, 440.0);
    write_wav(&music.join("beta.wav"), 44_100, 10_000, 550.0);
    write_wav(&album.join("gamma.wav"), 44_100, 800, 660.0);
    let config = root.join("config").join("settings.json");
    let canon = |path: &std::path::Path| fs::canonicalize(path).expect("canonicalize");

    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.relative_path.clone()).collect()
    };
    let initial = names(&core);
    assert_eq!(initial, vec!["album/gamma.wav", "alpha.wav", "beta.wav"]);
    let alpha_index = 1usize;
    core.play_index(alpha_index).expect("play alpha");
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Unrelated text file and an out-of-source event are ignored.
    fs::write(music.join("notes.txt"), b"not audio").expect("write notes");
    let summary = core.apply_fs_changes(&[canon(&music.join("notes.txt"))]);
    assert!(!summary.changed, "unrelated file must be a no-op");
    let outside = root.join("outside.wav");
    write_wav(&outside, 44_100, 300, 300.0);
    let summary = core.apply_fs_changes(&[canon(&outside)]);
    assert!(!summary.changed, "events outside configured sources must be ignored");

    // New audio file: appended in place, playback continues untouched.
    let delta_file = music.join("delta.wav");
    write_wav(&delta_file, 44_100, 500, 660.0);
    let delta_path = canon(&delta_file);
    let summary = core.apply_fs_changes(&[delta_path.clone()]);
    assert_eq!((summary.added, summary.removed, summary.updated), (1, 0, 0));
    assert_eq!(names(&core), vec!["album/gamma.wav", "alpha.wav", "beta.wav", "delta.wav"]);
    assert_eq!(core.state().current_index, Some(alpha_index));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);
    let short_delta_ms = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "delta.wav")
        .expect("delta")
        .duration_ms;

    // Cover added at the source root: every track (including inherited ones) refreshes.
    let root_cover = music.join("cover.png");
    fs::write(&root_cover, b"\x89PNG\r\n\x1a\nfake-cover").expect("write root cover");
    let summary = core.apply_fs_changes(&[canon(&root_cover)]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 0, 4));
    for track in core.state().queue {
        let cover = track.cover_path.expect("root cover inherited");
        assert!(cover.ends_with("cover.png"), "cover: {cover}");
        assert!(!cover.contains("album"), "root cover expected, got {cover}");
    }
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Cover added in a subfolder: only that subtree switches to the nearer cover.
    let album_cover = album.join("cover.png");
    fs::write(&album_cover, b"\x89PNG\r\n\x1a\nfake-album-cover").expect("write album cover");
    let summary = core.apply_fs_changes(&[canon(&album_cover)]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 0, 1));
    let gamma_cover = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "gamma.wav")
        .and_then(|track| track.cover_path.clone())
        .expect("gamma cover");
    assert!(gamma_cover.contains("album") && gamma_cover.ends_with("cover.png"), "{gamma_cover}");
    let alpha_cover = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "alpha.wav")
        .and_then(|track| track.cover_path.clone())
        .expect("alpha cover");
    assert!(!alpha_cover.contains("album"), "{alpha_cover}");

    // Removing the album cover falls back to the inherited root cover.
    let removed_cover = canon(&album_cover);
    fs::remove_file(&album_cover).expect("remove album cover");
    let summary = core.apply_fs_changes(&[removed_cover]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 0, 1));
    let gamma_cover = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "gamma.wav")
        .and_then(|track| track.cover_path.clone())
        .expect("gamma fallback cover");
    assert_eq!(
        gamma_cover,
        root_cover.canonicalize().unwrap().to_string_lossy().to_string()
    );

    // Modified audio file (new size/mtime): refreshed in place, same position.
    std::thread::sleep(Duration::from_millis(25));
    write_wav(&delta_file, 44_100, 2500, 660.0);
    let summary = core.apply_fs_changes(&[delta_path.clone()]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 0, 1));
    assert_eq!(names(&core), vec!["album/gamma.wav", "alpha.wav", "beta.wav", "delta.wav"]);
    let long_delta_ms = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "delta.wav")
        .expect("delta")
        .duration_ms;
    assert!(
        long_delta_ms > short_delta_ms + 1000,
        "modified file should be re-read: {short_delta_ms} -> {long_delta_ms}"
    );
    assert_eq!(core.state().current_index, Some(alpha_index));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Deleting a non-playing track keeps the current playback and shifts indices.
    let beta_path = canon(&music.join("beta.wav"));
    fs::remove_file(music.join("beta.wav")).expect("remove beta");
    let summary = core.apply_fs_changes(&[beta_path]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 1, 0));
    assert_eq!(names(&core), vec!["album/gamma.wav", "alpha.wav", "delta.wav"]);
    assert_eq!(core.state().current_index, Some(alpha_index));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Rename (old missing path + new existing path in one batch): remove + append.
    let epsilon_file = music.join("epsilon.wav");
    fs::rename(&delta_file, &epsilon_file).expect("rename delta -> epsilon");
    let summary = core.apply_fs_changes(&[delta_path.clone(), canon(&epsilon_file)]);
    assert_eq!((summary.added, summary.removed, summary.updated), (1, 1, 0));
    assert_eq!(names(&core), vec!["album/gamma.wav", "alpha.wav", "epsilon.wav"]);
    assert_eq!(core.state().current_index, Some(alpha_index));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Single-file source: cover changes in its parent folder apply only to it.
    let single_dir = root.join("single");
    let one_file = single_dir.join("one.wav");
    write_wav(&one_file, 44_100, 1500, 440.0);
    core.add_paths(&[one_file.to_string_lossy().to_string()])
        .expect("add single file source");
    assert_eq!(
        names(&core),
        vec!["album/gamma.wav", "alpha.wav", "epsilon.wav", "one.wav"]
    );
    let single_cover = single_dir.join("cover.png");
    fs::write(&single_cover, b"\x89PNG\r\n\x1a\nfake-single-cover").expect("write single cover");
    let summary = core.apply_fs_changes(&[canon(&single_cover)]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 0, 1));
    let one_cover = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "one.wav")
        .and_then(|track| track.cover_path.clone())
        .expect("single cover");
    assert!(one_cover.contains("single") && one_cover.ends_with("cover.png"), "{one_cover}");
    let alpha_cover = core
        .state()
        .queue
        .iter()
        .find(|track| track.file_name == "alpha.wav")
        .and_then(|track| track.cover_path.clone())
        .expect("alpha cover");
    assert_eq!(
        alpha_cover,
        root_cover.canonicalize().unwrap().to_string_lossy().to_string(),
        "unrelated tracks keep their cover"
    );

    // Deleting the currently playing file stops playback and drops the track.
    let alpha_path = canon(&music.join("alpha.wav"));
    fs::remove_file(music.join("alpha.wav")).expect("remove playing alpha");
    let summary = core.apply_fs_changes(&[alpha_path.clone()]);
    assert_eq!((summary.added, summary.removed, summary.updated), (0, 1, 0));
    assert_eq!(names(&core), vec!["album/gamma.wav", "epsilon.wav", "one.wav"]);
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);
    assert!(core.state().current_index.is_none());
    let _ = core.tick();
    assert!(core.current_position_ms().is_none());

    // Order is persisted so a restart restores the same queue.
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    let order = saved["trackOrder"].as_array().expect("trackOrder");
    assert_eq!(order.len(), 3);
    assert!(order[1].as_str().expect("path").ends_with("epsilon.wav"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn folder_add_and_rename_keep_current_index() {
    let root = std::env::temp_dir().join(format!(
        "momsory-folder-rename-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    write_wav(&music.join("alpha.wav"), 44_100, 20_000, 440.0);
    write_wav(&music.join("gamma.wav"), 44_100, 20_000, 660.0);
    let config = root.join("config").join("settings.json");
    let canon = |path: &std::path::Path| fs::canonicalize(path).expect("canonicalize");

    let mut core = AppCore::new(Some(config)).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    core.play_index(0).expect("play alpha");
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.relative_path.clone()).collect()
    };
    assert_eq!(names(&core), vec!["alpha.wav", "gamma.wav"]);
    assert_eq!(core.state().current_index, Some(0));

    // New subfolder + audio file (dir event unknown -> recursive scan).
    let sub = music.join("sub");
    write_wav(&sub.join("song.wav"), 44_100, 20_000, 550.0);
    let summary = core.apply_fs_changes(&[canon(&sub), canon(&sub.join("song.wav"))]);
    assert_eq!((summary.added, summary.removed, summary.updated), (1, 0, 0));
    assert_eq!(names(&core), vec!["alpha.wav", "gamma.wav", "sub/song.wav"]);
    assert_eq!(core.state().current_index, Some(0), "playing track must not shift");

    // Rename the folder: old dir/child missing, new dir/child present.
    let renamed = music.join("renamed");
    fs::rename(&sub, &renamed).expect("rename folder");
    let old_song = canon(&music).join("sub").join("song.wav");
    let new_song = canon(&renamed).join("song.wav");
    let summary = core.apply_fs_changes(&[
        canon(&music).join("sub"),
        old_song,
        canon(&renamed),
        new_song,
    ]);
    assert_eq!((summary.added, summary.removed, summary.updated), (1, 1, 0));
    assert_eq!(names(&core), vec!["alpha.wav", "gamma.wav", "renamed/song.wav"]);
    assert_eq!(
        core.state().current_index,
        Some(0),
        "current index must follow the playing track, got: {:?}",
        core.state().current_track.map(|track| track.relative_path)
    );
    assert_eq!(core.state().status, PlaybackStatus::Playing);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn search_queue_and_sort_queue_work_together() {
    let root = std::env::temp_dir().join(format!(
        "momsory-sort-search-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let music = root.join("music");
    write_wav(&music.join("zeta.wav"), 44_100, 30_000, 440.0);
    write_wav(&music.join("alpha.wav"), 44_100, 10_000, 550.0);
    write_wav(&music.join("album").join("beta.wav"), 44_100, 20_000, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let titles = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.title.clone()).collect()
    };

    // Initial scan order: album/beta.wav, alpha.wav, zeta.wav. Untagged WAV titles = file stems.
    assert_eq!(names(&core), vec!["beta.wav", "alpha.wav", "zeta.wav"]);
    assert_eq!(titles(&core), vec!["beta", "alpha", "zeta"]);

    // Advanced search returns matching queue indices in queue order.
    assert_eq!(core.search_queue("alpha"), vec![1]);
    // Untagged WAVs have no album tag, so album: matches nothing while folder: matches the folder.
    assert_eq!(core.search_queue("album:album"), Vec::<usize>::new());
    assert_eq!(core.search_queue("folder:album"), vec![0]);
    assert_eq!(core.search_queue("ext:wav -file:zeta"), vec![0, 1]);
    assert_eq!(core.search_queue("ext:mp3"), Vec::<usize>::new());
    assert_eq!(core.search_queue("file:alpha"), vec![1]);
    assert_eq!(core.search_queue("artist:pink"), Vec::<usize>::new());
    assert_eq!(core.search_queue("\"beta\" -folder:album"), Vec::<usize>::new());
    assert_eq!(core.search_queue("\"beta\" -folder:other"), vec![0]);
    assert_eq!(core.search_queue(""), vec![0, 1, 2]);

    // Play alpha (index 1); sorting keeps playback on it and search follows the new order.
    core.play_index(1).expect("play alpha");
    core.sort_queue(SortKey::Title, false).expect("sort title asc");
    assert_eq!(titles(&core), vec!["alpha", "beta", "zeta"]);
    assert_eq!(core.state().current_index, Some(0));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);
    assert_eq!(core.search_queue("alpha"), vec![0]);
    assert_eq!(core.search_queue("folder:album"), vec![1]);

    core.sort_queue(SortKey::Title, true).expect("sort title desc");
    assert_eq!(titles(&core), vec!["zeta", "beta", "alpha"]);
    assert_eq!(core.state().current_index, Some(2));
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    core.sort_queue(SortKey::Duration, false).expect("sort duration asc");
    assert_eq!(titles(&core), vec!["alpha", "beta", "zeta"]);
    assert_eq!(core.state().current_index, Some(0));
    core.sort_queue(SortKey::Duration, true).expect("sort duration desc");
    assert_eq!(titles(&core), vec!["zeta", "beta", "alpha"]);
    assert_eq!(core.state().current_index, Some(2));

    core.sort_queue(SortKey::FileName, false).expect("sort filename asc");
    assert_eq!(names(&core), vec!["alpha.wav", "beta.wav", "zeta.wav"]);
    assert_eq!(core.state().current_index, Some(0));

    // All artists are missing: stable sort keeps the existing relative order.
    core.sort_queue(SortKey::Artist, false).expect("sort artist");
    assert_eq!(names(&core), vec!["alpha.wav", "beta.wav", "zeta.wav"]);

    // Order is persisted so a restart restores the sorted queue.
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    let order = saved["trackOrder"].as_array().expect("trackOrder");
    assert_eq!(order.len(), 3);
    assert!(order[0].as_str().expect("path").ends_with("alpha.wav"));
    assert!(order[2].as_str().expect("path").ends_with("zeta.wav"));

    // A paused current track also stays current across a sort.
    core.toggle_pause().expect("pause");
    core.sort_queue(SortKey::Title, true).expect("sort while paused");
    assert_eq!(titles(&core), vec!["zeta", "beta", "alpha"]);
    assert_eq!(core.playback_status(), PlaybackStatus::Paused);
    assert_eq!(core.state().current_index, Some(2));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smart_playlist_rename_validates_collisions_and_persists() {
    let root = std::env::temp_dir().join(format!(
        "momsory-smart-rename-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.save_smart_playlist("Rock 90s", "folder:rock")
        .expect("save rock");
    core.save_smart_playlist("Chill", "folder:chill")
        .expect("save chill");

    // Unknown old name, empty/too long new names and collisions are rejected.
    assert!(core.rename_smart_playlist("Missing", "New").is_err());
    assert!(core.rename_smart_playlist("Rock 90s", "   ").is_err());
    assert!(core
        .rename_smart_playlist("Rock 90s", &"x".repeat(41))
        .is_err());
    assert!(core.rename_smart_playlist("Rock 90s", "chill").is_err());
    assert_eq!(core.state().smart_playlists.len(), 2);

    // Renaming keeps the query and position; only the name changes.
    let renamed = core
        .rename_smart_playlist("Rock 90s", "  Classic Rock  ")
        .expect("rename");
    assert_eq!(
        renamed,
        vec![
            SmartPlaylist {
                name: "Classic Rock".to_string(),
                query: "folder:rock".to_string(),
            },
            SmartPlaylist {
                name: "Chill".to_string(),
                query: "folder:chill".to_string(),
            },
        ]
    );
    assert_eq!(core.state().smart_playlists, renamed);
    // Case-only rename updates the stored casing.
    let recased = core
        .rename_smart_playlist("classic rock", "classic rock")
        .expect("recase");
    assert_eq!(recased[0].name, "classic rock");
    // Saving with an existing name still overwrites its query.
    let overwritten = core
        .save_smart_playlist("CHILL", "artist:chill -ext:mid")
        .expect("overwrite");
    assert_eq!(overwritten[1].query, "artist:chill -ext:mid");

    // Persisted names/queries survive a restart.
    let reopened = AppCore::new(Some(config)).expect("reopen");
    assert_eq!(
        reopened.state().smart_playlists,
        vec![
            SmartPlaylist {
                name: "classic rock".to_string(),
                query: "folder:rock".to_string(),
            },
            SmartPlaylist {
                name: "CHILL".to_string(),
                query: "artist:chill -ext:mid".to_string(),
            },
        ]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn smart_playlists_save_overwrite_delete_and_persist() {
    let root = std::env::temp_dir().join(format!(
        "momsory-smart-playlist-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().smart_playlists.is_empty());

    // Validation: empty/blank name or query (or a query with no search terms) is rejected.
    assert!(core.save_smart_playlist("", "folder:rock").is_err());
    assert!(core.save_smart_playlist("   ", "folder:rock").is_err());
    assert!(core.save_smart_playlist("Empty", "   ").is_err());
    assert!(core.save_smart_playlist("Empty", "\"\"").is_err());
    assert!(core.save_smart_playlist(&"x".repeat(41), "folder:rock").is_err());
    assert!(core.state().smart_playlists.is_empty());

    let saved = core
        .save_smart_playlist("Rock 90s", "  folder:rock -title:live  ")
        .expect("save smart playlist");
    assert_eq!(
        saved,
        vec![SmartPlaylist {
            name: "Rock 90s".to_string(),
            query: "folder:rock -title:live".to_string(),
        }]
    );
    assert_eq!(core.state().smart_playlists, saved);

    // Same name (case-insensitive) overwrites in place instead of duplicating.
    let saved = core
        .save_smart_playlist("rock 90s", "ext:flac")
        .expect("overwrite by name");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "rock 90s");
    assert_eq!(saved[0].query, "ext:flac");
    let saved = core
        .save_smart_playlist("Rock 90s", "folder:rock -title:live")
        .expect("overwrite again");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "Rock 90s");

    let saved = core
        .save_smart_playlist("Chill", "artist:\"pink floyd\"")
        .expect("second smart playlist");
    assert_eq!(saved.len(), 2);
    let settings_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(settings_json["smartPlaylists"][0]["name"], "Rock 90s");
    assert_eq!(settings_json["smartPlaylists"][1]["query"], "artist:\"pink floyd\"");

    // Persists across restart.
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().smart_playlists.len(), 2);
    assert_eq!(reopened.state().smart_playlists[1].name, "Chill");

    // Delete is case-insensitive; deleting an unknown name is a no-op.
    reopened.delete_smart_playlist("chill").expect("delete");
    assert_eq!(reopened.state().smart_playlists.len(), 1);
    assert_eq!(reopened.state().smart_playlists[0].name, "Rock 90s");
    reopened
        .delete_smart_playlist("does-not-exist")
        .expect("noop delete");
    assert_eq!(reopened.state().smart_playlists.len(), 1);

    // Limit: 20 entries total; overwriting an existing entry still works at the limit.
    for n in 2..=20 {
        reopened
            .save_smart_playlist(&format!("Mix {n}"), &format!("folder:folder-{n}"))
            .expect("within limit");
    }
    assert_eq!(reopened.state().smart_playlists.len(), 20);
    assert!(reopened.save_smart_playlist("Overflow", "folder:x").is_err());
    reopened
        .save_smart_playlist("Mix 20", "folder:updated")
        .expect("overwrite at limit");
    assert_eq!(reopened.state().smart_playlists.len(), 20);
    assert_eq!(reopened.state().smart_playlists[19].query, "folder:updated");

    // Saved queries are usable with the search engine (empty queue -> no matches).
    let query = reopened.state().smart_playlists[19].query.clone();
    assert_eq!(reopened.search_queue(&query), Vec::<usize>::new());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m3u_history_remembers_saved_and_opened_files_and_prunes_missing() {
    fn m3u_names(core: &AppCore) -> Vec<String> {
        core.state()
            .m3u_paths
            .iter()
            .filter_map(|path| {
                Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
            })
            .collect()
    }

    let root = unique_root("m3u-history-test");
    let music = root.join("music");
    write_wav(&music.join("one.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("two.wav"), 44_100, 300, 550.0);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(config.parent().expect("config parent")).expect("create config dir");
    fs::create_dir_all(root.join("imports")).expect("create imports dir");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    assert!(core.state().m3u_paths.is_empty());
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music");

    // Saving remembers the file path; saving another prepends it; overwriting
    // the same path dedupes and moves it back to the front.
    let save_a = root.join("lists").join("save-a.m3u");
    let save_b = root.join("other").join("save-b.m3u");
    core.export_m3u(save_a.to_str().unwrap())
        .expect("export save-a");
    assert_eq!(m3u_names(&core), vec!["save-a.m3u"]);
    assert!(
        Path::new(&core.state().m3u_paths[0]).is_file(),
        "remembered path should be an absolute existing file"
    );
    assert!(
        !core.state().m3u_paths[0].starts_with(r"\\?\"),
        "verbatim prefix should be stripped: {:?}",
        core.state().m3u_paths
    );

    core.export_m3u(save_b.to_str().unwrap())
        .expect("export save-b");
    assert_eq!(m3u_names(&core), vec!["save-b.m3u", "save-a.m3u"]);
    core.export_m3u(save_a.to_str().unwrap())
        .expect("overwrite save-a");
    assert_eq!(m3u_names(&core), vec!["save-a.m3u", "save-b.m3u"]);

    // Opening an M3U file also registers it at the front.
    let open_path = root.join("imports").join("open.m3u");
    fs::write(
        &open_path,
        format!(
            "#EXTM3U\n#EXTINF:1,One\n{}\n",
            music.join("one.wav").to_string_lossy()
        ),
    )
    .expect("write open m3u");
    core.import_m3u(open_path.to_str().unwrap())
        .expect("import open m3u");
    assert_eq!(
        m3u_names(&core),
        vec!["open.m3u", "save-a.m3u", "save-b.m3u"]
    );

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings"))
            .expect("settings json");
    let saved_paths = saved["m3uPaths"].as_array().expect("m3uPaths array");
    assert_eq!(saved_paths.len(), 3);
    assert_eq!(saved_paths[0].as_str().unwrap(), core.state().m3u_paths[0]);
    assert_eq!(saved_paths[2].as_str().unwrap(), core.state().m3u_paths[2]);

    // Restart keeps the remembered list in order.
    drop(core);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(
        m3u_names(&reopened),
        vec!["open.m3u", "save-a.m3u", "save-b.m3u"]
    );

    // A file removed while the app is running is dropped on the next menu sync
    // and the pruned list is persisted immediately.
    fs::remove_file(&save_b).expect("remove save-b");
    let synced = reopened.sync_m3u_paths();
    assert_eq!(
        synced,
        reopened.state().m3u_paths,
        "sync returns the surviving list"
    );
    assert_eq!(m3u_names(&reopened), vec!["open.m3u", "save-a.m3u"]);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read pruned settings"))
            .expect("settings json");
    assert_eq!(
        saved["m3uPaths"].as_array().expect("pruned array").len(),
        2
    );
    let saved_text = saved.to_string();
    assert!(!saved_text.contains("save-b.m3u"), "{saved_text}");
    // Repeating the sync is a no-op.
    assert_eq!(reopened.sync_m3u_paths(), synced);

    // Failed opens (empty / missing files) do not register anything.
    let empty_path = root.join("imports").join("empty.m3u");
    fs::write(&empty_path, "#EXTM3U\n").expect("write empty m3u");
    assert!(reopened.import_m3u(empty_path.to_str().unwrap()).is_err());
    assert!(reopened
        .import_m3u(root.join("imports").join("missing.m3u").to_str().unwrap())
        .is_err());
    assert_eq!(m3u_names(&reopened), vec!["open.m3u", "save-a.m3u"]);

    // Missing files are also pruned on startup (including after a crash before
    // the menu could be opened).
    let save_c = root.join("lists").join("save-c.m3u");
    reopened
        .export_m3u(save_c.to_str().unwrap())
        .expect("export save-c");
    assert_eq!(
        m3u_names(&reopened),
        vec!["save-c.m3u", "open.m3u", "save-a.m3u"]
    );
    fs::remove_file(&save_c).expect("remove save-c");
    drop(reopened);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen after prune");
    assert_eq!(m3u_names(&reopened), vec!["open.m3u", "save-a.m3u"]);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read startup-pruned"))
            .expect("settings json");
    assert_eq!(saved["m3uPaths"].as_array().expect("array").len(), 2);
    assert!(!saved.to_string().contains("save-c.m3u"));

    // Removing every remembered file leaves an empty list in state and settings.
    fs::remove_file(&open_path).expect("remove open");
    fs::remove_file(&save_a).expect("remove save-a");
    assert!(reopened.sync_m3u_paths().is_empty());
    assert!(reopened.state().m3u_paths.is_empty());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read empty settings"))
            .expect("settings json");
    assert!(saved["m3uPaths"].as_array().expect("array").is_empty());

    let _ = fs::remove_dir_all(&root);
}

fn unique_root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "momsory-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ))
}

#[test]
fn background_initial_scan_fills_queue_after_worker_scan() {
    let root = unique_root("bgscan-test");
    let music = root.join("music");
    write_wav(&music.join("one.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("two.wav"), 44_100, 300, 550.0);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    fs::write(
        &config,
        serde_json::json!({ "sources": [music.to_string_lossy()], "volume": 0.0 }).to_string(),
    )
    .expect("write settings");

    let mut core = AppCore::new_deferred(Some(config.clone())).expect("deferred core");
    let initial = core.state();
    assert!(initial.scanning, "deferred core starts in scanning state");
    assert!(initial.queue.is_empty(), "queue stays empty until the worker applies tracks");

    // Off-lock scan (the host runs this on a worker thread).
    let request = core.begin_scan();
    assert_eq!(
        core.state().scan_progress,
        Some(ScanProgress { scanned: 0, total: 0 }),
        "begin_scan resets progress"
    );
    let cancel = AtomicBool::new(false);
    let mut progress: Vec<(usize, usize)> = Vec::new();
    let outcome = app_core::run_background_scan(request.clone(), &cancel, &mut |scanned, total| {
        progress.push((scanned, total));
    });
    assert!(!outcome.cancelled);
    assert_eq!((outcome.scanned, outcome.total), (2, 2));
    assert_eq!(progress, vec![(0, 2), (1, 2), (2, 2)]);
    assert_eq!(outcome.tracks.len(), 2, "worker scanned the configured source");

    // While the worker scans, state snapshots stay available and keep advancing.
    let during = core.state();
    assert!(during.scanning);
    assert!(during.queue.is_empty());
    assert!(during.state_seq > initial.state_seq, "snapshots advance while scanning");

    // Progress updates from the worker are reflected in snapshots (and dirty the state).
    core.set_scan_progress(1, 2);
    let mid = core.state();
    assert_eq!(mid.scan_progress, Some(ScanProgress { scanned: 1, total: 2 }));
    let tick_mid = core.tick();
    let mid_emitted = tick_mid.state.expect("progress update marks state dirty");
    assert_eq!(mid_emitted.scan_progress, Some(ScanProgress { scanned: 1, total: 2 }));
    assert_eq!(mid_emitted.queue.len(), 0, "queue still empty while scanning");

    let summary = core.finish_background_scan(&request, outcome);
    assert!(summary.changed);
    assert_eq!(summary.added, 2);
    let tick = core.tick();
    let emitted = tick.state.expect("finish marks state dirty so the host emits it");
    assert!(!emitted.scanning, "scanning clears in the emitted snapshot");
    assert_eq!(emitted.scan_progress, None, "progress clears when the scan finishes");
    assert_eq!(emitted.queue.len(), 2);
    assert_eq!(emitted.queue[0].file_name, "one.wav");
    assert_eq!(emitted.queue[1].file_name, "two.wav");
    assert!(emitted.state_seq > during.state_seq);
    assert_eq!(core.playback_status(), PlaybackStatus::Stopped);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_scan_applies_library_changes_made_while_scanning() {
    let root = unique_root("bgscan-change-test");
    let first = root.join("first");
    let second = root.join("second");
    write_wav(&first.join("a.wav"), 44_100, 300, 440.0);
    write_wav(&second.join("b.wav"), 44_100, 300, 550.0);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    fs::write(
        &config,
        serde_json::json!({ "sources": [first.to_string_lossy()], "volume": 0.0 }).to_string(),
    )
    .expect("write settings");

    let mut core = AppCore::new_deferred(Some(config)).expect("deferred core");
    let request = core.begin_scan();
    let cancel = AtomicBool::new(false);
    let stale = app_core::run_background_scan(request.clone(), &cancel, &mut |_, _| {});
    assert_eq!(stale.tracks.len(), 1);

    // While the worker was scanning, the user added another folder.
    core.add_paths(&[second.to_string_lossy().to_string()])
        .expect("add second folder");
    assert!(core.state().scanning, "still scanning until the worker reports back");
    assert_eq!(
        core.state().queue.len(),
        1,
        "interactive add only queues its own folder while the first source is still scanning"
    );
    assert_eq!(core.state().queue[0].file_name, "b.wav");

    // Applying the stale worker result must not drop the new folder: the core
    // notices the config changed and reconciles with a full rescan instead.
    let summary = core.finish_background_scan(&request, stale);
    assert!(summary.changed);
    let ready = core.state();
    assert!(!ready.scanning);
    assert_eq!(ready.queue.len(), 2);
    let names: Vec<&str> = ready.queue.iter().map(|track| track.file_name.as_str()).collect();
    assert!(names.contains(&"a.wav") && names.contains(&"b.wav"), "names: {names:?}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_scan_of_empty_library_clears_scanning() {
    let root = unique_root("bgscan-empty-test");
    let config = root.join("config").join("settings.json");

    let mut core = AppCore::new_deferred(Some(config)).expect("deferred core");
    assert!(core.state().scanning);
    let request = core.begin_scan();
    let cancel = AtomicBool::new(false);
    let mut progress: Vec<(usize, usize)> = Vec::new();
    let outcome = app_core::run_background_scan(request.clone(), &cancel, &mut |scanned, total| {
        progress.push((scanned, total));
    });
    assert_eq!(progress, vec![(0, 0)], "empty library reports only the initial tick");
    assert!(outcome.tracks.is_empty());
    let summary = core.finish_background_scan(&request, outcome);
    assert!(!summary.changed, "empty queue stays empty");

    // Even an unchanged (empty) library must emit a snapshot so the loading
    // state clears in the UI.
    let tick = core.tick();
    let emitted = tick.state.expect("unchanged scan still emits state");
    assert!(!emitted.scanning);
    assert_eq!(emitted.scan_progress, None);
    assert!(emitted.queue.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_scan_reports_progress_and_honors_cancel() {
    let root = unique_root("bgscan-cancel-test");
    let music = root.join("music");
    for album in 0..3 {
        for n in 0..4 {
            write_wav(
                &music.join(format!("album-{album}")).join(format!("track-{n}.wav")),
                44_100,
                200,
                440.0,
            );
        }
    }
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    fs::write(
        &config,
        serde_json::json!({ "sources": [music.to_string_lossy()], "volume": 0.0 }).to_string(),
    )
    .expect("write settings");

    let mut core = AppCore::new_deferred(Some(config)).expect("deferred core");
    let request = core.begin_scan();
    assert_eq!(core.state().scan_progress, Some(ScanProgress { scanned: 0, total: 0 }));

    // The progress callback mirrors the host worker: it records progress on the
    // core and requests cancellation once five files have been ticked.
    let cancel = AtomicBool::new(false);
    let mut ticks: Vec<(usize, usize)> = Vec::new();
    let outcome = {
        let mut report = |scanned: usize, total: usize| {
            ticks.push((scanned, total));
            core.set_scan_progress(scanned, total);
            if scanned >= 5 {
                cancel.store(true, Ordering::SeqCst);
            }
        };
        app_core::run_background_scan(request.clone(), &cancel, &mut report)
    };

    assert!(outcome.cancelled, "scan stops after the cancel flag is set");
    assert_eq!(outcome.total, 12, "total counts every audio file under the sources");
    assert_eq!(outcome.scanned, 5, "cancellation is checked between files");
    assert_eq!(outcome.tracks.len(), 5, "partial tracks up to cancellation are kept");
    assert_eq!(ticks, (0..=5).map(|n| (n, 12)).collect::<Vec<_>>(), "progress ticks: {ticks:?}");
    assert!(core.state().scan_progress.is_some(), "progress stays in state while scanning");
    assert_eq!(
        core.state().scan_progress,
        Some(ScanProgress { scanned: 5, total: 12 }),
        "last reported progress is visible in snapshots"
    );

    // Finishing a cancelled scan applies the partial tracks and clears the
    // loading state without triggering a full rescan.
    let summary = core.finish_background_scan(&request, outcome);
    assert!(summary.changed);
    assert_eq!(summary.added, 5);
    let after_cancel = core.state();
    assert!(!after_cancel.scanning);
    assert_eq!(after_cancel.scan_progress, None);
    assert_eq!(after_cancel.queue.len(), 5, "partial queue applied after cancel");
    let tick = core.tick();
    let emitted = tick.state.expect("cancelled scan emits a snapshot");
    assert!(!emitted.scanning);
    assert_eq!(emitted.queue.len(), 5);

    // A later full scan still finds every track (cancel did not prune the cache).
    let request = core.begin_scan();
    let cancel = AtomicBool::new(false);
    let mut ticks: Vec<(usize, usize)> = Vec::new();
    let outcome = app_core::run_background_scan(request.clone(), &cancel, &mut |scanned, total| {
        ticks.push((scanned, total));
    });
    assert!(!outcome.cancelled);
    assert_eq!((outcome.scanned, outcome.total), (12, 12));
    assert_eq!(ticks.first(), Some(&(0, 12)));
    assert_eq!(ticks.last(), Some(&(12, 12)));
    let summary = core.finish_background_scan(&request, outcome);
    assert_eq!(summary.added, 7, "the remaining 7 tracks are appended");
    let ready = core.state();
    assert!(!ready.scanning);
    assert_eq!(ready.scan_progress, None);
    assert_eq!(ready.queue.len(), 12);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn custom_templates_save_overwrite_delete_and_persist() {
    let root = unique_root("custom-template-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().custom_templates.is_empty());

    let element = serde_json::json!({
        "type": "Container", "id": "my-card", "rect": [5, 6, 200, 80], "radius": 10,
        "children": [
            { "type": "Image", "id": "my-card-bg", "rect": [0, 0, 200, 80], "color": "panel",
              "anchor": ["left", "top", "right", "bottom"] },
            { "type": "Text", "id": "my-card-title", "rect": [8, 8, 184, 20], "bind": "track.title",
              "style": { "color": "text" } }
        ]
    });
    let saved = core.save_custom_template("  My Card  ", &element).expect("save container");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "My Card", "name is trimmed");
    assert_eq!(saved[0].element["type"], "Container");
    assert_eq!(saved[0].element["rect"], serde_json::json!([5.0, 6.0, 200.0, 80.0]));
    assert_eq!(saved[0].element["children"].as_array().map(Vec::len), Some(2));
    assert!(saved[0].element.get("anchor").is_none(), "default anchor is omitted");
    assert_eq!(core.state().custom_templates, saved);
    let tick = core.tick();
    assert!(tick.state.is_some_and(|state| state.custom_templates.len() == 1), "state snapshot carries templates");

    // Overwrite by case-insensitive name with a changed size.
    let updated = serde_json::json!({ "type": "Container", "id": "other", "rect": [0, 0, 220, 90], "children": [] });
    let saved = core.save_custom_template("my card", &updated).expect("overwrite");
    assert_eq!(saved.len(), 1, "case-insensitive overwrite");
    assert_eq!(saved[0].name, "my card");
    assert_eq!(saved[0].element["rect"], serde_json::json!([0.0, 0.0, 220.0, 90.0]));

    // Validation: name, element type and size.
    assert!(core.save_custom_template("   ", &element).is_err(), "empty name");
    assert!(core.save_custom_template(&"가".repeat(41), &element).is_err(), "name over 40 chars");
    assert!(core.save_custom_template("bad\u{0007}name", &element).is_err(), "control char in name");
    let text_element = serde_json::json!({ "type": "Text", "id": "t", "rect": [0, 0, 40, 20] });
    assert!(core.save_custom_template("Text Only", &text_element).is_err(), "non-container rejected");
    assert!(core.save_custom_template("Unknown", &serde_json::json!({ "type": "Nope" })).is_err());
    let tiny = serde_json::json!({ "type": "Container", "id": "c", "rect": [0, 0, 4, 20], "children": [] });
    assert!(core.save_custom_template("Tiny", &tiny).is_err(), "too small");
    let huge = serde_json::json!({ "type": "Container", "id": "c", "rect": [0, 0, 5000, 20], "children": [] });
    assert!(core.save_custom_template("Huge", &huge).is_err(), "too large");
    assert_eq!(core.state().custom_templates.len(), 1, "failed saves do not change the list");

    // Persisted and restored on restart.
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().custom_templates.len(), 1);
    assert_eq!(reopened.state().custom_templates[0].name, "my card");
    assert_eq!(reopened.state().custom_templates[0].element["rect"][2], serde_json::json!(220.0));

    // Limit: 20 entries, overwriting an existing one still works at the limit.
    let mut core = AppCore::new(Some(config.clone())).expect("reopen mutable core");
    for n in 2..=20 {
        let element = serde_json::json!({ "type": "Container", "id": format!("c-{n}"), "rect": [0, 0, 120, 40], "children": [] });
        core.save_custom_template(&format!("Template {n}"), &element).expect("within limit");
    }
    assert_eq!(core.state().custom_templates.len(), 20);
    let overflow = serde_json::json!({ "type": "Container", "id": "over", "rect": [0, 0, 100, 40], "children": [] });
    assert!(core.save_custom_template("Overflow", &overflow).is_err(), "21st template rejected");
    core.save_custom_template("Template 20", &updated).expect("overwrite at limit");
    assert_eq!(core.state().custom_templates.len(), 20);
    assert_eq!(core.state().custom_templates[19].name, "Template 20");
    assert_eq!(core.state().custom_templates[19].element["rect"], serde_json::json!([0.0, 0.0, 220.0, 90.0]));

    // Delete is case-insensitive; deleting a missing name is a no-op.
    let remaining = core.delete_custom_template("MY CARD").expect("delete");
    assert_eq!(remaining.len(), 19);
    assert!(remaining.iter().all(|item| item.name.to_lowercase() != "my card"));
    let remaining = core.delete_custom_template("does-not-exist").expect("noop delete");
    assert_eq!(remaining.len(), 19);
    let persisted: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(persisted["customTemplates"].as_array().map(Vec::len), Some(19));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_and_playlist_views_persist() {
    let root = unique_root("views-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert_eq!(core.state().library_view, LibraryView::List, "default library view");
    assert_eq!(core.state().playlist_view, PlaylistView::List, "default playlist view");
    assert_eq!(core.state().playlist_view, PlaylistView::List, "default playlist view");

    // New library views + the third playlist view round-trip through snapshots and settings.
    core.set_library_view(LibraryView::Grid).expect("grid");
    core.set_playlist_view(PlaylistView::Thumbnail).expect("thumbnail playlist");
    let emitted = core.tick().state.expect("view change marks state dirty");
    assert_eq!(emitted.library_view, LibraryView::Grid);
    assert_eq!(emitted.playlist_view, PlaylistView::Thumbnail);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["libraryView"], "grid");
    assert_eq!(saved["playlistView"], "thumbnail");

    // Restored on restart; every combination serializes with the expected names.
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().library_view, LibraryView::Grid);
    assert_eq!(reopened.state().playlist_view, PlaylistView::Thumbnail);
    reopened.set_library_view(LibraryView::ThumbnailTracks).expect("thumbnail tracks library");
    reopened.set_playlist_view(PlaylistView::Masonry).expect("masonry playlist");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["libraryView"], "thumbnailTracks");
    assert_eq!(saved["playlistView"], "masonry");
    reopened.set_playlist_view(PlaylistView::Gallery).expect("gallery playlist");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["libraryView"], "thumbnailTracks");
    assert_eq!(saved["playlistView"], "gallery");
    let reopened = AppCore::new(Some(config.clone())).expect("reopen again");
    assert_eq!(reopened.state().library_view, LibraryView::ThumbnailTracks);
    assert_eq!(reopened.state().playlist_view, PlaylistView::Gallery);

    // Legacy settings that still contain the removed `"thumbnail"` library
    // view load as `thumbnailTracks` and normalize on the next save.
    fs::write(
        &config,
        r#"{"volume":0.5,"skin":"default","libraryView":"thumbnail"}"#,
    )
    .expect("legacy thumbnail settings");
    let mut legacy_thumb = AppCore::new(Some(config.clone())).expect("legacy thumbnail core");
    assert_eq!(legacy_thumb.state().library_view, LibraryView::ThumbnailTracks);
    legacy_thumb.set_volume(0.6).expect("save legacy thumbnail core");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["libraryView"], "thumbnailTracks");

    // Settings without the view keys (older files) fall back to the list views.
    fs::write(&config, r#"{"volume":0.5,"skin":"default"}"#).expect("legacy settings");
    let legacy = AppCore::new(Some(config)).expect("legacy core");
    assert_eq!(legacy.state().library_view, LibraryView::List);
    assert_eq!(legacy.state().playlist_view, PlaylistView::List);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_source_drops_folder_tracks_and_persists() {
    let root = unique_root("remove-source-test");
    let music = root.join("music");
    let extra = root.join("extra");
    write_wav(&music.join("a.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("sub").join("b.wav"), 44_100, 300, 550.0);
    write_wav(&extra.join("c.wav"), 44_100, 300, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("add music");
    core.add_paths(&[extra.to_string_lossy().to_string()]).expect("add extra");
    assert_eq!(core.state().queue.len(), 3);
    core.play_index(2).expect("play c.wav (extra)");
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Removing the music folder drops both of its tracks while playback continues.
    let music_source = core
        .state()
        .sources
        .iter()
        .find(|source| source.to_lowercase().contains("music"))
        .cloned()
        .expect("music source recorded");
    assert!(core.remove_source(&music_source).expect("remove music source"));
    let state = core.state();
    assert_eq!(state.queue.len(), 1, "nested folder tracks removed too");
    assert_eq!(state.queue[0].file_name, "c.wav");
    assert_eq!(state.sources.len(), 1);
    assert_eq!(state.current_index, Some(0), "playing extra/c.wav keeps its slot");
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert!(!core.remove_source("C:\\no-such-folder\\momsory").expect("noop"), "unknown source is a no-op");

    // Removing the source of the playing track stops playback and empties the queue.
    let extra_source = state.sources[0].clone();
    assert!(core.remove_source(&extra_source).expect("remove extra source"));
    let state = core.state();
    assert!(state.queue.is_empty());
    assert!(state.sources.is_empty());
    assert_eq!(state.status, PlaybackStatus::Stopped);
    assert!(state.current_index.is_none());

    // Persisted: restart does not bring the removed folders back.
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert!(reopened.state().queue.is_empty());
    assert!(reopened.state().sources.is_empty());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(0));

    // Re-adding the folder restores its tracks (removal exclusions are cleared by add).
    let mut core = AppCore::new(Some(config.clone())).expect("reopen mutable core");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("re-add music");
    assert_eq!(core.state().queue.len(), 2);
    assert_eq!(core.state().sources.len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_source_matches_plain_configured_paths() {
    let root = unique_root("remove-source-plain-test");
    let music = root.join("music");
    write_wav(&music.join("one.wav"), 44_100, 250, 440.0);
    write_wav(&music.join("sub").join("two.wav"), 44_100, 250, 550.0);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    // Plain (non-verbatim) path in settings, as if hand-written or migrated from an older build.
    fs::write(
        &config,
        serde_json::json!({ "sources": [music.to_string_lossy()], "volume": 0.0 }).to_string(),
    )
    .expect("write settings");
    let mut core = AppCore::new(Some(config)).expect("audio device is required for this test");
    assert_eq!(core.state().queue.len(), 2, "restored from the plain source path");
    assert!(
        !core.state().sources[0].starts_with(r"\\?\"),
        "plain source path is kept as written"
    );
    let source = core.state().sources[0].clone();
    assert!(core.remove_source(&source).expect("remove source"));
    assert!(
        core.state().queue.is_empty(),
        "canonical (\\\\?\\) track paths are matched by the plain source path"
    );
    assert!(core.state().sources.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_width_clamps_and_persists() {
    let root = unique_root("library-width-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert_eq!(core.state().library_width, 310.0, "default library width");

    core.set_library_width(432.0).expect("set width");
    let emitted = core.tick().state.expect("width change marks state dirty");
    assert_eq!(emitted.library_width, 432.0);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["libraryWidth"], serde_json::json!(432.0));

    // Clamped to 220..=560 px; non-finite values are rejected.
    core.set_library_width(100.0).expect("clamp min");
    assert_eq!(core.state().library_width, 220.0);
    core.set_library_width(9999.0).expect("clamp max");
    assert_eq!(core.state().library_width, 560.0);
    assert!(core.set_library_width(f32::NAN).is_err(), "non-finite width rejected");
    assert_eq!(core.state().library_width, 560.0, "rejected width keeps the previous value");

    // Restored on restart.
    core.set_library_width(388.0).expect("set width for restart");
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().library_width, 388.0);

    // Out-of-range value in settings is clamped on load; missing field uses the default.
    fs::write(&config, r#"{"libraryWidth": 9999, "volume": 0.5}"#).expect("write out-of-range settings");
    let clamped = AppCore::new(Some(config.clone())).expect("reopen clamped");
    assert_eq!(clamped.state().library_width, 560.0);
    fs::write(&config, r#"{"volume": 0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert_eq!(legacy.state().library_width, 310.0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn move_folder_reorders_groups_keeps_current_and_persists() {
    let root = unique_root("move-folder-test");
    let music = root.join("music");
    for (folder, files) in [
        ("A", ["a1.wav", "a2.wav"]),
        ("B", ["b1.wav", "b2.wav"]),
        ("C", ["c1.wav", "c2.wav"]),
    ] {
        for file in files {
            write_wav(&music.join(folder).join(file), 22_050, 2_000, 440.0);
        }
    }
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music folders");
    let initial = core.state();
    let names = |core: &AppCore| -> Vec<String> {
        core.state()
            .queue
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };
    assert_eq!(names(&core), ["a1.wav", "a2.wav", "b1.wav", "b2.wav", "c1.wav", "c2.wav"]);
    let keys: Vec<String> = initial
        .queue
        .iter()
        .map(|track| track.folder_key.clone())
        .collect();
    let (a, b, c) = (keys[0].clone(), keys[2].clone(), keys[4].clone());
    assert_ne!(a, b);
    assert_ne!(b, c);

    // Current track follows its folder reorder.
    core.play_index(1).expect("play a2");
    core.move_folder(&c, &a, true).expect("move C after A");
    let state = core.state();
    assert_eq!(names(&core), ["a1.wav", "a2.wav", "c1.wav", "c2.wav", "b1.wav", "b2.wav"]);
    assert_eq!(state.current_track.as_ref().map(|t| t.file_name.as_str()), Some("a2.wav"));
    assert_eq!(state.current_index, Some(1));
    core.stop().expect("stop");

    core.move_folder(&c, &a, false).expect("move C before A");
    assert_eq!(names(&core), ["c1.wav", "c2.wav", "a1.wav", "a2.wav", "b1.wav", "b2.wav"]);
    core.move_folder(&a, &b, true).expect("move A after B");
    assert_eq!(names(&core), ["c1.wav", "c2.wav", "b1.wav", "b2.wav", "a1.wav", "a2.wav"]);

    // No-op drops keep the order; unknown folders are rejected.
    core.move_folder(&a, &a, false).expect("same folder is a no-op");
    core.move_folder(&a, &b, true).expect("A already right after B");
    core.move_folder(&b, &a, false).expect("B already right before A");
    assert_eq!(names(&core), ["c1.wav", "c2.wav", "b1.wav", "b2.wav", "a1.wav", "a2.wav"]);
    assert!(core.move_folder("Z:\\missing", &a, false).is_err());
    assert!(core.move_folder(&a, "Z:\\missing", false).is_err());

    // Order is written to settings and restored after a restart.
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    let order: Vec<&str> = saved["trackOrder"]
        .as_array()
        .expect("trackOrder array")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(order[0].ends_with("c1.wav"));
    assert!(order[1].ends_with("c2.wav"));
    assert!(order[4].ends_with("a1.wav"));
    let reopened = AppCore::new(Some(config)).expect("reopen core");
    assert_eq!(names(&reopened), ["c1.wav", "c2.wav", "b1.wav", "b2.wav", "a1.wav", "a2.wav"]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_all_sources_clears_library_and_readding_restores() {
    let root = unique_root("remove-all-sources-test");
    let first = root.join("first-album");
    let second = root.join("second-album");
    write_wav(&first.join("a.wav"), 22_050, 3_000, 440.0);
    write_wav(&first.join("b.wav"), 22_050, 3_000, 480.0);
    write_wav(&second.join("c.wav"), 22_050, 3_000, 560.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[
        first.to_string_lossy().to_string(),
        second.to_string_lossy().to_string(),
    ])
    .expect("add two sources");
    core.play_index(0).expect("play first");
    assert_eq!(core.state().queue.len(), 3);
    assert_eq!(core.state().sources.len(), 2);

    let removed = core.remove_all_sources().expect("remove all sources");
    assert_eq!(removed, 3);
    let state = core.state();
    assert!(state.queue.is_empty());
    assert!(state.sources.is_empty());
    assert_eq!(state.status, PlaybackStatus::Stopped);
    assert_eq!(state.current_index, None);
    assert!(state.library_folder_order.is_empty());
    // Files are untouched; removed tracks are remembered as excluded.
    assert!(first.join("a.wav").is_file());
    assert!(second.join("c.wav").is_file());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["excludedTracks"].as_array().map(Vec::len), Some(3));
    assert!(saved["sources"].as_array().expect("sources").is_empty());
    assert!(saved["trackOrder"].as_array().expect("trackOrder").is_empty());

    // Idempotent when already empty.
    assert_eq!(core.remove_all_sources().expect("remove empty"), 0);

    // Re-adding an explicit folder clears its exclusions and restores its tracks.
    core.add_paths(&[first.to_string_lossy().to_string()])
        .expect("re-add first folder");
    let restored = core.state();
    assert_eq!(restored.queue.len(), 2);
    assert_eq!(restored.sources.len(), 1);
    let saved_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(
        saved_after["excludedTracks"].as_array().map(Vec::len),
        Some(1),
        "second folder stays excluded"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_add_scan_reports_progress_and_appends_tracks() {
    use std::sync::atomic::AtomicBool;
    let root = unique_root("background-add-scan-test");
    let music = root.join("new-album");
    for (index, freq) in [440.0f32, 520.0, 660.0].into_iter().enumerate() {
        write_wav(&music.join(format!("track-{index}.wav")), 22_050, 500, freq);
    }
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    assert!(!core.state().scanning);

    let request = core
        .begin_add_scan(&[music.to_string_lossy().to_string()])
        .expect("begin background add");
    assert!(core.is_scanning());
    let during_begin = core.state();
    assert!(during_begin.scanning);
    assert_eq!(during_begin.scan_progress, Some(ScanProgress { scanned: 0, total: 0 }));
    // A second add (or initial scan) cannot start while one is already running.
    assert!(core
        .begin_add_scan(&[music.to_string_lossy().to_string()])
        .is_err());

    let cancel = AtomicBool::new(false);
    let mut progress: Vec<(usize, usize)> = Vec::new();
    let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |scanned, total| {
        progress.push((scanned, total));
    });
    assert_eq!(outcome.total, 3);
    assert_eq!(outcome.scanned, 3);
    assert_eq!(outcome.tracks.len(), 3);
    assert!(!outcome.cancelled);
    assert_eq!(progress.first(), Some(&(0, 3)));
    assert_eq!(progress.last(), Some(&(3, 3)));
    // Existing queue is untouched while the worker is still scanning.
    assert!(core.state().queue.is_empty());
    assert!(core.state().scanning);

    let added = core.finish_add_paths_scan(&request, outcome);
    assert_eq!(added, 3);
    let state = core.state();
    assert!(!state.scanning);
    assert_eq!(state.scan_progress, None);
    assert_eq!(state.queue.len(), 3);
    assert_eq!(state.sources.len(), 1);
    assert!(state.sources[0].ends_with("new-album"));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["trackOrder"].as_array().map(Vec::len), Some(3));

    // Re-adding the same folder adds no duplicates but succeeds.
    let request_again = core
        .begin_add_scan(&[music.to_string_lossy().to_string()])
        .expect("begin duplicate add");
    let outcome_again = run_add_paths_scan(request_again.clone(), &cancel, &mut |_, _| {});
    assert_eq!(outcome_again.tracks.len(), 3);
    assert_eq!(core.finish_add_paths_scan(&request_again, outcome_again), 0);
    assert_eq!(core.state().queue.len(), 3);

    // Missing / invalid paths fail fast without leaving the scanning flag stuck.
    let missing = root.join("does-not-exist");
    assert!(core
        .begin_add_scan(&[missing.to_string_lossy().to_string()])
        .is_err());
    assert!(!core.state().scanning);
    assert!(core.state().error.is_some());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_add_scan_cancel_keeps_partial_tracks_and_clears_state() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = unique_root("background-add-cancel-test");
    let music = root.join("cancel-album");
    for index in 0..6 {
        write_wav(&music.join(format!("track-{index}.wav")), 22_050, 400, 440.0);
    }
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config)).expect("audio device is required");
    let request = core
        .begin_add_scan(&[music.to_string_lossy().to_string()])
        .expect("begin add scan");
    let cancel = AtomicBool::new(false);
    let mut progress: Vec<(usize, usize)> = Vec::new();
    let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |scanned, total| {
        progress.push((scanned, total));
        if scanned >= 1 {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(outcome.cancelled);
    assert_eq!(outcome.scanned, 1);
    assert_eq!(outcome.tracks.len(), 1);
    assert_eq!(outcome.total, 6);
    assert_eq!(progress.last().copied(), Some((1, 6)));

    let added = core.finish_add_paths_scan(&request, outcome);
    assert_eq!(added, 1);
    let state = core.state();
    assert!(!state.scanning);
    assert_eq!(state.scan_progress, None);
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.sources.len(), 1, "partial source still registers");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_folder_order_is_independent_from_playlist_order() {
    let root = unique_root("library-folder-order-test");
    let music = root.join("music");
    for (folder, files) in [
        ("A", ["a1.wav", "a2.wav"]),
        ("B", ["b1.wav", "b2.wav"]),
        ("C", ["c1.wav", "c2.wav"]),
    ] {
        for file in files {
            write_wav(&music.join(folder).join(file), 22_050, 1_000, 440.0);
        }
    }
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music folders");
    let initial = core.state();
    let keys: Vec<String> = initial
        .queue
        .iter()
        .map(|track| track.folder_key.clone())
        .collect();
    let (a, b, c) = (keys[0].clone(), keys[2].clone(), keys[4].clone());
    assert_ne!(a, b);
    assert_ne!(b, c);
    assert_eq!(initial.library_folder_order, vec![a.clone(), b.clone(), c.clone()]);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["libraryFolderOrder"].as_array().map(Vec::len), Some(3));

    // Reordering folders in the playlist queue must not change the library order.
    core.move_folder(&c, &a, false).expect("playlist folder reorder");
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    assert_eq!(names(&core), ["c1.wav", "c2.wav", "a1.wav", "a2.wav", "b1.wav", "b2.wav"]);
    assert_eq!(core.state().library_folder_order, vec![a.clone(), b.clone(), c.clone()]);

    // Reordering the library must not change the playlist queue order.
    core.set_library_folder_order(vec![c.clone(), b.clone(), a.clone()])
        .expect("library folder reorder");
    assert_eq!(names(&core), ["c1.wav", "c2.wav", "a1.wav", "a2.wav", "b1.wav", "b2.wav"]);
    assert_eq!(core.state().library_folder_order, vec![c.clone(), b.clone(), a.clone()]);

    // Unknown/duplicate/empty keys are sanitized; missing current folders are appended.
    core.set_library_folder_order(vec![b.clone(), "Z:\\missing".into(), b.clone(), "".into()])
        .expect("sanitize library order");
    assert_eq!(core.state().library_folder_order, vec![b.clone(), c.clone(), a.clone()]);

    // Independent queue order and library order both survive a restart.
    let reopened = AppCore::new(Some(config)).expect("reopen core");
    let restored = reopened.state();
    assert_eq!(
        restored.queue.iter().map(|track| track.file_name.clone()).collect::<Vec<_>>(),
        ["c1.wav", "c2.wav", "a1.wav", "a2.wav", "b1.wav", "b2.wav"]
    );
    assert_eq!(restored.library_folder_order, vec![b, c, a]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_track_order_reorders_within_folders_and_persists() {
    let root = unique_root("library-track-order-test");
    let music = root.join("music");
    let folders: [(&str, &[&str]); 2] = [
        ("A", &["a1.wav", "a2.wav", "a3.wav"]),
        ("B", &["b1.wav", "b2.wav"]),
    ];
    for (folder, files) in folders {
        for file in files {
            write_wav(&music.join(folder).join(file), 22_050, 1_000, 440.0);
        }
    }
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.add_paths(&[music.to_string_lossy().to_string()])
        .expect("add music folders");
    let names = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };
    let queue_names = |core: &AppCore| -> Vec<String> {
        core.state()
            .queue
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };
    let initial_library = names(&core);
    assert_eq!(
        initial_library,
        ["a1.wav", "a2.wav", "a3.wav", "b1.wav", "b2.wav"]
    );
    let initial_queue = queue_names(&core);
    assert_eq!(initial_queue, initial_library);

    let paths = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.path.clone())
            .collect()
    };
    let p = paths(&core);
    // Move a3 before a1 inside folder A.
    core.set_library_track_order(vec![
        p[2].clone(),
        p[0].clone(),
        p[1].clone(),
        p[3].clone(),
        p[4].clone(),
    ])
    .expect("library track reorder");
    assert_eq!(
        names(&core),
        ["a3.wav", "a1.wav", "a2.wav", "b1.wav", "b2.wav"]
    );
    // The playlist queue order is untouched.
    assert_eq!(queue_names(&core), initial_queue);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["libraryTrackOrder"].as_array().map(Vec::len), Some(5));
    assert_eq!(saved["trackOrder"].as_array().map(Vec::len), Some(5));

    // Cross-folder flat order: only relative positions inside one folder matter.
    core.set_library_track_order(vec![
        p[3].clone(), // b1
        p[1].clone(), // a2
        p[4].clone(), // b2
        p[2].clone(), // a3
        p[0].clone(), // a1
    ])
    .expect("cross-folder order");
    assert_eq!(
        names(&core),
        ["a2.wav", "a3.wav", "a1.wav", "b1.wav", "b2.wav"]
    );
    assert_eq!(queue_names(&core), initial_queue);

    // Unknown, duplicate and empty entries are sanitized; missing tracks are
    // appended in their previous order (so b2 jumps before b1).
    core.set_library_track_order(vec![
        "Z:\\missing\\x.wav".into(),
        p[4].clone(),
        p[4].clone(),
        "".into(),
    ])
    .expect("sanitize library track order");
    assert_eq!(
        names(&core),
        ["a2.wav", "a3.wav", "a1.wav", "b2.wav", "b1.wav"]
    );
    assert_eq!(queue_names(&core), initial_queue);

    // The custom library order survives a restart; queue order is still intact.
    let reopened = AppCore::new(Some(config)).expect("reopen core");
    assert_eq!(
        names(&reopened),
        ["a2.wav", "a3.wav", "a1.wav", "b2.wav", "b1.wav"]
    );
    assert_eq!(queue_names(&reopened), initial_queue);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn panel_visibility_toggles_persist_and_default_visible() {
    let root = unique_root("panel-visibility-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    let initial = core.state();
    assert!(!initial.library_hidden, "library visible by default");
    assert!(!initial.playlist_hidden, "playlist visible by default");

    core.set_library_hidden(true).expect("hide library");
    let emitted = core.tick().state.expect("hide marks state dirty");
    assert!(emitted.library_hidden);
    assert!(!emitted.playlist_hidden);
    // Repeating the same value does not dirty the state again.
    core.set_library_hidden(true).expect("same value");
    assert!(core.tick().state.is_none());

    core.set_playlist_hidden(true).expect("hide playlist");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["libraryHidden"], serde_json::json!(true));
    assert_eq!(saved["playlistHidden"], serde_json::json!(true));

    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    let restored = reopened.state();
    assert!(restored.library_hidden);
    assert!(restored.playlist_hidden);

    let mut shown = reopened;
    shown.set_library_hidden(false).expect("show library");
    shown.set_playlist_hidden(false).expect("show playlist");
    let current = shown.state();
    assert!(!current.library_hidden);
    assert!(!current.playlist_hidden);

    // Legacy settings without the fields keep both panels visible.
    fs::write(&config, r#"{"volume": 0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert!(!legacy.state().library_hidden);
    assert!(!legacy.state().playlist_hidden);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn appearance_settings_are_sanitized_and_persist() {
    let root = unique_root("appearance-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    let initial = core.state();
    assert_eq!(initial.appearance.library, AppearanceSettings::default());
    assert_eq!(initial.appearance.playlist, AppearanceSettings::default());
    assert_eq!(initial.appearance.library.title_size, DEFAULT_TITLE_SIZE);
    assert_eq!(initial.appearance.library.thumbnail_scale, DEFAULT_THUMBNAIL_SCALE);

    // Library values are clamped/normalized; the playlist scope is untouched.
    core.set_appearance(
        AppearanceScope::Library,
        AppearanceSettings {
            title_size: 99.0,
            title_color: "#AbCdEf".into(),
            track_size: 1.0,
            track_color: "blue".into(),
            thumbnail_scale: 999.0,
        },
    )
    .expect("set library appearance");
    let emitted = core.tick().state.expect("appearance change marks state dirty");
    let library = &emitted.appearance.library;
    assert_eq!(library.title_size, MAX_TITLE_SIZE);
    assert_eq!(library.title_color, "#abcdef");
    assert_eq!(library.track_size, MIN_TRACK_SIZE);
    assert_eq!(library.track_color, DEFAULT_TRACK_COLOR);
    assert_eq!(library.thumbnail_scale, MAX_THUMBNAIL_SCALE);
    assert_eq!(emitted.appearance.playlist, AppearanceSettings::default());

    // Playlist valid values persist to settings.json.
    core.set_appearance(
        AppearanceScope::Playlist,
        AppearanceSettings {
            title_size: 17.5,
            title_color: "#FF00AA".into(),
            track_size: 16.0,
            track_color: "#00ffCC".into(),
            thumbnail_scale: 75.0,
        },
    )
    .expect("set playlist appearance");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["appearance"]["library"]["titleSize"], serde_json::json!(MAX_TITLE_SIZE));
    assert_eq!(saved["appearance"]["library"]["titleColor"], "#abcdef");
    assert_eq!(saved["appearance"]["library"]["thumbnailScale"], serde_json::json!(MAX_THUMBNAIL_SCALE));
    assert_eq!(saved["appearance"]["playlist"]["titleSize"], serde_json::json!(17.5));
    assert_eq!(saved["appearance"]["playlist"]["titleColor"], "#ff00aa");
    assert_eq!(saved["appearance"]["playlist"]["trackSize"], serde_json::json!(16.0));
    assert_eq!(saved["appearance"]["playlist"]["trackColor"], "#00ffcc");
    assert_eq!(saved["appearance"]["playlist"]["thumbnailScale"], serde_json::json!(75.0));

    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().appearance, core.state().appearance);

    // Non-finite sizes and malformed colors fall back to defaults; out-of-range clamps.
    core.set_appearance(
        AppearanceScope::Playlist,
        AppearanceSettings {
            title_size: f32::NAN,
            title_color: "red".into(),
            track_size: 99.0,
            track_color: "#00FFCC".into(),
            thumbnail_scale: 1.0,
        },
    )
    .expect("sanitize invalid appearance");
    let playlist = &core.state().appearance.playlist;
    assert_eq!(playlist.title_size, DEFAULT_TITLE_SIZE);
    assert_eq!(playlist.title_color, DEFAULT_TITLE_COLOR);
    assert_eq!(playlist.track_size, app_core::MAX_TRACK_SIZE);
    assert_eq!(playlist.track_color, "#00ffcc");
    assert_eq!(playlist.thumbnail_scale, MIN_THUMBNAIL_SCALE);

    // Invalid stored values are sanitized on load; legacy files use defaults.
    fs::write(
        &config,
        r##"{"volume":0.5,"appearance":{"library":{"titleSize":999,"titleColor":"oops","trackSize":-5,"trackColor":"#GGGGGG","thumbnailScale":5}}}"##,
    )
    .expect("write invalid appearance settings");
    let sanitized = AppCore::new(Some(config.clone())).expect("reopen sanitized");
    let lib = &sanitized.state().appearance.library;
    assert_eq!(lib.title_size, MAX_TITLE_SIZE);
    assert_eq!(lib.title_color, DEFAULT_TITLE_COLOR);
    assert_eq!(lib.track_size, MIN_TRACK_SIZE);
    assert_eq!(lib.track_color, DEFAULT_TRACK_COLOR);
    assert_eq!(lib.thumbnail_scale, MIN_THUMBNAIL_SCALE);
    assert_eq!(sanitized.state().appearance.playlist, AppearanceSettings::default());
    fs::write(&config, r#"{"volume":0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert_eq!(legacy.state().appearance, app_core::Appearance::default());
    assert_eq!(legacy.state().appearance.playlist.track_size, DEFAULT_TRACK_SIZE);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn close_to_tray_defaults_on_and_persists() {
    let root = unique_root("close-to-tray-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().close_to_tray, "close to tray defaults on");
    assert!(core.close_to_tray());

    core.set_close_to_tray(false).expect("disable close to tray");
    let emitted = core.tick().state.expect("close-to-tray change marks state dirty");
    assert!(!emitted.close_to_tray);
    assert!(!core.close_to_tray());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["closeToTray"], serde_json::json!(false));

    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert!(!reopened.state().close_to_tray, "setting persists across restart");
    let mut reopened = reopened;
    reopened.set_close_to_tray(true).expect("reenable close to tray");
    assert!(reopened.state().close_to_tray);

    // Settings files without the key keep the previous tray-resident default.
    fs::write(&config, r#"{"volume":0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert!(legacy.state().close_to_tray);
    assert!(legacy.close_to_tray());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn track_colors_set_clear_and_persist() {
    let root = unique_root("track-colors-test");
    let music = root.join("music");
    write_wav(&music.join("alpha.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("beta.wav"), 44_100, 320, 550.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("add music");
    core.tick();
    let state = core.state();
    assert_eq!(state.queue.len(), 2);
    assert!(state.track_colors.is_empty(), "no custom colors by default");
    let first = state.queue[0].id.clone();
    let second = state.queue[1].id.clone();

    // Colors are normalized to lower-case #rrggbb and persisted by track id.
    core.set_track_color(&first, Some("#AbCdEf")).expect("set color");
    let emitted = core.tick().state.expect("color change marks state dirty");
    assert_eq!(emitted.track_colors.get(&first).map(String::as_str), Some("#abcdef"));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["trackColors"][&first], serde_json::json!("#abcdef"));

    core.set_track_color(&second, Some("#123456")).expect("set second color");
    assert!(core.set_track_color(&first, Some("red")).is_err(), "invalid color rejected");
    assert_eq!(core.state().track_colors.get(&first).map(String::as_str), Some("#abcdef"));
    assert!(core.set_track_color("not-a-track", Some("#111111")).is_err(), "unknown track rejected");

    // Passing None (or an empty string) clears the custom background again.
    core.set_track_color(&first, None).expect("clear first");
    assert!(!core.state().track_colors.contains_key(&first));
    core.set_track_color(&second, Some("")).expect("empty color clears");
    assert!(core.state().track_colors.is_empty());

    // Restored on restart.
    core.set_track_color(&first, Some("#AABBCC")).expect("set first again");
    core.set_track_color(&second, Some("#112233")).expect("set second again");
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert_eq!(reopened.state().track_colors.get(&first).map(String::as_str), Some("#aabbcc"));
    assert_eq!(reopened.state().track_colors.get(&second).map(String::as_str), Some("#112233"));

    // Stored values are sanitized on load (invalid colors dropped, valid normalized).
    let bad = serde_json::json!({
        "sources": [music.to_string_lossy().to_string()],
        "volume": 0.0,
        "trackColors": { first.clone(): "oops", second.clone(): "#00FF00" }
    });
    fs::write(&config, bad.to_string()).expect("write invalid colors");
    let sanitized = AppCore::new(Some(config.clone())).expect("reopen sanitized");
    let colors = sanitized.state().track_colors;
    assert!(!colors.contains_key(&first), "invalid stored color dropped");
    assert_eq!(colors.get(&second).map(String::as_str), Some("#00ff00"));

    // Legacy settings files without trackColors start with no custom colors.
    fs::write(&config, r#"{"sources": []}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert!(legacy.state().track_colors.is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn confirm_delete_defaults_on_and_persists() {
    let root = unique_root("confirm-delete-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().confirm_delete, "confirm-before-delete defaults on");

    core.set_confirm_delete(false).expect("disable confirm delete");
    let emitted = core.tick().state.expect("confirm-delete change marks state dirty");
    assert!(!emitted.confirm_delete);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["confirmDelete"], serde_json::json!(false));

    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert!(!reopened.state().confirm_delete, "setting persists across restart");

    fs::write(&config, r#"{"volume":0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config)).expect("reopen legacy");
    assert!(legacy.state().confirm_delete, "legacy settings default on");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn portable_storage_moves_settings_and_index_and_restores() {
    let root = unique_root("portable-storage-test");
    let appdata = root.join("appdata");
    let exe_dir = root.join("exe");
    let music = root.join("music");
    fs::create_dir_all(&appdata).expect("create appdata");
    fs::create_dir_all(&exe_dir).expect("create exe dir");
    write_wav(&music.join("alpha.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("beta.wav"), 44_100, 320, 550.0);
    let default_config = appdata.join("settings.json");
    let appdata_str = appdata.to_string_lossy().to_string();
    let exe_str = exe_dir.to_string_lossy().to_string();

    let mut core = AppCore::new(Some(default_config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("add music");
    core.set_close_to_tray(false).expect("close to tray off");
    core.set_confirm_delete(false).expect("confirm delete off");
    let first_id = core.state().queue[0].id.clone();
    core.set_track_color(&first_id, Some("#112233")).expect("track color");
    assert!(appdata.join("library-index.sqlite3").is_file(), "index lives next to settings.json");
    let state = core.state();
    assert!(!state.portable);
    assert_eq!(state.storage_dir.as_deref(), Some(appdata_str.as_str()));

    // Enable portable storage: settings + index are copied next to the "exe".
    core.set_portable_storage(true, &exe_dir, &appdata).expect("enable portable");
    let state = core.state();
    assert!(state.portable, "portable flag on");
    assert_eq!(state.storage_dir.as_deref(), Some(exe_str.as_str()));
    assert!(exe_dir.join("settings.json").is_file(), "settings.json copied to exe dir");
    assert!(exe_dir.join("library-index.sqlite3").is_file(), "library index copied to exe dir");
    let exe_saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(exe_dir.join("settings.json")).expect("read exe settings"))
            .expect("exe settings json");
    assert_eq!(exe_saved["sources"].as_array().map(Vec::len), Some(1));
    assert_eq!(exe_saved["closeToTray"], serde_json::json!(false));
    assert_eq!(exe_saved["confirmDelete"], serde_json::json!(false));
    assert_eq!(exe_saved["trackColors"][&first_id], serde_json::json!("#112233"));

    // Later changes go to the portable settings, leaving the old appdata copy stale.
    core.set_confirm_delete(true).expect("confirm delete on after portable");
    let exe_saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(exe_dir.join("settings.json")).expect("read exe settings"))
            .expect("exe settings json");
    let app_saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&default_config).expect("read app settings"))
            .expect("app settings json");
    assert_eq!(exe_saved["confirmDelete"], serde_json::json!(true));
    assert_eq!(app_saved["confirmDelete"], serde_json::json!(false), "old appdata copy untouched while portable");
    drop(core);

    // Startup in portable mode (host resolves exe/settings.json when present).
    let mut core = AppCore::new_with_storage(
        Some(exe_dir.join("settings.json")),
        Some(appdata.clone()),
        true,
    )
    .expect("reopen portable core");
    core.set_volume(0.0).expect("mute portable");
    let reopened = core.state();
    assert!(reopened.portable);
    assert_eq!(reopened.storage_dir.as_deref(), Some(exe_str.as_str()));
    assert_eq!(reopened.queue.len(), 2, "library restored from portable settings");
    assert!(reopened.confirm_delete, "latest portable setting restored");

    // Disable portable storage: latest settings move back to appdata, exe copies removed.
    core.set_volume(0.0).expect("mute portable");
    core.set_portable_storage(false, &exe_dir, &appdata).expect("disable portable");
    let state = core.state();
    assert!(!state.portable);
    assert_eq!(state.storage_dir.as_deref(), Some(appdata_str.as_str()));
    assert!(!exe_dir.join("settings.json").exists(), "exe settings removed after moving back");
    assert!(!exe_dir.join("library-index.sqlite3").exists(), "exe index removed after moving back");
    assert!(appdata.join("library-index.sqlite3").is_file(), "index restored in appdata");
    let app_saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&default_config).expect("read app settings"))
            .expect("app settings json");
    assert_eq!(app_saved["confirmDelete"], serde_json::json!(true), "latest setting copied back");
    assert_eq!(app_saved["sources"].as_array().map(Vec::len), Some(1));

    // Normal startup later loads the appdata folder again.
    let normal = AppCore::new(Some(default_config.clone())).expect("reopen normal core");
    assert!(!normal.state().portable);
    assert_eq!(normal.state().storage_dir.as_deref(), Some(appdata_str.as_str()));
    assert_eq!(normal.state().queue.len(), 2);

    // A blocked exe folder fails cleanly and keeps the previous non-portable state.
    let blocked = root.join("blocked");
    fs::write(&blocked, b"not a folder").expect("create blocking file");
    let mut blocked_core = AppCore::new(Some(default_config)).expect("reopen for failure test");
    assert!(blocked_core.set_portable_storage(true, &blocked, &appdata).is_err());
    assert!(!blocked_core.state().portable);
    assert_eq!(blocked_core.state().storage_dir.as_deref(), Some(appdata_str.as_str()));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_track_and_folder_move_files_to_recycle_bin() {
    let root = unique_root("delete-to-trash-test");
    let music = root.join("music");
    let folder_a = music.join("a-folder");
    let folder_b = music.join("b-folder");
    let single = root.join("single").join("solo.wav");
    write_wav(&folder_a.join("alpha.wav"), 44_100, 300, 440.0);
    write_wav(&folder_a.join("beta.wav"), 44_100, 300, 500.0);
    write_wav(&folder_b.join("gamma.wav"), 44_100, 300, 600.0);
    write_wav(&folder_b.join("delta.wav"), 44_100, 300, 700.0);
    write_wav(&single, 44_100, 300, 800.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string(), single.to_string_lossy().to_string()])
        .expect("add music + single file");
    let state = core.state();
    assert_eq!(state.queue.len(), 5);

    let alpha_index = state.queue.iter().position(|t| t.file_name == "alpha.wav").expect("alpha queued");
    let alpha_id = state.queue[alpha_index].id.clone();
    let alpha_path = state.queue[alpha_index].path.clone();
    core.set_track_color(&alpha_id, Some("#112233")).expect("color alpha");
    core.play_index(alpha_index).expect("play alpha");
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);

    // Deleting the playing track stops playback first, moves the file to the
    // Recycle Bin, drops it from the queue and does not exclude it forever.
    core.delete_track_to_trash(alpha_index).expect("delete alpha to trash");
    let state = core.state();
    assert!(!fs::exists(&alpha_path).expect("exists check"), "alpha.wav moved out of the folder");
    assert!(!folder_a.join("alpha.wav").exists());
    assert_eq!(state.queue.len(), 4);
    assert!(state.queue.iter().all(|t| t.file_name != "alpha.wav"));
    assert_eq!(state.status, PlaybackStatus::Stopped);
    assert!(state.current_index.is_none());
    assert!(!state.track_colors.contains_key(&alpha_id), "track color removed with the track");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert!(saved["excludedTracks"].as_array().map(Vec::len).unwrap_or(0) == 0, "trash deletion is not permanently excluded");
    assert!(saved.get("trackColors").and_then(|v| v.get(&alpha_id)).is_none());

    // Deleting a folder group moves all of its audio files to the Recycle Bin.
    let gamma_path = state.queue.iter().find(|t| t.file_name == "gamma.wav").expect("gamma queued").path.clone();
    let delta_path = state.queue.iter().find(|t| t.file_name == "delta.wav").expect("delta queued").path.clone();
    let folder_key = state.queue.iter().find(|t| t.file_name == "gamma.wav").unwrap().folder_key.clone();
    let removed = core.delete_folder_to_trash(&folder_key).expect("delete folder to trash");
    assert_eq!(removed, 2);
    assert!(!fs::exists(&gamma_path).expect("exists gamma"));
    assert!(!fs::exists(&delta_path).expect("exists delta"));
    assert!(!folder_b.join("gamma.wav").exists());
    assert!(!folder_b.join("delta.wav").exists());
    assert_eq!(core.state().queue.len(), 2);

    // Deleting a single-file track also drops its single-file source entry.
    let state = core.state();
    let solo_index = state.queue.iter().position(|t| t.file_name == "solo.wav").expect("solo queued");
    let solo_path = state.queue[solo_index].path.clone();
    core.delete_track_to_trash(solo_index).expect("delete solo to trash");
    assert!(!fs::exists(&solo_path).expect("exists solo"));
    let state = core.state();
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.queue[0].file_name, "beta.wav");
    assert_eq!(state.sources.len(), 1, "only the folder source remains");
    assert!(state.sources.iter().all(|source| !source.to_lowercase().contains("solo.wav")), "single-file source removed with its track");
    assert!(folder_a.join("beta.wav").is_file(), "other tracks stay on disk");

    // Reopening keeps only the remaining file.
    let reopened = AppCore::new(Some(config)).expect("reopen core");
    assert_eq!(reopened.state().queue.len(), 1);
    assert_eq!(reopened.state().queue[0].file_name, "beta.wav");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn delete_to_trash_defaults_off_and_list_only_delete_keeps_files() {
    let root = unique_root("delete-mode-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    assert!(core.state().confirm_delete, "confirm defaults on");
    assert!(!core.state().delete_to_trash, "delete-to-trash defaults off");

    core.set_delete_to_trash(true).expect("enable trash delete");
    let emitted = core.tick().state.expect("delete-to-trash change marks state dirty");
    assert!(emitted.delete_to_trash);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["deleteToTrash"], serde_json::json!(true));

    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    assert!(reopened.state().delete_to_trash, "setting persists across restart");
    reopened.set_delete_to_trash(false).expect("disable trash delete");
    assert!(!reopened.state().delete_to_trash);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert_eq!(saved["deleteToTrash"], serde_json::json!(false));

    // Legacy settings without the key default to list-only deletion.
    fs::write(&config, r#"{"volume":0.5}"#).expect("write legacy settings");
    let legacy = AppCore::new(Some(config.clone())).expect("reopen legacy");
    assert!(!legacy.state().delete_to_trash, "legacy default is off");

    // List-only delete removes queued entries and excludes them (re-adding restores),
    // while keeping the audio files on disk.
    let music = root.join("music");
    write_wav(&music.join("alpha.wav"), 44_100, 300, 440.0);
    write_wav(&music.join("beta.wav"), 44_100, 300, 550.0);
    let mut core = AppCore::new(Some(config.clone())).expect("reopen for list-only delete");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("add music");
    core.tick();
    let state = core.state();
    let alpha_index = state.queue.iter().position(|t| t.file_name == "alpha.wav").expect("alpha queued");
    let alpha = state.queue[alpha_index].clone();
    let folder_key = alpha.folder_key.clone();
    core.delete_track_with_mode(alpha_index, false).expect("list-only track delete");
    let after = core.state();
    assert_eq!(after.queue.len(), 1);
    assert_eq!(after.queue[0].file_name, "beta.wav");
    assert!(music.join("alpha.wav").is_file(), "list-only delete keeps the file on disk");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("settings json");
    assert!(saved["excludedTracks"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row.as_str().is_some_and(|text| text.ends_with("alpha.wav")))));

    // Re-adding the folder restores the still-present file.
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("re-add music");
    assert_eq!(core.state().queue.len(), 2);

    // List-only folder delete removes both entries but leaves both files on disk.
    let removed = core.delete_folder_with_mode(&folder_key, false).expect("list-only folder delete");
    assert_eq!(removed, 2);
    assert!(core.state().queue.is_empty());
    assert!(music.join("alpha.wav").is_file());
    assert!(music.join("beta.wav").is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn odyssey_builtin_skin_loads_with_all_assets() {
    let root = unique_root("odyssey-skin-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    let listed = core
        .state()
        .skins
        .iter()
        .find(|skin| skin.id == "odyssey")
        .cloned()
        .expect("odyssey listed among built-in skins");
    assert!(listed.built_in);
    assert_eq!(listed.name, "Odyssey Synth");
    assert_eq!(listed.author.as_deref(), Some("momsory"));

    core.set_skin("odyssey").expect("activate odyssey skin");
    let bundle = core
        .get_skin_bundle()
        .expect("bundle query")
        .expect("odyssey bundle present");
    assert_eq!(bundle.id, "odyssey");
    assert_eq!(bundle.skin.name, "Odyssey Synth");
    assert!(bundle.skin.responsive, "responsive by default like every skin");
    assert_eq!(bundle.skin.chrome.as_deref(), Some("odyssey"));
    assert_eq!(bundle.skin.size.width, 560.0);
    assert_eq!(bundle.skin.size.height, 236.0);
    assert_eq!(bundle.skin.elements.len(), 41);
    assert_eq!(bundle.assets.len(), 16);
    for (src, _) in skin_core::builtin::odyssey_assets() {
        assert!(bundle.assets.contains_key(src), "asset {src} embedded");
        assert!(
            bundle.assets[src].starts_with("data:image/svg+xml;base64,"),
            "{src} must be an SVG data URL"
        );
    }
    assert_eq!(core.state().active_skin, "odyssey");
    drop(core);

    let reopened = AppCore::new(Some(config)).expect("reopen with odyssey skin");
    assert_eq!(reopened.state().active_skin, "odyssey");
    let _ = fs::remove_dir_all(&root);
}

fn layout_leaf(panel: PanelId, hidden: bool) -> LayoutNode {
    LayoutNode::Panel { panel, hidden }
}

fn layout_split(
    direction: LayoutDirection,
    sizes: Vec<LayoutSize>,
    children: Vec<LayoutNode>,
) -> LayoutNode {
    LayoutNode::Split {
        direction,
        sizes,
        children,
    }
}

#[test]
fn library_and_playlist_drops_are_managed_separately() {
    let root = unique_root("library-playlist-separation-test");
    let library_folder = root.join("library");
    let playlist_folder = root.join("playlist");
    write_wav(&library_folder.join("lib1.wav"), 22_050, 400, 440.0);
    write_wav(&library_folder.join("lib2.wav"), 22_050, 400, 550.0);
    write_wav(&playlist_folder.join("pl1.wav"), 22_050, 400, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    let run_add = |core: &mut AppCore, request: app_core::AddScanRequest| -> usize {
        let cancel = AtomicBool::new(false);
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |_, _| {});
        core.finish_add_paths_scan(&request, outcome)
    };
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let library_names = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };

    // Library drop: registers in the library/Options source list only.
    let request = core
        .begin_library_scan(&[library_folder.to_string_lossy().to_string()])
        .expect("begin library scan");
    assert_eq!(run_add(&mut core, request), 2);
    let state = core.state();
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert!(state.queue.is_empty(), "library drop must not touch the playlist");
    assert_eq!(state.sources.len(), 1);
    assert!(state.sources[0].ends_with("library"));
    // The finished scan dirties state so the UI receives the updated library.
    let tick = core.tick();
    let emitted = tick.state.expect("library scan emits state");
    assert_eq!(emitted.library_tracks.len(), 2);
    assert!(emitted.queue.is_empty());
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["libraryOnlySources"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["trackOrder"].as_array().map(Vec::len), Some(0));
    // Rescan/restart keep the library-only source out of the playlist.
    assert!(!core.rescan_sources().changed);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert!(names(&core).is_empty());
    let mut core = AppCore::new(Some(config.clone())).expect("reopen after library drop");
    core.set_volume(0.0).expect("mute");
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert!(names(&core).is_empty());
    assert_eq!(core.state().sources.len(), 1);

    // Playlist drop: adds to the playlist queue only, never to the library or
    // the Options source list.
    let request = core
        .begin_playlist_scan(&[playlist_folder.to_string_lossy().to_string()])
        .expect("begin playlist scan");
    assert_eq!(run_add(&mut core, request), 1);
    assert_eq!(names(&core), vec!["pl1.wav"]);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert_eq!(core.state().sources.len(), 1, "playlist drop is not a source");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["playlistExtras"].as_array().map(Vec::len), Some(1));
    // Rescan keeps playlist-only tracks; restart restores them from playlistExtras.
    assert!(!core.rescan_sources().changed);
    assert_eq!(names(&core), vec!["pl1.wav"]);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    let mut core = AppCore::new(Some(config.clone())).expect("reopen after playlist drop");
    core.set_volume(0.0).expect("mute");
    assert_eq!(names(&core), vec!["pl1.wav"]);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert_eq!(core.state().sources.len(), 1);

    // A playlist-only folder is not watched: new files there are not auto-added.
    write_wav(&playlist_folder.join("pl2.wav"), 22_050, 400, 770.0);
    let pl2 = fs::canonicalize(playlist_folder.join("pl2.wav")).expect("canonical pl2");
    let summary = core.apply_fs_changes(&[pl2]);
    assert!(!summary.changed, "playlist-only folder must not be watched as a source");
    assert_eq!(names(&core), vec!["pl1.wav"]);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);

    // Deleting from the playlist keeps the library entry; re-dropping the folder
    // onto the playlist restores removed tracks (including the newly added file).
    core.remove_track(0).expect("remove from playlist");
    assert!(names(&core).is_empty());
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    let request = core
        .begin_playlist_scan(&[playlist_folder.to_string_lossy().to_string()])
        .expect("begin playlist rescan");
    assert_eq!(run_add(&mut core, request), 2);
    assert_eq!(names(&core), vec!["pl1.wav", "pl2.wav"]);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert_eq!(core.state().sources.len(), 1);

    // Playing from the library appends the track to the playlist queue and
    // persists it without registering a new library source.
    let lib1 = core
        .state()
        .library_tracks
        .iter()
        .find(|track| track.file_name == "lib1.wav")
        .expect("lib1 in library")
        .path
        .clone();
    core.play_library_path(&lib1).expect("play library track");
    assert_eq!(names(&core), vec!["pl1.wav", "pl2.wav", "lib1.wav"]);
    assert_eq!(core.playback_status(), PlaybackStatus::Playing);
    assert_eq!(library_names(&core), vec!["lib1.wav", "lib2.wav"]);
    assert_eq!(core.state().sources.len(), 1);

    let reopened = AppCore::new(Some(config)).expect("reopen after library play");
    assert_eq!(names(&reopened), vec!["pl1.wav", "pl2.wav", "lib1.wav"]);
    assert_eq!(library_names(&reopened), vec!["lib1.wav", "lib2.wav"]);
    assert_eq!(reopened.state().sources.len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn m3u_import_adds_playlist_only_tracks_that_survive_rescan_and_restart() {
    use std::sync::atomic::AtomicBool;
    let root = unique_root("m3u-import-playlist-only-test");
    let music = root.join("music");
    let extras = root.join("extras");
    write_wav(&music.join("m1.wav"), 22_050, 400, 440.0);
    write_wav(&music.join("m2.wav"), 22_050, 400, 550.0);
    write_wav(&extras.join("x1.wav"), 22_050, 400, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    let run_add = |core: &mut AppCore, request: app_core::AddScanRequest| -> usize {
        let cancel = AtomicBool::new(false);
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |_, _| {});
        core.finish_add_paths_scan(&request, outcome)
    };
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let library_names = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };

    // Library-only drop: the music folder is not part of the playlist.
    let request = core
        .begin_library_scan(&[music.to_string_lossy().to_string()])
        .expect("begin library scan");
    assert_eq!(run_add(&mut core, request), 2);
    assert!(names(&core).is_empty());
    assert_eq!(library_names(&core), vec!["m1.wav", "m2.wav"]);
    let sources_before = core.state().sources.clone();
    assert_eq!(sources_before.len(), 1);

    // M3U with one library-only track (absolute) and one outside file (relative).
    let lists = root.join("lists");
    fs::create_dir_all(&lists).expect("create lists dir");
    let m3u = lists.join("mix.m3u");
    fs::write(
        &m3u,
        format!(
            "#EXTM3U\n#EXTINF:1,M2\n{}\n..\\extras\\x1.wav\n",
            music.join("m2.wav").to_str().unwrap()
        ),
    )
    .expect("write mix m3u");
    let added = core.import_m3u(m3u.to_str().unwrap()).expect("import mix m3u");
    assert_eq!(
        added.iter().map(|track| track.file_name.as_str()).collect::<Vec<_>>(),
        vec!["m2.wav", "x1.wav"]
    );
    assert_eq!(names(&core), vec!["m2.wav", "x1.wav"]);
    assert_eq!(library_names(&core), vec!["m1.wav", "m2.wav"]);
    assert_eq!(
        core.state().sources,
        sources_before,
        "M3U import must not register sources"
    );
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved["playlistExtras"].as_array().map(Vec::len), Some(2));
    assert_eq!(saved["m3uPaths"].as_array().map(Vec::len), Some(1));

    // The folder watcher's full rescan (triggered by unrelated source changes)
    // and a restart both keep the imported tracks in the playlist.
    let summary = core.rescan_sources();
    assert!(!summary.changed, "rescan must reproduce the same queue");
    assert_eq!(names(&core), vec!["m2.wav", "x1.wav"]);
    assert_eq!(library_names(&core), vec!["m1.wav", "m2.wav"]);
    drop(core);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen after m3u import");
    reopened.set_volume(0.0).expect("mute");
    assert_eq!(names(&reopened), vec!["m2.wav", "x1.wav"]);
    assert_eq!(library_names(&reopened), vec!["m1.wav", "m2.wav"]);
    assert_eq!(reopened.state().sources, sources_before);

    // Reopening the same M3U adds no duplicates and still succeeds.
    let again = reopened
        .import_m3u(m3u.to_str().unwrap())
        .expect("reimport mix m3u");
    assert!(again.is_empty());
    assert_eq!(names(&reopened), vec!["m2.wav", "x1.wav"]);

    // Removing an imported track and opening the M3U again restores it at the end.
    reopened.remove_track(0).expect("remove imported track");
    assert_eq!(names(&reopened), vec!["x1.wav"]);
    let restored = reopened
        .import_m3u(m3u.to_str().unwrap())
        .expect("restore from mix m3u");
    assert_eq!(
        restored.iter().map(|track| track.file_name.as_str()).collect::<Vec<_>>(),
        vec!["m2.wav"]
    );
    assert_eq!(names(&reopened), vec!["x1.wav", "m2.wav"]);
    let summary = reopened.rescan_sources();
    assert!(!summary.changed, "restored track survives the next rescan");
    assert_eq!(names(&reopened), vec!["x1.wav", "m2.wav"]);

    // An M3U with no playable files fails and is not remembered.
    let bad = lists.join("bad.m3u");
    fs::write(&bad, "#EXTM3U\nC:\\definitely-missing\\nope.wav\n").expect("write bad m3u");
    assert!(reopened.import_m3u(bad.to_str().unwrap()).is_err());
    assert_eq!(reopened.state().m3u_paths.len(), 1);
    assert!(reopened.state().m3u_paths[0].ends_with("mix.m3u"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_drop_keeps_removed_playlist_tracks_out_of_playlist() {
    let root = unique_root("library-playlist-exclusion-test");
    let legacy = root.join("legacy");
    let library_folder = root.join("library");
    write_wav(&legacy.join("a.wav"), 22_050, 400, 440.0);
    write_wav(&legacy.join("b.wav"), 22_050, 400, 550.0);
    write_wav(&library_folder.join("x.wav"), 22_050, 400, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    let run_add = |core: &mut AppCore, request: app_core::AddScanRequest| -> usize {
        let cancel = AtomicBool::new(false);
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |_, _| {});
        core.finish_add_paths_scan(&request, outcome)
    };
    let names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let library_names = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };

    // Legacy add: existing behavior keeps legacy sources in both library and playlist.
    core.add_paths(&[legacy.to_string_lossy().to_string()])
        .expect("legacy add");
    assert_eq!(names(&core), vec!["a.wav", "b.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav"]);

    // Removing a track from the playlist must not remove it from the library.
    core.remove_track(0).expect("remove a.wav from playlist");
    assert_eq!(names(&core), vec!["b.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav"]);
    assert!(!core.rescan_sources().changed);
    assert_eq!(names(&core), vec!["b.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav"]);
    let reopened = AppCore::new(Some(config.clone())).expect("reopen after removal");
    assert_eq!(names(&reopened), vec!["b.wav"]);
    assert_eq!(library_names(&reopened), vec!["a.wav", "b.wav"]);

    // Dropping a new folder on the library must not clear playlist removal memory
    // or re-add the removed legacy track to the playlist.
    let request = core
        .begin_library_scan(&[library_folder.to_string_lossy().to_string()])
        .expect("begin library scan");
    assert_eq!(run_add(&mut core, request), 1);
    assert_eq!(names(&core), vec!["b.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav"]);
    let reopened = AppCore::new(Some(config.clone())).expect("reopen after library drop");
    assert_eq!(names(&reopened), vec!["b.wav"]);
    assert_eq!(library_names(&reopened), vec!["a.wav", "b.wav", "x.wav"]);
    assert_eq!(reopened.state().sources.len(), 2);

    // Re-adding the already-known legacy source (legacy combined add) restores the
    // removed track and the source stays a legacy auto-playlist source.
    let _ = core
        .add_paths(&[legacy.to_string_lossy().to_string()])
        .expect("legacy re-add restores a.wav");
    assert_eq!(names(&core), vec!["b.wav", "a.wav"]);
    let mut core = AppCore::new(Some(config.clone())).expect("reopen after legacy re-add");
    core.set_volume(0.0).expect("mute");
    assert_eq!(names(&core), vec!["b.wav", "a.wav"]);

    // Dropping the existing legacy source on the library leaves playlist untouched.
    let request = core
        .begin_library_scan(&[legacy.to_string_lossy().to_string()])
        .expect("begin library drop of legacy source");
    assert_eq!(run_add(&mut core, request), 0);
    assert_eq!(names(&core), vec!["b.wav", "a.wav"]);
    let reopened = AppCore::new(Some(config.clone())).expect("reopen after legacy library drop");
    assert_eq!(names(&reopened), vec!["b.wav", "a.wav"]);
    assert_eq!(library_names(&reopened), vec!["a.wav", "b.wav", "x.wav"]);

    // Explicitly dropping the legacy folder on the playlist clears removals only
    // for that folder and restores the removed tracks to the playlist.
    core.remove_track(0).expect("remove b.wav");
    core.remove_track(0).expect("remove a.wav");
    assert!(names(&core).is_empty());
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav"]);
    let request = core
        .begin_playlist_scan(&[legacy.to_string_lossy().to_string()])
        .expect("begin playlist scan of legacy folder");
    assert_eq!(run_add(&mut core, request), 2);
    assert_eq!(names(&core), vec!["a.wav", "b.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav"]);
    assert_eq!(core.state().sources.len(), 2, "playlist drop adds no source");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn background_initial_scan_separates_library_only_sources() {
    let root = unique_root("bgscan-library-only-test");
    let legacy = root.join("legacy");
    let library_only = root.join("library-only");
    write_wav(&legacy.join("a.wav"), 22_050, 400, 440.0);
    write_wav(&library_only.join("x.wav"), 22_050, 400, 550.0);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(root.join("config")).expect("create config dir");
    fs::write(
        &config,
        serde_json::json!({
            "sources": [legacy.to_string_lossy(), library_only.to_string_lossy()],
            "libraryOnlySources": [library_only.to_string_lossy()],
            "volume": 0.0
        })
        .to_string(),
    )
    .expect("write settings");

    let mut core = AppCore::new_deferred(Some(config.clone())).expect("deferred core");
    let request = core.begin_scan();
    let cancel = AtomicBool::new(false);
    let outcome = app_core::run_background_scan(request.clone(), &cancel, &mut |_, _| {});
    assert_eq!(outcome.tracks.len(), 2, "background scan covers the whole library");
    let summary = core.finish_background_scan(&request, outcome);
    assert!(summary.changed);
    let state = core.state();
    let library: Vec<&str> = state
        .library_tracks
        .iter()
        .map(|track| track.file_name.as_str())
        .collect();
    let queue: Vec<&str> = state.queue.iter().map(|track| track.file_name.as_str()).collect();
    assert_eq!(library, vec!["a.wav", "x.wav"]);
    assert_eq!(queue, vec!["a.wav"], "library-only source stays out of the playlist");
    assert_eq!(state.sources.len(), 2);
    assert!(core.tick().state.is_some(), "scanned library is emitted");

    let reopened = AppCore::new(Some(config)).expect("reopen with library-only source");
    let reopened_state = reopened.state();
    let library: Vec<&str> = reopened_state
        .library_tracks
        .iter()
        .map(|track| track.file_name.as_str())
        .collect();
    let queue: Vec<&str> = reopened_state
        .queue
        .iter()
        .map(|track| track.file_name.as_str())
        .collect();
    assert_eq!(library, vec!["a.wav", "x.wav"]);
    assert_eq!(queue, vec!["a.wav"]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_sidebar_delete_hides_without_touching_playlist() {
    let root = unique_root("library-delete-test");
    let music = root.join("music");
    write_wav(&music.join("album-a").join("a1.wav"), 22_050, 400, 440.0);
    write_wav(&music.join("album-a").join("a2.wav"), 22_050, 400, 450.0);
    write_wav(&music.join("album-b").join("b1.wav"), 22_050, 400, 550.0);
    write_wav(&music.join("album-c").join("c1.wav"), 22_050, 400, 660.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    core.add_paths(&[music.to_string_lossy().to_string()]).expect("add music");
    let run_add = |core: &mut AppCore, request: app_core::AddScanRequest| -> usize {
        let cancel = AtomicBool::new(false);
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |_, _| {});
        core.finish_add_paths_scan(&request, outcome)
    };
    let library_names = |core: &AppCore| -> Vec<String> {
        let mut names: Vec<String> = core
            .state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect();
        names.sort();
        names
    };
    let queue_names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let saved_json = |config: &Path| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(config).expect("read settings")).expect("json")
    };

    // 1) List-only deletion of one library track: hidden from the library,
    // file kept and playlist entry preserved independently.
    let a1 = core
        .state()
        .library_tracks
        .iter()
        .find(|track| track.file_name == "a1.wav")
        .cloned()
        .expect("a1 in library");
    core.delete_library_track_with_mode(&a1.path, false)
        .expect("list-only library track delete");
    assert_eq!(library_names(&core), vec!["a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert!(music.join("album-a").join("a1.wav").is_file(), "file stays on disk");
    let saved = saved_json(&config);
    assert_eq!(saved["excludedLibraryTracks"].as_array().map(Vec::len), Some(1));
    assert!(saved["playlistExtras"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row.as_str().is_some_and(|text| text.ends_with("a1.wav")))));
    assert!(!core.rescan_sources().changed);
    assert_eq!(library_names(&core), vec!["a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    let mut core = AppCore::new(Some(config.clone())).expect("reopen after track delete");
    assert_eq!(library_names(&core), vec!["a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);

    // 2) List-only deletion of a library folder: folder hidden from the library,
    // files stay on disk and playlist keeps the folder's tracks.
    let b1 = core
        .state()
        .library_tracks
        .iter()
        .find(|track| track.file_name == "b1.wav")
        .cloned()
        .expect("b1 in library");
    let folder_b = b1.folder_key.clone();
    let removed = core
        .delete_library_folder_with_mode(&folder_b, false)
        .expect("list-only library folder delete");
    assert_eq!(removed, 1);
    assert_eq!(library_names(&core), vec!["a2.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert!(music.join("album-b").join("b1.wav").is_file());
    assert!(core.state().library_folder_order.iter().all(|key| !key.eq_ignore_ascii_case(&folder_b)));
    let saved = saved_json(&config);
    assert_eq!(saved["excludedLibraryFolders"].as_array().map(Vec::len), Some(1));
    assert!(!core.rescan_sources().changed);
    let mut core = AppCore::new(Some(config.clone())).expect("reopen after folder delete");
    assert_eq!(library_names(&core), vec!["a2.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);

    // 2b) Filesystem events stay filtered: editing the hidden track keeps it
    // hidden in the library (playlist entry refreshes), and a new file in the
    // hidden folder is not resurrected into either list.
    let hidden_b2 = music.join("album-b").join("b2.wav");
    let hidden_a1 = music.join("album-a").join("a1.wav");
    write_wav(&hidden_b2, 22_050, 420, 560.0);
    write_wav(&hidden_a1, 22_050, 420, 441.0);
    let _ = core.apply_fs_changes(&[hidden_b2.clone(), hidden_a1.clone()]);
    assert_eq!(library_names(&core), vec!["a2.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    fs::remove_file(&hidden_b2).expect("remove temp hidden file");
    let _ = core.apply_fs_changes(&[hidden_b2]);

    // 3) Re-adding the source to the library revives the hidden track/folder in
    // the library only (playlist stays unchanged).
    let request = core
        .begin_library_scan(&[music.to_string_lossy().to_string()])
        .expect("begin library revive scan");
    assert_eq!(run_add(&mut core, request), 2, "a1.wav and b1.wav return");
    assert_eq!(library_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert!(core.state().library_folder_order.iter().any(|key| key.eq_ignore_ascii_case(&folder_b)));
    let saved = saved_json(&config);
    assert!(saved["excludedLibraryTracks"].as_array().is_some_and(Vec::is_empty));
    assert!(saved["excludedLibraryFolders"].as_array().is_some_and(Vec::is_empty));

    // 4) Deleting a library-only track (not in the playlist) must not add it to
    // the playlist; the hidden state persists across restart until re-added.
    let libonly = root.join("libonly");
    write_wav(&libonly.join("x.wav"), 22_050, 400, 770.0);
    let request = core
        .begin_library_scan(&[libonly.to_string_lossy().to_string()])
        .expect("begin library-only add");
    assert_eq!(run_add(&mut core, request), 1);
    assert_eq!(library_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav", "x.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    let x_path = core
        .state()
        .library_tracks
        .iter()
        .find(|track| track.file_name == "x.wav")
        .expect("x in library")
        .path
        .clone();
    core.delete_library_track_with_mode(&x_path, false)
        .expect("delete library-only track");
    assert_eq!(library_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&core), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    let reopened = AppCore::new(Some(config)).expect("reopen after library-only track delete");
    assert_eq!(library_names(&reopened), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);
    assert_eq!(queue_names(&reopened), vec!["a1.wav", "a2.wav", "b1.wav", "c1.wav"]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn drag_library_to_playlist_adds_only_to_queue() {
    let root = unique_root("library-drag-playlist-test");
    let legacy = root.join("legacy");
    let library_only = root.join("library-only");
    write_wav(&legacy.join("a.wav"), 22_050, 400, 440.0);
    write_wav(&legacy.join("b.wav"), 22_050, 400, 550.0);
    write_wav(&library_only.join("x.wav"), 22_050, 400, 660.0);
    write_wav(&library_only.join("y.wav"), 22_050, 400, 770.0);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_volume(0.0).expect("mute");
    let run_add = |core: &mut AppCore, request: app_core::AddScanRequest| -> usize {
        let cancel = AtomicBool::new(false);
        let outcome = run_add_paths_scan(request.clone(), &cancel, &mut |_, _| {});
        core.finish_add_paths_scan(&request, outcome)
    };
    let queue_names = |core: &AppCore| -> Vec<String> {
        core.state().queue.iter().map(|track| track.file_name.clone()).collect()
    };
    let library_names = |core: &AppCore| -> Vec<String> {
        core.state()
            .library_tracks
            .iter()
            .map(|track| track.file_name.clone())
            .collect()
    };
    let library_path = |core: &AppCore, name: &str| -> String {
        core.state()
            .library_tracks
            .iter()
            .find(|track| track.file_name == name)
            .unwrap_or_else(|| panic!("{name} in library"))
            .path
            .clone()
    };

    // Legacy source is in both library and playlist; remove "a.wav" from playlist.
    core.add_paths(&[legacy.to_string_lossy().to_string()]).expect("legacy add");
    core.remove_track(0).expect("remove a.wav from playlist");
    assert_eq!(queue_names(&core), vec!["b.wav"]);
    // Library-only source exists only in the library.
    let request = core
        .begin_library_scan(&[library_only.to_string_lossy().to_string()])
        .expect("begin library scan");
    assert_eq!(run_add(&mut core, request), 2);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    assert_eq!(queue_names(&core), vec!["b.wav"]);

    // Drag library-only folder tracks x/y -> playlist only.
    let x_path = library_path(&core, "x.wav");
    let y_path = library_path(&core, "y.wav");
    let added = core
        .add_library_paths_to_playlist(&[x_path.clone(), y_path.clone()])
        .expect("drag library-only folder to playlist");
    assert_eq!(added, 2);
    assert_eq!(queue_names(&core), vec!["b.wav", "x.wav", "y.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    assert_eq!(core.state().sources.len(), 2, "dragging to playlist adds no source");
    // Duplicate drag adds nothing and creates no duplicate queue row.
    assert_eq!(
        core.add_library_paths_to_playlist(&[x_path.clone()]).expect("duplicate drag"),
        0
    );
    assert_eq!(queue_names(&core), vec!["b.wav", "x.wav", "y.wav"]);

    // Dragging a previously removed legacy track restores it in the playlist only.
    let a_path = library_path(&core, "a.wav");
    assert_eq!(
        core.add_library_paths_to_playlist(&[a_path]).expect("drag removed legacy track"),
        1
    );
    assert_eq!(queue_names(&core), vec!["b.wav", "x.wav", "y.wav", "a.wav"]);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["sources"].as_array().map(Vec::len), Some(2));
    assert!(saved["excludedTracks"].as_array().is_some_and(Vec::is_empty));
    assert!(saved["playlistExtras"]
        .as_array()
        .is_some_and(|rows| rows.len() >= 3));

    // Rescan and restart preserve the queue/library separation and order.
    assert!(!core.rescan_sources().changed);
    assert_eq!(library_names(&core), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    assert_eq!(queue_names(&core), vec!["b.wav", "x.wav", "y.wav", "a.wav"]);
    let mut reopened = AppCore::new(Some(config.clone())).expect("reopen");
    assert_eq!(library_names(&reopened), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    assert_eq!(queue_names(&reopened), vec!["b.wav", "x.wav", "y.wav", "a.wav"]);
    assert_eq!(reopened.state().sources.len(), 2);

    // Deleting a library->playlist track from the playlist keeps it in the library.
    let x_index = reopened
        .state()
        .queue
        .iter()
        .position(|track| track.file_name == "x.wav")
        .expect("x in queue");
    reopened.remove_track(x_index).expect("remove x from playlist");
    assert_eq!(queue_names(&reopened), vec!["b.wav", "y.wav", "a.wav"]);
    assert_eq!(library_names(&reopened), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    let after = AppCore::new(Some(config)).expect("reopen after playlist removal");
    assert_eq!(library_names(&after), vec!["a.wav", "b.wav", "x.wav", "y.wav"]);
    assert_eq!(queue_names(&after), vec!["b.wav", "y.wav", "a.wav"]);

    // Unknown paths fail cleanly.
    assert!(reopened
        .add_library_paths_to_playlist(&["C:\\no-such-library-track.wav".to_string()])
        .is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn library_thumbnail_tracks_view_persists() {
    let root = unique_root("library-thumbnail-tracks-view-test");
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    core.set_library_view(LibraryView::ThumbnailTracks)
        .expect("set thumbnail tracks view");
    assert_eq!(core.state().library_view, LibraryView::ThumbnailTracks);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["libraryView"], serde_json::json!("thumbnailTracks"));
    let reopened = AppCore::new(Some(config)).expect("reopen");
    assert_eq!(reopened.state().library_view, LibraryView::ThumbnailTracks);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_library_thumbnail_view_loads_as_thumbnail_tracks() {
    let root = unique_root("library-legacy-thumbnail-view-test");
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(config.parent().expect("config parent")).expect("create config dir");
    fs::write(
        &config,
        r#"{"volume":0.5,"skin":"default","libraryView":"thumbnail"}"#,
    )
    .expect("write legacy thumbnail setting");
    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required");
    assert_eq!(core.state().library_view, LibraryView::ThumbnailTracks);
    core.set_library_view(LibraryView::Grid).expect("set grid");
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["libraryView"], "grid");
    let _ = fs::remove_dir_all(&root);
}

fn player_top_layout(player_height: f32, library_width: f32, hidden_library: bool) -> LayoutConfig {
    LayoutConfig {
        version: LAYOUT_VERSION,
        preset: "player-top".to_string(),
        root: layout_split(
            LayoutDirection::Column,
            vec![LayoutSize::Px(player_height), LayoutSize::Fill],
            vec![
                layout_leaf(PanelId::Player, false),
                layout_split(
                    LayoutDirection::Row,
                    vec![LayoutSize::Px(library_width), LayoutSize::Fill],
                    vec![
                        layout_leaf(PanelId::Library, hidden_library),
                        layout_leaf(PanelId::Playlist, false),
                    ],
                ),
            ],
        ),
    }
}

#[test]
fn layout_migrates_from_legacy_fields_and_persists() {
    let root = std::env::temp_dir().join(format!("momsory-layout-migrate-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let config = root.join("config").join("settings.json");
    fs::create_dir_all(config.parent().expect("config parent")).expect("create config dir");
    fs::write(
        &config,
        r#"{"libraryWidth": 432, "libraryHidden": true, "playlistHidden": true, "volume": 0.5}"#,
    )
    .expect("write legacy settings");

    let core = AppCore::new(Some(config.clone())).expect("open core");
    let state = core.state();
    assert_eq!(state.layout.version, LAYOUT_VERSION);
    assert_eq!(state.layout.preset, "default");
    assert_eq!(state.layout.library_width(), Some(432.0));
    assert!(state.layout.panel_hidden(PanelId::Library));
    assert!(state.layout.panel_hidden(PanelId::Playlist));
    assert!(!state.layout.panel_hidden(PanelId::Player));
    assert!(state.library_hidden);
    assert!(state.playlist_hidden);
    assert_eq!(state.library_width, 432.0);
    match &state.layout.root {
        LayoutNode::Split {
            direction,
            sizes,
            children,
        } => {
            assert_eq!(*direction, LayoutDirection::Row);
            assert_eq!(sizes, &vec![LayoutSize::Px(432.0), LayoutSize::Fill]);
            match &children[1] {
                LayoutNode::Split {
                    direction,
                    sizes,
                    children: inner,
                } => {
                    assert_eq!(*direction, LayoutDirection::Column);
                    assert_eq!(sizes, &vec![LayoutSize::Auto, LayoutSize::Fill]);
                    assert_eq!(inner[0], layout_leaf(PanelId::Player, false));
                    assert_eq!(inner[1], layout_leaf(PanelId::Playlist, true));
                }
                other => panic!("expected nested column split, got {other:?}"),
            }
        }
        other => panic!("expected root row split, got {other:?}"),
    }

    // The migrated layout is written immediately with its version + legacy sync.
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read migrated settings"))
            .expect("json");
    assert_eq!(saved["layout"]["version"], serde_json::json!(1));
    assert_eq!(saved["layout"]["preset"], serde_json::json!("default"));
    assert_eq!(
        saved["layout"]["root"]["sizes"][0],
        serde_json::json!(432.0)
    );
    assert_eq!(
        saved["layout"]["root"]["children"][0]["hidden"],
        serde_json::json!(true)
    );
    assert_eq!(saved["libraryWidth"], serde_json::json!(432.0));
    assert_eq!(saved["libraryHidden"], serde_json::json!(true));
    assert_eq!(saved["playlistHidden"], serde_json::json!(true));

    // Once a versioned layout exists it wins over conflicting legacy fields.
    let mut conflicting = saved.clone();
    conflicting["libraryWidth"] = serde_json::json!(250.0);
    conflicting["libraryHidden"] = serde_json::json!(false);
    conflicting["playlistHidden"] = serde_json::json!(false);
    fs::write(&config, conflicting.to_string()).expect("write conflicting settings");
    let reopened = AppCore::new(Some(config.clone())).expect("reopen core");
    let restored = reopened.state();
    assert_eq!(restored.layout.library_width(), Some(432.0));
    assert!(restored.layout.panel_hidden(PanelId::Library));
    assert!(restored.layout.panel_hidden(PanelId::Playlist));
    assert_eq!(restored.library_width, 432.0);
    assert!(restored.library_hidden);
    assert!(restored.playlist_hidden);

    // Legacy setters keep editing the tree (hidden leaves + library size).
    let mut core = reopened;
    core.set_library_hidden(false).expect("show library");
    core.set_playlist_hidden(false).expect("show playlist");
    core.set_library_width(480.0).expect("resize library");
    let updated = core.state();
    assert!(!updated.library_hidden && !updated.playlist_hidden);
    assert!(!updated.layout.panel_hidden(PanelId::Library));
    assert!(!updated.layout.panel_hidden(PanelId::Playlist));
    assert_eq!(updated.layout.library_width(), Some(480.0));
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(
        saved["layout"]["root"]["children"][0]["hidden"],
        serde_json::json!(false)
    );
    assert_eq!(
        saved["layout"]["root"]["children"][1]["children"][1]["hidden"],
        serde_json::json!(false)
    );
    assert_eq!(
        saved["layout"]["root"]["sizes"][0],
        serde_json::json!(480.0)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn set_layout_validates_presets_and_persists() {
    let root = std::env::temp_dir().join(format!("momsory-layout-set-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let config = root.join("config").join("settings.json");
    let mut core = AppCore::new(Some(config.clone())).expect("open core");

    // Player spans the top; library width 9999 is clamped to 560.
    core.set_layout(player_top_layout(300.0, 9999.0, false))
        .expect("set player-top");
    let emitted = core.tick().state.expect("layout change dirties state");
    assert_eq!(emitted.layout.preset, "player-top");
    assert_eq!(emitted.layout.panel_size(PanelId::Player), Some(LayoutSize::Px(300.0)));
    assert_eq!(emitted.layout.library_width(), Some(560.0));
    assert_eq!(emitted.library_width, 560.0);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).expect("read settings")).expect("json");
    assert_eq!(saved["layout"]["version"], serde_json::json!(1));
    assert_eq!(saved["layout"]["preset"], serde_json::json!("player-top"));
    assert_eq!(
        saved["layout"]["root"]["sizes"][0],
        serde_json::json!(300.0)
    );
    assert_eq!(
        saved["layout"]["root"]["children"][1]["sizes"][0],
        serde_json::json!(560.0)
    );
    assert_eq!(saved["libraryWidth"], serde_json::json!(560.0));

    // Applying the exact same layout again is a no-op.
    core.set_layout(emitted.layout.clone()).expect("idempotent");
    assert!(core.tick().state.is_none());

    // Invalid layouts are rejected and keep the previous layout.
    let before = core.state().layout;
    let mut bad_version = player_top_layout(300.0, 310.0, false);
    bad_version.version = 2;
    assert!(core.set_layout(bad_version).is_err());
    let mut duplicate_panel = player_top_layout(300.0, 310.0, false);
    if let LayoutNode::Split { children, .. } = &mut duplicate_panel.root {
        children[0] = layout_leaf(PanelId::Library, false);
    }
    assert!(core.set_layout(duplicate_panel).is_err());
    let mut two_fills = player_top_layout(300.0, 310.0, false);
    if let LayoutNode::Split { sizes, .. } = &mut two_fills.root {
        sizes[0] = LayoutSize::Fill;
    }
    assert!(core.set_layout(two_fills).is_err());
    let mut bad_sizes = player_top_layout(300.0, 310.0, false);
    if let LayoutNode::Split { sizes, .. } = &mut bad_sizes.root {
        sizes.pop();
    }
    assert!(core.set_layout(bad_sizes).is_err());
    let mut missing_panel = player_top_layout(300.0, 310.0, false);
    if let LayoutNode::Split { children, .. } = &mut missing_panel.root {
        children[1] = layout_leaf(PanelId::Playlist, false);
    }
    assert!(core.set_layout(missing_panel).is_err());
    assert_eq!(core.state().layout, before);

    // Unknown preset ids normalize to "custom"; hidden leaves are stored in the
    // tree and mirrored to the legacy snapshot/settings fields.
    let library_right = LayoutConfig {
        version: LAYOUT_VERSION,
        preset: "made-up".to_string(),
        root: layout_split(
            LayoutDirection::Row,
            vec![LayoutSize::Fill, LayoutSize::Px(100.0)],
            vec![
                layout_split(
                    LayoutDirection::Column,
                    vec![LayoutSize::Auto, LayoutSize::Fill],
                    vec![
                        layout_leaf(PanelId::Player, false),
                        layout_leaf(PanelId::Playlist, true),
                    ],
                ),
                layout_leaf(PanelId::Library, true),
            ],
        ),
    };
    core.set_layout(library_right).expect("set library-right");
    let current = core.state();
    assert_eq!(current.layout.preset, "custom");
    assert_eq!(current.layout.panel_size(PanelId::Player), Some(LayoutSize::Auto));
    assert_eq!(current.layout.library_width(), Some(220.0));
    assert!(current.layout.panel_hidden(PanelId::Library));
    assert!(current.layout.panel_hidden(PanelId::Playlist));
    assert!(current.library_hidden && current.playlist_hidden);
    assert_eq!(current.library_width, 220.0);

    drop(core);
    let reopened = AppCore::new(Some(config)).expect("reopen core");
    let restored = reopened.state();
    assert_eq!(restored.layout.preset, "custom");
    assert_eq!(restored.layout.library_width(), Some(220.0));
    assert_eq!(restored.layout.panel_size(PanelId::Player), Some(LayoutSize::Auto));
    assert!(restored.layout.panel_hidden(PanelId::Library));
    assert!(restored.layout.panel_hidden(PanelId::Playlist));
    assert_eq!(restored.library_width, 220.0);
    assert!(restored.library_hidden && restored.playlist_hidden);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cover_thumbnails_downscale_large_raster_and_preserve_small_or_invalid_images() {
    let root = unique_root("cover-thumb-test");
    fs::create_dir_all(&root).expect("root");

    let large = root.join("large.png");
    let pixels = image::RgbImage::from_fn(1600, 800, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x * 7 + y * 13) % 256) as u8])
    });
    image::DynamicImage::ImageRgb8(pixels)
        .save(&large)
        .expect("save large png");
    let thumb = read_cover_thumb_bytes(large.to_str().unwrap(), 512).expect("large thumb");
    assert!(thumb.starts_with(&[0xff, 0xd8]), "large raster becomes JPEG");
    let decoded = image::load_from_memory(&thumb).expect("decode thumb");
    assert_eq!((decoded.width(), decoded.height()), (512, 256));
    let large_bytes = fs::metadata(&large).expect("large metadata").len();
    assert!(thumb.len() < large_bytes as usize);

    let small = root.join("small.png");
    let pixels = image::RgbImage::from_pixel(64, 48, image::Rgb([10, 20, 30]));
    image::DynamicImage::ImageRgb8(pixels)
        .save(&small)
        .expect("save small png");
    let original = fs::read(&small).expect("read small");
    assert_eq!(
        read_cover_thumb_bytes(small.to_str().unwrap(), 640).expect("small thumb"),
        original,
        "images within the limit are returned untouched"
    );

    let broken = root.join("broken.png");
    fs::write(&broken, b"\x89PNG\r\n\x1a\nfake-cover").expect("write broken");
    assert_eq!(
        read_cover_thumb_bytes(broken.to_str().unwrap(), 64).expect("broken thumb"),
        b"\x89PNG\r\n\x1a\nfake-cover",
        "undecodable files fall back to raw bytes"
    );

    let not_image = root.join("notes.txt");
    fs::write(&not_image, "hi").expect("write notes");
    assert!(read_cover_thumb_bytes(not_image.to_str().unwrap(), 640).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn user_plugin_package_install_update_and_remove() {
    use std::collections::BTreeMap;

    let root = std::env::temp_dir().join(format!(
        "momsory-plugin-install-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let manifest_v1 = r#"{
      "abiVersion": 1,
      "id": "pulse-lines",
      "name": "Pulse Lines",
      "version": "1.0.0",
      "author": "tester",
      "description": "remote visualizer fixture",
      "kind": "visualizer",
      "entry": "visualizer.js"
    }"#;
    let js_v1 = "function onFrame(data) { return [[\"circle\", 10, 10, 2, \"#fff\"]]; }";
    let package = |manifest: &str, js: &str| -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        files.insert("plugin.json".to_string(), manifest.as_bytes().to_vec());
        files.insert("visualizer.js".to_string(), js.as_bytes().to_vec());
        files
    };

    let mut core = AppCore::new(Some(config.clone())).expect("audio device is required for this test");

    // Install a valid visualizer package from its "download" file map.
    let manifest = core
        .install_user_plugin("pulse-lines", &package(manifest_v1, js_v1))
        .expect("valid package installs");
    assert_eq!(manifest.id, "pulse-lines");
    assert_eq!(manifest.version, "1.0.0");
    let plugin_dir = root.join("config").join("plugins").join("pulse-lines");
    assert!(plugin_dir.join("plugin.json").is_file());
    assert!(plugin_dir.join("visualizer.js").is_file());
    let state = core.state();
    let installed = state
        .plugins
        .iter()
        .find(|plugin| plugin.id == "pulse-lines")
        .expect("installed plugin listed");
    assert!(!installed.built_in);
    assert_eq!(installed.kind, "visualizer");
    assert_eq!(installed.author.as_deref(), Some("tester"));
    assert!(!installed.enabled);
    // Activating it makes the JS source available for the host.
    core.set_plugin_enabled("pulse-lines", true).expect("enable visualizer");
    assert_eq!(core.state().active_visualizer.as_deref(), Some("pulse-lines"));
    assert_eq!(
        core.get_visualizer_script("pulse-lines").expect("script"),
        js_v1
    );

    // Re-installing with the same id replaces files and updates the version.
    let manifest_v2 = manifest_v1.replace("\"1.0.0\"", "\"1.1.0\"");
    let js_v2 = "function onFrame() { return []; }";
    let updated = core
        .install_user_plugin("pulse-lines", &package(&manifest_v2, js_v2))
        .expect("update installs");
    assert_eq!(updated.version, "1.1.0");
    assert_eq!(
        fs::read_to_string(plugin_dir.join("visualizer.js")).unwrap(),
        js_v2
    );
    assert_eq!(core.get_visualizer_script("pulse-lines").unwrap(), js_v2);
    // No staging/backup folders are left behind.
    let leftovers: Vec<String> = fs::read_dir(root.join("config").join("plugins"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");

    // Rejections leave the installed plugin and folder untouched.
    let mut mismatch = package(manifest_v1, "tampered");
    assert!(core
        .install_user_plugin("other-id", &mismatch)
        .unwrap_err()
        .contains("다릅니다"));
    assert_eq!(core.get_visualizer_script("pulse-lines").unwrap(), js_v2);
    mismatch.insert("../evil.js".to_string(), b"x".to_vec());
    assert!(core
        .install_user_plugin("pulse-lines", &mismatch)
        .unwrap_err()
        .contains("안전하지 않은"));
    assert!(!plugin_dir.join("../evil.js").exists());
    let mut backslash = package(manifest_v1, "x");
    backslash.insert("dir\\file.js".to_string(), b"x".to_vec());
    assert!(core.install_user_plugin("pulse-lines", &backslash).is_err());
    let mut hidden = package(manifest_v1, "x");
    hidden.insert(".hidden.js".to_string(), b"x".to_vec());
    assert!(core.install_user_plugin("pulse-lines", &hidden).is_err());
    // Built-in ids and malformed ids are rejected even with a valid manifest.
    let builtin_manifest = manifest_v1.replace("pulse-lines", "example-rings");
    assert!(core
        .install_user_plugin("example-rings", &package(&builtin_manifest, js_v1))
        .unwrap_err()
        .contains("내장"));
    assert!(core.install_user_plugin("Bad_ID", &package(manifest_v1, js_v1)).is_err());
    // Missing plugin.json / missing entry file / invalid manifest are rejected.
    let mut no_manifest = package(manifest_v1, js_v1);
    no_manifest.remove("plugin.json");
    assert!(core.install_user_plugin("pulse-lines", &no_manifest).is_err());
    let mut no_entry = package(manifest_v1, js_v1);
    no_entry.remove("visualizer.js");
    assert!(core
        .install_user_plugin("pulse-lines", &no_entry)
        .unwrap_err()
        .contains("entry"));
    let mut bad_manifest = package(manifest_v1, js_v1);
    bad_manifest.insert("plugin.json".to_string(), b"{ not json".to_vec());
    assert!(core.install_user_plugin("pulse-lines", &bad_manifest).is_err());
    assert_eq!(core.get_visualizer_script("pulse-lines").unwrap(), js_v2);

    // Removing the user plugin deletes its folder and prunes active state.
    core.remove_user_plugin("pulse-lines").expect("remove user plugin");
    assert!(!plugin_dir.exists());
    let state = core.state();
    assert!(!state.plugins.iter().any(|plugin| plugin.id == "pulse-lines"));
    assert_eq!(state.active_visualizer, None);
    let saved = fs::read_to_string(&config).expect("settings saved");
    assert!(!saved.contains("pulse-lines"), "settings: {saved}");
    assert!(core.remove_user_plugin("pulse-lines").is_err());
    assert!(core.remove_user_plugin("example-rings").unwrap_err().contains("내장"));
    assert!(core.remove_user_plugin("../escape").is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn updating_an_enabled_dsp_plugin_rebuilds_the_dsp_chain() {
    use std::collections::BTreeMap;
    let root = std::env::temp_dir().join(format!(
        "momsory-plugin-update-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let config = root.join("config").join("settings.json");
    let manifest = |version: &str| -> String {
        format!(
            r#"{{
              "abiVersion": 1,
              "id": "my-dsp",
              "name": "My DSP",
              "version": "{version}",
              "author": "tester",
              "description": "user dsp fixture",
              "kind": "dsp",
              "wasm": "plugin.wasm"
            }}"#
        )
    };
    let package = |manifest: &str, wasm: &[u8]| -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        files.insert("plugin.json".to_string(), manifest.as_bytes().to_vec());
        files.insert("plugin.wasm".to_string(), wasm.to_vec());
        files
    };

    let mut core =
        AppCore::new(Some(config.clone())).expect("audio device is required for this test");
    core.install_user_plugin(
        "my-dsp",
        &package(&manifest("1.0.0"), plugin_host::BUILTIN_EXAMPLE_WASM),
    )
    .expect("install dsp");
    core.set_plugin_enabled("my-dsp", true).expect("enable dsp");
    assert!(core
        .state()
        .plugins
        .iter()
        .any(|plugin| plugin.id == "my-dsp" && plugin.enabled));
    assert!(core.state().error.is_none(), "{:?}", core.state().error);

    // Updating an enabled DSP plugin rebuilds the chain with the new module.
    let updated = core
        .install_user_plugin(
            "my-dsp",
            &package(&manifest("1.1.0"), plugin_host::BUILTIN_EXAMPLE_WASM),
        )
        .expect("update dsp");
    assert_eq!(updated.version, "1.1.0");
    let state = core.state();
    assert!(state.error.is_none(), "{:?}", state.error);
    assert!(state
        .plugins
        .iter()
        .any(|plugin| plugin.id == "my-dsp" && plugin.enabled && plugin.version == "1.1.0"));

    // The rebuild really runs during install: a corrupt replacement module
    // makes the enabled plugin fail to load and surfaces the build error right
    // away instead of silently keeping the old instance.
    core.install_user_plugin("my-dsp", &package(&manifest("1.2.0"), b"not wasm"))
        .expect("corrupt update still replaces files");
    let state = core.state();
    assert!(state.error.is_some(), "rebuild error must be surfaced");
    assert!(state
        .plugins
        .iter()
        .any(|plugin| plugin.id == "my-dsp" && plugin.version == "1.2.0"));

    // Disabled plugins are not rebuilt on update (no error for a corrupt
    // module while disabled; enabling it later still validates and fails).
    core.set_plugin_enabled("my-dsp", false).expect("disable dsp");
    core.install_user_plugin("my-dsp", &package(&manifest("1.3.0"), b"not wasm"))
        .expect("disabled corrupt update installs");
    assert!(core.set_plugin_enabled("my-dsp", true).is_err());

    core.remove_user_plugin("my-dsp").expect("remove dsp");
    let _ = fs::remove_dir_all(&root);
}
