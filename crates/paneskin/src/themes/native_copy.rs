//! Native text reveal and sheen sampled on the shared artwork clock.
//!
//! Timing and colour formulas follow Agent Bloom's runtime/slots.py copy_timing
//! and draw_copy (SHA-256 d478383b3b86280e28746565b53a0db9c1fd63befd6b4f8763bb6a102579ce18).

use std::fmt;

use serde::Deserialize;
use unicode_width::UnicodeWidthChar;

use super::Rgb;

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

const MAX_LINE_BYTES: usize = 256;

#[derive(Debug, Eq, PartialEq)]
pub struct Span {
    pub text: String,
    pub foreground: Rgb,
    pub bold: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Line {
    pub row: u16,
    pub column: u16,
    pub spans: Vec<Span>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Frame {
    pub lines: [Line; 3],
    /// Absolute microseconds on the same paused logical clock as `elapsed_us`.
    pub next_change_us: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidText,
    TooWide,
    Geometry,
    Timing,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidText => "native copy contains unsupported native text",
            Self::TooWide => "native copy group exceeds its available width",
            Self::Geometry => "native copy group coordinates exceed the geometry limit",
            Self::Timing => "native copy timing or deadline is invalid",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy)]
struct Motion {
    reveal: f64,
    sheen: Option<f64>,
    next: u64,
}

fn add(a: u64, b: u64) -> Result<u64, Error> {
    a.checked_add(b).ok_or(Error::Timing)
}

fn motion(timing: CopyTiming, now: u64, intro: bool) -> Result<Motion, Error> {
    let CopyTiming {
        intro_start_us: start,
        intro_duration_us: reveal_for,
        intro_end_us: artwork_end,
        period_us: period,
        duration_us: sweep_for,
        frame_us: step,
    } = timing;
    if step == 0 || reveal_for == 0 || sweep_for == 0 || sweep_for > period {
        return Err(Error::Timing);
    }
    let reveal_end = add(start, reveal_for)?;
    let first_sweep_with_intro = add(artwork_end, period)?;
    if first_sweep_with_intro < reveal_end {
        return Err(Error::Timing);
    }
    if intro && now < start {
        return Ok(Motion {
            reveal: 0.0,
            sheen: None,
            next: start,
        });
    }
    if intro && now < reveal_end {
        let tick = now / step * step;
        return Ok(Motion {
            reveal: tick.saturating_sub(start) as f64 / reveal_for as f64,
            sheen: None,
            next: add(now, (reveal_end - now).min(step - now % step))?,
        });
    }
    let first_sweep = if intro {
        first_sweep_with_intro
    } else {
        period
    };
    if now < first_sweep {
        return Ok(Motion {
            reveal: 1.0,
            sheen: None,
            next: first_sweep,
        });
    }
    let position = (now - first_sweep) % period;
    if position >= sweep_for {
        return Ok(Motion {
            reveal: 1.0,
            sheen: None,
            next: add(now, period - position)?,
        });
    }
    Ok(Motion {
        reveal: 1.0,
        sheen: Some((position / step * step) as f64 / sweep_for as f64),
        next: add(now, (step - position % step).min(sweep_for - position))?,
    })
}

fn line_width(text: &str) -> Result<u16, Error> {
    if text.is_empty() || text.len() > MAX_LINE_BYTES {
        return Err(Error::InvalidText);
    }
    let mut columns = 0;
    for glyph in text.chars() {
        if glyph.is_control() || matches!(glyph, '\u{2028}' | '\u{2029}') {
            return Err(Error::InvalidText);
        }
        // The built-in strings consist of printable ASCII and CJK glyphs.
        // Zero-width or combining input requires a separate cluster policy.
        let width = glyph
            .width()
            .filter(|&n| n != 0)
            .ok_or(Error::InvalidText)?;
        columns += width as u16;
    }
    Ok(columns)
}

fn mix(from: Rgb, to: Rgb, factor: f64) -> Rgb {
    let factor = factor.clamp(0.0, 1.0);
    std::array::from_fn(|index| {
        let low = f64::from(from[index]);
        let high = f64::from(to[index]);
        (low + (high - low) * factor).round_ties_even() as u8
    })
}

/// Minimum complete native copy width before any rows may be reserved.
pub fn minimum_columns(spec: &CopySpec) -> Result<u16, Error> {
    spec.lines
        .iter()
        .try_fold(0, |width, line| Ok(width.max(line_width(&line.text)?)))
}

/// Produce native copy intents, with `top` the first text row of the authorized
/// block. The caller accounts for its gap from the artwork, outer padding, VT
/// cell width agreement, display authority and clipping before drawing.
pub fn sample(
    spec: &CopySpec,
    elapsed_us: u64,
    intro_enabled: bool,
    left: u16,
    top: u16,
    columns: u16,
) -> Result<Frame, Error> {
    let widths = [
        line_width(&spec.lines[0].text)?,
        line_width(&spec.lines[1].text)?,
        line_width(&spec.lines[2].text)?,
    ];
    let width = widths.into_iter().max().unwrap();
    if width > columns {
        return Err(Error::TooWide);
    }
    let line_step = spec.layout.line_gap.checked_add(1).ok_or(Error::Geometry)?;
    let mid_row = top.checked_add(line_step).ok_or(Error::Geometry)?;
    let bottom_row = mid_row.checked_add(line_step).ok_or(Error::Geometry)?;
    left.checked_add(columns).ok_or(Error::Geometry)?;
    let motion = motion(spec.timing, elapsed_us, intro_enabled)?;
    let band = f64::from((width / 8).max(2));
    let sweep_left = left + (columns - width) / 2;
    let centre = motion
        .sheen
        .map(|t| -band + (f64::from(width) + 2.0 * band) * (t * t * (3.0 - 2.0 * t)));

    let rows = [top, mid_row, bottom_row];
    let lines = std::array::from_fn(|index| {
        let source = &spec.lines[index];
        let column = left + (columns - widths[index]) / 2;
        let mut line = Line {
            row: rows[index],
            column,
            spans: Vec::new(),
        };
        if motion.reveal >= 1.0 && centre.is_none() {
            line.spans.push(Span {
                text: source.text.clone(),
                foreground: source.foreground,
                bold: source.bold,
            });
            return line;
        }
        let count = source.text.chars().count();
        let mut cursor = column;
        for (char_index, glyph) in source.text.chars().enumerate() {
            let delay = match index {
                0 => 0.08 * char_index as f64 / count as f64,
                1 => 0.30,
                _ => 0.45,
            };
            let width = glyph.width().expect("validated copy glyph");
            let base = source.foreground;
            let foreground = if motion.reveal < 1.0 {
                mix(spec.background, base, (motion.reveal - delay) / 0.45)
            } else if let Some(centre) = centre {
                let glow = (1.0 - (f64::from(cursor - sweep_left) - centre).abs() / band).max(0.0);
                let target = if base == spec.accent {
                    spec.ink
                } else {
                    spec.accent
                };
                mix(base, target, 0.65 * glow * glow)
            } else {
                base
            };
            if line
                .spans
                .last()
                .is_none_or(|span| span.foreground != foreground)
            {
                line.spans.push(Span {
                    text: String::new(),
                    foreground,
                    bold: source.bold,
                });
            }
            let text = &mut line.spans.last_mut().unwrap().text;
            if motion.reveal <= delay {
                text.extend(std::iter::repeat_n(' ', width));
            } else {
                text.push(glyph);
            }
            cursor += width as u16;
        }
        line
    });
    Ok(Frame {
        lines,
        next_change_us: Some(motion.next),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> CopySpec {
        CopySpec {
            lines: [
                CopyLine {
                    text: "讓想法".into(),
                    bold: true,
                    foreground: [238, 233, 228],
                },
                CopyLine {
                    text: "A B".into(),
                    bold: false,
                    foreground: [128, 121, 119],
                },
                CopyLine {
                    text: "──  平台  ──".into(),
                    bold: false,
                    foreground: [232, 52, 60],
                },
            ],
            background: [14, 15, 18],
            ink: [238, 233, 228],
            accent: [232, 52, 60],
            timing: CopyTiming {
                intro_start_us: 2_950_000,
                intro_duration_us: 1_100_000,
                intro_end_us: 2_950_000,
                period_us: 8_000_000,
                duration_us: 2_000_000,
                frame_us: 33_334,
            },
            layout: CopyLayout {
                padding_top: 1,
                padding_bottom: 2,
                gap: 1,
                line_gap: 0,
            },
        }
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn absolute_source_timing_preserves_per_line_reveal_boundaries() {
        let spec = fixture();
        for (time, observed) in [
            (2_950_000, [false, false, false]),
            (2_966_726, [true, false, false]),
            (3_300_065, [true, false, false]),
            (3_300_066, [true, true, false]),
            (3_466_735, [true, true, false]),
            (3_466_736, [true, true, true]),
        ] {
            let frame = sample(&spec, time, true, 5, 10, 40).unwrap();
            let present = frame
                .lines
                .each_ref()
                .map(|line| !text(line).trim().is_empty());
            assert_eq!(present, observed, "elapsed {time}");
        }
        let edge = sample(&spec, 2_950_000, true, 5, 10, 40).unwrap();
        assert_eq!(edge.next_change_us, Some(2_966_726));
        assert_eq!(text(&edge.lines[0]), "      ");
        let first = sample(&spec, 2_966_726, true, 5, 10, 40).unwrap();
        assert_eq!(first.lines[0].spans[0].text, "讓");
        assert_eq!(first.lines[0].spans[0].foreground, [22, 22, 25]);
        assert_eq!(text(&first.lines[0]), "讓    ");
        let settled = sample(&spec, 4_050_000, true, 5, 10, 40).unwrap();
        assert_eq!(settled.next_change_us, Some(10_950_000));
        assert_eq!(settled.lines.each_ref().map(|line| line.row), [10, 11, 12]);
        assert_eq!(settled.lines[0].column, 22);
        for (line, source) in settled.lines.iter().zip(spec.lines) {
            assert_eq!(
                line.spans,
                [Span {
                    text: source.text,
                    foreground: source.foreground,
                    bold: source.bold
                }]
            );
        }
    }

    #[test]
    fn sheen_preserves_text_and_reenters_static_quiet_phase() {
        let spec = fixture();
        let settled = sample(&spec, 4_050_000, true, 0, 0, 40).unwrap();
        let start = sample(&spec, 10_950_000, true, 0, 0, 40).unwrap();
        assert_eq!(start.lines, settled.lines);
        assert_eq!(start.next_change_us, Some(10_983_334));
        let moving = sample(&spec, 11_950_020, true, 0, 0, 40).unwrap();
        assert_eq!(
            moving.lines.each_ref().map(text),
            settled.lines.each_ref().map(text)
        );
        assert_ne!(moving.lines, settled.lines);
        let end = sample(&spec, 12_950_000, true, 0, 0, 40).unwrap();
        assert_eq!(end.lines, settled.lines);
        assert_eq!(end.next_change_us, Some(18_950_000));
        let disabled = sample(&spec, 0, false, 0, 0, 40).unwrap();
        assert_eq!(disabled.lines, settled.lines);
        assert_eq!(disabled.next_change_us, Some(8_000_000));
        assert_eq!(
            sample(&spec, 8_000_000, false, 0, 0, 40)
                .unwrap()
                .next_change_us,
            Some(8_033_334)
        );
    }

    #[test]
    fn late_sampling_keeps_deadlines_on_the_original_sheen_grid() {
        let spec = fixture();
        for origin in [10_950_000, 18_950_000] {
            for offset in [1, 30_000, 33_334, 65_000] {
                let frame = sample(&spec, origin + offset, true, 0, 0, 40).unwrap();
                let next = origin + (offset / 33_334 + 1) * 33_334;
                assert_eq!(frame.next_change_us, Some(next));
            }
            assert_eq!(
                sample(&spec, origin + 1_999_999, true, 0, 0, 40)
                    .unwrap()
                    .next_change_us,
                Some(origin + 2_000_000)
            );
        }
    }

    #[test]
    fn whole_group_is_rejected_when_any_line_or_clock_is_invalid() {
        let mut spec = fixture();
        assert_eq!(sample(&spec, 0, true, 0, 0, 7), Err(Error::TooWide));
        assert_eq!(
            sample(&spec, 0, true, 0, u16::MAX, 40),
            Err(Error::Geometry)
        );
        assert_eq!(sample(&spec, u64::MAX, true, 0, 0, 40), Err(Error::Timing));
        spec.timing.frame_us = 0;
        assert_eq!(sample(&spec, 0, true, 0, 0, 40), Err(Error::Timing));
        spec.lines[0].text.push('\x1b');
        assert_eq!(sample(&spec, 0, true, 0, 0, 40), Err(Error::InvalidText));
    }
}
