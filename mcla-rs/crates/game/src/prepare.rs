//! Windowless `--prepare` mode for RecompLauncher (and headless setup scripts).
//!
//! Runs `mcla_install::install` before any SDL/wgpu/window initialisation, writes flushed UTF-8
//! progress lines (`progress <0.00..1.00> <label>`) to stdout, skips rebuilding when the existing
//! `manifest.local.json` matches the embedded manifest and disc size, removes any stale
//! `manifest.local.json` before rebuilding so interrupted runs never look complete, and emits
//! `wrong-input game <reason>` on wrong/corrupt disc images.

use mcla_install::layout::dir_has_files;
use mcla_install::{Cancel, Ctx, ErrorKind, Event, InstallError, InstallOptions, Layout, LocalManifest, Manifest, Stage};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareArgs {
    pub game: Option<PathBuf>,
    pub data: PathBuf,
    pub full_checksum: bool,
    pub jobs: usize,
}

/// True when `--prepare` is present in `args` (arguments after `argv[0]`).
pub fn is_prepare(args: &[String]) -> bool {
    args.iter().any(|a| a == "--prepare")
}

/// Parse `--prepare` arguments with an optional `RECOMPLAUNCHER_DATA` fallback.
pub fn parse_args_from(args: &[String], recomp_data: Option<&str>) -> Result<PrepareArgs, String> {
    let mut game: Option<PathBuf> = None;
    let mut data: Option<PathBuf> = None;
    let mut full_checksum = true;
    let mut jobs: usize = 0;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--prepare" {
            i += 1;
        } else if a == "--no-checksum" {
            full_checksum = false;
            i += 1;
        } else if let Some(v) = a.strip_prefix("--game=") {
            if v.trim().is_empty() {
                return Err("missing value for --game".into());
            }
            game = Some(PathBuf::from(v));
            i += 1;
        } else if a == "--game" {
            let v = args.get(i + 1).ok_or_else(|| "missing value for --game".to_string())?;
            if v.trim().is_empty() {
                return Err("missing value for --game".into());
            }
            game = Some(PathBuf::from(v));
            i += 2;
        } else if let Some(v) = a.strip_prefix("--data=") {
            if v.trim().is_empty() {
                return Err("missing value for --data".into());
            }
            data = Some(PathBuf::from(v));
            i += 1;
        } else if a == "--data" {
            let v = args.get(i + 1).ok_or_else(|| "missing value for --data".to_string())?;
            if v.trim().is_empty() {
                return Err("missing value for --data".into());
            }
            data = Some(PathBuf::from(v));
            i += 2;
        } else if let Some(v) = a.strip_prefix("--jobs=") {
            jobs = v.trim().parse::<usize>().map_err(|_| format!("invalid --jobs value: {v}"))?;
            i += 1;
        } else if a == "--jobs" {
            let v = args.get(i + 1).ok_or_else(|| "missing value for --jobs".to_string())?;
            jobs = v.trim().parse::<usize>().map_err(|_| format!("invalid --jobs value: {v}"))?;
            i += 2;
        } else {
            return Err(format!("unknown --prepare argument: {a}"));
        }
    }

    let data = data
        .or_else(|| recomp_data.filter(|s| !s.trim().is_empty()).map(PathBuf::from))
        .ok_or_else(|| "missing --data <dir> (or RECOMPLAUNCHER_DATA)".to_string())?;

    Ok(PrepareArgs { game, data, full_checksum, jobs })
}

/// True when `root` already holds a complete build matching `manifest` (and `iso` size, when given).
pub fn already_built(root: &Path, iso: Option<&Path>, manifest: &Manifest) -> bool {
    let layout = Layout::new(root);
    let Some(local) = LocalManifest::load(&layout) else { return false };
    if local.data_version != manifest.data_version {
        return false;
    }
    if let Some(iso_path) = iso {
        let Ok(meta) = std::fs::metadata(iso_path) else { return false };
        if !meta.is_file() || meta.len() != local.iso.size {
            return false;
        }
    }
    layout.cache().is_dir() && dir_has_files(&layout.cache()) && layout.empty_media_dirs().is_empty()
}

fn single_line(s: &str) -> String {
    s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect::<String>().trim().to_string()
}

fn stage_range(stage: Stage) -> Option<(f64, f64, &'static str)> {
    match stage {
        Stage::Preflight => Some((0.00, 0.02, "Checking folder")),
        Stage::Validate => Some((0.02, 0.05, "Checking disc image")),
        Stage::Checksum => None, // runs in parallel; ignore so overall progress stays monotonic
        Stage::Extract => Some((0.05, 0.38, "Extracting game data")),
        Stage::Shaders => Some((0.38, 0.44, "Translating shaders")),
        Stage::Ffmpeg => Some((0.44, 0.48, "Preparing ffmpeg")),
        Stage::Audio => Some((0.48, 0.82, "Converting audio")),
        Stage::Video => Some((0.82, 0.95, "Converting video")),
        Stage::Stamp => Some((0.95, 0.97, "Writing install manifest")),
        Stage::Verify => Some((0.97, 1.00, "Verifying game data")),
    }
}

/// Format an `mcla_install::Event` as a RecompLauncher `progress <0.00..1.00> <label>` line.
pub fn format_progress(e: &Event) -> Option<String> {
    let (start, end, default_label) = stage_range(e.stage)?;
    let frac = if e.finished {
        1.0
    } else if e.total > 0 {
        (e.done as f64 / e.total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let overall = (start + (end - start) * frac).clamp(0.0, 1.0);
    let msg = single_line(&e.message);
    let label = if msg.is_empty() { default_label } else { msg.as_str() };
    Some(format!("progress {overall:.2} {label}"))
}

/// True when `kind` means the user picked the wrong or damaged disc image.
pub fn is_wrong_input(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WrongGame
            | ErrorKind::NotXbox360
            | ErrorKind::CompressedImage
            | ErrorKind::Truncated
            | ErrorKind::UnsupportedEdition
            | ErrorKind::MissingFile
            | ErrorKind::NotAnImage
    )
}

/// Format an `InstallError` for RecompLauncher: `wrong-input game <reason>` when the disc is wrong.
pub fn format_error(err: &InstallError) -> String {
    let reason = single_line(err.kind.friendly());
    if is_wrong_input(err.kind) {
        format!("wrong-input game {reason}")
    } else {
        let detail = single_line(&err.detail);
        if detail.is_empty() {
            reason
        } else {
            format!("{reason} ({detail})")
        }
    }
}

fn emit_line(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

pub fn run(raw_args: &[String]) -> ExitCode {
    let recomp_data = std::env::var("RECOMPLAUNCHER_DATA").ok();
    let parsed = match parse_args_from(raw_args, recomp_data.as_deref()) {
        Ok(a) => a,
        Err(msg) => {
            emit_line(&msg);
            return ExitCode::from(1);
        }
    };

    let manifest = Manifest::embedded();
    if already_built(&parsed.data, parsed.game.as_deref(), &manifest) {
        emit_line("progress 1.00 Already built");
        return ExitCode::SUCCESS;
    }

    let Some(iso) = parsed.game else {
        emit_line("wrong-input game Choose the .iso file of Midnight Club: Los Angeles - Complete Edition.");
        return ExitCode::from(1);
    };

    // Remove any stale completion marker so an interrupted rebuild never looks complete.
    let layout = Layout::new(&parsed.data);
    let _ = std::fs::remove_file(layout.local_manifest());

    let mut opts = InstallOptions::new(iso, &parsed.data);
    opts.manifest = manifest;
    opts.full_checksum = parsed.full_checksum;
    opts.jobs = parsed.jobs;

    let ctx = Ctx::new(
        Arc::new(|e| {
            if let Some(line) = format_progress(e) {
                emit_line(&line);
            }
        }),
        Cancel::new(),
    );

    match mcla_install::install(&opts, &ctx) {
        Ok(_) => {
            emit_line("progress 1.00 Done");
            ExitCode::SUCCESS
        }
        Err(err) => {
            emit_line(&format_error(&err));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcla_install::layout::{FfmpegNote, StageSummary};
    use mcla_install::validate::IsoIdentity;
    use mcla_install::Unit;
    use std::collections::BTreeMap;

    fn args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mcla_prepare_test_{}_{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn fake_local_manifest(data_version: u32, iso_size: u64) -> LocalManifest {
        LocalManifest {
            schema: 1,
            data_version,
            installed_unix: 0,
            iso: IsoIdentity {
                file_name: "disc.iso".into(),
                size: iso_size,
                partition_base: 0,
                title_id: "545407F8".into(),
                region_mask: "0".into(),
                rpf_entries: 0,
                sha256: None,
                dump: "not_checked".into(),
            },
            ffmpeg: None::<FfmpegNote>,
            paths: BTreeMap::new(),
            stages: BTreeMap::<String, StageSummary>::new(),
            files_list: "files.tsv".into(),
            files_count: 1,
            files_bytes: 1,
            files_list_sha256: String::new(),
            audio_problems: 0,
            shaders: BTreeMap::new(),
        }
    }

    #[test]
    fn parse_flags_and_equals_forms() {
        let p = parse_args_from(&args(&["--prepare", "--game=G:/mcla.iso", "--data", "D:/data", "--no-checksum", "--jobs=4"]), None).unwrap();
        assert_eq!(p.game, Some(PathBuf::from("G:/mcla.iso")));
        assert_eq!(p.data, PathBuf::from("D:/data"));
        assert!(!p.full_checksum);
        assert_eq!(p.jobs, 4);

        let p2 = parse_args_from(&args(&["--prepare", "--game", "G:/mcla.iso", "--jobs", "2"]), Some("D:/from-env")).unwrap();
        assert_eq!(p2.data, PathBuf::from("D:/from-env"));
        assert!(p2.full_checksum);
        assert_eq!(p2.jobs, 2);

        assert!(is_prepare(&args(&["--prepare"])));
        assert!(!is_prepare(&args(&["--data", "D:/data"])));
        assert!(parse_args_from(&args(&["--prepare"]), None).is_err());
        assert!(parse_args_from(&args(&["--prepare", "--data", "D:/data", "--bogus"]), None).is_err());
        assert!(parse_args_from(&args(&["--prepare", "--data", "D:/data", "--jobs=nope"]), None).is_err());
    }

    #[test]
    fn progress_formatting_and_checksum_skip() {
        let ev = Event { stage: Stage::Extract, done: 50, total: 100, unit: Unit::Bytes, message: "Unpacking\nfile".into(), check: None, finished: false };
        assert_eq!(format_progress(&ev).as_deref(), Some("progress 0.22 Unpacking file"));

        let done = Event { stage: Stage::Verify, done: 1, total: 1, unit: Unit::Items, message: "".into(), check: None, finished: true };
        assert_eq!(format_progress(&done).as_deref(), Some("progress 1.00 Verifying game data"));

        let csum = Event { stage: Stage::Checksum, done: 10, total: 100, unit: Unit::Bytes, message: "hashing".into(), check: None, finished: false };
        assert_eq!(format_progress(&csum), None);
    }

    #[test]
    fn wrong_input_and_other_error_formatting() {
        for kind in [ErrorKind::WrongGame, ErrorKind::NotXbox360, ErrorKind::CompressedImage, ErrorKind::Truncated, ErrorKind::UnsupportedEdition, ErrorKind::MissingFile, ErrorKind::NotAnImage] {
            let line = format_error(&InstallError::new(kind, "detail"));
            assert!(line.starts_with("wrong-input game "), "expected wrong-input prefix for {kind:?}: {line}");
        }
        let disk = format_error(&InstallError::new(ErrorKind::DiskSpace, "need 8 GB\nfree 1 GB"));
        assert!(!disk.starts_with("wrong-input"));
        assert!(disk.contains("need 8 GB free 1 GB"));
    }

    #[test]
    fn already_built_checks_version_size_and_media_dirs() {
        let root = temp_dir("already_built");
        let iso = root.join("disc.iso");
        std::fs::write(&iso, b"123456").unwrap();
        let manifest = Manifest::embedded();
        let layout = Layout::new(&root);

        assert!(!already_built(&root, Some(&iso), &manifest));

        std::fs::create_dir_all(layout.cache()).unwrap();
        std::fs::create_dir_all(layout.audio_pc()).unwrap();
        std::fs::create_dir_all(layout.video_pc()).unwrap();
        std::fs::write(layout.cache().join("a.bin"), b"x").unwrap();
        std::fs::write(layout.audio_pc().join("a.mp3"), b"x").unwrap();
        std::fs::write(layout.video_pc().join("a.mcv"), b"x").unwrap();
        fake_local_manifest(manifest.data_version, 6).save(&layout).unwrap();
        assert!(already_built(&root, Some(&iso), &manifest));
        assert!(already_built(&root, None, &manifest));

        // Mismatched ISO size or data version forces a rebuild.
        fake_local_manifest(manifest.data_version, 99).save(&layout).unwrap();
        assert!(!already_built(&root, Some(&iso), &manifest));
        assert!(already_built(&root, None, &manifest));

        fake_local_manifest(manifest.data_version + 1, 6).save(&layout).unwrap();
        assert!(!already_built(&root, Some(&iso), &manifest));

        let _ = std::fs::remove_dir_all(&root);
    }
}
