//! Explicit developer entry for a fresh, exclusively owned direct terminal.
//! Normal `run` keeps its existing transparent startup behavior.

use std::ffi::OsString;
use std::io;
use std::path::{Component, PathBuf};

use clap::{Args, ValueEnum};
use paneskin::adapters::{self, App, Recognition};
use paneskin_runtime::{
    CellRegion, OwnedMedia, OwnedTheme, assets::worker::AssetSource, observation::PredictionView,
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
        let (program, locate): (&str, fn(&PredictionView<'_>) -> Option<CellRegion>) =
            match self.app {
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
            media: OwnedMedia::Static {
                clip: "static".into(),
            },
            allow_integer_upscale: true,
            variant: "large".into(),
            locate,
        };
        Ok((program.into(), self.args, theme))
    }
}

fn region(app: App, view: &PredictionView<'_>) -> Option<CellRegion> {
    let Recognition::Tentative(targets) = adapters::recognize(app, Some(view)) else {
        return None;
    };
    let target = targets.decoration?;
    // This is semantic geometry only. Session must independently establish the
    // owned surface's current state and blank-region provenance before display.
    Some(CellRegion {
        column: target.column,
        row: target.row,
        width: target.width,
        height: target.height,
    })
}

fn claude_region(view: &PredictionView<'_>) -> Option<CellRegion> {
    region(App::Claude, view)
}
fn codex_region(view: &PredictionView<'_>) -> Option<CellRegion> {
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
