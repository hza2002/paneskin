//! Explicit developer entry for a fresh, exclusively owned direct terminal.
//! Normal `run` keeps its existing transparent startup behavior.

use std::ffi::OsString;
use std::io;
use std::path::{Component, PathBuf};

use crate::builtin::Theme;
use clap::{Args, ValueEnum};
use paneskin::adapters::{self, App};
use paneskin::themes::{
    huawei::{self, Locale, Palette},
    huawei_copy,
};
use paneskin_runtime::{
    CellRegion, OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan, OwnedHeroSizing,
    OwnedMedia, OwnedOverlay, OwnedTargets, OwnedTheme, assets::worker::AssetSource,
    observation::PredictionView, playback::FrameRate,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Application {
    Claude,
    Codex,
}

impl Application {
    pub(crate) fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn tmux_theme(self, theme: Theme, cache: PathBuf) -> Option<OwnedTheme> {
        if !cache_path_valid(&cache) {
            return None;
        }
        Some(owned_theme(
            theme,
            self,
            cache,
            true,
            Profile::default(),
            None,
            Surface::Tmux,
        ))
    }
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
    /// Built-in theme to preview
    #[arg(long, value_enum, default_value_t)]
    theme: Theme,
    /// Existing asset cache
    #[arg(long, value_name = "ABS")]
    cache: PathBuf,
    /// Confirm this is a new, dedicated direct Ghostty window, not an existing shell
    #[arg(long, required = true)]
    owned_terminal: bool,
    /// Measure intro and idle playback with unverified terminal rates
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
    pub(crate) fn theme(&self) -> Theme {
        self.theme
    }

    pub(crate) fn invocation(self) -> io::Result<(OsString, Vec<OsString>, OwnedTheme)> {
        if !self.owned_terminal || !cache_path_valid(&self.cache) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "owned-preview needs a new owned terminal and an absolute cache path without '..'",
            ));
        }
        let theme = owned_theme(
            self.theme,
            self.app,
            self.cache,
            self.animation_trial,
            self.profile,
            self.locale,
            Surface::Direct,
        );
        Ok((self.app.program().into(), self.args, theme))
    }
}

fn cache_path_valid(cache: &std::path::Path) -> bool {
    cache.is_absolute() && !cache.components().any(|part| part == Component::ParentDir)
}

#[derive(Clone, Copy)]
enum Surface {
    Direct,
    #[cfg(target_os = "macos")]
    Tmux,
}

fn owned_theme(
    theme: Theme,
    app: Application,
    cache: PathBuf,
    animation_trial: bool,
    profile: Profile,
    locale: Option<Locale>,
    surface: Surface,
) -> OwnedTheme {
    match theme {
        Theme::Huawei => huawei_theme(app, cache, animation_trial, profile, locale, surface),
    }
}

fn huawei_theme(
    app: Application,
    cache: PathBuf,
    animation_trial: bool,
    profile: Profile,
    locale: Option<Locale>,
    surface: Surface,
) -> OwnedTheme {
    type Locator = fn(&PredictionView<'_>) -> Result<OwnedTargets, &'static str>;
    let program = app.program();
    let locate: Locator = match app {
        Application::Claude => claude_targets,
        Application::Codex => codex_targets,
    };
    let palette = profile.palette();
    let full = profile.full();
    let profile = palette.profile(full);
    let content = animation_trial
        .then(|| huawei::content(program, locale, palette).ok())
        .flatten();
    OwnedTheme {
        cache,
        badge: animation_trial.then(|| OwnedOverlay {
            title_columns: None,
            native_title: None,
            clip: match surface {
                Surface::Direct => huawei::BADGE_CLIP,
                #[cfg(target_os = "macos")]
                Surface::Tmux => huawei::TMUX_BADGE_CLIP,
            }
            .into(),
        }),
        title: content.as_ref().map(|content| OwnedOverlay {
            native_title: Some(content.title.clone()),
            clip: format!(
                "title-{program}-{}",
                match locale.unwrap_or(Locale::ZhHant) {
                    Locale::ZhHant => "hant",
                    Locale::ZhHans => "hans",
                }
            ),
            title_columns: Some(
                u16::try_from(unicode_width::UnicodeWidthStr::width(
                    content.title.as_str(),
                ))
                .unwrap_or(u16::MAX),
            ),
        }),
        copy: content
            .filter(|_| full)
            .and_then(|content| huawei_native_copy(content.copy)),
        source: AssetSource::Selection {
            name: Theme::Huawei.name().into(),
            source_stamp: Theme::Huawei.source_stamp().into(),
            profiles: vec![profile.into()],
        },
        media: if animation_trial {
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
        hero_sizing: OwnedHeroSizing::Contain {
            reference_variant: "small".into(),
        },
        variants: Vec::new(),
        locate,
    }
}

fn huawei_native_copy(spec: huawei::CopySpec) -> Option<OwnedCopy> {
    let layout = spec.layout;
    let gaps = u16::try_from(spec.lines.len().checked_sub(1)?).ok()?;
    let rows = layout
        .line_gap
        .checked_add(1)?
        .checked_mul(gaps)?
        .checked_add(1)?;
    let minimum_columns = huawei_copy::minimum_columns(&spec).ok()?;
    Some(OwnedCopy {
        minimum_columns,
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

fn targets(app: App, view: &PredictionView<'_>) -> Result<OwnedTargets, &'static str> {
    let (recognition, reason) = adapters::recognize_with_reason(app, Some(view));
    let adapters::Recognition::Tentative(targets) = recognition else {
        return Err(reason);
    };
    let to_region = |rect: adapters::Rect| CellRegion {
        row: rect.row,
        column: rect.column,
        width: rect.width,
        height: rect.height,
    };
    Ok(OwnedTargets {
        decoration: targets.decoration.map(to_region),
        badge: Some(to_region(targets.logo)),
        title: Some(to_region(targets.title)),
    })
}

fn claude_targets(view: &PredictionView<'_>) -> Result<OwnedTargets, &'static str> {
    targets(App::Claude, view)
}

fn codex_targets(view: &PredictionView<'_>) -> Result<OwnedTargets, &'static str> {
    targets(App::Codex, view)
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
