use std::f32::consts::TAU;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use audio_core::{AudioEngine, AudioEvent};

fn write_wav(path: &Path, sample_rate: u32, duration_ms: u32) {
    write_wav_freq(path, sample_rate, duration_ms, 440.0);
}

fn write_wav_freq(path: &Path, sample_rate: u32, duration_ms: u32, frequency: f32) {
    let frames = sample_rate * duration_ms / 1000;
    let mut data = Vec::with_capacity(frames as usize * 2);
    for i in 0..frames {
        let t = i as f32 / sample_rate as f32;
        let sample = (t * frequency * TAU).sin() * 0.2;
        let value = (sample * i16::MAX as f32) as i16;
        data.extend_from_slice(&value.to_le_bytes());
    }

    let data_len = data.len() as u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&data);

    fs::write(path, wav).expect("write test wav");
}

fn wait_for_end(engine: &AudioEngine, serial: u64, timeout: Duration) -> (bool, u64) {
    let start = Instant::now();
    let mut max_position = 0u64;
    while start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(40));
        max_position = max_position.max(engine.position_ms());
        for event in engine.take_events() {
            match event {
                AudioEvent::TrackEnded { serial: s } if s == serial => return (true, max_position),
                AudioEvent::Error { serial: s, message } if s == serial => {
                    panic!("engine error for serial {serial}: {message}")
                }
                _ => {}
            }
        }
    }
    (false, max_position)
}

#[test]
fn plays_seeks_and_finishes_generated_wav() {
    let dir = std::env::temp_dir().join("momsory-audio-core-test");
    fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("tone-1s.wav");

    // Deliberately use a different rate than the device so the resampler path is exercised.
    let engine = AudioEngine::new().expect("an audio output device is required for this test");
    let device_rate = engine.device_rate();
    let file_rate = if device_rate == 44_100 { 48_000 } else { 44_100 };
    write_wav(&path, file_rate, 1000);

    // ---------------------------------------------------------------------
    // 1. Play to the end (silent gain, samples are still consumed).
    // ---------------------------------------------------------------------
    engine.set_volume(0.0);
    engine.play(&path, 42).expect("play");
    let (ended, max_position) = wait_for_end(&engine, 42, Duration::from_secs(6));
    assert!(
        ended,
        "track did not finish in time (max position {max_position} ms, device rate {device_rate})"
    );
    assert!(
        max_position > 500,
        "position did not advance as expected: {max_position} ms"
    );

    // ---------------------------------------------------------------------
    // 2. Pause / resume keeps position, then seek jumps and still ends.
    // ---------------------------------------------------------------------
    engine.play(&path, 43).expect("play for seek test");
    std::thread::sleep(Duration::from_millis(200));
    engine.pause();
    std::thread::sleep(Duration::from_millis(150));
    let paused_a = engine.position_ms();
    std::thread::sleep(Duration::from_millis(150));
    let paused_b = engine.position_ms();
    assert!(
        paused_b.abs_diff(paused_a) <= 50,
        "position moved while paused: {paused_a} -> {paused_b}"
    );
    engine.resume();

    engine.seek(600, 43).expect("seek");
    let seek_start = Instant::now();
    let mut ended_after_seek = false;
    let mut seek_position = 0u64;
    while seek_start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(40));
        seek_position = seek_position.max(engine.position_ms());
        for event in engine.take_events() {
            match event {
                AudioEvent::TrackEnded { serial } if serial == 43 => ended_after_seek = true,
                AudioEvent::Error { serial, message } => {
                    panic!("engine error for serial {serial}: {message}")
                }
                _ => {}
            }
        }
        if ended_after_seek {
            break;
        }
    }
    assert!(ended_after_seek, "track did not end after seek");
    assert!(
        seek_position >= 900,
        "seek position did not reach the end range: {seek_position} ms"
    );
}

#[test]
fn spectrum_and_equalizer_run_while_playing() {
    let dir = std::env::temp_dir().join("momsory-audio-core-test");
    fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("tone-440.wav");
    write_wav(&path, 48_000, 1000);

    let engine = AudioEngine::new().expect("an audio output device is required for this test");
    engine.set_volume(0.0);
    engine.set_spectrum_active(true);
    engine.set_eq_enabled(true);
    let mut gains = [0.0f32; 10];
    gains[5] = 6.0; // 1 kHz boost, exercises the EQ path
    engine.set_eq_gains(gains);

    engine.play(&path, 44).expect("play tone");
    let start = Instant::now();
    let mut peak_band = None;
    let mut peak_value = 0.0f32;
    while start.elapsed() < Duration::from_millis(900) {
        std::thread::sleep(Duration::from_millis(40));
        let snapshot = engine.spectrum_snapshot();
        if let Some((index, value)) = snapshot
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        {
            if *value > peak_value {
                peak_value = *value;
                peak_band = Some(index);
            }
        }
    }
    engine.stop();

    let band = peak_band.expect("spectrum data should flow while playing");
    assert!(
        (10..=16).contains(&band),
        "440 Hz should peak near band 13, got band {band} (value {peak_value})"
    );
    assert!(peak_value > 0.2, "spectrum peak too low: {peak_value}");

    // The same FFT worker feeds stereo LED VU meter levels.
    engine.set_spectrum_active(true);
    engine.play(&path, 46).expect("play tone");
    let mut peak_levels = [0.0f32; 2];
    let level_start = Instant::now();
    while level_start.elapsed() < Duration::from_millis(700) {
        std::thread::sleep(Duration::from_millis(40));
        let levels = engine.levels_snapshot();
        for (slot, value) in peak_levels.iter_mut().zip(levels) {
            *slot = slot.max(value);
        }
    }
    engine.stop();
    assert!(
        peak_levels.iter().all(|value| *value > 0.2),
        "stereo VU levels should rise while playing: {peak_levels:?}"
    );

    engine.set_spectrum_active(false);
    assert_eq!(engine.spectrum_snapshot().iter().sum::<f32>(), 0.0);
    assert_eq!(engine.levels_snapshot(), [0.0, 0.0]);
}

#[test]
fn dsp_plugin_chain_processes_playback_without_errors() {
    let host = plugin_host::PluginHost::new().expect("plugin host");
    let plugin = host
        .instantiate(plugin_host::BUILTIN_EXAMPLE_WASM)
        .expect("instantiate builtin plugin");

    let dir = std::env::temp_dir().join("momsory-audio-core-test");
    fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("plugin-tone.wav");
    write_wav(&path, 44_100, 600);

    let engine = AudioEngine::new().expect("an audio output device is required for this test");
    engine.set_volume(0.0);
    engine.set_plugins(vec![plugin]);
    engine.play(&path, 45).expect("play with plugin chain");
    let (ended, max_position) = wait_for_end(&engine, 45, Duration::from_secs(6));
    assert!(
        ended,
        "track with plugin chain did not finish (max position {max_position} ms)"
    );
    let errors = engine.take_plugin_errors();
    assert!(errors.is_empty(), "plugin chain reported errors: {errors:?}");
    engine.set_plugins(Vec::new());
}

#[test]
fn gapless_next_track_advances_in_the_same_ring() {
    let dir = std::env::temp_dir().join("momsory-audio-core-test");
    fs::create_dir_all(&dir).expect("create temp dir");
    let path_a = dir.join("gapless-a.wav");
    let path_b = dir.join("gapless-b.wav");
    write_wav_freq(&path_a, 44_100, 500, 440.0);
    write_wav_freq(&path_b, 44_100, 500, 660.0);

    let engine = AudioEngine::new().expect("an audio output device is required for this test");
    engine.set_volume(0.0);
    engine.play_with_gain(&path_a, 101, 0.5).expect("play first stream");
    engine
        .set_next_track(Some(audio_core::NextTrack {
            path: path_b.clone(),
            serial: 102,
            gain: 0.5,
        }))
        .expect("schedule next stream");

    let start = Instant::now();
    let mut advanced: Option<(u64, u64, u64)> = None;
    let mut ended_first = false;
    let mut ended_second = false;
    let mut boundary_marked = false;
    let mut position_after_boundary = None;

    while start.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(20));
        for event in engine.take_events() {
            match event {
                AudioEvent::TrackAdvanced {
                    from_serial,
                    to_serial,
                    boundary_frames,
                } => {
                    advanced = Some((from_serial, to_serial, boundary_frames));
                }
                AudioEvent::TrackEnded { serial } => {
                    if serial == 101 {
                        ended_first = true;
                    }
                    if serial == 102 {
                        ended_second = true;
                    }
                }
                AudioEvent::Error { message, .. } => panic!("engine error: {message}"),
            }
        }

        if let Some((_, _, boundary)) = advanced {
            if !boundary_marked && engine.played_frames() >= boundary {
                engine.mark_track_boundary(boundary);
                boundary_marked = true;
                std::thread::sleep(Duration::from_millis(80));
                position_after_boundary = Some(engine.position_ms());
            }
        }
        if ended_second {
            break;
        }
    }

    let (from_serial, to_serial, boundary_frames) =
        advanced.expect("gapless TrackAdvanced event expected");
    assert_eq!((from_serial, to_serial), (101, 102));
    let expected = engine.device_rate() as u64 * 500 / 1000;
    assert!(
        boundary_frames.abs_diff(expected) < expected / 3,
        "boundary {boundary_frames} frames far from expected ~{expected}"
    );
    assert!(
        !ended_first,
        "gapless handoff must not emit TrackEnded for the first stream"
    );
    assert!(ended_second, "second gapless stream must finish with TrackEnded");
    assert!(boundary_marked, "boundary should be reached during playback");
    let position = position_after_boundary.expect("position sample");
    assert!(
        position < 500,
        "position should restart near zero after the gapless boundary, got {position} ms"
    );
}
