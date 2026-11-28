//! Explicit developer entry for a fresh, exclusively owned direct terminal.
//! Normal `run` keeps its existing transparent startup behavior.

use std::ffi::OsString;
use std::io;
use std::path::{Component, PathBuf};

use clap::{Args, ValueEnum};
use paneskin::adapters::{self, App};
use paneskin_runtime::{
    CellRegion, OwnedMedia, OwnedTheme, assets::worker::AssetSource, observation::PredictionView,
    playback::FrameRate,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Application {
    Claude,
    Codex,
}

#[derive(Debug, Args)]
pub(crate) struct OwnedPreview {
    /// Application whose version-specific adapter should identify the welcome area
    #[arg(long, value_enum)]
    app: Application,
    /// Existing Huawei asset cache; this command never builds it
    #[arg(long, value_name = "ABS")]
    cache: PathBuf,
    /// Confirm this is a new, dedicated direct Ghostty window, not an existing shell
    #[arg(long, required = true)]
    owned_terminal: bool,
    /// Measure Huawei intro and idle playback with unverified terminal rates
    #[arg(long)]
    animation_trial: bool,
    /// Arguments passed directly to the application without a shell
    #[arg(last = true, value_name = "APP_ARGS")]
    args: Vec<OsString>,
}

impl OwnedPreview {
    pub(crate) fn invocation(self) -> io::Result<(OsString, Vec<OsString>, OwnedTheme)> {
        if !self.owned_terminal
            || !self.cache.is_absolute()
            || self
                .cache
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "owned-preview needs a new owned terminal and an absolute cache path without '..'",
            ));
        }
        type Locator = fn(&PredictionView<'_>) -> Result<CellRegion, &'static str>;
        let (program, locate): (&str, Locator) = match self.app {
            Application::Claude => ("claude", claude_region),
            Application::Codex => ("codex", codex_region),
        };
        let theme = OwnedTheme {
            cache: self.cache,
            source: AssetSource::Selection {
                name: "huawei".into(),
                source_stamp: env!("PANESKIN_HUAWEI_SOURCE_STAMP").into(),
                profiles: vec!["dark_full".into()],
            },
            media: if self.animation_trial {
                OwnedMedia::AnimationTrial {
                    intro: "intro".into(),
                    idle: "idle".into(),
                    intro_rate: FrameRate::new(60, 1).expect("positive trial intro rate"),
                    idle_rate: FrameRate::new(30, 1).expect("positive trial idle rate"),
                }
            } else {
                OwnedMedia::Static {
                    clip: "static".into(),
                }
            },
            allow_integer_upscale: true,
            variant: "large".into(),
            locate,
        };
        Ok((program.into(), self.args, theme))
    }
}

fn region(app: App, view: &PredictionView<'_>) -> Result<CellRegion, &'static str> {
    let target = adapters::locate_decoration(app, view)?;
    Ok(CellRegion {
        column: target.column,
        row: target.row,
        width: target.width,
        height: target.height,
    })
}

fn claude_region(view: &PredictionView<'_>) -> Result<CellRegion, &'static str> {
    region(App::Claude, view)
}
fn codex_region(view: &PredictionView<'_>) -> Result<CellRegion, &'static str> {
    region(App::Codex, view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        preview: OwnedPreview,
    }

    #[test]
    fn owned_entry_requires_explicit_surface_and_preserves_arguments() {
        assert!(
            TestCli::try_parse_from(["test", "--app", "codex", "--cache", "/tmp/cache"]).is_err()
        );
        let preview = TestCli::try_parse_from([
            "test",
            "--app",
            "claude",
            "--cache",
            "/tmp/cache",
            "--owned-terminal",
            "--",
            "--safe-mode",
            "two words",
            "",
            "$(touch not-a-command)",
        ])
        .unwrap()
        .preview;
        let (program, args, theme) = preview.invocation().unwrap();
        assert_eq!(program, "claude");
        assert_eq!(
            args,
            ["--safe-mode", "two words", "", "$(touch not-a-command)"].map(OsString::from)
        );
        assert_eq!(theme.cache, PathBuf::from("/tmp/cache"));
        assert!(matches!(theme.media, OwnedMedia::Static { .. }));
    }

    #[test]
    fn animation_trial_uses_huawei_intro_and_idle() {
        let preview = TestCli::parse_from([
            "test",
            "--app",
            "codex",
            "--cache",
            "/tmp/cache",
            "--owned-terminal",
            "--animation-trial",
        ])
        .preview;
        let (_, _, theme) = preview.invocation().unwrap();
        let OwnedMedia::AnimationTrial {
            intro,
            idle,
            intro_rate,
            idle_rate,
        } = theme.media
        else {
            panic!("expected animation trial");
        };
        assert_eq!(intro, "intro");
        assert_eq!(idle, "idle");
        assert_eq!(intro_rate, FrameRate::new(60, 1).unwrap());
        assert_eq!(idle_rate, FrameRate::new(30, 1).unwrap());
    }

    #[test]
    fn invalid_cache_path_is_rejected_before_session_start() {
        for path in ["relative", "/tmp/../cache"] {
            let preview = TestCli::try_parse_from([
                "test",
                "--app",
                "codex",
                "--cache",
                path,
                "--owned-terminal",
            ])
            .unwrap()
            .preview;
            assert_eq!(
                preview.invocation().err().unwrap().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}
