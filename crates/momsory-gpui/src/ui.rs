//! momsory native GPUI prototype.
//!
//! Reuses the existing Rust core (`app-core`, `audio-core`, `skin-core`) and
//! draws the window with GPUI Kit (no WebView2, no Svelte). The first milestone
//! proves the foundation: window, library sidebar with search input, playback
//! controls, seek/volume sliders, live spectrum, cover thumbnails, and a
//! Glint-style theme / plugin market surface.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use app_core::{AppCore, PlaybackStatus, PlayerState, PluginInfo, Track, read_cover_thumb_bytes};
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::palette::{Palette, apply_to_gpui_kit, color as c, load_themes};

const TICK_MS: u64 = 33;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PrototypeState {
    active_theme: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarketView {
    Player,
    Themes,
    Plugins,
}

pub struct MomsoryApp {
    core: AppCore,
    state: PlayerState,
    themes: Vec<Palette>,
    theme_idx: usize,
    saved_theme_idx: usize,
    saved_theme_id: String,
    themes_dir: PathBuf,
    state_path: PathBuf,
    theme_warnings: Vec<String>,
    view: MarketView,
    search: Entity<InputState>,
    search_query: String,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    seek_preview: Option<f32>,
    position_ms: u64,
    duration_ms: u64,
    volume_before_mute: Option<f32>,
    spectrum: [f32; 32],
    cover_key: String,
    cover: Option<Arc<Image>>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MomsoryApp {
    pub fn new(
        mut core: AppCore,
        window: &mut Window,
        cx: &mut Context<Self>,
        themes_dir: PathBuf,
        state_path: PathBuf,
    ) -> Self {
        let state = core.state();
        core.set_spectrum_active(true);
        let _ = fs::create_dir_all(&themes_dir);
        let crate::palette::ThemeLibrary {
            themes,
            warnings: theme_warnings,
        } = load_themes(Some(&themes_dir));
        let saved = fs::read_to_string(&state_path)
            .ok()
            .and_then(|text| serde_json::from_str::<PrototypeState>(&text).ok())
            .unwrap_or_default();
        let saved_theme_idx = themes
            .iter()
            .position(|theme| theme.id == saved.active_theme)
            .unwrap_or(0);
        let saved_theme_id = themes
            .get(saved_theme_idx)
            .map(|theme| theme.id.to_string())
            .unwrap_or_default();
        let theme_idx = saved_theme_idx;
        if let Some(palette) = themes.get(theme_idx) {
            apply_to_gpui_kit(cx, palette);
        }

        let volume_value = (state.volume * 100.0).round();
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(volume_value)
        });
        let initial_max = state
            .current_track
            .as_ref()
            .map(|track| track.duration_ms.max(1) as f32)
            .unwrap_or(1000.0);
        let seek = cx.new(|_| SliderState::new().min(0.0).max(initial_max).step(100.0));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("라이브러리 검색…"));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &search,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe(
            &seek,
            |this: &mut Self, _slider, event: &SliderEvent, cx| {
                if this.duration_ms == 0 {
                    return;
                }
                match event {
                    SliderEvent::Change(value) => {
                        let value = slider_value(*value).clamp(0.0, this.duration_ms as f32);
                        this.seek_preview = Some(value);
                        this.position_ms = value.round() as u64;
                        cx.notify();
                    }
                    SliderEvent::Release(value) => {
                        let value = slider_value(*value).clamp(0.0, this.duration_ms as f32);
                        this.seek_preview = None;
                        this.position_ms = value.round() as u64;
                        let _ = this.core.seek(this.position_ms);
                        cx.notify();
                    }
                }
            },
        ));
        subscriptions.push(cx.subscribe(
            &volume,
            |this: &mut Self, _slider, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    let ratio = (slider_value(*value) / 100.0).clamp(0.0, 1.0);
                    let _ = this.core.set_volume(ratio);
                    this.state.volume = ratio;
                    if ratio > 0.0 {
                        this.volume_before_mute = Some(ratio);
                    }
                    cx.notify();
                }
                SliderEvent::Release(_) => {}
            },
        ));

        let mut app = Self {
            core,
            state,
            themes,
            theme_idx,
            saved_theme_idx,
            saved_theme_id,
            themes_dir,
            state_path,
            theme_warnings,
            view: MarketView::Player,
            search,
            search_query: String::new(),
            seek,
            volume,
            seek_preview: None,
            position_ms: 0,
            duration_ms: 0,
            volume_before_mute: None,
            spectrum: [0.0; 32],
            cover_key: String::new(),
            cover: None,
            notice: None,
            _subscriptions: subscriptions,
        };
        app.sync_from_state(window, cx);
        app.ensure_cover(cx);

        // Plays the role of Tauri's 30 Hz host loop: pump the audio engine and
        // push fresh state into the GPUI view.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(TICK_MS))
                    .await;
                if this
                    .update_in(cx, |app, window, cx| app.on_tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        app
    }

    pub fn palette(&self) -> &Palette {
        self.themes
            .get(self.theme_idx)
            .or_else(|| self.themes.first())
            .expect("at least one built-in theme")
    }

    fn sync_from_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = self.core.state();
        self.duration_ms = self
            .state
            .current_track
            .as_ref()
            .map(|track| track.duration_ms)
            .unwrap_or(0);
        if self.seek_preview.is_none() {
            self.position_ms = self.position_ms.min(self.duration_ms.max(0));
        }
        let volume_value = (self.state.volume * 100.0).round();
        self.volume.update(cx, |slider, cx| {
            let current = slider_value(slider.value());
            if (current - volume_value).abs() > 0.5 {
                slider.set_value(volume_value, window, cx);
            }
        });
        self.sync_seek_slider(window, cx);
    }

    fn sync_seek_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let max = self.duration_ms.max(1) as f32;
        let value = self
            .seek_preview
            .unwrap_or(self.position_ms as f32)
            .min(max);
        let dragging = self.seek_preview.is_some();
        self.seek.update(cx, |slider, cx| {
            if (slider.max_value() - max).abs() > 0.5 {
                slider.set_max(max, window, cx);
            }
            if !dragging {
                let current = slider_value(slider.value());
                if (current - value).abs() > 60.0 {
                    slider.set_value(value, window, cx);
                }
            }
        });
    }

    fn ensure_cover(&mut self, cx: &mut Context<Self>) {
        let key = self
            .state
            .current_track
            .as_ref()
            .and_then(|track| track.cover_path.clone())
            .unwrap_or_default();
        if key == self.cover_key {
            return;
        }
        self.cover_key = key.clone();
        self.cover = if key.is_empty() {
            None
        } else {
            match read_cover_thumb_bytes(&key, 512) {
                Ok(bytes) => image_format_for(&bytes)
                    .and_then(|format| Some(Arc::new(Image::from_bytes(format, bytes)))),
                Err(_) => None,
            }
        };
        cx.notify();
    }

    fn on_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tick = self.core.tick();
        let mut dirty = false;
        if let Some(state) = tick.state {
            self.state = state;
            self.duration_ms = self
                .state
                .current_track
                .as_ref()
                .map(|track| track.duration_ms)
                .unwrap_or(0);
            dirty = true;
        }
        if let Some(position) = tick.position {
            if self.seek_preview.is_none() {
                self.position_ms = position.position_ms;
                if position.duration_ms > 0 {
                    self.duration_ms = position.duration_ms;
                }
            }
            dirty = true;
        }
        if let Some(spectrum) = tick.spectrum {
            self.spectrum = spectrum;
            dirty = true;
        }
        self.ensure_cover(cx);
        self.sync_seek_slider(window, cx);
        if dirty {
            cx.notify();
        }
    }

    fn play_library_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.play_library_path(path) {
            self.notice = Some(error);
        } else {
            self.position_ms = 0;
            self.seek_preview = None;
            self.notice = None;
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn play_queue_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.play_index(index) {
            self.notice = Some(error);
        } else {
            self.position_ms = 0;
            self.seek_preview = None;
            self.notice = None;
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = match self.state.status {
            PlaybackStatus::Stopped => {
                if let Some(index) = self.state.current_index {
                    self.core.play_index(index).map(|_| ())
                } else if let Some(first) = self.state.queue.first() {
                    let path = first.path.clone();
                    self.core
                        .play_index(0)
                        .map(|_| ())
                        .or_else(|_| self.core.play_library_path(&path).map(|_| ()))
                } else if let Some(first) = self.state.library_tracks.first() {
                    let path = first.path.clone();
                    self.core.play_library_path(&path)
                } else {
                    Ok(())
                }
            }
            _ => self.core.toggle_pause(),
        };
        if let Err(error) = result {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn step_track(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let result = if next {
            self.core.next_track()
        } else {
            self.core.prev_track()
        };
        if let Err(error) = result {
            self.notice = Some(error);
        }
        self.sync_from_state(window, cx);
        self.ensure_cover(cx);
        cx.notify();
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.core.stop() {
            self.notice = Some(error);
        }
        self.position_ms = 0;
        self.seek_preview = None;
        self.sync_from_state(window, cx);
        cx.notify();
    }

    fn toggle_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.state.volume > 0.0 {
            self.volume_before_mute = Some(self.state.volume);
            0.0
        } else {
            self.volume_before_mute.unwrap_or(0.7)
        };
        if self.core.set_volume(target).is_ok() {
            self.state.volume = target;
            self.volume.update(cx, |slider, cx| {
                slider.set_value(target * 100.0, window, cx)
            });
        }
        cx.notify();
    }

    fn apply_theme_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(theme) = self.themes.get(index).copied() {
            self.theme_idx = index;
            apply_to_gpui_kit(cx, &theme);
        }
    }

    /// Glint-style "Try it on": applies the theme live without saving it.
    fn preview_theme(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.themes.len() {
            return;
        }
        self.apply_theme_index(index, cx);
        let theme = *self.palette();
        self.notice = Some(if self.theme_idx == self.saved_theme_idx {
            format!("저장된 테마: {}", theme.name)
        } else {
            format!(
                "Try on: {} — Keep it으로 유지, Take it off로 되돌리기",
                theme.name
            )
        });
        cx.notify();
    }

    /// Glint-style "Keep it": saves the previewed theme for the next launch.
    fn keep_theme(&mut self, cx: &mut Context<Self>) {
        let theme = *self.palette();
        self.saved_theme_idx = self.theme_idx;
        self.saved_theme_id = theme.id.to_string();
        let state = PrototypeState {
            active_theme: self.saved_theme_id.clone(),
        };
        let path = self.state_path.clone();
        let result = serde_json::to_string_pretty(&state)
            .map_err(|error| error.to_string())
            .and_then(|json| fs::write(&path, json).map_err(|error| error.to_string()));
        self.notice = Some(match result {
            Ok(()) => format!(
                "테마 유지(Keep it): {} · 다음 실행에도 유지됩니다",
                theme.name
            ),
            Err(error) => format!("테마 저장 실패: {error}"),
        });
        cx.notify();
    }

    /// Glint-style "Take it off": restores the last kept theme.
    fn take_off_theme(&mut self, cx: &mut Context<Self>) {
        let saved = self
            .saved_theme_idx
            .min(self.themes.len().saturating_sub(1));
        self.apply_theme_index(saved, cx);
        let theme = *self.palette();
        self.notice = Some(format!("Try on 취소 — 저장된 테마: {}", theme.name));
        cx.notify();
    }

    /// Reloads built-in themes plus `<config>/themes/*.json` (drop-in user themes).
    fn reload_themes(&mut self, cx: &mut Context<Self>) {
        let current_id = self.palette().id.to_string();
        let mut library = load_themes(Some(&self.themes_dir));
        let warnings = std::mem::take(&mut library.warnings);
        if library.themes.is_empty() {
            self.notice = Some("테마를 불러오지 못했습니다".to_string());
            cx.notify();
            return;
        }
        self.themes = library.themes;
        self.saved_theme_idx = self
            .themes
            .iter()
            .position(|theme| theme.id == self.saved_theme_id)
            .unwrap_or(0);
        self.saved_theme_id = self.themes[self.saved_theme_idx].id.to_string();
        self.theme_idx = self
            .themes
            .iter()
            .position(|theme| theme.id == current_id)
            .unwrap_or(self.saved_theme_idx);
        let active = *self.palette();
        apply_to_gpui_kit(cx, &active);
        self.theme_warnings = warnings;
        self.notice = Some(if self.theme_warnings.is_empty() {
            format!("테마 {}개 불러옴", self.themes.len())
        } else {
            format!(
                "테마 {}개 불러옴 · 경고 {}개 ({})",
                self.themes.len(),
                self.theme_warnings.len(),
                self.theme_warnings.first().cloned().unwrap_or_default()
            )
        });
        cx.notify();
    }

    fn toggle_plugin(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        match self.core.set_plugin_enabled(id, enabled) {
            Ok(()) => {
                self.state = self.core.state();
                self.notice = Some(format!(
                    "플러그인 {}: {}",
                    id,
                    if enabled { "사용" } else { "사용 안 함" }
                ));
            }
            Err(error) => self.notice = Some(error),
        }
        cx.notify();
    }

    fn folder_groups(&self) -> Vec<(String, String, Vec<Track>)> {
        let terms: Vec<String> = self
            .search_query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        let mut groups: Vec<(String, String, Vec<Track>)> = Vec::new();
        for track in &self.state.library_tracks {
            if !terms.is_empty() {
                let haystack = format!(
                    "{}\n{}\n{}\n{}\n{}\n{}",
                    track.title,
                    track.artist.clone().unwrap_or_default(),
                    track.album.clone().unwrap_or_default(),
                    track.file_name,
                    track.relative_path,
                    track.folder_label
                )
                .to_lowercase();
                if !terms.iter().all(|term| haystack.contains(term)) {
                    continue;
                }
            }
            let label = if track.folder_label == "." {
                leaf_name(&track.folder_key)
            } else {
                track.folder_label.clone()
            };
            match groups
                .iter_mut()
                .find(|(key, _, _)| *key == track.folder_key)
            {
                Some((_, _, items)) => items.push(track.clone()),
                None => groups.push((track.folder_key.clone(), label, vec![track.clone()])),
            }
        }
        groups
    }

    fn library_folder_count(&self) -> usize {
        let mut keys: Vec<&str> = self
            .state
            .library_tracks
            .iter()
            .map(|track| track.folder_key.as_str())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys.len()
    }
}

impl Render for MomsoryApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *self.palette();
        let content = match self.view {
            MarketView::Player => self.render_player(cx).into_any_element(),
            MarketView::Themes => self.render_themes(cx).into_any_element(),
            MarketView::Plugins => self.render_plugins(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(c(p.bg))
            .text_color(c(p.text))
            .font_family("Segoe UI")
            .child(
                TitleBar::new().child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            Icon::new(IconName::Music)
                                .size(px(14.))
                                .text_color(c(p.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.text))
                                .child("momsory · GPUI native prototype"),
                        )
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(999.))
                                .bg(c(p.panel_alt))
                                .border_1()
                                .border_color(c(p.border))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("no WebView2"),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .items_start()
                    .child(self.render_sidebar(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .relative()
                            .child(content)
                            .when_some(self.notice.clone(), |el, notice| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(0.))
                                        .right(px(0.))
                                        .bottom(px(14.))
                                        .flex()
                                        .justify_center()
                                        .child(
                                            div()
                                                .px(px(14.))
                                                .py(px(7.))
                                                .rounded(px(10.))
                                                .bg(c(p.panel_alt))
                                                .border_1()
                                                .border_color(c(p.accent))
                                                .text_size(px(11.5))
                                                .text_color(c(p.text))
                                                .child(notice),
                                        ),
                                )
                            }),
                    ),
            )
    }
}

impl MomsoryApp {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let groups = self.folder_groups();
        let folder_count = self.library_folder_count();
        let track_count = self.state.library_tracks.len();
        let group_count = groups.len();
        let shown_tracks: usize = groups.iter().map(|(_, _, items)| items.len()).sum();
        let searching = !self.search_query.trim().is_empty();
        let current_path = self
            .state
            .current_track
            .as_ref()
            .map(|track| track.path.to_lowercase());

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut row_id = 0usize;
        if self.state.library_tracks.is_empty() {
            rows.push(
                v_flex()
                    .p(px(14.))
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child("라이브러리가 비어 있습니다"),
                    )
                    .child(
                        div().text_size(px(11.5)).text_color(c(p.muted)).child(
                            "실행 파일에 음악 폴더를 인자로 넘기면 라이브러리를 스캔합니다.",
                        ),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .p(px(8.))
                            .rounded(px(8.))
                            .bg(c(p.cover_bg))
                            .font_family("Cascadia Mono")
                            .text_size(px(10.5))
                            .text_color(c(p.accent))
                            .child("momsory-gpui.exe \"C:\\Music\""),
                    )
                    .into_any_element(),
            );
        } else if groups.is_empty() {
            rows.push(
                div()
                    .p(px(14.))
                    .text_size(px(12.))
                    .text_color(c(p.muted))
                    .child(format!(
                        "“{}” 검색 결과가 없습니다.",
                        self.search_query.trim()
                    ))
                    .into_any_element(),
            );
        }
        for (_key, label, tracks) in groups {
            let count = tracks.len();
            rows.push(
                h_flex()
                    .mt(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .gap(px(6.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(12.))
                            .text_color(c(p.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.text))
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(format!("{count}곡")),
                    )
                    .into_any_element(),
            );
            for track in tracks {
                let path = track.path.clone();
                let active = current_path
                    .as_deref()
                    .is_some_and(|current| current == track.path.to_lowercase());
                row_id += 1;
                let time = format_time(track.duration_ms);
                rows.push(
                    h_flex()
                        .id(SharedString::from(format!("lib-track-{row_id}")))
                        .mx(px(2.))
                        .px(px(8.))
                        .py(px(5.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .when(active, |el| el.bg(c(p.panel_alt)))
                        .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.play_library_path(&path, window, cx);
                        }))
                        .child(
                            div()
                                .w(px(15.))
                                .flex_none()
                                .font_family("Cascadia Mono")
                                .text_size(px(9.5))
                                .text_color(c(p.dim))
                                .child(if active { "▶" } else { "♪" }),
                        )
                        .child(
                            div().flex_1().min_w(px(0.)).child(
                                v_flex()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(if active {
                                                c(p.accent)
                                            } else {
                                                c(p.text)
                                            })
                                            .child(track.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(c(p.muted))
                                            .child(track.artist.clone().unwrap_or_else(|| {
                                                "알 수 없는 아티스트".to_string()
                                            })),
                                    ),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family("Cascadia Mono")
                                .text_size(px(9.5))
                                .text_color(c(p.dim))
                                .child(time),
                        )
                        .into_any_element(),
                );
            }
        }

        let counts = if searching {
            format!("{}/{}곡 · {}폴더", shown_tracks, track_count, group_count)
        } else {
            format!("{folder_count}폴더 · {track_count}곡")
        };

        v_flex()
            .w(px(286.))
            .h_full()
            .flex_none()
            .bg(c(p.panel))
            .border_r_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .size(px(34.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .bg(c(p.accent))
                            .child(
                                Icon::new(IconName::Music)
                                    .size(px(18.))
                                    .text_color(c(p.cover_bg)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("momsory"),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.dim))
                                    .child("GPUI · NATIVE PLAYER"),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px(px(16.))
                    .pb(px(6.))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(p.muted))
                            .child("LIBRARY"),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(counts),
                    ),
            )
            .child(
                div()
                    .px(px(10.))
                    .pb(px(8.))
                    .child(Input::new(&self.search).cleanable(true)),
            )
            .child(
                div()
                    .id("library-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(6.))
                    .pb(px(8.))
                    .children(rows),
            )
            .child(
                v_flex()
                    .flex_none()
                    .gap(px(2.))
                    .p(px(8.))
                    .border_t_1()
                    .border_color(c(p.border_soft))
                    .child(self.nav_item(MarketView::Player, IconName::Music, "Player", cx))
                    .child(self.nav_item(
                        MarketView::Themes,
                        IconName::Palette,
                        "Theme Gallery",
                        cx,
                    ))
                    .child(self.nav_item(
                        MarketView::Plugins,
                        IconName::Puzzle,
                        "Plugin Market",
                        cx,
                    )),
            )
    }

    fn nav_item(
        &self,
        target: MarketView,
        icon: IconName,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let p = *self.palette();
        let active = self.view == target;
        let id = SharedString::from(format!("nav-{label}"));
        h_flex()
            .id(id)
            .px(px(10.))
            .py(px(8.))
            .gap(px(8.))
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .when(active, |el| el.bg(c(p.panel_alt)))
            .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.view = target;
                cx.notify();
            }))
            .child(Icon::new(icon).size(px(15.)).text_color(if active {
                c(p.accent)
            } else {
                c(p.muted)
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active { c(p.text) } else { c(p.muted) })
                    .child(label),
            )
            .when(active, |el| {
                el.child(div().flex_1())
                    .child(div().size(px(6.)).rounded_full().bg(c(p.accent)))
            })
    }

    fn render_player(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .gap(px(12.))
            .p(px(14.))
            .child(self.player_card(cx))
            .child(self.queue_panel(cx))
    }

    fn player_card(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let track = self.state.current_track.clone();
        let status = self.state.status;
        let (status_label, status_color) = match status {
            PlaybackStatus::Playing => ("재생 중", p.accent),
            PlaybackStatus::Paused => ("일시정지", p.accent_alt),
            PlaybackStatus::Stopped if track.is_some() => ("정지", p.muted),
            PlaybackStatus::Stopped => ("대기", p.dim),
        };
        let title = track
            .as_ref()
            .map(|track| track.title.clone())
            .unwrap_or_else(|| "재생할 곡을 선택하세요".to_string());
        let artist = track
            .as_ref()
            .and_then(|track| track.artist.clone())
            .unwrap_or_else(|| "알 수 없는 아티스트".to_string());
        let album = track
            .as_ref()
            .and_then(|track| track.album.clone())
            .unwrap_or_default();
        let subtitle = if album.is_empty() {
            artist
        } else {
            format!("{artist}  ·  {album}")
        };
        let file = track
            .as_ref()
            .map(|track| track.relative_path.clone())
            .unwrap_or_default();
        let format_badge = track
            .as_ref()
            .map(|track| {
                track
                    .file_name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_uppercase())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let duration = self
            .duration_ms
            .max(track.as_ref().map(|track| track.duration_ms).unwrap_or(0));
        let position = self
            .seek_preview
            .map(|value| value.round() as u64)
            .unwrap_or(self.position_ms)
            .min(duration.max(0));
        let can_seek = track.is_some() && status != PlaybackStatus::Stopped && duration > 0;
        let is_playing = status == PlaybackStatus::Playing;
        let volume_percent = (self.state.volume * 100.0).round() as i32;
        let muted = self.state.volume <= 0.0;

        let cover = match self.cover.clone() {
            Some(image) => div()
                .size_full()
                .child(img(image).size_full().object_fit(ObjectFit::Cover))
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c(p.cover_bg))
                .child(
                    div()
                        .size(px(94.))
                        .rounded_full()
                        .bg(c(p.bg))
                        .border_1()
                        .border_color(c(p.border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(34.))
                                .rounded_full()
                                .bg(c(p.accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Music)
                                        .size(px(15.))
                                        .text_color(c(p.cover_bg)),
                                ),
                        ),
                )
                .into_any_element(),
        };

        let spectrum = h_flex().h(px(46.)).items_end().gap(px(2.)).children(
            self.spectrum.iter().enumerate().map(|(index, value)| {
                let height = 5.0 + value.clamp(0.0, 1.0) * 40.0;
                let bar_color = if index % 7 == 0 {
                    p.accent
                } else {
                    p.accent_alt
                };
                div()
                    .w(px(5.))
                    .h(px(height))
                    .rounded(px(2.))
                    .bg(c(bar_color))
                    .opacity(0.9)
            }),
        );

        v_flex()
            .flex_none()
            .gap(px(14.))
            .p(px(22.))
            .rounded(px(16.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .child(
                h_flex()
                    .gap(px(20.))
                    .items_start()
                    .child(
                        div()
                            .size(px(164.))
                            .flex_none()
                            .rounded(px(14.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(c(p.border))
                            .child(cover),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(6.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .gap(px(6.))
                                            .items_center()
                                            .px(px(8.))
                                            .py(px(3.))
                                            .rounded(px(999.))
                                            .bg(c(p.panel_alt))
                                            .border_1()
                                            .border_color(c(p.border_soft))
                                            .child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(c(status_color)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(p.text))
                                                    .child(status_label),
                                            ),
                                    )
                                    .when(!format_badge.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(2.))
                                                .rounded(px(5.))
                                                .bg(c(p.accent))
                                                .text_size(px(9.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(c(p.cover_bg))
                                                .child(format_badge),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(29.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(c(p.muted))
                                    .child(subtitle),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.5))
                                    .text_color(c(p.dim))
                                    .child(if file.is_empty() {
                                        "momsory gpui prototype".to_string()
                                    } else {
                                        file
                                    }),
                            )
                            .child(div().mt(px(4.)).child(spectrum)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .w(px(46.))
                            .text_right()
                            .font_family("Cascadia Mono")
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(format_time(position)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(Slider::new(&self.seek).disabled(!can_seek)),
                    )
                    .child(
                        div()
                            .w(px(46.))
                            .font_family("Cascadia Mono")
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(format_time(duration)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("btn-prev")
                                    .ghost()
                                    .icon(IconName::SkipBack)
                                    .tooltip("이전 곡")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.step_track(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-play")
                                    .primary()
                                    .icon(if is_playing {
                                        IconName::Pause
                                    } else {
                                        IconName::Play
                                    })
                                    .label(if is_playing { "일시정지" } else { "재생" })
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_play(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-next")
                                    .ghost()
                                    .icon(IconName::SkipForward)
                                    .tooltip("다음 곡")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.step_track(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("btn-stop")
                                    .ghost()
                                    .icon(IconName::Square)
                                    .tooltip("정지")
                                    .disabled(status == PlaybackStatus::Stopped)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.stop(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new("btn-mute")
                                    .ghost()
                                    .icon(if muted {
                                        IconName::VolumeX
                                    } else {
                                        IconName::Volume2
                                    })
                                    .tooltip(if muted {
                                        "음소거 해제"
                                    } else {
                                        "음소거"
                                    })
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.toggle_mute(window, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .w(px(132.))
                                    .child(Slider::new(&self.volume).accessibility_label("볼륨")),
                            )
                            .child(
                                div()
                                    .w(px(34.))
                                    .text_right()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(11.))
                                    .text_color(c(p.muted))
                                    .child(format!("{volume_percent}")),
                            ),
                    ),
            )
    }

    fn queue_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let queue = self.state.queue.clone();
        let current_index = self.state.current_index;
        let mut rows: Vec<AnyElement> = Vec::new();
        if queue.is_empty() {
            rows.push(
                div()
                    .p(px(14.))
                    .text_size(px(12.))
                    .text_color(c(p.muted))
                    .child(
                        "재생목록이 비어 있습니다. 라이브러리에서 곡을 클릭하면 여기에 추가됩니다.",
                    )
                    .into_any_element(),
            );
        }
        for (index, track) in queue.iter().take(200).enumerate() {
            let active = current_index == Some(index);
            let time = format_time(track.duration_ms);
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("queue-row-{index}")))
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(10.))
                    .items_center()
                    .cursor_pointer()
                    .when(active, |el| el.bg(c(p.panel_alt)))
                    .when(!active, |el| el.hover(|style| style.bg(c(p.panel_alt))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.play_queue_index(index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(24.))
                            .flex_none()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(format!("{:02}", index + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if active { c(p.accent) } else { c(p.text) })
                            .child(track.title.clone()),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .flex_none()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(c(p.muted))
                            .child(track.artist.clone().unwrap_or_else(|| "—".to_string())),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(time),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .rounded(px(14.))
            .bg(c(p.panel))
            .border_1()
            .border_color(c(p.border))
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .px(px(14.))
                    .py(px(9.))
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(c(p.border_soft))
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .items_center()
                            .child(
                                Icon::new(IconName::List)
                                    .size(px(13.))
                                    .text_color(c(p.accent)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child("재생목록"),
                            ),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.))
                            .text_color(c(p.dim))
                            .child(format!("{}곡", queue.len())),
                    ),
            )
            .child(
                div()
                    .id("queue-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .py(px(4.))
                    .children(rows),
            )
    }

    fn render_themes(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let active = self.theme_idx;
        let saved = self.saved_theme_idx;
        let previewing = active != saved;
        let active_theme = *self.palette();
        let saved_theme = self.themes.get(saved).copied().unwrap_or(p);
        let cards = self
            .themes
            .iter()
            .enumerate()
            .map(|(index, theme)| {
                self.theme_card(index, theme, active, saved, cx)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let theme_count = self.themes.len();
        let user_count = theme_count.saturating_sub(5);
        let themes_dir = self.themes_dir.display().to_string();
        let footer = if self.theme_warnings.is_empty() {
            format!(
                "내장 5종 + 사용자 {user_count}종 · 내 테마 폴더의 *.json을 새로고침으로 불러옵니다. GitHub Pages 갤러리 연동은 다음 단계입니다."
            )
        } else {
            format!(
                "테마 {theme_count}개 · 경고 {}개: {}",
                self.theme_warnings.len(),
                self.theme_warnings.join(" / ")
            )
        };

        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(c(p.panel_alt))
            .p(px(18.))
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("Theme Gallery"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(p.muted))
                                    .child(
                                        "Glint 스타일: 코드 없는 테마 JSON · Try on으로 미리 입어보고 Keep it으로 유지, Take it off로 되돌립니다.",
                                    ),
                            ),
                    )
                    .child(
                        Button::new("theme-reload")
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label("테마 새로고침")
                            .tooltip(format!(
                                "{themes_dir} 의 *.json 테마를 다시 불러옵니다"
                            ))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.reload_themes(cx);
                            })),
                    ),
            )
            .when(previewing, |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .gap(px(10.))
                        .items_center()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(10.))
                        .bg(c(active_theme.panel))
                        .border_1()
                        .border_color(c(active_theme.accent))
                        .child(
                            Icon::new(IconName::Palette)
                                .size(px(16.))
                                .text_color(c(active_theme.accent)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(active_theme.text))
                                        .child(format!("Try on 중: {}", active_theme.name)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(c(active_theme.muted))
                                        .child("아직 저장되지 않았습니다. Keep it을 누르면 다음 실행에도 유지됩니다."),
                                ),
                        )
                        .child(
                            Button::new("theme-keep")
                                .primary()
                                .icon(IconName::Check)
                                .label("Keep it")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.keep_theme(cx);
                                })),
                        )
                        .child(
                            Button::new("theme-take-off")
                                .secondary()
                                .icon(IconName::X)
                                .label("Take it off")
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.take_off_theme(cx);
                                })),
                        ),
                )
            })
            .when(!previewing, |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .items_center()
                        .px(px(4.))
                        .child(
                            Icon::new(IconName::Check)
                                .size(px(13.))
                                .text_color(c(p.accent)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c(p.muted))
                                .child(format!(
                                    "저장된 테마: {} ({}) — 다른 테마를 눌러 Try on 해보세요.",
                                    saved_theme.name, saved_theme.id
                                )),
                        ),
                )
            })
            .child(
                div()
                    .id("theme-gallery-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(14.))
                            .items_start()
                            .children(cards),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .items_center()
                    .px(px(4.))
                    .child(
                        Icon::new(IconName::Store)
                            .size(px(13.))
                            .text_color(c(p.dim)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(11.))
                            .text_color(if self.theme_warnings.is_empty() {
                                c(p.dim)
                            } else {
                                c(p.accent_alt)
                            })
                            .child(footer),
                    ),
            )
    }

    fn theme_card(
        &self,
        index: usize,
        theme: &Palette,
        active_index: usize,
        saved_index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let active = index == active_index;
        let saved = index == saved_index;
        let tp = *theme;
        let preview = theme_preview(&tp);
        let button_id = SharedString::from(format!("theme-apply-{index}"));
        v_flex()
            .w(px(342.))
            .rounded(px(14.))
            .bg(c(tp.panel))
            .border_1()
            .border_color(if active { c(tp.accent) } else { c(tp.border) })
            .overflow_hidden()
            .child(preview)
            .child(
                v_flex()
                    .p(px(14.))
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(tp.text))
                                    .child(theme.name),
                            )
                            .when(saved || active, |el| {
                                let (badge, badge_color) = if saved {
                                    ("SAVED", tp.accent)
                                } else {
                                    ("TRY ON", tp.accent_alt)
                                };
                                el.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded(px(999.))
                                        .bg(c(badge_color))
                                        .text_size(px(9.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(c(tp.cover_bg))
                                        .child(badge),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(tp.muted))
                            .child(format!("by {} · {}", theme.author, theme.mode)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c(tp.text))
                            .child(theme.about),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_wrap()
                            .children(theme.tags.iter().map(|tag| {
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .bg(c(tp.panel_alt))
                                    .border_1()
                                    .border_color(c(tp.border_soft))
                                    .font_family("Cascadia Mono")
                                    .text_size(px(9.5))
                                    .text_color(c(tp.muted))
                                    .child(*tag)
                            })),
                    )
                    .child(
                        h_flex()
                            .mt(px(4.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                Button::new(button_id)
                                    .when(active, |button| button.primary())
                                    .when(!active, |button| button.secondary())
                                    .icon(if saved && active {
                                        IconName::Check
                                    } else {
                                        IconName::Palette
                                    })
                                    .label(if saved && active {
                                        "유지됨"
                                    } else if active {
                                        "미리보기 중"
                                    } else {
                                        "Try on"
                                    })
                                    .tooltip(if active {
                                        "미리보기 중인 테마입니다"
                                    } else {
                                        "저장하지 않고 이 테마를 입어봅니다"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            this.preview_theme(index, cx);
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(9.5))
                                    .text_color(c(tp.dim))
                                    .child(theme.id),
                            ),
                    ),
            )
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement + 'static {
        let p = *self.palette();
        let plugins = self.state.plugins.clone();
        let enabled = plugins.iter().filter(|plugin| plugin.enabled).count();
        let cards = plugins
            .iter()
            .map(|plugin| self.plugin_card(plugin.clone(), cx).into_any_element())
            .collect::<Vec<_>>();
        let planned = [
            ("Scrobbler", "DSP", "재생 기록을 Last.fm 등으로 전송"),
            ("Lyrics Overlay", "VIS", "가사 패널과 동기화 스크롤"),
            ("Web Radio", "ACTION", "인터넷 라디오 스트림 추가"),
        ];
        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(c(p.panel_alt))
            .p(px(18.))
            .gap(px(12.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(p.text))
                                    .child("Plugin Market"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c(p.muted))
                                    .child(format!(
                                        "Glint 스타일: 플러그인은 선언형 manifest(plugin.json)와 코드/WASM으로 배포합니다 · 현재 {} / {} 사용 중",
                                        enabled,
                                        plugins.len()
                                    )),
                            ),
                    )
                    .child(
                        Button::new("plugin-refresh")
                            .secondary()
                            .icon(IconName::RefreshCw)
                            .label("새로고침")
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state = this.core.state();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("plugin-market-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(v_flex().gap(px(10.)).child(
                        h_flex().gap(px(8.)).items_center().child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(p.muted))
                                .child("설치된 플러그인 (로컬 카탈로그)"),
                        ),
                    ).children(cards).child(
                        v_flex()
                            .mt(px(8.))
                            .gap(px(10.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(p.muted))
                                            .child("커뮤니티 마켓 (다음 단계 · 목업)"),
                                    ),
                            )
                            .children(planned.iter().map(|(name, kind, about)| {
                                v_flex()
                                    .p(px(12.))
                                    .gap(px(4.))
                                    .rounded(px(12.))
                                    .bg(c(p.panel))
                                    .border_1()
                                    .border_color(c(p.border_soft))
                                    .opacity(0.72)
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .rounded(px(5.))
                                                    .bg(c(p.panel_alt))
                                                    .font_family("Cascadia Mono")
                                                    .text_size(px(9.))
                                                    .text_color(c(p.dim))
                                                    .child(*kind),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(p.text))
                                                    .child(*name),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.))
                                                    .py(px(2.))
                                                    .rounded(px(999.))
                                                    .border_1()
                                                    .border_color(c(p.border))
                                                    .text_size(px(9.5))
                                                    .text_color(c(p.dim))
                                                    .child("coming soon"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(c(p.muted))
                                            .child(*about),
                                    )
                            })),
                    )),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .items_center()
                    .px(px(4.))
                    .child(
                        Icon::new(IconName::Github)
                            .size(px(13.))
                            .text_color(c(p.dim)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(p.dim))
                            .child(
                                "마켓 설계: zagk/momsory-plugins 저장소의 plugin.json + release 자산을 앱에서 목록/설치/업데이트하고, WASM DSP·시각화·액션을 권한과 함께 명시합니다.",
                            ),
                    ),
            )
    }

    fn plugin_card(
        &self,
        plugin: PluginInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + 'static {
        let p = *self.palette();
        let kind_label: &'static str = match plugin.kind.as_str() {
            "dsp" => "DSP",
            "visualizer" => "VIS",
            "action" => "ACTION",
            "vumeter" => "VU",
            _ => "PLUGIN",
        };
        let kind_color = match plugin.kind.as_str() {
            "dsp" => p.accent,
            "visualizer" => p.accent_alt,
            "action" => p.text,
            _ => p.muted,
        };
        let enabled = plugin.enabled;
        let id = plugin.id.clone();
        let toggle_id = SharedString::from(format!("plugin-toggle-{}", plugin.id));
        let params = if plugin.params.is_empty() {
            String::new()
        } else {
            format!(" · 파라미터 {}개", plugin.params.len())
        };
        let description = plugin
            .description
            .clone()
            .unwrap_or_else(|| "설명 없음".to_string());
        let author = plugin
            .author
            .clone()
            .unwrap_or_else(|| "momsory".to_string());
        h_flex()
            .gap(px(12.))
            .p(px(14.))
            .items_center()
            .rounded(px(12.))
            .bg(c(p.panel))
            .border_1()
            .border_color(if enabled { c(p.accent) } else { c(p.border) })
            .child(
                div()
                    .w(px(46.))
                    .h(px(46.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(11.))
                    .bg(c(p.panel_alt))
                    .border_1()
                    .border_color(c(p.border_soft))
                    .font_family("Cascadia Mono")
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(kind_color))
                    .child(kind_label),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(p.text))
                                    .child(plugin.name.clone()),
                            )
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(9.5))
                                    .text_color(c(p.dim))
                                    .child(format!("v{}", plugin.version)),
                            )
                            .when(plugin.built_in, |el| {
                                el.child(
                                    div()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded(px(5.))
                                        .bg(c(p.panel_alt))
                                        .text_size(px(9.))
                                        .text_color(c(p.muted))
                                        .child("built-in"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c(p.muted))
                            .child(description),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(9.5))
                            .text_color(c(p.dim))
                            .child(format!("{}{} · {}", author, params, plugin.id)),
                    ),
            )
            .child(
                Button::new(toggle_id)
                    .when(enabled, |button| button.primary())
                    .when(!enabled, |button| button.secondary())
                    .icon(if enabled {
                        IconName::Check
                    } else {
                        IconName::Plus
                    })
                    .label(if enabled { "사용 중" } else { "사용" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.toggle_plugin(&id, !enabled, cx);
                    })),
            )
    }
}

fn theme_preview(p: &Palette) -> impl IntoElement + 'static {
    div()
        .relative()
        .w_full()
        .h(px(132.))
        .bg(c(p.bg))
        .overflow_hidden()
        .child(
            v_flex()
                .absolute()
                .left(px(10.))
                .top(px(10.))
                .bottom(px(10.))
                .w(px(64.))
                .p(px(7.))
                .gap(px(5.))
                .rounded(px(8.))
                .bg(c(p.panel))
                .border_1()
                .border_color(c(p.border))
                .child(div().w(px(30.)).h(px(5.)).rounded_full().bg(c(p.accent)))
                .child(div().w(px(40.)).h(px(4.)).rounded_full().bg(c(p.muted)))
                .child(div().w(px(26.)).h(px(4.)).rounded_full().bg(c(p.dim)))
                .child(div().w(px(36.)).h(px(4.)).rounded_full().bg(c(p.dim))),
        )
        .child(
            h_flex()
                .absolute()
                .right(px(10.))
                .top(px(10.))
                .w(px(212.))
                .h(px(70.))
                .p(px(9.))
                .gap(px(9.))
                .rounded(px(8.))
                .bg(c(p.panel))
                .border_1()
                .border_color(c(p.border))
                .child(
                    div()
                        .size(px(46.))
                        .flex_none()
                        .rounded(px(7.))
                        .bg(c(p.cover_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(16.)).rounded_full().bg(c(p.accent))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(5.))
                        .child(div().w(px(104.)).h(px(7.)).rounded_full().bg(c(p.text)))
                        .child(div().w(px(66.)).h(px(5.)).rounded_full().bg(c(p.muted)))
                        .child(
                            h_flex()
                                .gap(px(3.))
                                .items_end()
                                .child(div().w(px(44.)).h(px(4.)).rounded_full().bg(c(p.accent)))
                                .child(
                                    div().w(px(8.)).h(px(4.)).rounded_full().bg(c(p.accent_alt)),
                                ),
                        ),
                ),
        )
        .child(
            h_flex()
                .absolute()
                .right(px(10.))
                .bottom(px(10.))
                .w(px(212.))
                .h(px(30.))
                .px(px(9.))
                .gap(px(6.))
                .items_center()
                .rounded(px(8.))
                .bg(c(p.panel_alt))
                .border_1()
                .border_color(c(p.border_soft))
                .child(div().size(px(14.)).rounded_full().bg(c(p.accent)))
                .child(div().w(px(100.)).h(px(4.)).rounded_full().bg(c(p.muted)))
                .child(div().w(px(28.)).h(px(4.)).rounded_full().bg(c(p.dim))),
        )
}

fn leaf_name(path: &str) -> String {
    path.split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .last()
        .unwrap_or(path)
        .to_string()
}

fn slider_value(value: SliderValue) -> f32 {
    match value {
        SliderValue::Single(value) => value,
        SliderValue::Range(start, _) => start,
    }
}

fn format_time(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes}:{seconds:02}")
}

fn image_format_for(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 8 && bytes[..8] == [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 4 && &bytes[..4] == b"GIF8" {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some(ImageFormat::Bmp);
    }
    None
}

pub fn run(core: AppCore, settings_root: PathBuf) {
    let themes_dir = settings_root.join("themes");
    let state_path = settings_root.join("gpui-state.json");
    let app = gpui_kit::application().with_assets(AllAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(760.)), cx)),
            window_min_size: Some(size(px(940.), px(620.))),
            ..TitleBar::window_options()
        };
        let core_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(core)));
        let themes_dir = themes_dir.clone();
        let state_path = state_path.clone();
        gpui_kit::open_window(window_options, cx, move |window, cx| {
            window.set_window_title("momsory");
            Theme::change(ThemeMode::Dark, Some(window), cx);
            let core = core_slot
                .lock()
                .expect("core slot")
                .take()
                .expect("core is created once");
            cx.new(|cx| MomsoryApp::new(core, window, cx, themes_dir, state_path))
        })
        .detach_and_log_err(cx);
    });
}
