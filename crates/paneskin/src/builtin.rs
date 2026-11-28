use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;

use clap::ValueEnum;
use paneskin_runtime::assets::{
    manifest::Manifest,
    store::{BuildKey, CacheStore, StoreError},
};
use serde_json::{Value, json};

const TOOL: &str = "paneskin-prebuild";
const SOURCE_STAMP: &str = env!("PANESKIN_HUAWEI_SOURCE_STAMP");
const PROFILES: [&str; 4] = ["dark_full", "dark_mark", "light_full", "light_mark"];
const MAX_PIPE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Theme {
    Huawei,
}

impl Theme {
    fn name(self) -> &'static str {
        match self {
            Self::Huawei => "huawei",
        }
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

    fn action(&self) -> &'static str {
        if self.code == "PS_BUILD_FAILED" && self.detail.contains("THEME_SOURCE_MISMATCH") {
            return "rebuild PaneSkin and reinstall the prebuild companion from the same checkout";
        }
        match self.code {
            "PS_CACHE_PATH" => "specify an absolute physical path with --cache",
            "PS_CACHE_BUSY" => "wait for the active cache operation and retry",
            "PS_BUILD_TOOL_MISSING" => {
                "install the matching PaneSkin prebuild companion and put paneskin-prebuild on PATH"
            }
            _ => {
                "inspect `paneskin logs --last`, then run `paneskin build huawei` with the same cache path"
            }
        }
    }
}

pub(crate) fn run(action: Action, theme: Theme, cache: Option<PathBuf>, machine: bool) -> ExitCode {
    let theme = theme.name();
    let logs = crate::diagnostics::Diagnostics::start();
    let build_tool = if build_tool_available() {
        "found"
    } else {
        "not_found"
    };
    let result = cache_path(cache).and_then(|cache| examine(action, theme, &cache, build_tool));
    let code = match &result {
        Ok(_) => action.success_code(),
        Err(error) => error.code,
    };
    logs.command_result(
        action.name(),
        theme,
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
                    "{}. Terminal capabilities and pixel decoding were not checked.",
                    match action {
                        Action::Build => "Huawei cache prepared and verified (4 profiles)",
                        Action::Doctor => "Huawei cache is healthy (4 profiles verified)",
                    }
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
            if machine {
                let _ = print_json(
                    &mut io::stdout().lock(),
                    &json!({
                        "ok": false, "scope": "cache", "command": action.name(), "theme": theme,
                        "code": error.code, "detail": error.detail, "next": error.action(),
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
                error.action()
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

fn examine(action: Action, theme: &str, cache: &Path, build_tool: &str) -> Result<Value, Failure> {
    let builder_report = match action {
        Action::Build => Some(build(theme, cache)?),
        Action::Doctor => None,
    };

    let selected = CacheStore::open(cache)
        .and_then(|store| store.open_selection(theme, SOURCE_STAMP))
        .map_err(Failure::cache)?;
    let selection = selected.selection();
    let keys = selection.profiles();
    check_profile_keys(keys)?;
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
        if !huawei_manifest(pack.manifest().raw()) {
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
        "ok": true, "command": action.name(), "theme": theme, "scope": "cache",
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

fn check_profile_keys(keys: &BTreeMap<String, BuildKey>) -> Result<(), Failure> {
    if keys.len() != PROFILES.len() || PROFILES.iter().any(|name| !keys.contains_key(*name)) {
        return Err(Failure::new(
            "PS_CACHE_INVALID",
            "expected exactly four Huawei profiles",
        ));
    }
    if keys
        .values()
        .map(BuildKey::as_str)
        .collect::<BTreeSet<_>>()
        .len()
        != PROFILES.len()
    {
        return Err(Failure::new(
            "PS_CACHE_INVALID",
            "Huawei profiles must select distinct build keys",
        ));
    }
    Ok(())
}

fn huawei_manifest(manifest: &Manifest) -> bool {
    let hero = [
        ("small", 320, 288),
        ("large", 640, 576),
        ("retina", 1218, 1120),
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
                            && clip.variants.len() == sizes.len()
                            && sizes.iter().all(|&(name, width, height)| {
                                clip.variants.iter().any(|variant| {
                                    variant.id == name
                                        && variant.width == width
                                        && variant.height == height
                                })
                            })
                    })
            })
}

fn build(theme: &str, cache: &Path) -> Result<Value, Failure> {
    let mut child = Command::new(TOOL)
        .args(["build", "--theme", theme, "--cache"])
        .arg(cache)
        .args(["--expected-source-stamp", SOURCE_STAMP])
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
    if report["version"].as_u64() != Some(1)
        || report["theme"].as_str() != Some(theme)
        || report["source_stamp"].as_str() != Some(SOURCE_STAMP)
        || report["toolchain_fingerprint"].as_str().is_none()
        || report["selection"].as_str() != Some("themes/huawei.json")
        || report["reused"].as_bool().is_none()
        || report["profiles"].as_object().is_none()
    {
        return Err(Failure::new(
            "PS_BUILD_REPORT_INVALID",
            "builder report has missing or incompatible fields",
        ));
    }
    Ok(report)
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
        let mut keys: BTreeMap<_, _> = PROFILES
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    name.to_owned(),
                    BuildKey::parse(&format!("{index:064x}")).unwrap(),
                )
            })
            .collect();
        assert!(check_profile_keys(&keys).is_ok());
        keys.insert("light_mark".to_owned(), keys["dark_mark"].clone());
        let failure = check_profile_keys(&keys).expect_err("aliased profile");
        assert_eq!(failure.code, "PS_CACHE_INVALID");
        assert!(failure.detail.contains("distinct build keys"));
    }
}
