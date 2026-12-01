//! DeepSeek labels shared with the header asset builder.

use std::sync::OnceLock;

use serde::Deserialize;

use super::native_copy::{CopyLayout, CopyLine, CopySpec, CopyTiming};
use super::{Locale, Palette, Rgb};

const SOURCE: &str = include_str!(
    "../../../../tools/prebuild/paneskin_prebuild_data/deepseek/brand/presentation.json"
);
pub const BADGE_CLIP: &str = "badge";
pub const TMUX_BADGE_CLIP: &str = "badge-tmux";

#[derive(Deserialize)]
struct Presentation {
    titles: Titles,
    copy: Copy,
    colours: Colours,
    copy_motion: CopyTiming,
}

#[derive(Deserialize)]
struct Titles {
    claude: String,
    codex: String,
}

#[derive(Deserialize)]
struct Copy {
    #[serde(rename = "zh-Hans")]
    simplified: [String; 3],
    #[serde(rename = "zh-Hant")]
    traditional: [String; 3],
}

#[derive(Deserialize)]
struct Colours {
    dark: PaletteColours,
    light: PaletteColours,
}

#[derive(Deserialize)]
struct PaletteColours {
    ink: Rgb,
    muted: Rgb,
    accent: Rgb,
    background: Rgb,
}

fn presentation() -> &'static Presentation {
    static CONTENT: OnceLock<Presentation> = OnceLock::new();
    CONTENT.get_or_init(|| serde_json::from_str(SOURCE).expect("bundled DeepSeek presentation"))
}

pub fn title(program: &str) -> Option<&'static str> {
    let titles = &presentation().titles;
    match program {
        "claude" => Some(&titles.claude),
        "codex" => Some(&titles.codex),
        _ => None,
    }
}

pub fn copy_spec(locale: Option<Locale>, palette: Palette) -> CopySpec {
    let source = presentation();
    let [slogan, tagline, projects] = match locale.unwrap_or(Locale::ZhHant) {
        Locale::ZhHans => &source.copy.simplified,
        Locale::ZhHant => &source.copy.traditional,
    };
    let colours = match palette {
        Palette::Dark => &source.colours.dark,
        Palette::Light => &source.colours.light,
    };
    CopySpec {
        lines: [
            CopyLine {
                text: slogan.clone(),
                foreground: colours.ink,
                bold: true,
            },
            CopyLine {
                text: tagline.clone(),
                foreground: colours.muted,
                bold: false,
            },
            CopyLine {
                text: format!("──  {projects}  ──"),
                foreground: colours.accent,
                bold: false,
            },
        ],
        background: colours.background,
        ink: colours.ink,
        accent: colours.accent,
        timing: source.copy_motion,
        layout: CopyLayout {
            padding_top: 0,
            padding_bottom: 1,
            gap: 1,
            line_gap: 0,
        },
    }
}
