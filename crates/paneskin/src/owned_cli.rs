//! Explicit developer entry for a fresh, exclusively owned direct terminal.
//! Normal `run` keeps its existing transparent startup behavior.

use std::ffi::OsString;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Component, PathBuf};

use crate::builtin::{DEEPSEEK_ACTIONS, DEEPSEEK_BASE, Theme};
use clap::{Args, ValueEnum};
use paneskin::adapters::{self, App, WelcomeDirectory};
use paneskin::themes::{Locale, Palette, deepseek, huawei, native_copy};
use paneskin_runtime::{
    CellRegion, OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan, OwnedHeroSizing,
    OwnedMedia, OwnedOverlay, OwnedTargetLocator, OwnedTargets, OwnedTheme, OwnedThemeCandidate,
    OwnedThemeChoice, assets::worker::AssetSource, observation::PredictionView,
    playback::FrameRate,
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
    pub(crate) fn noninteractive(self, args: &[OsString]) -> bool {
        // Never try to parse a user's prompt or application options after its
        // own separator. Output modes must retain the caller's pipes and tty.
        let mut args = args.iter().take_while(|arg| *arg != "--");
        let mut command_pending = true;
        while let Some(arg) = args.next() {
            let Some(arg) = arg.to_str() else {
                command_pending = false;
                continue;
            };
            match (self, arg) {
                (_, "-h" | "--help" | "--version" | "-V" | "--json" | "--jsonl") => return true,
                (Self::Claude, "-v" | "-p" | "--print" | "--output-format" | "--input-format") => {
                    return true;
                }
                (Self::Claude, flag)
                    if flag.starts_with("--output-format=")
                        || flag.starts_with("--input-format=") =>
                {
                    return true;
                }
                // Skip separate option values before looking for a subcommand.
                // A profile or model can itself be named "exec".
                (
                    Self::Codex,
                    "-c"
                    | "--config"
                    | "--enable"
                    | "--disable"
                    | "--remote"
                    | "--remote-auth-token-env"
                    | "--env"
                    | "-i"
                    | "--image"
                    | "-m"
                    | "--model"
                    | "--local-provider"
                    | "-p"
                    | "--profile"
                    | "-s"
                    | "--sandbox"
                    | "-C"
                    | "--cd"
                    | "--add-dir"
                    | "-a"
                    | "--ask-for-approval",
                ) => {
                    args.next();
                }
                (_, "help")
                | (
                    Self::Codex,
                    "exec" | "e" | "review" | "execpolicy" | "completion" | "mcp-server"
                    | "exec-server" | "app-server" | "doctor",
                ) if command_pending => return true,
                _ if !arg.starts_with('-') => command_pending = false,
                _ => {}
            }
        }
        false
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn tmux_theme(
        self,
        theme: Option<Theme>,
        cache: PathBuf,
    ) -> Option<OwnedThemeChoice> {
        if !cache_path_valid(&cache) {
            return None;
        }
        Some(theme_choice(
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
    /// Built-in theme to preview (random among available themes if omitted)
    #[arg(long, value_enum)]
    theme: Option<Theme>,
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
    pub(crate) fn selection(&self) -> (Option<Theme>, Application) {
        (self.theme, self.app)
    }

    pub(crate) fn invocation(self) -> io::Result<(OsString, Vec<OsString>, OwnedThemeChoice)> {
        if !self.owned_terminal || !cache_path_valid(&self.cache) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "owned-preview needs a new owned terminal and an absolute cache path without '..'",
            ));
        }
        let theme = theme_choice(
            self.selection().0,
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

struct WelcomeTargets {
    application: Application,
    directory: Option<WelcomeDirectory>,
}

impl WelcomeTargets {
    fn capture(application: Application) -> Self {
        let directory = std::env::current_dir().ok().map(|directory| {
            let user_dirs = directories::BaseDirs::new();
            WelcomeDirectory::new(&directory, user_dirs.as_ref().map(|dirs| dirs.home_dir()))
        });
        Self {
            application,
            directory,
        }
    }

    fn locator(&self) -> OwnedTargetLocator {
        let app = match self.application {
            Application::Claude => App::Claude,
            Application::Codex => App::Codex,
        };
        let directory = self.directory.clone();
        Box::new(move |view| targets(app, view, directory.as_ref()))
    }
}

fn theme_choice(
    theme: Option<Theme>,
    app: Application,
    cache: PathBuf,
    animation_trial: bool,
    profile: Profile,
    locale: Option<Locale>,
    surface: Surface,
) -> OwnedThemeChoice {
    let welcome = WelcomeTargets::capture(app);
    let configure = |theme| {
        owned_theme(
            theme,
            &welcome,
            cache.clone(),
            animation_trial,
            profile,
            locale,
            surface,
        )
    };
    if let Some(theme) = theme {
        return configure(theme).into();
    }
    // Each theme has equal probability of being checked first. The worker
    // keeps the first available cache, so one eligible theme always wins.
    let mut themes = Theme::value_variants().to_vec();
    fastrand::shuffle(&mut themes);
    OwnedThemeChoice::Random(
        themes
            .into_iter()
            .map(|theme| OwnedThemeCandidate {
                name: theme.name(),
                theme: configure(theme),
                validate: theme.mandatory_manifest_check(),
            })
            .collect(),
    )
}

fn owned_theme(
    theme: Theme,
    welcome: &WelcomeTargets,
    cache: PathBuf,
    animation_trial: bool,
    profile: Profile,
    locale: Option<Locale>,
    surface: Surface,
) -> OwnedTheme {
    match theme {
        Theme::Deepseek => {
            let rate = FrameRate::new(24, 1).expect("positive source rate");
            let wave = animation_trial && RandomState::new().hash_one("intro") & 1 == 1;
            let program = welcome.application.program();
            OwnedTheme {
                cache,
                badge: Some(OwnedOverlay {
                    clip: match surface {
                        Surface::Direct => deepseek::BADGE_CLIP,
                        #[cfg(target_os = "macos")]
                        Surface::Tmux => deepseek::TMUX_BADGE_CLIP,
                    }
                    .into(),
                    title_columns: None,
                    native_title: None,
                }),
                title: deepseek::title(program).and_then(|title| {
                    let width = u16::try_from(unicode_width::UnicodeWidthStr::width(title)).ok()?;
                    Some(OwnedOverlay {
                        clip: format!("title-{program}"),
                        title_columns: Some(width),
                        native_title: Some(title.into()),
                    })
                }),
                copy: profile
                    .full()
                    .then(|| {
                        let mut spec = deepseek::copy_spec(locale, profile.palette());
                        if wave {
                            spec.timing.intro_end_us = 6_333_333;
                            spec.timing.intro_start_us = 5_200_000;
                        }
                        spec
                    })
                    .and_then(animated_native_copy),
                source: AssetSource::BoundSelection {
                    name: theme.name().into(),
                    source_stamp: theme.source_stamp().into(),
                    profiles: if animation_trial {
                        vec![DEEPSEEK_BASE.into(), DEEPSEEK_ACTIONS.into()]
                    } else {
                        vec![DEEPSEEK_BASE.into()]
                    },
                },
                media: if animation_trial {
                    OwnedMedia::AnimationTrial {
                        intro: if wave { "intro-wave" } else { "intro" }.into(),
                        idle: "idle".into(),
                        intro_rate: rate,
                        idle_rate: rate,
                    }
                } else {
                    OwnedMedia::Static {
                        clip: "static".into(),
                    }
                },
                variants: Vec::new(),
                hero_sizing: OwnedHeroSizing::Contain {
                    reference_variant: "small".into(),
                },
                locate: welcome.locator(),
            }
        }
        Theme::Huawei => huawei_theme(welcome, cache, animation_trial, profile, locale, surface),
    }
}

fn huawei_theme(
    welcome: &WelcomeTargets,
    cache: PathBuf,
    animation_trial: bool,
    profile: Profile,
    locale: Option<Locale>,
    surface: Surface,
) -> OwnedTheme {
    let program = welcome.application.program();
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
            .and_then(|content| animated_native_copy(content.copy)),
        source: AssetSource::BoundSelection {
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
        locate: welcome.locator(),
    }
}

fn animated_native_copy(spec: native_copy::CopySpec) -> Option<OwnedCopy> {
    let layout = spec.layout;
    let gaps = u16::try_from(spec.lines.len().checked_sub(1)?).ok()?;
    let rows = layout
        .line_gap
        .checked_add(1)?
        .checked_mul(gaps)?
        .checked_add(1)?;
    let minimum_columns = native_copy::minimum_columns(&spec).ok()?;
    Some(OwnedCopy {
        minimum_columns,
        padding_top: layout.padding_top,
        padding_bottom: layout.padding_bottom,
        gap: layout.gap,
        rows,
        sample: Box::new(move |elapsed, intro, area| {
            if area.height < rows {
                return None;
            }
            let frame =
                native_copy::sample(&spec, elapsed, intro, area.column, area.row, area.width)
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

fn targets(
    app: App,
    view: &PredictionView<'_>,
    directory: Option<&WelcomeDirectory>,
) -> Result<OwnedTargets, &'static str> {
    let (recognition, reason) = adapters::recognize_in_directory(app, Some(view), directory);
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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        preview: OwnedPreview,
    }

    fn fixed(choice: OwnedThemeChoice) -> OwnedTheme {
        let OwnedThemeChoice::Fixed(theme) = choice else {
            panic!("expected a fixed theme");
        };
        *theme
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adapter_modes_respect_application_specific_options_and_prompt_boundaries() {
        let codex = Application::Codex;
        let claude = Application::Claude;
        assert!(!codex.noninteractive(&["-p".into(), "work".into()]));
        assert!(claude.noninteractive(&["-p".into(), "work".into()]));
        assert!(claude.noninteractive(&["--output-format=stream-json".into()]));
        assert!(codex.noninteractive(&["e".into(), "run this".into()]));
        assert!(codex.noninteractive(&["--model".into(), "test".into(), "exec".into()]));
        assert!(codex.noninteractive(&["-C".into(), "/tmp".into(), "review".into()]));
        assert!(codex.noninteractive(&["--config=a=1".into(), "e".into()]));
        assert!(!codex.noninteractive(&["-p".into(), "exec".into()]));
        assert!(!codex.noninteractive(&["resume".into(), "review".into()]));
        assert!(!codex.noninteractive(&["-m".into(), "test".into(), "--".into(), "exec".into()]));
        assert!(!codex.noninteractive(&["--".into(), "--help".into()]));
        assert!(!codex.noninteractive(&["resume".into(), "--last".into()]));
        assert!(!claude.noninteractive(&["--settings".into(), "{}".into()]));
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
        let OwnedThemeChoice::Random(candidates) = theme else {
            panic!("expected random selection");
        };
        let mut names = candidates
            .iter()
            .map(|candidate| candidate.name)
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(names, ["deepseek", "huawei"]);
        for candidate in candidates {
            assert_eq!(candidate.theme.cache, PathBuf::from("/tmp/cache"));
            assert!(matches!(candidate.theme.media, OwnedMedia::Static { .. }));
        }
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
            "--theme",
            "huawei",
        ])
        .preview;
        let (_, _, theme) = preview.invocation().unwrap();
        let OwnedMedia::AnimationTrial {
            intro,
            idle,
            intro_rate,
            idle_rate,
        } = fixed(theme).media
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
            "--theme",
            "huawei",
            "--profile",
            "light-mark",
            "--locale",
            "zh-Hans",
        ])
        .preview;
        assert_eq!(preview.locale, Some(Locale::ZhHans));
        let (_, _, theme) = preview.invocation().unwrap();
        let theme = fixed(theme);
        assert!(theme.copy.is_none());
        assert!(
            matches!(theme.source, AssetSource::BoundSelection {profiles, ..} if profiles == ["light_mark"])
        );
    }

    #[test]
    fn deepseek_binds_header_and_native_copy_for_each_application() {
        for (app, label, columns) in [
            (Application::Claude, "DSH·Claude", 11),
            (Application::Codex, "DSH · Codex", 12),
        ] {
            let verify = |theme: OwnedTheme, badge_clip| {
                assert!(
                    matches!(&theme.source, AssetSource::BoundSelection { profiles, .. }
                    if profiles == &[DEEPSEEK_BASE, DEEPSEEK_ACTIONS])
                );
                assert_eq!(theme.badge.unwrap().clip, badge_clip);
                let title = theme.title.unwrap();
                assert_eq!(title.clip, format!("title-{}", app.program()));
                assert_eq!(title.native_title.as_deref(), Some(label));
                assert!(title.title_columns.is_some_and(|width| width <= columns));
                let copy = theme.copy.unwrap();
                let area = CellRegion {
                    row: 5,
                    column: 3,
                    width: 60,
                    height: 6,
                };
                let hidden = (copy.sample)(0, true, area).unwrap();
                let (start, end) = match &theme.media {
                    OwnedMedia::AnimationTrial { intro, .. } if intro == "intro-wave" => {
                        (5_200_000, 6_333_333)
                    }
                    _ => (4_116_667, 5_666_667),
                };
                assert_eq!(hidden.next_change_us, Some(start));
                let has_text = |line: &OwnedCopyLine| {
                    line.spans.iter().any(|span| !span.text.trim().is_empty())
                };
                assert!(!hidden.lines.iter().any(has_text));
                let reveal = (copy.sample)(start + 50_000, true, area).unwrap();
                assert!(has_text(&reveal.lines[0]));
                assert!(!reveal.lines[1..].iter().any(has_text));
                let frame = (copy.sample)(start + 1_100_000, true, area).unwrap();
                let without_intro = (copy.sample)(0, false, area).unwrap();
                assert_eq!(without_intro.lines, frame.lines);
                assert_eq!(frame.next_change_us, Some(end + 8_000_000));
                assert_eq!(frame.lines.len(), usize::from(copy.rows));
                for (line, expected) in frame.lines.iter().zip([
                    "探索未至之境",
                    "能力不斷拓展，工作由你掌握",
                    "──  DSH · DeepEP · DeepGEMM · EPLB  ──",
                ]) {
                    assert_eq!(line.spans[0].text, expected);
                    let width = unicode_width::UnicodeWidthStr::width(expected);
                    assert_eq!(
                        usize::from(line.column),
                        usize::from(area.column) + (usize::from(area.width) - width) / 2
                    );
                }
                assert_eq!(
                    frame
                        .lines
                        .iter()
                        .map(|line| (line.spans[0].bold, line.spans[0].foreground))
                        .collect::<Vec<_>>(),
                    [
                        (true, [231, 238, 255]),
                        (false, [146, 158, 183]),
                        (false, [133, 156, 255]),
                    ]
                );
                let sheen = (copy.sample)(end + 9_000_000, true, area).unwrap();
                assert_ne!(sheen.lines, frame.lines);
                assert!(
                    (copy.sample)(
                        0,
                        true,
                        CellRegion {
                            width: copy.minimum_columns - 1,
                            ..area
                        }
                    )
                    .is_none()
                );
            };
            verify(
                owned_theme(
                    Theme::Deepseek,
                    &WelcomeTargets {
                        application: app,
                        directory: None,
                    },
                    PathBuf::from("/tmp/cache"),
                    true,
                    Profile::default(),
                    None,
                    Surface::Direct,
                ),
                deepseek::BADGE_CLIP,
            );
            #[cfg(target_os = "macos")]
            verify(
                fixed(
                    app.tmux_theme(Some(Theme::Deepseek), PathBuf::from("/tmp/cache"))
                        .unwrap(),
                ),
                deepseek::TMUX_BADGE_CLIP,
            );
        }
    }

    #[test]
    fn deepseek_keeps_explicit_simplified_copy_in_light_palettes() {
        let spec = deepseek::copy_spec(Some(Locale::ZhHans), Palette::Light);
        assert_eq!(spec.lines[1].text, "能力不断拓展，工作由你掌握");
        assert_eq!(spec.background, [250, 250, 250]);
        assert_eq!(spec.lines[2].foreground, spec.accent);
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
