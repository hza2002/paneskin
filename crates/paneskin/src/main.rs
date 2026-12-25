mod builtin;
mod diagnostics;
#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
mod local_ghostty;
mod logs;
mod notice;
#[cfg(feature = "graphics-lab")]
mod owned_cli;
#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
mod tmux_cli;
mod wait;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use notice::{Notices, emit_stderr};

#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
    #[command(subcommand)]
    command: Option<Commands>,
    #[cfg(not(all(feature = "graphics-lab", target_os = "macos")))]
    #[command(subcommand)]
    command: Commands,
}

impl Cli {
    fn into_command(self) -> Commands {
        #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
        {
            self.command
                .unwrap_or_else(|| Commands::Codex(Launch::default()))
        }
        #[cfg(not(all(feature = "graphics-lab", target_os = "macos")))]
        {
            self.command
        }
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Default application. Launch Codex in the current tmux pane or in a themed Ghostty window
    #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
    Codex(Launch),
    /// Launch Claude Code in the current tmux pane or in a dedicated Ghostty window
    #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
    Claude(Launch),
    /// Preview themed art in a new, exclusively owned direct Ghostty window
    #[cfg(feature = "graphics-lab")]
    #[command(hide = true)]
    OwnedPreview(owned_cli::OwnedPreview),
    /// Run an application through a transparent terminal session
    #[command(override_usage = "paneskin run -- <PROGRAM> [ARGS]...")]
    Run {
        /// Application executable followed by its arguments, passed without a shell
        #[arg(last = true, required = true, num_args = 1.., value_name = "PROGRAM")]
        command: Vec<OsString>,
    },
    /// Prepare the built-in theme cache
    Build {
        /// Built-in theme to prepare
        theme: builtin::Theme,
        /// Absolute asset cache directory
        #[arg(long, value_name = "ABS")]
        cache: Option<PathBuf>,
        /// Output a JSON result
        #[arg(long)]
        json: bool,
    },
    /// Verify the built-in theme cache without writing to it
    Doctor {
        /// Built-in theme to check
        theme: builtin::Theme,
        /// Absolute asset cache directory
        #[arg(long, value_name = "ABS")]
        cache: Option<PathBuf>,
        /// Output a JSON result
        #[arg(long)]
        json: bool,
    },
    /// Inspect structured diagnostics from a session
    Logs {
        /// Select the latest session (the default)
        #[arg(long)]
        last: bool,
        /// Read both log segments for this exact session ID
        #[arg(long, conflicts_with = "last", value_name = "ID")]
        session: Option<String>,
        /// Output a JSON object instead of human-readable diagnostics
        #[arg(long)]
        json: bool,
    },
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
#[derive(Debug, Default, clap::Args)]
struct Launch {
    /// Open the themed preview in a separate Ghostty window even inside tmux
    #[arg(long)]
    new_window: bool,
    /// Built-in theme to use (random among available themes if omitted)
    #[arg(long, value_enum)]
    theme: Option<builtin::Theme>,
    /// Use an existing asset cache
    #[arg(long, value_name = "ABS")]
    cache: Option<PathBuf>,
    /// Application arguments (use -- to pass options)
    #[arg(last = true, value_name = "APP_ARGS")]
    args: Vec<OsString>,
}

#[cfg(feature = "graphics-lab")]
fn bypass_graphics(application: owned_cli::Application, args: &[OsString]) -> Option<ExitCode> {
    use std::os::unix::process::CommandExt;

    let remote = ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
        .into_iter()
        .any(|name| std::env::var_os(name).is_some());
    let noninteractive = application.noninteractive(args);
    if !noninteractive && !remote {
        return None;
    }
    let app = application.program();
    if remote && !noninteractive {
        // Warn before exec, while the application has not yet taken ownership of the tty.
        notice::before_exec(format_args!(
            "[PaneSkin 警告] PS_SSH_FALLBACK: graphics disabled over SSH. Running {app} in the current terminal"
        ));
    }
    let error = std::process::Command::new(app).args(args).exec();
    emit_stderr(format_args!("[PaneSkin 错误] cannot run {app}: {error}"));
    Some(ExitCode::FAILURE)
}

#[cfg(all(feature = "graphics-lab", target_os = "macos"))]
fn launch(application: owned_cli::Application, options: Launch) -> ExitCode {
    use std::os::unix::process::CommandExt;

    if let Some(status) = bypass_graphics(application, &options.args) {
        return status;
    }
    let app = application.program();
    let cache = options.cache.or_else(builtin::default_cache_path);
    if !options.new_window && std::env::var_os("TMUX").is_some_and(|value| !value.is_empty()) {
        if let Some(theme) = cache.and_then(|cache| application.tmux_theme(options.theme, cache))
            && let Some(mut observer) = tmux_cli::Observer::start()
        {
            let mut args = options.args;
            // Request the renderer before Claude reads settings. Keep the
            // environment local to the child and respect explicit overrides.
            let app = if args.is_empty()
                && matches!(application, owned_cli::Application::Claude)
                && std::env::var_os("CLAUDE_CODE_NO_FLICKER").is_none()
            {
                args.extend(["CLAUDE_CODE_NO_FLICKER=1".into(), app.into()]);
                "/usr/bin/env"
            } else {
                app
            };
            return run_session_with_report(
                || {
                    paneskin_runtime::run_tmux(
                        app.as_ref(),
                        &args,
                        theme,
                        observer.state(),
                        observer.take_probe(),
                    )
                },
                SessionSurface::Tmux(options.theme, application),
                None,
            );
        }

        return run_session_with_report(
            || paneskin_runtime::run(app.as_ref(), &options.args),
            SessionSurface::Tmux(options.theme, application),
            Some(
                "theme unavailable for this pane. Check the theme cache, tmux `allow-passthrough` and `codepoint-widths`, or use `--new-window` in Ghostty",
            ),
        );
    }

    let result = (|| -> std::io::Result<()> {
        let cache = cache
            .filter(|path| path.is_absolute())
            .ok_or_else(|| std::io::Error::other("expected an absolute asset cache directory"))?;
        let mut launcher = std::process::Command::new("/bin/sh");
        launcher.args(["-c", include_str!("ghostty.sh"), "paneskin"]);
        // Pass the physical path without forking a subshell for pwd -P.
        if let Ok(directory) = std::env::current_dir() {
            launcher.arg("--cwd").arg(directory);
        }
        Err(launcher
            .arg(std::env::current_exe()?)
            .arg(app)
            .arg(cache)
            .arg(options.theme.map_or("", builtin::Theme::name))
            .args(options.args)
            .exec())
    })();
    match result {
        Err(error) => {
            emit_stderr(format_args!("paneskin: {error}"));
            ExitCode::FAILURE
        }
        Ok(()) => ExitCode::SUCCESS,
    }
}

fn main() -> ExitCode {
    if let Some(result) = paneskin_runtime::monitor_entry() {
        return match result {
            Ok(status) => finish(status.code(), status.signal()),
            // The private monitor reports errors over its control socket, not
            // the application's terminal stream.
            Err(_) => ExitCode::FAILURE,
        };
    }
    let command = Cli::parse().into_command();
    match command {
        #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
        Commands::Codex(options) => launch(owned_cli::Application::Codex, options),
        #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
        Commands::Claude(options) => launch(owned_cli::Application::Claude, options),
        Commands::Run { command } => {
            run_session(|| paneskin_runtime::run(&command[0], &command[1..]))
        }
        #[cfg(feature = "graphics-lab")]
        Commands::OwnedPreview(preview) => {
            let (theme, application) = preview.selection();
            if let Some(status) = bypass_graphics(application, &preview.args) {
                return status;
            }
            run_session_with_report(
                || {
                    let (program, args, theme) = preview.invocation()?;
                    #[cfg(target_os = "macos")]
                    if local_ghostty::owned_terminal_is_local() {
                        return paneskin_runtime::run_local_owned(&program, &args, theme);
                    }
                    paneskin_runtime::run_owned(&program, &args, theme)
                },
                SessionSurface::DirectPreview(theme, application),
                None,
            )
        }
        Commands::Build { theme, cache, json } => {
            builtin::run(builtin::Action::Build, theme, cache, json)
        }
        Commands::Doctor { theme, cache, json } => {
            builtin::run(builtin::Action::Doctor, theme, cache, json)
        }
        Commands::Logs { session, json, .. } => {
            let result = diagnostics::default_log_dir()
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::NotFound, "no log directory available")
                })
                .and_then(|directory| {
                    logs::show(
                        &directory,
                        session.as_deref(),
                        json,
                        &mut std::io::stdout().lock(),
                    )
                });
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(error) => {
                    let action = if error.kind() == std::io::ErrorKind::NotFound {
                        "no matching log is available. Check the session ID or run a session first"
                    } else {
                        "check the log directory and its permissions"
                    };
                    emit_stderr(format_args!(
                        "[PaneSkin 错误] PS_LOG_READ_FAILED: {error}; {action}"
                    ));
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum SessionSurface {
    Plain,
    #[cfg(feature = "graphics-lab")]
    DirectPreview(Option<builtin::Theme>, owned_cli::Application),
    #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
    Tmux(Option<builtin::Theme>, owned_cli::Application),
}

impl SessionSurface {
    fn is_direct_preview(self) -> bool {
        match self {
            #[cfg(feature = "graphics-lab")]
            Self::DirectPreview(..) => true,
            _ => false,
        }
    }

    #[cfg(feature = "graphics-lab")]
    fn selection(self) -> Option<(Option<builtin::Theme>, owned_cli::Application)> {
        match self {
            Self::Plain => None,
            Self::DirectPreview(theme, app) => Some((theme, app)),
            #[cfg(target_os = "macos")]
            Self::Tmux(theme, app) => Some((theme, app)),
        }
    }

    #[cfg(feature = "graphics-lab")]
    fn theme_name(self, summary: Option<&paneskin_runtime::OwnedSummary>) -> Option<&'static str> {
        self.selection()
            .and_then(|(theme, _)| theme.map(builtin::Theme::name))
            .or_else(|| summary.and_then(|summary| summary.selected_theme))
    }

    #[cfg(feature = "graphics-lab")]
    fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::DirectPreview(..) => "direct",
            #[cfg(target_os = "macos")]
            Self::Tmux(..) => "tmux",
        }
    }
}

fn run_session(run: impl FnOnce() -> std::io::Result<paneskin_runtime::SessionExit>) -> ExitCode {
    run_session_with_report(run, SessionSurface::Plain, None)
}

fn run_session_with_report(
    run: impl FnOnce() -> std::io::Result<paneskin_runtime::SessionExit>,
    surface: SessionSurface,
    fallback: Option<&'static str>,
) -> ExitCode {
    let diagnostics = diagnostics::Diagnostics::start();
    #[cfg(feature = "graphics-lab")]
    if let Some((theme, app)) = surface.selection() {
        diagnostics.themed_session_started(
            app.program(),
            theme.map(builtin::Theme::name),
            surface.name(),
        );
    } else {
        diagnostics.session_started();
    }
    #[cfg(not(feature = "graphics-lab"))]
    diagnostics.session_started();
    if let Some(reason) = fallback {
        diagnostics.session_warning("PS_GRAPHICS_UNAVAILABLE", reason, None);
    }
    let result = run();
    // The session has restored its signal handlers. Losing the controlling
    // tty during log or notice delivery must not replace the child's status.
    // SAFETY: this one-shot CLI will only report and exit. No child inherits
    // the disposition. finish() reinstates the default for a real child HUP.
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
    let mut notices = Notices::default();
    match &result {
        Ok(status) => {
            #[cfg(feature = "graphics-lab")]
            if let Some(summary) = status.owned_summary() {
                diagnostics.theme_finished(
                    summary,
                    surface.theme_name(Some(summary)),
                    surface.name(),
                    surface.is_direct_preview(),
                );
                if surface.is_direct_preview() {
                    notices.line(format_args!(
                        "[PaneSkin 预览] placement_acknowledged={}, removal_barrier_observed={}; visual appearance requires owner review",
                        summary.placement_acknowledged, summary.removal_barrier_observed
                    ));
                }
            }
            for &warning in status.diagnostics() {
                let action = warning_action(warning, surface, status);
                diagnostics.session_warning(
                    warning.code(),
                    &action,
                    status.diagnostic_error(warning),
                );
                notices.line(format_args!("[PaneSkin 警告] {}: {action}", warning.code()));
            }
            if let Some(reason) = fallback {
                notices.line(format_args!(
                    "[PaneSkin 警告] PS_GRAPHICS_UNAVAILABLE: {reason}"
                ));
            }
            diagnostics.session_finished(status.code(), status.signal(), status.terminal_hangup());
        }
        Err(failure) => {
            #[cfg(feature = "graphics-lab")]
            let error = if let Some(detail) = failure
                .get_ref()
                .and_then(|e| e.downcast_ref::<paneskin_runtime::PresentationFailure>())
            {
                diagnostics.theme_finished(
                    &detail.summary,
                    surface.theme_name(Some(&detail.summary)),
                    surface.name(),
                    surface.is_direct_preview(),
                );
                &detail.source
            } else {
                failure
            };
            #[cfg(not(feature = "graphics-lab"))]
            let error = failure;
            if let Some(restore) = error
                .get_ref()
                .and_then(|source| source.downcast_ref::<paneskin_runtime::SessionIoError>())
                .and_then(|detail| detail.restore_error.as_ref())
            {
                diagnostics.session_warning(
                    "PS_TERMINAL_RESTORE_FAILED",
                    RESTORE_ACTION,
                    Some(restore),
                );
                notices.line(format_args!(
                    "[PaneSkin 警告] PS_TERMINAL_RESTORE_FAILED: {RESTORE_ACTION}"
                ));
            }
            diagnostics.session_failed(error);
            notices.line(format_args!("[PaneSkin 错误] PS_SESSION_FAILED: {failure}"));
        }
    }
    // Finish the log before attempting terminal I/O, including on restoration failure.
    notices.finish(&diagnostics.finish());
    match result {
        Ok(status) => finish(status.code(), status.signal()),
        Err(_) => ExitCode::FAILURE,
    }
}

const RESTORE_ACTION: &str =
    "terminal mode restoration failed. Reconnect or reset the terminal before continuing";

// These actions are persisted. Use only fixed text and built-in theme identifiers.
fn warning_action(
    warning: paneskin_runtime::SessionDiagnostic,
    surface: SessionSurface,
    _status: &paneskin_runtime::SessionExit,
) -> std::borrow::Cow<'static, str> {
    use paneskin_runtime::SessionDiagnostic;

    let check_cache = |reason: &str| {
        #[cfg(feature = "graphics-lab")]
        if let Some(theme) = surface.theme_name(_status.owned_summary()) {
            return format!("{reason}. Run `paneskin doctor {theme}` with the same cache path")
                .into();
        }
        format!("{reason}. Run `paneskin doctor --help` to check the selected theme cache").into()
    };
    let action = match warning {
        SessionDiagnostic::OutputDrainTimedOut => {
            "output drain timed out; some final output may be missing; check terminal responsiveness"
        }
        SessionDiagnostic::TerminalRestoreFailed => RESTORE_ACTION,
        SessionDiagnostic::TransportFailed => {
            "terminal transport failed. PaneSkin preserved the application exit status. Check the terminal connection before retrying"
        }
        #[cfg(feature = "graphics-lab")]
        SessionDiagnostic::GraphicsUnavailable
            if _status.owned_summary().is_some_and(|summary| {
                let mut reasons = summary
                    .transitions()
                    .filter(|(_, state, _)| *state == "candidate_absent");
                summary.primary_screen_observed
                    && summary.first_alternate_screen_ms.is_none()
                    && summary.metadata_loaded
                    && !summary.candidate_observed
                    && summary.transitions_dropped() == 0
                    && reasons
                        .next()
                        .is_some_and(|(_, _, why)| why == Some("primary_screen"))
                    && reasons.all(|(_, _, why)| why == Some("primary_screen"))
            }) =>
        {
            "no fullscreen welcome was recognized. The app was observed on its primary screen; check the app's fullscreen setting"
        }
        SessionDiagnostic::GraphicsUnavailable if surface.is_direct_preview() => {
            return check_cache("theme display was unavailable");
        }
        #[cfg(feature = "graphics-lab")]
        SessionDiagnostic::GraphicsUnavailable
            if _status
                .owned_summary()
                .is_some_and(|summary| summary.tmux_route_lost) =>
        {
            "the tmux display route could no longer be verified. Check tmux `allow-passthrough` and `codepoint-widths`, or run again with `--new-window` in Ghostty"
        }
        SessionDiagnostic::GraphicsUnavailable => {
            return check_cache(
                "theme display was unavailable. Check Ghostty and tmux `allow-passthrough` and `codepoint-widths`",
            );
        }
        SessionDiagnostic::CacheStale => {
            #[cfg(feature = "graphics-lab")]
            if let Some(theme) = surface.theme_name(_status.owned_summary()) {
                return format!("theme cache is out of date. Run `paneskin build {theme}` with the same cache path").into();
            }
            "theme cache is out of date. Rebuild the selected theme with the matching prebuild companion"
        }
        SessionDiagnostic::NoEligibleTheme => {
            "no available theme cache for this app. Run `paneskin build huawei` or `paneskin build deepseek` with the same cache path"
        }
        SessionDiagnostic::GraphicsRevoked if surface.is_direct_preview() => {
            "the preview stopped after input or a screen change. Start a fresh preview to inspect it again"
        }
        SessionDiagnostic::GraphicsRevoked => {
            "theme display stopped after the pane changed. For a dedicated Ghostty window, run again with `--new-window`"
        }
        SessionDiagnostic::IdleActionsUnavailable => {
            return check_cache("optional idle actions are unavailable");
        }
        SessionDiagnostic::HeroFrameUnavailable => {
            return check_cache(
                "the central artwork stopped because a cached frame could not be read",
            );
        }
        SessionDiagnostic::OverlayUnavailable => {
            #[cfg(feature = "graphics-lab")]
            if let Some(summary) = _status.owned_summary() {
                let actions = [
                    ("badge", summary.badge_failure),
                    ("title", summary.title_failure),
                ]
                .into_iter()
                .filter_map(|(layer, failure)| {
                    failure.map(|why| overlay_action(layer, why, check_cache))
                })
                .collect::<Vec<_>>();
                if !actions.is_empty() {
                    return actions.join(". ").into();
                }
            }
            return check_cache("a badge or title could not be loaded");
        }
        SessionDiagnostic::AnimationRateUnavailable => {
            "animation paused because the requested frame rate exceeds a known limit or could not be verified. Check display and transport settings"
        }
        SessionDiagnostic::HeroResolutionLimitedByTransport => {
            "the graphics transport could not carry the resolution needed for this pane. A smaller cached image was used"
        }
        SessionDiagnostic::TmuxWidthsChanged => {
            "tmux character widths changed during display. Check `codepoint-widths` or run again with `--new-window` in Ghostty"
        }
        SessionDiagnostic::TmuxSplitUnverified => {
            "graphics paused because tmux can drop images in a split window with allow-passthrough on. Run again with `--new-window` in Ghostty"
        }
        SessionDiagnostic::TmuxReentryUnverified => {
            "graphics paused after alternate-screen reentry because tmux may drop images during redraw. Run again with `--new-window` in Ghostty"
        }
        SessionDiagnostic::TitleDoesNotFit => {
            "the theme title did not fit. The original name was kept. Choose a theme with a shorter title"
        }
        SessionDiagnostic::GraphicsCleanupUncertain if surface.is_direct_preview() => {
            "theme cleanup could not be confirmed. Close this dedicated preview window"
        }
        SessionDiagnostic::GraphicsCleanupUncertain => {
            "theme cleanup could not be confirmed. If artifacts remain, open a new pane"
        }
    };
    action.into()
}

#[cfg(feature = "graphics-lab")]
fn overlay_action(
    layer: &str,
    failure: paneskin_runtime::OverlayFailure,
    check_cache: impl Fn(&str) -> std::borrow::Cow<'static, str>,
) -> String {
    use paneskin_runtime::{OverlayFailure, graphics::pending::Outcome};

    match failure {
        OverlayFailure::Cache => {
            check_cache(&format!("the {layer} could not be loaded")).into_owned()
        }
        OverlayFailure::ImageLease => format!(
            "could not reserve a local image ID for the {layer}. Check free space and permissions in the system temporary directory"
        ),
        OverlayFailure::Preparation => {
            format!("could not prepare the {layer} for display. Retry in a fresh Ghostty window")
        }
        OverlayFailure::Allocation(Outcome::Rejected)
        | OverlayFailure::Placement(Outcome::Rejected) => format!(
            "the terminal rejected a request during {layer} {}. Check terminal graphics support and available image memory",
            failure.stage()
        ),
        OverlayFailure::Allocation(_) | OverlayFailure::Placement(_) => format!(
            "could not confirm {layer} {}. Retry in a fresh Ghostty window",
            failure.stage()
        ),
    }
}

fn finish(code: Option<i32>, signal: Option<i32>) -> ExitCode {
    if let Some(code) = code {
        return ExitCode::from(code as u8);
    }
    if let Some(signal) = signal {
        // Session has already restored the terminal and released its resources.
        // Preserve signal termination for a supervising shell/process, not only
        // its conventional numeric exit-code approximation.
        if let Err(error) = signal_hook::low_level::emulate_default_handler(signal) {
            emit_stderr(format_args!(
                "[PaneSkin 错误] PS_SIGNAL_FORWARD_FAILED: could not preserve child termination signal: {error}"
            ));
        }
        return ExitCode::from((128 + signal) as u8);
    }
    emit_stderr(format_args!(
        "[PaneSkin 错误] PS_INVALID_EXIT_STATUS: application ended without an exit code or termination signal"
    ));
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn overlay_actions_distinguish_terminal_responses_from_local_failures() {
        use paneskin_runtime::{OverlayFailure::*, graphics::pending::Outcome};

        for layer in ["badge", "title"] {
            for (failure, action) in [
                (Allocation(Outcome::Rejected), "terminal rejected"),
                (Placement(Outcome::Rejected), "terminal rejected"),
                (Allocation(Outcome::TimedOut), "could not confirm"),
                (Placement(Outcome::MissingAck), "could not confirm"),
                (Preparation, "fresh Ghostty window"),
                (ImageLease, "temporary directory"),
                (Cache, "doctor"),
            ] {
                let text = overlay_action(layer, failure, |reason| {
                    format!("{reason}. Run doctor").into()
                });
                assert!(text.contains(action) && text.contains(layer), "{text}");
                assert_eq!(text.contains("doctor"), failure == Cache);
            }
        }
    }

    fn parse_command(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
        match Cli::try_parse_from(args)
            .expect("valid application invocation")
            .into_command()
        {
            Commands::Run { command } => command,
            _ => panic!("expected run command"),
        }
    }

    #[test]
    fn preserves_argument_boundaries_and_hyphens() {
        let args = [
            "paneskin",
            "run",
            "--",
            "codex",
            "--help",
            "two words",
            "",
            "--",
            "$HOME",
            "$(touch should-not-exist)",
        ];
        let command = parse_command(args.map(OsString::from));
        assert_eq!(
            command,
            args[3..].iter().map(OsString::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn requires_program_after_separator() {
        for args in [vec!["paneskin", "run"], vec!["paneskin", "run", "--"]] {
            assert_eq!(
                Cli::try_parse_from(args).unwrap_err().kind(),
                ErrorKind::MissingRequiredArgument
            );
        }
        assert!(Cli::try_parse_from(["paneskin", "run", "codex"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_program_and_arguments() {
        use std::os::unix::ffi::OsStringExt;

        let program = OsString::from_vec(b"tool-\xff".to_vec());
        let argument = OsString::from_vec(b"arg-\xfe".to_vec());
        let command = parse_command([
            "paneskin".into(),
            "run".into(),
            "--".into(),
            program.clone(),
            argument.clone(),
        ]);
        assert_eq!(command, vec![program, argument]);
    }

    #[cfg(all(feature = "graphics-lab", target_os = "macos"))]
    #[test]
    fn built_in_launch_defaults_to_random_and_accepts_explicit_theme() {
        let default = Cli::try_parse_from(["paneskin"]).unwrap().into_command();
        assert!(matches!(
            default,
            Commands::Codex(Launch { theme: None, .. })
        ));

        let explicit = Cli::try_parse_from([
            "paneskin",
            "claude",
            "--theme",
            "huawei",
            "--",
            "--theme",
            "application-option",
        ])
        .unwrap()
        .into_command();
        let Commands::Claude(Launch { theme, args, .. }) = explicit else {
            panic!("expected Claude launch");
        };
        assert!(matches!(theme, Some(builtin::Theme::Huawei)));
        assert_eq!(args, ["--theme", "application-option"]);
        assert!(Cli::try_parse_from(["paneskin", "codex", "--theme", "unknown"]).is_err());
    }

    #[cfg(feature = "graphics-lab")]
    #[test]
    fn ghostty_passes_the_theme_choice_separately_from_application_arguments() {
        // Record the launcher arguments without opening a window.
        let script = include_str!("ghostty.sh").replace("exec /usr/bin/open ", "printf '%s\\0' ");
        for (theme, suffix) in [
            ("", vec!["--", "--theme", "app value", ""]),
            (
                "deepseek",
                vec!["--theme", "deepseek", "--", "--theme", "app value", ""],
            ),
        ] {
            for directory in [Some("/tmp/a b/$HOME"), None] {
                let mut launcher = std::process::Command::new("/bin/sh");
                launcher.current_dir("/").args(["-c", &script, "paneskin"]);
                if let Some(path) = directory {
                    launcher.args(["--cwd", path]);
                }
                let result = launcher
                    .args(["/tmp/paneskin", "claude", "/tmp/cache", theme])
                    .args(["--theme", "app value", ""])
                    .output()
                    .unwrap();
                assert!(result.status.success());
                let stdout = String::from_utf8(result.stdout).unwrap();
                let argv = stdout.strip_suffix('\0').unwrap().split('\0');
                let expected = format!("--working-directory={}", directory.unwrap_or("/"));
                assert!(argv.clone().any(|arg| arg == expected));
                assert_eq!(
                    argv.skip_while(|arg| *arg != "--app").collect::<Vec<_>>(),
                    ["--app", "claude", "--cache", "/tmp/cache"]
                        .into_iter()
                        .chain(suffix.iter().copied())
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn command_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[cfg(unix)]
    #[test]
    fn preserves_signal_termination() {
        use std::os::unix::process::ExitStatusExt;

        if std::env::var_os("PANESKIN_TEST_TERMINATE").is_some() {
            let _ = finish(None, Some(signal_hook::consts::SIGTERM));
            panic!("SIGTERM unexpectedly returned");
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::preserves_signal_termination",
                "--nocapture",
            ])
            .env("PANESKIN_TEST_TERMINATE", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.signal(), Some(signal_hook::consts::SIGTERM));
    }
}
