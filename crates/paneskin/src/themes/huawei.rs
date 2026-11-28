//! Internal Huawei content sourced from the packaged presentation data.

use std::{fmt, sync::OnceLock};

use serde::Deserialize;

const SOURCE: &str = include_str!(
    "../../../../tools/prebuild/paneskin_prebuild_data/huawei/source/presentation.json"
);
pub const BADGE_CLIP: &str = "badge";
pub const TMUX_BADGE_CLIP: &str = "badge-tmux";

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub enum Locale {
    #[serde(rename = "zh-Hant")]
    ZhHant,
    #[serde(rename = "zh-Hans")]
    ZhHans,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Palette {
    Dark,
    Light,
}

impl Palette {
    pub fn profile(self, full: bool) -> &'static str {
        match (self, full) {
            (Self::Dark, true) => "dark_full",
            (Self::Dark, false) => "dark_mark",
            (Self::Light, true) => "light_full",
            (Self::Light, false) => "light_mark",
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct CopyLine {
    pub text: String,
    pub bold: bool,
    pub foreground: Rgb,
}

#[derive(Debug, Eq, PartialEq)]
pub struct CopySpec {
    pub lines: [CopyLine; 3],
    pub background: Rgb,
    pub ink: Rgb,
    pub accent: Rgb,
    pub timing: CopyTiming,
    pub layout: CopyLayout,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CopyTiming {
    pub intro_start_us: u64,
    pub intro_duration_us: u64,
    /// Artwork intro end, used as the origin for the idle cycle.
    pub intro_end_us: u64,
    pub period_us: u64,
    pub duration_us: u64,
    pub frame_us: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopyLayout {
    pub padding_top: u16,
    pub padding_bottom: u16,
    pub gap: u16,
    pub line_gap: u16,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Content {
    pub title: String,
    pub full_profile: &'static str,
    pub mark_profile: &'static str,
    pub copy: CopySpec,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    UnsupportedApplication,
    InvalidSource,
    InvalidText,
    InvalidTiming,
    InvalidTracking,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedApplication => "Huawei content does not support this application",
            Self::InvalidSource => "Huawei presentation source has an invalid structure",
            Self::InvalidText => "Huawei presentation contains unsupported native text",
            Self::InvalidTiming => "Huawei copy timing is invalid",
            Self::InvalidTracking => "Huawei tagline tracking is out of bounds",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Deserialize)]
struct Source {
    default_locale: Locale,
    locales: Locales,
    colours: Colours,
    copy_styles: CopyStyles,
    copy_layout: SourceLayout,
    copy_motion: CopyTiming,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Locales {
    #[serde(rename = "zh-Hant")]
    traditional: Applications,
    #[serde(rename = "zh-Hans")]
    simplified: Applications,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Applications {
    claude: Application,
    codex: Application,
}

#[derive(Deserialize)]
struct Application {
    // The source's separate window title is outside the PaneSkin target contract.
    header: String,
    slogan: String,
    tagline: String,
    platform: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Colours {
    dark: PaletteSource,
    light: PaletteSource,
}

#[derive(Deserialize)]
struct PaletteSource {
    ink: Rgb,
    muted: Rgb,
    accent: Rgb,
    bg: Rgb,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Colour {
    Ink,
    Muted,
    Accent,
}

impl PaletteSource {
    fn resolve(&self, colour: &Colour) -> Rgb {
        match colour {
            Colour::Ink => self.ink,
            Colour::Muted => self.muted,
            Colour::Accent => self.accent,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyStyles {
    slogan: SloganStyle,
    tagline: TaglineStyle,
    platform: PlatformStyle,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SloganStyle {
    bold: bool,
    colour: Colour,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaglineStyle {
    tracking: u8,
    colour: Colour,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlatformStyle {
    prefix: String,
    suffix: String,
    colour: Colour,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceLayout {
    padding_top: u16,
    padding_bottom: u16,
    gap: u16,
    line_gap: u16,
    // Only the authored position below the hero is supported.
    #[serde(rename = "anchor")]
    _anchor: CopyAnchor,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum CopyAnchor {
    AfterHero,
}

impl Source {
    fn parse(input: &str) -> Result<Self, Error> {
        let source: Self = serde_json::from_str(input).map_err(|_| Error::InvalidSource)?;
        for applications in [&source.locales.traditional, &source.locales.simplified] {
            for app in [&applications.claude, &applications.codex] {
                for text in [&app.header, &app.slogan, &app.tagline, &app.platform] {
                    if !plain_text(text) || text.trim().is_empty() {
                        return Err(Error::InvalidText);
                    }
                }
                if !app.tagline.is_ascii() {
                    return Err(Error::InvalidText);
                }
            }
        }
        for text in [
            &source.copy_styles.platform.prefix,
            &source.copy_styles.platform.suffix,
        ] {
            if !plain_text(text) {
                return Err(Error::InvalidText);
            }
        }
        if source.copy_styles.tagline.tracking > 8 {
            return Err(Error::InvalidTracking);
        }
        let timing = source.copy_motion;
        if timing.intro_duration_us == 0
            || timing.frame_us == 0
            || timing.duration_us == 0
            || timing.duration_us > timing.period_us
            || timing
                .intro_start_us
                .checked_add(timing.intro_duration_us)
                .is_none()
            || timing.intro_end_us.checked_add(timing.period_us).is_none()
        {
            return Err(Error::InvalidTiming);
        }
        Ok(source)
    }
}

fn plain_text(text: &str) -> bool {
    text.len() <= 256
        && !text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

pub fn content(
    adapter_id: &str,
    locale: Option<Locale>,
    palette: Palette,
) -> Result<Content, Error> {
    static PRESENTATION: OnceLock<Result<Source, Error>> = OnceLock::new();
    let source = PRESENTATION
        .get_or_init(|| Source::parse(SOURCE))
        .as_ref()
        .map_err(|error| *error)?;
    let apps = match locale.unwrap_or(source.default_locale) {
        Locale::ZhHant => &source.locales.traditional,
        Locale::ZhHans => &source.locales.simplified,
    };
    let app = match adapter_id {
        "claude" => &apps.claude,
        "codex" => &apps.codex,
        _ => return Err(Error::UnsupportedApplication),
    };
    let colours = match palette {
        Palette::Dark => &source.colours.dark,
        Palette::Light => &source.colours.light,
    };
    let style = &source.copy_styles;
    let spacing = " ".repeat(usize::from(style.tagline.tracking));
    let mut tagline = String::new();
    for (index, ch) in app.tagline.chars().enumerate() {
        if index != 0 {
            tagline.push_str(&spacing);
        }
        tagline.push(ch);
    }
    let platform = format!(
        "{}{}{}",
        style.platform.prefix, app.platform, style.platform.suffix
    );
    let layout = &source.copy_layout;
    Ok(Content {
        title: app.header.clone(),
        full_profile: palette.profile(true),
        mark_profile: palette.profile(false),
        copy: CopySpec {
            lines: [
                CopyLine {
                    text: app.slogan.clone(),
                    bold: style.slogan.bold,
                    foreground: colours.resolve(&style.slogan.colour),
                },
                CopyLine {
                    text: tagline,
                    bold: false,
                    foreground: colours.resolve(&style.tagline.colour),
                },
                CopyLine {
                    text: platform,
                    bold: false,
                    foreground: colours.resolve(&style.platform.colour),
                },
            ],
            background: colours.bg,
            ink: colours.ink,
            accent: colours.accent,
            timing: source.copy_motion,
            layout: CopyLayout {
                padding_top: layout.padding_top,
                padding_bottom: layout.padding_bottom,
                gap: layout.gap,
                line_gap: layout.line_gap,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_bindings_for_both_applications_locales_and_palettes() {
        for (app, locale, title, slogan, tagline, platform) in [
            (
                "claude",
                None,
                "盤古·Claude",
                "從一行代碼，打開新的可能",
                "M A K E   I T   P O S S I B L E",
                "──  盤古大模型 · 昇騰計算平台  ──",
            ),
            (
                "codex",
                None,
                "盤古 · Codex",
                "讓想法，碼上成真",
                "C O D E   I T   P O S S I B L E",
                "──  盤古大模型 · 昇騰計算平台  ──",
            ),
            (
                "claude",
                Some(Locale::ZhHans),
                "盘古·Claude",
                "从一行代码，打开新的可能",
                "M A K E   I T   P O S S I B L E",
                "──  盘古大模型 · 昇腾计算平台  ──",
            ),
            (
                "codex",
                Some(Locale::ZhHans),
                "盘古 · Codex",
                "让想法，码上成真",
                "C O D E   I T   P O S S I B L E",
                "──  盘古大模型 · 昇腾计算平台  ──",
            ),
        ] {
            for (palette, full, mark, colours, background) in [
                (
                    Palette::Dark,
                    "dark_full",
                    "dark_mark",
                    [[238, 233, 228], [128, 121, 119], [232, 52, 60]],
                    [14, 15, 18],
                ),
                (
                    Palette::Light,
                    "light_full",
                    "light_mark",
                    [[30, 26, 27], [122, 116, 114], [199, 0, 11]],
                    [250, 250, 250],
                ),
            ] {
                let value = content(app, locale, palette).unwrap();
                assert_eq!(value.title, title);
                assert_eq!((value.full_profile, value.mark_profile), (full, mark));
                assert_eq!(
                    value.copy.lines.each_ref().map(|line| line.text.as_str()),
                    [slogan, tagline, platform]
                );
                assert_eq!(
                    value.copy.lines.each_ref().map(|line| line.bold),
                    [true, false, false]
                );
                assert_eq!(
                    value.copy.lines.each_ref().map(|line| line.foreground),
                    colours
                );
                assert_eq!(value.copy.background, background);
            }
        }
        assert_eq!(
            content("other", None, Palette::Light),
            Err(Error::UnsupportedApplication)
        );
        assert_eq!(
            content("claude", Some(Locale::ZhHant), Palette::Dark),
            content("claude", None, Palette::Dark)
        );
    }

    #[test]
    fn validates_copy_source_and_preserves_authored_timing() {
        let copy = content("claude", None, Palette::Dark).unwrap().copy;
        assert_eq!(
            copy.timing,
            CopyTiming {
                intro_start_us: 2_950_000,
                intro_duration_us: 1_100_000,
                intro_end_us: 2_950_000,
                period_us: 8_000_000,
                duration_us: 2_000_000,
                frame_us: 33_334,
            }
        );
        assert_eq!(
            copy.layout,
            CopyLayout {
                padding_top: 1,
                padding_bottom: 2,
                gap: 1,
                line_gap: 0
            }
        );
        for (source, error) in [
            (
                SOURCE.replace("盤古·Claude", "bad\\u001b[1m"),
                Error::InvalidText,
            ),
            (
                SOURCE.replace("盤古·Claude", "bad\\u2028title"),
                Error::InvalidText,
            ),
            (
                SOURCE.replace("after_hero", "before_hero"),
                Error::InvalidSource,
            ),
            (SOURCE.replace("8000000", "0"), Error::InvalidTiming),
        ] {
            assert_eq!(Source::parse(&source).err(), Some(error));
        }
    }
}
