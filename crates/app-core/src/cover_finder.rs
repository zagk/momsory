//! Album cover lookup for the built-in "action" plugin `album-cover-finder`.
//!
//! Uses the public iTunes Search API (no credentials) to find the best matching
//! album, downloads the highest-resolution artwork and saves it as
//! `cover.jpg` / `cover.png` next to the audio file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Returns the current local date as `(year, month, day)`. Windows uses
/// `GetLocalTime`; other platforms fall back to the UTC date.
#[cfg(target_os = "windows")]
fn today_local_date() -> (u16, u16, u16) {
    #[repr(C)]
    struct WinSystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut WinSystemTime);
    }
    let mut value = WinSystemTime {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    // SAFETY: `GetLocalTime` only writes the 16-byte SYSTEMTIME to the pointer.
    unsafe { GetLocalTime(&mut value) };
    if value.year >= 1970 && (1..=12).contains(&value.month) && (1..=31).contains(&value.day) {
        (value.year, value.month, value.day)
    } else {
        utc_date_from_system_time()
    }
}

#[cfg(not(target_os = "windows"))]
fn today_local_date() -> (u16, u16, u16) {
    utc_date_from_system_time()
}

fn utc_date_from_system_time() -> (u16, u16, u16) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    (year as u16, month as u16, day as u16)
}

/// Parses generated unique cover stems `cover-YYYY-MM-DD-N` (N >= 1).
pub(crate) fn dated_cover_key(stem: &str) -> Option<(u32, u32)> {
    let lower = stem.to_ascii_lowercase();
    let rest = lower.strip_prefix("cover-")?;
    if !rest.is_ascii() || rest.len() < 12 {
        return None;
    }
    let bytes = rest.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'-' {
        return None;
    }
    let year: u32 = rest[..4].parse().ok()?;
    let month: u32 = rest[5..7].parse().ok()?;
    let day: u32 = rest[8..10].parse().ok()?;
    let number_text = &rest[11..];
    if number_text.is_empty() || !number_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number: u32 = number_text.parse().ok()?;
    if number == 0 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year * 10_000 + month * 100 + day, number))
}

fn file_stem_lower(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub const PROVIDER_NAME: &str = "iTunes";
pub const DEFAULT_SEARCH_ENDPOINT: &str = "https://itunes.apple.com/search";
const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;

/// Metadata + paths needed to search for and store a cover. Extracted from a
/// queue track while the core lock is held, then fetched off-lock.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverQuery {
    pub track_id: String,
    pub folder: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub folder_name: String,
}

/// Downloaded, validated cover bytes before they are written to disk.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadedCover {
    pub bytes: Vec<u8>,
    pub source_url: String,
    pub matched_album: String,
    pub matched_artist: String,
    pub provider: String,
}

/// Serializable result returned by the `find_cover_for_track` command.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverResult {
    pub track_id: String,
    pub cover_path: String,
    pub matched_album: String,
    pub matched_artist: String,
    pub provider: String,
    pub updated_tracks: usize,
}

#[derive(Debug, Deserialize)]
struct ItunesResponse {
    #[serde(default)]
    results: Vec<ItunesResult>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItunesResult {
    #[serde(default)]
    collection_name: Option<String>,
    #[serde(default)]
    track_name: Option<String>,
    #[serde(default)]
    artist_name: Option<String>,
    #[serde(default)]
    artwork_url100: Option<String>,
    #[serde(default)]
    artwork_url60: Option<String>,
    #[serde(default)]
    artwork_url30: Option<String>,
}

impl ItunesResult {
    fn best_artwork(&self) -> Option<&str> {
        self.artwork_url100
            .as_deref()
            .or(self.artwork_url60.as_deref())
            .or(self.artwork_url30.as_deref())
            .filter(|url| !url.trim().is_empty())
    }

    fn display_album(&self) -> String {
        self.collection_name
            .as_deref()
            .or(self.track_name.as_deref())
            .unwrap_or("알 수 없는 앨범")
            .trim()
            .to_string()
    }

    fn display_artist(&self) -> String {
        self.artist_name
            .as_deref()
            .unwrap_or("알 수 없는 아티스트")
            .trim()
            .to_string()
    }
}

fn push_attempt(attempts: &mut Vec<(&'static str, String)>, entity: &'static str, term: String) {
    let term = term.trim().to_string();
    if !term.is_empty() && !attempts.iter().any(|(e, t)| *e == entity && *t == term) {
        attempts.push((entity, term));
    }
}

/// Ordered iTunes search attempts: primary album/song query, then fallbacks.
fn search_attempts(query: &CoverQuery) -> Vec<(&'static str, String)> {
    let artist = query.artist.trim();
    let album = query.album.trim();
    let title = query.title.trim();
    let folder = query.folder_name.trim();
    let mut attempts: Vec<(&'static str, String)> = Vec::new();
    if !album.is_empty() {
        push_attempt(&mut attempts, "album", format!("{artist} {album}"));
        if !title.is_empty() {
            push_attempt(&mut attempts, "song", format!("{artist} {title}"));
        }
        if !folder.is_empty() {
            push_attempt(&mut attempts, "album", format!("{artist} {folder}"));
        }
    } else {
        if !title.is_empty() {
            push_attempt(&mut attempts, "song", format!("{artist} {title}"));
        }
        if !folder.is_empty() {
            push_attempt(&mut attempts, "album", format!("{artist} {folder}"));
        }
    }
    if attempts.is_empty() {
        push_attempt(
            &mut attempts,
            "song",
            format!("{artist} {album} {title} {folder}"),
        );
    }
    attempts
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn token_set(value: &str) -> Vec<String> {
    value
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| part.to_lowercase())
        .collect()
}

/// 0..=1 similarity: exact normalized match > containment > token overlap.
fn similarity(want: &str, got: &str) -> f32 {
    let want_norm = normalize(want);
    let got_norm = normalize(got);
    if want_norm.is_empty() || got_norm.is_empty() {
        return 0.0;
    }
    if want_norm == got_norm {
        return 1.0;
    }
    if got_norm.contains(&want_norm) || want_norm.contains(&got_norm) {
        return 0.78;
    }
    let want_tokens = token_set(want);
    let got_tokens = token_set(got);
    if want_tokens.is_empty() || got_tokens.is_empty() {
        return 0.0;
    }
    let hits = want_tokens
        .iter()
        .filter(|token| got_tokens.iter().any(|other| other == *token))
        .count();
    let union = want_tokens.len() + got_tokens.len() - hits;
    if union == 0 {
        0.0
    } else {
        hits as f32 / union as f32
    }
}

/// Picks the highest-scoring result that has artwork and some textual match.
fn choose_result<'a>(results: &'a [ItunesResult], query: &CoverQuery) -> Option<&'a ItunesResult> {
    let album_wanted = !query.album.trim().is_empty();
    let title_wanted = !query.title.trim().is_empty();
    let artist_wanted = !query.artist.trim().is_empty();
    let mut best: Option<(&ItunesResult, f32)> = None;
    for result in results {
        if result.best_artwork().is_none() {
            continue;
        }
        let primary_got = if album_wanted {
            result.collection_name.as_deref().unwrap_or("")
        } else {
            result
                .track_name
                .as_deref()
                .or(result.collection_name.as_deref())
                .unwrap_or("")
        };
        let primary_want = if album_wanted {
            query.album.trim()
        } else {
            query.title.trim()
        };
        let mut score = similarity(primary_want, primary_got) * 2.0;
        if artist_wanted {
            score += similarity(query.artist.trim(), result.artist_name.as_deref().unwrap_or("")) * 1.2;
        }
        if album_wanted && title_wanted {
            if let Some(track_name) = result.track_name.as_deref() {
                score += similarity(query.title.trim(), track_name) * 0.3;
            }
        }
        if score <= 0.05 {
            continue;
        }
        if best.is_none_or(|(_, best_score)| score > best_score) {
            best = Some((result, score));
        }
    }
    best.map(|(result, _)| result)
}

/// iTunes returns 100x100 thumbnails; request a 600x600 version of the same image.
fn upgrade_artwork_url(url: &str) -> String {
    let trimmed = url.trim();
    for (from, to) in [
        ("100x100bb", "600x600bb"),
        ("100x100", "600x600"),
        ("60x60bb", "600x600bb"),
        ("50x50bb", "600x600bb"),
    ] {
        if trimmed.contains(from) {
            return trimmed.replacen(from, to, 1);
        }
    }
    trimmed.to_string()
}

fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        Some("jpg")
    } else if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        Some("png")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        Some("bmp")
    } else {
        None
    }
}

#[allow(deprecated)]
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn build_client() -> Result<reqwest::blocking::Client, String> {
    // reqwest is built with `rustls-no-provider` (shared with tauri updater);
    // install the ring provider once before the default rustls client is built.
    install_crypto_provider();
    reqwest::blocking::Client::builder()
        .user_agent(format!(
            "momsory/{} (album-cover-finder plugin)",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| format!("커버 검색 클라이언트를 만들지 못했습니다: {error}"))
}

fn download_image(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("커버 이미지를 내려받지 못했습니다: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "커버 이미지 서버 오류 (HTTP {})",
            response.status().as_u16()
        ));
    }
    let bytes = response
        .bytes()
        .map_err(|error| format!("커버 이미지를 읽지 못했습니다: {error}"))?;
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Err("커버 이미지 크기가 올바르지 않습니다".to_string());
    }
    let bytes = bytes.to_vec();
    if image_extension(&bytes).is_none() {
        return Err("내려받은 파일이 지원되는 이미지가 아닙니다".to_string());
    }
    Ok(bytes)
}

fn fetch_cover_with_client(
    client: &reqwest::blocking::Client,
    query: &CoverQuery,
    search_endpoint: &str,
) -> Result<DownloadedCover, String> {
    let attempts = search_attempts(query);
    let mut last_error: Option<String> = None;
    for (entity, term) in attempts {
        let response = match client
            .get(search_endpoint)
            .query(&[("term", term.as_str()), ("entity", entity), ("limit", "8")])
            .send()
        {
            Ok(response) => response,
            Err(error) => {
                return Err(format!("iTunes 검색에 연결하지 못했습니다: {error}"));
            }
        };
        if !response.status().is_success() {
            last_error = Some(format!(
                "iTunes 검색 오류 (HTTP {})",
                response.status().as_u16()
            ));
            continue;
        }
        let payload: ItunesResponse = match response.json() {
            Ok(payload) => payload,
            Err(error) => {
                last_error = Some(format!("iTunes 응답을 해석하지 못했습니다: {error}"));
                continue;
            }
        };
        let Some(pick) = choose_result(&payload.results, query) else {
            continue;
        };
        let Some(url100) = pick.best_artwork() else {
            continue;
        };
        let upgraded = upgrade_artwork_url(url100);
        let mut urls = vec![upgraded];
        if urls[0] != url100 {
            urls.push(url100.to_string());
        }
        for url in urls {
            match download_image(client, &url) {
                Ok(bytes) => {
                    return Ok(DownloadedCover {
                        bytes,
                        source_url: url,
                        matched_album: pick.display_album(),
                        matched_artist: pick.display_artist(),
                        provider: PROVIDER_NAME.to_string(),
                    });
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    Err(last_error.unwrap_or_else(|| "일치하는 앨범 커버를 찾지 못했습니다.".to_string()))
}

/// Searches iTunes and downloads the best matching cover (network only; no
/// files are touched). Call from a blocking worker thread, never while holding
/// the core lock.
pub fn fetch_cover(query: &CoverQuery) -> Result<DownloadedCover, String> {
    let client = build_client()?;
    fetch_cover_with_client(&client, query, DEFAULT_SEARCH_ENDPOINT)
}

/// Validates and writes cover bytes into `folder`. Uses `cover.<ext>` when no
/// cover-priority image exists yet; if `cover.*` or a generated `cover-*` file
/// already exists, preserves it and saves as `cover-YYYY-MM-DD-N.<ext>` with
/// today's local date and the next free number N.
pub fn save_cover_bytes(folder: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Err("커버 이미지 크기가 올바르지 않습니다".to_string());
    }
    let extension = image_extension(bytes).ok_or_else(|| {
        "내려받은 파일이 지원되는 이미지(jpg/png/gif/webp/bmp)가 아닙니다".to_string()
    })?;
    fs::create_dir_all(folder)
        .map_err(|error| format!("커버를 저장할 폴더를 만들지 못했습니다: {error}"))?;
    let entries: Vec<PathBuf> = fs::read_dir(folder)
        .map_err(|error| format!("커버 저장 폴더를 읽지 못했습니다: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    let stems: Vec<String> = entries.iter().map(|path| file_stem_lower(path)).collect();
    let plain_stem = "cover".to_string();
    let plain_path = folder.join(format!("cover.{extension}"));
    let has_cover_conflict = entries.iter().any(|path| path.is_file())
        && (stems
            .iter()
            .any(|stem| stem == &plain_stem || dated_cover_key(stem).is_some())
            || plain_path.exists());
    let path = if !has_cover_conflict {
        plain_path
    } else {
        let (year, month, day) = today_local_date();
        let mut number = 1u32;
        loop {
            let stem = format!("cover-{year:04}-{month:02}-{day:02}-{number}");
            let taken = stems
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&stem));
            if !taken {
                break folder.join(format!("{stem}.{extension}"));
            }
            number = number
                .checked_add(1)
                .ok_or_else(|| "커버 파일 번호를 더 이상 늘릴 수 없습니다".to_string())?;
        }
    };
    fs::write(&path, bytes)
        .map_err(|error| format!("커버 파일을 저장하지 못했습니다 ({}): {error}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    fn query() -> CoverQuery {
        CoverQuery {
            track_id: "track-1".to_string(),
            folder: std::env::temp_dir(),
            title: "Come Together".to_string(),
            artist: "The Beatles".to_string(),
            album: "Abbey Road".to_string(),
            folder_name: "Abbey Road".to_string(),
        }
    }

    #[test]
    fn search_attempts_prefer_album_and_fall_back_to_song() {
        let attempts = search_attempts(&query());
        assert_eq!(attempts[0], ("album", "The Beatles Abbey Road".to_string()));
        assert!(attempts.contains(&("song", "The Beatles Come Together".to_string())));
        let mut no_album = query();
        no_album.album.clear();
        let attempts = search_attempts(&no_album);
        assert_eq!(attempts[0].0, "song");
        assert!(attempts[0].1.contains("Come Together"));
    }

    #[test]
    fn chooses_matching_album_over_unrelated_result() {
        let results = vec![
            ItunesResult {
                collection_name: Some("Abbey Road (Remastered)".into()),
                track_name: Some("Come Together".into()),
                artist_name: Some("The Beatles".into()),
                artwork_url100: Some("https://example.test/good/100x100bb.jpg".into()),
                artwork_url60: None,
                artwork_url30: None,
            },
            ItunesResult {
                collection_name: Some("Random Hits".into()),
                track_name: None,
                artist_name: Some("Various Artists".into()),
                artwork_url100: Some("https://example.test/bad/100x100bb.jpg".into()),
                artwork_url60: None,
                artwork_url30: None,
            },
        ];
        let pick = choose_result(&results, &query()).expect("matching result");
        assert_eq!(pick.collection_name.as_deref(), Some("Abbey Road (Remastered)"));
        assert!(choose_result(&results[1..], &query()).is_none());
    }

    #[test]
    fn artwork_url_upgrade_and_magic_validation() {
        assert_eq!(
            upgrade_artwork_url("https://is1.example/Music/100x100bb.jpg"),
            "https://is1.example/Music/600x600bb.jpg"
        );
        assert_eq!(image_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(
            image_extension(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some("png")
        );
        assert_eq!(image_extension(b"<html>nope</html>"), None);
    }

    #[test]
    fn downloads_cover_from_local_search_server_and_saves_file() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local server");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let server = thread::spawn(move || {
            let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0x01, 0x02, 0x03, 0x04];
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0u8; 2048];
                        let read = stream.read(&mut request).unwrap_or(0);
                        let head = String::from_utf8_lossy(&request[..read]);
                        let path = head
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let (content_type, body): (&str, Vec<u8>) = if path.starts_with("/search") {
                            let json = format!(
                                r#"{{"resultCount":2,"results":[{{"collectionName":"Other Album","artistName":"Nobody","artworkUrl100":"http://{addr}/wrong.jpg"}},{{"collectionName":"Abbey Road","artistName":"The Beatles","artworkUrl100":"http://{addr}/art/100x100bb.jpg"}}]}}"#
                            );
                            ("application/json", json.into_bytes())
                        } else if path == "/art/100x100bb.jpg" || path == "/art/600x600bb.jpg" {
                            ("image/jpeg", jpeg.to_vec())
                        } else {
                            ("text/plain", b"not found".to_vec())
                        };
                        let status = if body == b"not found" { "404 Not Found" } else { "200 OK" };
                        let header = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client = build_client().expect("client");
        let endpoint = format!("http://{addr}/search");
        let downloaded =
            fetch_cover_with_client(&client, &query(), &endpoint).expect("local cover download");
        assert_eq!(downloaded.matched_album, "Abbey Road");
        assert_eq!(downloaded.matched_artist, "The Beatles");
        assert!(downloaded.source_url.ends_with("600x600bb.jpg"));
        assert_eq!(downloaded.provider, "iTunes");

        let dir = std::env::temp_dir().join(format!(
            "momsory-cover-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let saved = save_cover_bytes(&dir, &downloaded.bytes).expect("save cover");
        assert_eq!(saved.file_name().and_then(|name| name.to_str()), Some("cover.jpg"));
        assert_eq!(fs::read(&saved).expect("read saved cover"), downloaded.bytes);
        assert!(save_cover_bytes(&dir, b"not-an-image").is_err());
        let _ = fs::remove_dir_all(&dir);
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
    }

    #[test]
    fn existing_cover_names_are_preserved_with_date_and_number() {
        assert_eq!(dated_cover_key("cover-2026-12-19-3"), Some((20261219, 3)));
        assert_eq!(dated_cover_key("COVER-2026-01-05-12"), Some((20260105, 12)));
        assert_eq!(dated_cover_key("cover-2026-12-19-"), None);
        assert_eq!(dated_cover_key("cover-2026-12-19-0"), None);
        assert_eq!(dated_cover_key("cover"), None);

        let dir = std::env::temp_dir().join(format!(
            "momsory-cover-conflict-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create dir");
        let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0, 0x55, 0x66];
        fs::write(dir.join("cover.jpg"), b"existing-cover").expect("write existing cover");
        let (year, month, day) = today_local_date();
        let expected1 = format!("cover-{year:04}-{month:02}-{day:02}-1.jpg");
        let expected2 = format!("cover-{year:04}-{month:02}-{day:02}-2.jpg");

        let first = save_cover_bytes(&dir, &jpeg).expect("first numbered save");
        assert_eq!(
            first.file_name().and_then(|name| name.to_str()),
            Some(expected1.as_str())
        );
        assert_eq!(
            fs::read(dir.join("cover.jpg")).expect("old cover kept"),
            b"existing-cover"
        );
        let second = save_cover_bytes(&dir, &jpeg).expect("second numbered save");
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some(expected2.as_str())
        );

        // A different extension with the same stem (`cover.png`) also counts as
        // a same-name conflict, so the old file is not shadowed or overwritten.
        let png_dir = dir.join("png");
        fs::create_dir_all(&png_dir).expect("create png dir");
        fs::write(png_dir.join("cover.png"), b"old-png").expect("write existing png");
        let png_bytes = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x01];
        let png_saved = save_cover_bytes(&png_dir, &png_bytes).expect("png numbered save");
        assert_eq!(
            png_saved.file_name().and_then(|name| name.to_str()),
            Some(expected1.replace(".jpg", ".png").as_str())
        );
        assert_eq!(
            fs::read(png_dir.join("cover.png")).expect("old png kept"),
            b"old-png"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
