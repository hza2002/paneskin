use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;

use clap::ValueEnum;
use paneskin_runtime::assets::{
    manifest::{Clip, Manifest},
    store::{BuildKey, CacheStore, StoreError},
};
use serde_json::{Value, json};

const TOOL: &str = "paneskin-prebuild";
const MAX_PIPE_BYTES: usize = 16 * 1024;
pub(crate) const DEEPSEEK_BASE: &str = "transparent";
pub(crate) const DEEPSEEK_ACTIONS: &str = "idle_actions";

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub(crate) enum Theme {
    #[default]
    Huawei,
    Deepseek,
}

struct ThemeCache {
    name: &'static str,
    source_stamp: &'static str,
    profiles: &'static [&'static str],
    manifest_matches: fn(&str, &Manifest) -> bool,
}

impl Theme {
    #[cfg(feature = "graphics-lab")]
    pub(crate) fn mandatory_manifest_check(self) -> fn(&Manifest) -> bool {
        match self {
            Self::Huawei => huawei_manifest,
            Self::Deepseek => |manifest| deepseek_manifest(DEEPSEEK_BASE, manifest),
        }
    }

    fn cache(self) -> ThemeCache {
        match self {
            Self::Deepseek => ThemeCache {
                name: "deepseek",
                source_stamp: env!("PANESKIN_DEEPSEEK_SOURCE_STAMP"),
                profiles: &[DEEPSEEK_BASE, DEEPSEEK_ACTIONS],
                manifest_matches: deepseek_manifest,
            },
            Self::Huawei => ThemeCache {
                name: "huawei",
                source_stamp: env!("PANESKIN_HUAWEI_SOURCE_STAMP"),
                profiles: &["dark_full", "dark_mark", "light_full", "light_mark"],
                manifest_matches: |_, manifest| huawei_manifest(manifest),
            },
        }
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn name(self) -> &'static str {
        self.cache().name
    }

    #[cfg(feature = "graphics-lab")]
    pub(crate) fn source_stamp(self) -> &'static str {
        self.cache().source_stamp
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Build,
    Doctor,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Doctor => "doctor",
        }
    }

    fn success_code(self) -> &'static str {
        match self {
            Self::Build => "PS_BUILD_OK",
            Self::Doctor => "PS_CACHE_HEALTHY",
        }
    }
}

struct Failure {
    code: &'static str,
    detail: String,
}

impl Failure {
    fn new(code: &'static str, detail: impl ToString) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }

    fn cache(error: StoreError) -> Self {
        let code = match &error {
            StoreError::InvalidPath => "PS_CACHE_PATH",
            StoreError::SelectionSource => "PS_CACHE_STALE",
            StoreError::Busy => "PS_CACHE_BUSY",
            StoreError::Io(error) if error.kind() == io::ErrorKind::NotFound => "PS_CACHE_MISSING",
            _ => "PS_CACHE_INVALID",
        };
        Self::new(code, error)
    }

    fn action(&self, theme: &ThemeCache) -> String {
        if self.code == "PS_BUILD_FAILED" && self.detail.contains("THEME_SOURCE_MISMATCH") {
            return "rebuild PaneSkin and reinstall the prebuild companion from the same checkout"
                .into();
        }
        match self.code {
            "PS_CACHE_PATH" => "specify an absolute physical path with --cache".into(),
            "PS_CACHE_BUSY" => "wait for the active cache operation and retry".into(),
            "PS_BUILD_TOOL_MISSING" => {
                "install the matching PaneSkin prebuild companion and put paneskin-prebuild on PATH"
                    .into()
            }
            _ => format!(
                "inspect the session log, then run `paneskin build {}` with the same cache path",
                theme.name
            ),
        }
    }
}

pub(crate) fn run(action: Action, theme: Theme, cache: Option<PathBuf>, machine: bool) -> ExitCode {
    let theme = theme.cache();
    let logs = crate::diagnostics::Diagnostics::start();
    let build_tool = if build_tool_available() {
        "found"
    } else {
        "not_found"
    };
    let result = cache_path(cache).and_then(|cache| examine(action, &theme, &cache, build_tool));
    let code = match &result {
        Ok(_) => action.success_code(),
        Err(error) => error.code,
    };
    logs.command_result(
        action.name(),
        theme.name,
        code,
        result.as_ref().err().map(|error| error.detail.as_str()),
    );
    let report = logs.finish();
    crate::report_logging(&report);
    match result {
        Ok(mut payload) => {
            let mut out = io::stdout().lock();
            let written = if machine {
                payload["session_id"] = json!(report.session_id);
                payload["log_file"] =
                    json!(report.path.as_ref().map(|path| path.to_string_lossy()));
                print_json(&mut out, &payload)
            } else {
                writeln!(
                    out,
                    "{} cache {} ({} {} verified). Terminal capabilities and pixel decoding were not checked.",
                    theme.name,
                    match action {
                        Action::Build => "prepared",
                        Action::Doctor => "is healthy",
                    },
                    theme.profiles.len(),
                    if theme.profiles.len() == 1 { "profile" } else { "profiles" },
                ).and_then(|()| writeln!(out, "Build tool on PATH: {build_tool} (needed for rebuild; dependencies not probed)."))
            };
            if let Err(error) = written
                && error.kind() != io::ErrorKind::BrokenPipe
            {
                crate::emit_stderr(format_args!("[PaneSkin 错误] PS_OUTPUT_FAILED: {error}"));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let next = error.action(&theme);
            if machine {
                let _ = print_json(
                    &mut io::stdout().lock(),
                    &json!({
                        "ok": false, "scope": "cache", "command": action.name(), "theme": theme.name,
                        "code": error.code, "detail": error.detail, "next": next,
                        "build_tool": build_tool, "pixel_decode": false, "terminal": "not_checked",
                        "session_id": report.session_id,
                        "log_file": report.path.as_ref().map(|path| path.to_string_lossy()),
                    }),
                );
            }
            crate::emit_stderr(format_args!(
                "[PaneSkin 错误] {}: {}; {}",
                error.code,
                error.detail.escape_default(),
                next
            ));
            crate::report_location(&report);
            ExitCode::FAILURE
        }
    }
}

fn print_json(out: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    writeln!(out)
}

pub(crate) fn default_cache_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "paneskin").map(|dirs| dirs.cache_dir().join("assets"))
}

fn cache_path(path: Option<PathBuf>) -> Result<PathBuf, Failure> {
    let path = path.or_else(default_cache_path).ok_or_else(|| {
        Failure::new(
            "PS_CACHE_PATH",
            "no default asset cache directory is available",
        )
    })?;
    if !path.is_absolute()
        || path
            .components()
            .any(|component| component == Component::ParentDir)
    {
        return Err(Failure::cache(StoreError::InvalidPath));
    }
    Ok(path)
}

fn build_tool_available() -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            dir.join(TOOL).metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
    })
}

fn examine(
    action: Action,
    theme: &ThemeCache,
    cache: &Path,
    build_tool: &str,
) -> Result<Value, Failure> {
    let builder_report = match action {
        Action::Build => Some(build(theme, cache)?),
        Action::Doctor => None,
    };

    let selected = CacheStore::open(cache)
        .and_then(|store| store.open_selection(theme.name, theme.source_stamp))
        .map_err(Failure::cache)?;
    let selection = selected.selection();
    if !selection.has_profile_checksums() {
        return Err(Failure::new(
            "PS_CACHE_STALE",
            "cache lacks profile checksums",
        ));
    }
    let keys = selection.profiles();
    check_profile_keys(keys, theme.profiles)?;
    let profiles = json!(
        keys.iter()
            .map(|(name, key)| (name.clone(), Value::String(key.as_str().into())))
            .collect::<serde_json::Map<_, _>>()
    );
    let reused = if let Some(reply) = &builder_report {
        if reply["toolchain_fingerprint"].as_str() != Some(selection.toolchain_fingerprint())
            || reply["profiles"] != profiles
        {
            return Err(Failure::new(
                "PS_BUILD_REPORT_INVALID",
                "builder report does not match verified selection",
            ));
        }
        reply["reused"].as_bool()
    } else {
        None
    };

    let mut verified = serde_json::Map::new();
    for (name, pack) in selected.packs() {
        if !(theme.manifest_matches)(name, pack.manifest().raw()) {
            return Err(Failure::new(
                "PS_CACHE_INVALID",
                format!("{name}: unexpected clip or variant contract"),
            ));
        }
        pack.verify_all()
            .map_err(|error| Failure::new("PS_CACHE_INVALID", format!("{name}: {error}")))?;
        let manifest = pack.manifest().raw();
        verified.insert(
            name.clone(),
            json!({
                "build_key": manifest.build_key,
                "artifact_id": pack.artifact_id().as_str(),
                "pack_bytes": manifest.pack.bytes,
            }),
        );
    }
    let mut result = json!({
        "ok": true, "command": action.name(), "theme": theme.name, "scope": "cache",
        "code": action.success_code(), "cache": cache.display().to_string(),
        "source_stamp": selection.source_stamp(),
        "toolchain_fingerprint": selection.toolchain_fingerprint(),
        "profiles": verified, "build_tool": build_tool,
        "pixel_decode": false, "terminal": "not_checked",
    });
    if let Some(reused) = reused {
        result["reused"] = json!(reused);
    }
    Ok(result)
}

fn check_profile_keys(keys: &BTreeMap<String, BuildKey>, profiles: &[&str]) -> Result<(), Failure> {
    if keys.len() != profiles.len() || profiles.iter().any(|name| !keys.contains_key(*name)) {
        return Err(Failure::new(
            "PS_CACHE_INVALID",
            "cache selection does not match the required profiles",
        ));
    }
    if keys
        .values()
        .map(BuildKey::as_str)
        .collect::<BTreeSet<_>>()
        .len()
        != profiles.len()
    {
        return Err(Failure::new(
            "PS_CACHE_INVALID",
            "theme profiles must select distinct build keys",
        ));
    }
    Ok(())
}

fn deepseek_manifest(profile: &str, manifest: &Manifest) -> bool {
    let hero = [
        ("original", 1440, 1620),
        ("retina", 960, 1080),
        ("native", 720, 810),
        ("medium", 320, 360),
        ("small", 96, 108),
    ];
    let base = [
        ("intro", 24, 136, hero.as_slice()),
        ("intro-wave", 24, 152, hero.as_slice()),
        ("idle", 24, 48, hero.as_slice()),
        ("static", 1, 1, hero.as_slice()),
        ("badge", 1, 1, &[("small", 16, 16), ("large", 72, 48)]),
        ("badge-tmux", 1, 1, &[("small", 28, 28), ("large", 144, 96)]),
        ("title-claude", 1, 1, &[("native", 154, 32)]),
        ("title-codex", 1, 1, &[("native", 168, 32)]),
    ];
    let actions = [
        ("idle-action", 24, 124, hero.as_slice()),
        ("idle-action-shy", 24, 120, hero.as_slice()),
    ];
    let expected = match profile {
        DEEPSEEK_BASE => base.as_slice(),
        DEEPSEEK_ACTIONS => actions.as_slice(),
        _ => return false,
    };
    manifest.clips.len() == expected.len()
        && expected.iter().all(|&(name, fps, count, sizes)| {
            manifest
                .clips
                .iter()
                .find(|clip| clip.id == name)
                .is_some_and(|clip| {
                    clip.native_fps.num == fps
                        && clip.native_fps.den == 1
                        && clip.durations_us.len() == count
                        && clip.durations_us.iter().enumerate().all(|(i, &us)| {
                            let boundary = |n: usize| {
                                (n as u64 * 1_000_000 + u64::from(fps) / 2) / u64::from(fps)
                            };
                            us == boundary(i + 1) - boundary(i)
                        })
                        && variants_match(clip, sizes)
                })
        })
}

fn variants_match(clip: &Clip, sizes: &[(&str, u32, u32)]) -> bool {
    clip.variants.len() == sizes.len()
        && sizes.iter().all(|&(id, width, height)| {
            clip.variants.iter().any(|variant| {
                variant.id == id && variant.width == width && variant.height == height
            })
        })
}

fn huawei_manifest(manifest: &Manifest) -> bool {
    let hero = [
        ("small", 320, 288),
        ("large", 640, 576),
        ("retina", 1250, 1125),
    ];
    let badge = [("small", 16, 16), ("large", 72, 48)];
    let tmux_badge = [("small", 28, 28), ("large", 144, 96)];
    let claude_title = [("native", 154, 32)];
    let codex_title = [("native", 168, 32)];
    let expected = [
        ("intro", 60, 2_950_000, 8_000_000, 178, hero.as_slice()),
        ("idle", 30, 2_000_000, 6_000_000, 61, hero.as_slice()),
        ("static", 1, 0, 1_000_000, 1, hero.as_slice()),
        ("badge", 1, 0, 1_000_000, 1, badge.as_slice()),
        ("badge-tmux", 1, 0, 1_000_000, 1, tmux_badge.as_slice()),
        (
            "title-claude-hant",
            1,
            0,
            1_000_000,
            1,
            claude_title.as_slice(),
        ),
        (
            "title-claude-hans",
            1,
            0,
            1_000_000,
            1,
            claude_title.as_slice(),
        ),
        (
            "title-codex-hant",
            1,
            0,
            1_000_000,
            1,
            codex_title.as_slice(),
        ),
        (
            "title-codex-hans",
            1,
            0,
            1_000_000,
            1,
            codex_title.as_slice(),
        ),
    ];
    manifest.clips.len() == expected.len()
        && expected
            .into_iter()
            .all(|(name, fps, active, hold, count, sizes)| {
                manifest
                    .clips
                    .iter()
                    .find(|clip| clip.id == name)
                    .is_some_and(|clip| {
                        clip.native_fps.num == fps
                            && clip.native_fps.den == 1
                            && clip.durations_us.len() == count
                            && clip
                                .durations_us
                                .split_last()
                                .is_some_and(|(&last, motion)| {
                                    last == hold
                                        && motion
                                            .iter()
                                            .try_fold(0u64, |sum, &time| sum.checked_add(time))
                                            == Some(active)
                                })
                            && variants_match(clip, sizes)
                    })
            })
}

fn build(theme: &ThemeCache, cache: &Path) -> Result<Value, Failure> {
    let mut child = Command::new(TOOL)
        .args(["build", "--theme", theme.name, "--cache"])
        .arg(cache)
        .args(["--expected-source-stamp", theme.source_stamp])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            Failure::new(
                if error.kind() == io::ErrorKind::NotFound {
                    "PS_BUILD_TOOL_MISSING"
                } else {
                    "PS_BUILD_FAILED"
                },
                error,
            )
        })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, stdout, stderr) = thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        let errors = send.clone();
        scope.spawn(move || {
            let _ = send.send((0, read_pipe(stdout)));
        });
        scope.spawn(move || {
            let _ = errors.send((1, read_pipe(stderr)));
        });
        let mut streams = [Vec::new(), Vec::new()];
        let mut failure = None;
        for (which, data) in receive {
            match data {
                Ok(data) => streams[which] = data,
                Err(error) => {
                    let _ = child.kill();
                    failure = Some(error);
                }
            }
        }
        let waited = child.wait();
        if let Some(error) = failure {
            return Err(Failure::new("PS_BUILD_OUTPUT_LIMIT", error));
        }
        let status: ExitStatus = waited.map_err(|error| Failure::new("PS_BUILD_FAILED", error))?;
        let [stdout, stderr] = streams;
        Ok((status, stdout, stderr))
    })?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        let detail: String = stderr.trim().chars().take(512).collect();
        return Err(Failure::new(
            "PS_BUILD_FAILED",
            if detail.is_empty() {
                format!("prebuild exited with {status}")
            } else {
                detail
            },
        ));
    }
    let report: Value = serde_json::from_slice(&stdout).map_err(|_| {
        Failure::new(
            "PS_BUILD_REPORT_INVALID",
            "builder did not return one valid JSON object",
        )
    })?;
    validate_build_report(&report, theme)?;
    Ok(report)
}

fn validate_build_report(report: &Value, theme: &ThemeCache) -> Result<(), Failure> {
    let selection = format!("themes/{}.json", theme.name);
    if report["version"].as_u64() != Some(1)
        || report["theme"].as_str() != Some(theme.name)
        || report["source_stamp"].as_str() != Some(theme.source_stamp)
        || report["toolchain_fingerprint"].as_str().is_none()
        || report["selection"].as_str() != Some(selection.as_str())
        || report["reused"].as_bool().is_none()
        || report["profiles"].as_object().is_none()
    {
        return Err(Failure::new(
            "PS_BUILD_REPORT_INVALID",
            "builder report has missing or incompatible fields",
        ));
    }
    Ok(())
}

fn read_pipe(pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.take(MAX_PIPE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PIPE_BYTES {
        return Err(io::Error::other(
            "prebuild output exceeded the capture limit",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huawei_requires_distinct_builds_for_all_four_named_profiles() {
        let profiles = Theme::Huawei.cache().profiles;
        let mut keys: BTreeMap<_, _> = profiles
            .iter()
            .copied()
            .enumerate()
            .map(|(index, name)| {
                (
                    name.to_owned(),
                    BuildKey::parse(&format!("{index:064x}")).unwrap(),
                )
            })
            .collect();
        assert!(check_profile_keys(&keys, profiles).is_ok());
        keys.insert("light_mark".to_owned(), keys["dark_mark"].clone());
        let failure = check_profile_keys(&keys, profiles).expect_err("aliased profile");
        assert_eq!(failure.code, "PS_CACHE_INVALID");
        assert!(failure.detail.contains("distinct build keys"));
    }

    #[test]
    fn builder_receipt_must_identify_the_selected_theme() {
        let huawei = Theme::Huawei.cache();
        let fixture = ThemeCache {
            name: "fixture",
            source_stamp: "fixture-stamp",
            profiles: &["default"],
            manifest_matches: |_, _| true,
        };
        let mut receipt = json!({
            "version": 1,
            "theme": fixture.name,
            "source_stamp": fixture.source_stamp,
            "selection": "themes/fixture.json",
            "toolchain_fingerprint": "fixture-toolchain",
            "profiles": {},
            "reused": false,
        });
        assert!(validate_build_report(&receipt, &fixture).is_ok());
        assert!(validate_build_report(&receipt, &huawei).is_err());
        receipt["selection"] = json!("themes/huawei.json");
        assert!(validate_build_report(&receipt, &fixture).is_err());
    }
}
