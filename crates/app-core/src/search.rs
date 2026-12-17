//! Advanced playlist search.
//!
//! Query syntax (all terms must match = AND):
//! - `word` — substring match across title, artist, album, file name, relative
//!   path, folder label and folder key (case-insensitive);
//! - `"two words"` — phrase (same fields); field filters can take quotes too:
//!   `artist:"Pink Floyd"`;
//! - `-word` / `-artist:foo` — negation (exclude matches);
//! - `field:value` — restrict to a field: `title`, `artist`, `album`, `file`
//!   (file name + relative path), `path` (absolute + relative path), `folder`
//!   (folder label + absolute folder), `ext` (exact file extension, e.g. `ext:mp3`).
//!   Unknown prefixes (e.g. `foo:bar`) are searched as plain text.

use std::path::Path;

use crate::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchField {
    Title,
    Artist,
    Album,
    File,
    Path,
    Folder,
    Ext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerm {
    pub field: Option<SearchField>,
    pub value: String,
    pub negated: bool,
}

fn field_from_name(name: &str) -> Option<SearchField> {
    match name {
        "title" => Some(SearchField::Title),
        "artist" => Some(SearchField::Artist),
        "album" => Some(SearchField::Album),
        "file" | "filename" => Some(SearchField::File),
        "path" => Some(SearchField::Path),
        "folder" => Some(SearchField::Folder),
        "ext" => Some(SearchField::Ext),
        _ => None,
    }
}

/// Splits the query on whitespace, keeping `"quoted phrases"` together (the
/// quotes are removed). Field prefixes stay attached to their value.
fn tokenize(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_content = false;
    for ch in query.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_content = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_content || !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                    has_content = false;
                }
            }
            c => {
                current.push(c);
                has_content = true;
            }
        }
    }
    if has_content || !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Parses a query string into lowercase terms. Empty terms are ignored, an
/// unterminated quote consumes the rest of the query, and a lone `-` is literal.
pub fn parse_query(query: &str) -> Vec<SearchTerm> {
    let mut terms = Vec::new();
    for token in tokenize(query) {
        let (negated, rest) = match token.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, token.as_str()),
        };
        let (field, value) = match rest.split_once(':') {
            Some((prefix, value)) => match field_from_name(&prefix.to_ascii_lowercase()) {
                Some(field) => (Some(field), value),
                None => (None, rest),
            },
            None => (None, rest),
        };
        let value = value.trim().to_lowercase();
        if value.is_empty() {
            continue;
        }
        terms.push(SearchTerm {
            field,
            value,
            negated,
        });
    }
    terms
}

fn extension(track: &Track) -> String {
    Path::new(&track.file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn general_haystack(track: &Track) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}",
        track.title,
        track.artist.as_deref().unwrap_or(""),
        track.album.as_deref().unwrap_or(""),
        track.file_name,
        track.relative_path,
        track.folder_label,
        track.folder_key,
    )
    .to_lowercase()
}

fn term_hit(track: &Track, term: &SearchTerm) -> bool {
    match term.field {
        Some(SearchField::Ext) => extension(track) == term.value.trim_start_matches('.'),
        Some(SearchField::Title) => track.title.to_lowercase().contains(&term.value),
        Some(SearchField::Artist) => track
            .artist
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .contains(&term.value),
        Some(SearchField::Album) => track
            .album
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .contains(&term.value),
        Some(SearchField::File) => format!("{}\n{}", track.file_name, track.relative_path)
            .to_lowercase()
            .contains(&term.value),
        Some(SearchField::Path) => format!("{}\n{}", track.path, track.relative_path)
            .to_lowercase()
            .contains(&term.value),
        Some(SearchField::Folder) => format!("{}\n{}", track.folder_key, track.folder_label)
            .to_lowercase()
            .contains(&term.value),
        None => general_haystack(track).contains(&term.value),
    }
}

/// True when every term matches (and no negated term matches).
pub fn track_matches(track: &Track, terms: &[SearchTerm]) -> bool {
    terms.iter().all(|term| term_hit(track, term) != term.negated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        title: &str,
        artist: Option<&str>,
        album: Option<&str>,
        file_name: &str,
        folder_label: &str,
        path: &str,
    ) -> Track {
        Track {
            id: path.to_string(),
            path: path.to_string(),
            file_name: file_name.to_string(),
            relative_path: format!("{folder_label}/{file_name}"),
            folder_key: format!("C:\\Music\\{folder_label}"),
            folder_label: folder_label.to_string(),
            cover_path: None,
            title: title.to_string(),
            artist: artist.map(str::to_string),
            album: album.map(str::to_string),
            duration_ms: 0,
            track_number: None,
            replaygain_track_gain: None,
            replaygain_track_peak: None,
            replaygain_album_gain: None,
            replaygain_album_peak: None,
        }
    }

    fn matches(track: &Track, query: &str) -> bool {
        track_matches(track, &parse_query(query))
    }

    #[test]
    fn parse_handles_fields_quotes_negation_and_unknown_prefixes() {
        assert!(parse_query("   ").is_empty());
        assert_eq!(
            parse_query(r#"rock artist:"Pink Floyd" -title:live album:wish "dark side" ext:MP3"#),
            vec![
                SearchTerm { field: None, value: "rock".into(), negated: false },
                SearchTerm { field: Some(SearchField::Artist), value: "pink floyd".into(), negated: false },
                SearchTerm { field: Some(SearchField::Title), value: "live".into(), negated: true },
                SearchTerm { field: Some(SearchField::Album), value: "wish".into(), negated: false },
                SearchTerm { field: None, value: "dark side".into(), negated: false },
                SearchTerm { field: Some(SearchField::Ext), value: "mp3".into(), negated: false },
            ]
        );
        // Unknown prefix stays a plain term; lone '-' is literal; empty values are dropped.
        assert_eq!(
            parse_query("foo:bar - title: -x"),
            vec![
                SearchTerm { field: None, value: "foo:bar".into(), negated: false },
                SearchTerm { field: None, value: "-".into(), negated: false },
                SearchTerm { field: None, value: "x".into(), negated: true },
            ]
        );
        // Unterminated quote consumes the rest; filename alias maps to File.
        assert_eq!(
            parse_query("filename:a.mp3 \"let it be"),
            vec![
                SearchTerm { field: Some(SearchField::File), value: "a.mp3".into(), negated: false },
                SearchTerm { field: None, value: "let it be".into(), negated: false },
            ]
        );
    }

    #[test]
    fn matching_respects_fields_phrases_negation_and_extensions() {
        let track = sample(
            "Time",
            Some("Pink Floyd"),
            Some("The Dark Side of the Moon"),
            "05 Time.flac",
            "Rock",
            "C:\\Music\\Rock\\05 Time.flac",
        );
        assert!(matches(&track, ""));
        assert!(matches(&track, "time"));
        assert!(matches(&track, "pink moon"));
        assert!(matches(&track, r#"artist:"pink floyd" album:dark"#));
        assert!(matches(&track, "folder:rock ext:flac"));
        assert!(matches(&track, "path:music ext:.FLAC"));
        assert!(!matches(&track, "ext:mp3"));
        assert!(!matches(&track, "artist:beatles"));
        assert!(!matches(&track, "time -artist:pink"));
        assert!(matches(&track, "time -artist:beatles"));
        assert!(matches(&track, "-album:never"));
        assert!(!matches(&track, "time -title:time"));
        // Unknown prefix is literal text (not present in this track).
        assert!(!matches(&track, "foo:time"));
        assert!(matches(&track, "05 time"));
    }
}
