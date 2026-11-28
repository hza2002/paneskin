//! Explicit developer entry for a fresh, exclusively owned direct terminal.
//! Normal `run` keeps its existing transparent startup behavior.

use std::ffi::OsString;
use std::io;
use std::path::{Component, PathBuf};

use clap::{Args, ValueEnum};
use paneskin::adapters::{self, App};
use paneskin::themes::{
    huawei::{self, Locale, Palette},
    huawei_copy,
};
use paneskin_runtime::{
    CellRegion, OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan, OwnedMedia, OwnedOverlay,
    OwnedTheme, assets::worker::AssetSource, observation::PredictionView, playback::FrameRate,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Application {
    Claude,
    Codex,
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum Profile {
    #[default]
    DarkFull,
    DarkMark,
    LightFull,
    LightMark,
}

impl Profile {
    fn palette(self) -> Palette {
        match self {
            Self::DarkFull | Self::DarkMark => Palette::Dark,
            Self::LightFull | Self::LightMark => Palette::Light,
        }
    }

    fn full(self) -> bool {
        matches!(self, Self::DarkFull | Self::LightFull)
    }
}

fn locale(value: &str) -> Result<Locale, &'static str> {
    match value {
        "zh-Hant" => Ok(Locale::ZhHant),
        "zh-Hans" => Ok(Locale::ZhHans),
        _ => Err("expected zh-Hant or zh-Hans"),
    }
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
    /// Prebuilt Huawei palette and artwork layout
    #[arg(long, value_enum, default_value_t)]
    profile: Profile,
    /// Native copy language (defaults to the theme's authored locale)
    #[arg(long, value_parser = locale, value_name = "zh-Hant|zh-Hans")]
    locale: Option<Locale>,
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
        let palette = self.profile.palette();
        let full = self.profile.full();
        let profile = palette.profile(full);
        let content = self
            .animation_trial
            .then(|| huawei::content(program, self.locale, palette).ok())
            .flatten();
        let theme = OwnedTheme {
            cache: self.cache,
            badge: self.animation_trial.then(|| OwnedOverlay {
                title_columns: None,
                clip: huawei::BADGE_CLIP.into(),
                variant: match self.app {
                    Application::Claude => "large",
                    Application::Codex => "small",
                }
                .into(),
                locate: match self.app {
                    Application::Claude => claude_badge,
                    Application::Codex => codex_badge,
                },
            }),
            title: content.as_ref().map(|content| OwnedOverlay {
                clip: format!(
                    "title-{program}-{}",
                    match self.locale.unwrap_or(Locale::ZhHant) {
                        Locale::ZhHant => "hant",
                        Locale::ZhHans => "hans",
                    }
                ),
                variant: "native".into(),
                title_columns: Some(
                    content
                        .title
                        .chars()
                        .map(|ch| {
                            if matches!(ch, '\u{4e00}'..='\u{9fff}') {
                                2
                            } else {
                                1
                            }
                        })
                        .sum(),
                ),
                locate: match self.app {
                    Application::Claude => claude_title,
                    Application::Codex => codex_title,
                },
            }),
            copy: content
                .filter(|_| full)
                .and_then(|content| huawei_native_copy(content.copy)),
            source: AssetSource::Selection {
                name: "huawei".into(),
                source_stamp: env!("PANESKIN_HUAWEI_SOURCE_STAMP").into(),
                profiles: vec![profile.into()],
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
            variants: vec!["retina".into(), "large".into(), "small".into()],
            locate,
        };
        Ok((program.into(), self.args, theme))
    }
}

fn huawei_native_copy(spec: huawei::CopySpec) -> Option<OwnedCopy> {
    let layout = spec.layout;
    let rows = layout
        .line_gap
        .checked_add(1)?
        .checked_mul(2)?
        .checked_add(1)?;
    Some(OwnedCopy {
        padding_top: layout.padding_top,
        padding_bottom: layout.padding_bottom,
        gap: layout.gap,
        rows,
        sample: Box::new(move |elapsed, intro, area| {
            let frame =
                huawei_copy::sample(&spec, elapsed, intro, area.column, area.row, area.width)
                    .ok()?;
            Some(OwnedCopyFrame {
                next_change_us: frame.next_change_us,
                lines: frame
                    .lines
                    .into_iter()
                    .map(|line| OwnedCopyLine {
                        row: line.row,
                        column: line.column,
                        spans: line
                            .spans
                            .into_iter()
                            .map(|span| OwnedCopySpan {
                                text: span.text,
                                foreground: span.foreground,
                                bold: span.bold,
                            })
                            .collect(),
                    })
                    .collect(),
            })
        }),
    })
}

fn title_region(app: App, view: &PredictionView<'_>) -> Option<CellRegion> {
    let adapters::Recognition::Tentative(target) = adapters::recognize(app, Some(view)) else {
        return None;
    };
    Some(CellRegion {
        column: target.title.column,
        row: target.title.row,
        width: target.title.width,
        height: target.title.height,
    })
}

fn claude_title(view: &PredictionView<'_>) -> Option<CellRegion> {
    title_region(App::Claude, view)
}

fn codex_title(view: &PredictionView<'_>) -> Option<CellRegion> {
    title_region(App::Codex, view)
}

fn badge_region(app: App, view: &PredictionView<'_>) -> Option<CellRegion> {
    let adapters::Recognition::Tentative(target) = adapters::recognize(app, Some(view)) else {
        return None;
    };
    Some(CellRegion {
        column: target.logo.column,
        row: target.logo.row,
        width: target.logo.width,
        height: target.logo.height,
    })
}

fn claude_badge(view: &PredictionView<'_>) -> Option<CellRegion> {
    badge_region(App::Claude, view)
}

fn codex_badge(view: &PredictionView<'_>) -> Option<CellRegion> {
    badge_region(App::Codex, view)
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
    fn light_mark_trial_uses_only_the_matching_cache_profile() {
        let preview = TestCli::parse_from([
            "test",
            "--app",
            "claude",
            "--cache",
            "/tmp/cache",
            "--owned-terminal",
            "--animation-trial",
            "--profile",
            "light-mark",
            "--locale",
            "zh-Hans",
        ])
        .preview;
        assert_eq!(preview.locale, Some(Locale::ZhHans));
        let (_, _, theme) = preview.invocation().unwrap();
        assert!(theme.copy.is_none());
        assert!(
            matches!(theme.source, AssetSource::Selection {profiles, ..} if profiles == ["light_mark"])
        );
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
