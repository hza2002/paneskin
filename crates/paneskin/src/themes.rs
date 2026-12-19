use serde::Deserialize;

pub mod deepseek;
pub mod huawei;
pub mod native_copy;
pub use native_copy as huawei_copy;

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
