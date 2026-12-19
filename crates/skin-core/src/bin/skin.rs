//! `skin` CLI: inspect catalog, validate, canonicalize and scaffold skins.
//!
//! All output (except --stdout fmt) is JSON so AI agents and editors can parse it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use skin_core::preview::{PreviewFixture, PreviewOptions, PreviewState};
use skin_core::{builtin, catalog, format_skin, parse_skin, validate_skin};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("inspect") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&catalog()).unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        Some("validate") => cmd_validate(&args[1..]),
        Some("fmt") => cmd_fmt(&args[1..]),
        Some("preview") => cmd_preview(&args[1..]),
        Some("init") => cmd_init(&args[1..]),
        Some("help") | Some("--help") | Some("-h") | None => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("unknown command '{other}'\n\n{}", usage());
            ExitCode::from(2)
        }
    }
}

fn usage() -> &'static str {
    "momsory skin tool

Usage:
  skin inspect [--catalog]                 Print widgets/bindings/actions catalog as JSON
  skin validate <path>...                  Validate skin folders or skin.json files (JSON report)
  skin fmt <path> [--check] [--stdout]     Canonicalize skin.json in place, or check / print it
  skin preview <path> [--out <file.png>] [--scale <n>] [--size <W>x<H>]
               [--state playing|paused|stopped] [--frame <n>]
               [--title <text>] [--artist <text>] [--album <text>]
               [--duration <sec|m:ss>] [--position <sec|m:ss>] [--volume <0..1>]
                                           Render a deterministic PNG preview (fixture state, animator frame).
                                           --size re-flows anchors for another root size (e.g. 720x280);
                                           --frame picks the Animator sprite frame (modulo frames);
                                           --title/--artist/--album/--duration/--position/--volume override the fixture
  skin init <dir> [--force]                Create a starter skin from the built-in Modern template
  skin help                                Show this help"
}

fn resolve_skin_file(input: &str) -> PathBuf {
    let path = PathBuf::from(input);
    if path.is_dir() {
        path.join("skin.json")
    } else {
        path
    }
}

fn base_dir_for_file(file: &Path) -> PathBuf {
    match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn cmd_validate(args: &[String]) -> ExitCode {
    let paths: Vec<&String> = args.iter().filter(|arg| !arg.starts_with("--")).collect();
    if paths.is_empty() {
        eprintln!("validate requires at least one skin path\n\n{}", usage());
        return ExitCode::from(2);
    }

    let mut results = Vec::new();
    let mut all_valid = true;

    for input in paths {
        let file = resolve_skin_file(input);
        let base = base_dir_for_file(&file);
        let report = match fs::read_to_string(&file) {
            Ok(source) => match validate_skin(&source, Some(&base)) {
                Ok(skin) => json!({
                    "file": file.display().to_string(),
                    "valid": true,
                    "skinId": skin.id,
                    "elementCount": skin_core::count_elements(&skin.elements),
                    "diagnostics": [],
                }),
                Err(diagnostics) => {
                    all_valid = false;
                    json!({
                        "file": file.display().to_string(),
                        "valid": false,
                        "diagnostics": diagnostics,
                    })
                }
            },
            Err(error) => {
                all_valid = false;
                json!({
                    "file": file.display().to_string(),
                    "valid": false,
                    "diagnostics": [{
                        "code": "READ_ERROR",
                        "path": "",
                        "message": format!("failed to read {}: {error}", file.display()),
                    }],
                })
            }
        };
        results.push(report);
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "valid": all_valid, "results": results }))
            .unwrap_or_default()
    );
    if all_valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_fmt(args: &[String]) -> ExitCode {
    let mut check = false;
    let mut stdout = false;
    let mut input: Option<&String> = None;

    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            "--stdout" => stdout = true,
            other if other.starts_with("--") => {
                eprintln!("unknown flag '{other}'\n\n{}", usage());
                return ExitCode::from(2);
            }
            _ => {
                if input.is_some() {
                    eprintln!("fmt accepts a single skin path");
                    return ExitCode::from(2);
                }
                input = Some(arg);
            }
        }
    }

    let Some(input) = input else {
        eprintln!("fmt requires a skin path\n\n{}", usage());
        return ExitCode::from(2);
    };

    let file = resolve_skin_file(input);
    let source = match fs::read_to_string(&file) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("failed to read {}: {error}", file.display());
            return ExitCode::from(1);
        }
    };
    let skin = match parse_skin(&source) {
        Ok(skin) => skin,
        Err(diagnostics) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&json!({ "valid": false, "diagnostics": diagnostics }))
                    .unwrap_or_default()
            );
            return ExitCode::from(1);
        }
    };
    let formatted = format_skin(&skin);

    if stdout {
        print!("{formatted}");
        return ExitCode::SUCCESS;
    }

    let unchanged = source == formatted;
    if check {
        if unchanged {
            println!(
                "{}",
                json!({ "formatted": true, "file": file.display().to_string() })
            );
            ExitCode::SUCCESS
        } else {
            println!(
                "{}",
                json!({
                    "formatted": false,
                    "file": file.display().to_string(),
                    "hint": "Run `skin fmt <path>` to canonicalize the file.",
                })
            );
            ExitCode::from(1)
        }
    } else {
        if !unchanged {
            if let Err(error) = fs::write(&file, &formatted) {
                eprintln!("failed to write {}: {error}", file.display());
                return ExitCode::from(1);
            }
        }
        println!(
            "{}",
            json!({
                "formatted": true,
                "changed": !unchanged,
                "file": file.display().to_string(),
            })
        );
        ExitCode::SUCCESS
    }
}

fn cmd_preview(args: &[String]) -> ExitCode {
    let mut input: Option<&String> = None;
    let mut out: Option<PathBuf> = None;
    let mut scale: f32 = 1.0;
    let mut target_size: Option<(f32, f32)> = None;
    let mut preview_state = PreviewState::Playing;
    let mut preview_frame: usize = 0;
    let mut fixture = PreviewFixture::default();
    let mut index = 0usize;

    while index < args.len() {
        // Options that take a free-form value (may start with `-`).
        if let "--title" | "--artist" | "--album" | "--duration" | "--position" | "--volume" =
            args[index].as_str()
        {
            let flag = args[index].as_str();
            index += 1;
            let Some(value) = args.get(index) else {
                eprintln!("{flag} requires a value");
                return ExitCode::from(2);
            };
            match flag {
                "--title" => fixture.title = value.clone(),
                "--artist" => fixture.artist = value.clone(),
                "--album" => fixture.album = value.clone(),
                "--duration" => match parse_time_ms(value) {
                    Some(ms) => fixture.duration_ms = ms,
                    None => {
                        eprintln!("invalid --duration '{value}' (expected seconds or m:ss)");
                        return ExitCode::from(2);
                    }
                },
                "--position" => match parse_time_ms(value) {
                    Some(ms) => fixture.position_ms = ms,
                    None => {
                        eprintln!("invalid --position '{value}' (expected seconds or m:ss)");
                        return ExitCode::from(2);
                    }
                },
                "--volume" => match value.trim().parse::<f32>() {
                    Ok(volume) if volume.is_finite() && (0.0..=1.0).contains(&volume) => {
                        fixture.volume = volume;
                    }
                    _ => {
                        eprintln!("invalid --volume '{value}' (expected 0..1)");
                        return ExitCode::from(2);
                    }
                },
                _ => {}
            }
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--out" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--out requires a file path");
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(value));
            }
            "--state" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--state requires playing|paused|stopped");
                    return ExitCode::from(2);
                };
                match PreviewState::parse(value) {
                    Some(state) => preview_state = state,
                    None => {
                        eprintln!("invalid --state '{value}' (expected playing|paused|stopped)");
                        return ExitCode::from(2);
                    }
                }
            }
            "--frame" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--frame requires a non-negative integer");
                    return ExitCode::from(2);
                };
                match value.trim().parse::<usize>() {
                    Ok(frame) => preview_frame = frame,
                    Err(_) => {
                        eprintln!("invalid --frame '{value}' (expected a non-negative integer)");
                        return ExitCode::from(2);
                    }
                }
            }
            "--size" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--size requires <width>x<height>");
                    return ExitCode::from(2);
                };
                let parsed = value
                    .split_once(['x', 'X'])
                    .and_then(|(w, h)| Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?)));
                match parsed {
                    Some((w, h))
                        if w.is_finite()
                            && h.is_finite()
                            && (1.0..=8000.0).contains(&w)
                            && (1.0..=8000.0).contains(&h) =>
                    {
                        target_size = Some((w, h));
                    }
                    _ => {
                        eprintln!("invalid --size '{value}' (expected WxH, e.g. 720x280)");
                        return ExitCode::from(2);
                    }
                }
            }
            "--scale" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("--scale requires a number");
                    return ExitCode::from(2);
                };
                match value.parse::<f32>() {
                    Ok(parsed) if parsed.is_finite() && parsed > 0.0 => scale = parsed,
                    _ => {
                        eprintln!("invalid --scale '{value}'");
                        return ExitCode::from(2);
                    }
                }
            }
            other if other.starts_with("--") => {
                eprintln!("unknown flag '{other}'\n\n{}", usage());
                return ExitCode::from(2);
            }
            _ => {
                if input.is_some() {
                    eprintln!("preview accepts a single skin path");
                    return ExitCode::from(2);
                }
                input = args.get(index);
            }
        }
        index += 1;
    }

    let Some(input) = input else {
        eprintln!("preview requires a skin path\n\n{}", usage());
        return ExitCode::from(2);
    };

    let file = resolve_skin_file(input);
    let base = base_dir_for_file(&file);
    let source = match fs::read_to_string(&file) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("failed to read {}: {error}", file.display());
            return ExitCode::from(1);
        }
    };
    let skin = match validate_skin(&source, Some(&base)) {
        Ok(skin) => skin,
        Err(diagnostics) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&json!({ "valid": false, "diagnostics": diagnostics }))
                    .unwrap_or_default()
            );
            return ExitCode::from(1);
        }
    };

    let mut assets: std::collections::BTreeMap<String, Vec<u8>> = std::collections::BTreeMap::new();
    for resource in skin.resources.values() {
        match fs::read(base.join(&resource.src)) {
            Ok(bytes) => {
                assets.insert(resource.src.clone(), bytes);
            }
            Err(error) => {
                eprintln!("failed to read asset {}: {error}", resource.src);
                return ExitCode::from(1);
            }
        }
    }

    // `--size WxH` re-flows anchors for a different root size before rendering.
    let mut rendered_skin = skin.clone();
    if let Some((width, height)) = target_size {
        skin_core::layout::resize_skin(&mut rendered_skin, width, height);
    }

    let options = PreviewOptions {
        state: preview_state,
        frame: preview_frame,
        fixture: Some(fixture.clone()),
    };
    let png = match skin_core::preview::render_preview_with(&rendered_skin, &assets, scale, options)
    {
        Ok(png) => png,
        Err(error) => {
            eprintln!("preview failed: {error}");
            return ExitCode::from(1);
        }
    };

    let output = out.unwrap_or_else(|| base.join(format!("{}-preview.png", skin.id)));
    if let Err(error) = fs::write(&output, &png) {
        eprintln!("failed to write {}: {error}", output.display());
        return ExitCode::from(1);
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "preview": output.display().to_string(),
            "skinId": skin.id,
            "state": preview_state.as_str(),
            "frame": preview_frame,
            "fixture": {
                "title": fixture.title,
                "artist": fixture.artist,
                "album": fixture.album,
                "durationMs": fixture.duration_ms,
                "positionMs": fixture.position_ms,
                "volume": fixture.volume,
            },
            "width": (rendered_skin.size.width * scale).round() as u32,
            "height": (rendered_skin.size.height * scale).round() as u32,
            "bytes": png.len(),
        }))
        .unwrap_or_default()
    );
    ExitCode::SUCCESS
}

/// Parses a `--duration` / `--position` value: seconds (`125`, `1.5`) or `m:ss` (`2:05`).
fn parse_time_ms(raw: &str) -> Option<u64> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if let Some((minutes, seconds)) = value.split_once(':') {
        let minutes: u64 = minutes.trim().parse().ok()?;
        let seconds: f64 = seconds.trim().parse().ok()?;
        if !seconds.is_finite() || !(0.0..60.0).contains(&seconds) {
            return None;
        }
        minutes
            .checked_mul(60_000)?
            .checked_add((seconds * 1000.0).round() as u64)
    } else {
        let seconds: f64 = value.parse().ok()?;
        if !seconds.is_finite() || !(0.0..=86_400.0).contains(&seconds) {
            return None;
        }
        Some((seconds * 1000.0).round() as u64)
    }
}

fn cmd_init(args: &[String]) -> ExitCode {
    let mut force = false;
    let mut dir: Option<&String> = None;

    for arg in args {
        match arg.as_str() {
            "--force" => force = true,
            other if other.starts_with("--") => {
                eprintln!("unknown flag '{other}'\n\n{}", usage());
                return ExitCode::from(2);
            }
            _ => {
                if dir.is_some() {
                    eprintln!("init accepts a single target directory");
                    return ExitCode::from(2);
                }
                dir = Some(arg);
            }
        }
    }

    let Some(dir) = dir else {
        eprintln!("init requires a target directory\n\n{}", usage());
        return ExitCode::from(2);
    };

    let root = PathBuf::from(dir);
    let skin_json = root.join("skin.json");
    if skin_json.exists() && !force {
        eprintln!(
            "{} already exists (use --force to overwrite)",
            skin_json.display()
        );
        return ExitCode::from(1);
    }

    let skin = match parse_skin(builtin::MODERN_TEMPLATE_JSON) {
        Ok(skin) => skin,
        Err(diagnostics) => {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&json!({ "valid": false, "diagnostics": diagnostics }))
                    .unwrap_or_default()
            );
            return ExitCode::from(1);
        }
    };

    if let Err(error) = fs::create_dir_all(&root) {
        eprintln!("failed to create {}: {error}", root.display());
        return ExitCode::from(1);
    }

    let mut created: Vec<String> = Vec::new();
    if let Err(error) = fs::write(&skin_json, format_skin(&skin)) {
        eprintln!("failed to write {}: {error}", skin_json.display());
        return ExitCode::from(1);
    }
    created.push("skin.json".to_string());

    for (relative, content) in builtin::modern_template_assets() {
        let target = root.join(relative);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(error) = fs::write(&target, content) {
            eprintln!("failed to write {}: {error}", target.display());
            return ExitCode::from(1);
        }
        created.push(relative.to_string());
    }

    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "created": created,
            "dir": root.display().to_string(),
            "hint": "Edit skin.json (run `skin inspect` for widgets/bindings/actions), copy the folder into <app config>/skins/<id>/ to use it in momsory.",
        }))
        .unwrap_or_default()
    );
    ExitCode::SUCCESS
}
