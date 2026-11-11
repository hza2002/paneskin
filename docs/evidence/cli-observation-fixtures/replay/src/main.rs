use avt::{Observation, Observer, Operation, Terminal, parser::Function};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, Read, Write},
    num::NonZeroU16,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

fn increment(counts: &mut BTreeMap<String, usize>, key: String) {
    *counts.entry(key).or_default() += 1;
}

#[derive(Default)]
struct Controls {
    counts: BTreeMap<String, usize>,
    query_candidates: usize,
}
impl vt100::Callbacks for Controls {
    fn unhandled_csi(
        &mut self,
        _: &mut vt100::Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        final_char: char,
    ) {
        increment(
            &mut self.counts,
            format!("CSI:{first:?}:{second:?}:{params:?}:{}", final_char as u32),
        );
        if matches!(final_char, 'n' | 'c')
            || (final_char == 't'
                && params
                    .first()
                    .and_then(|v| v.first())
                    .is_some_and(|p| matches!(p, 11 | 13 | 14 | 15 | 16 | 18 | 19 | 20 | 21)))
            || (final_char == 'u' && first == Some(b'?'))
            || (final_char == 'p' && (first == Some(b'$') || second == Some(b'$')))
        {
            self.query_candidates += 1;
        }
    }
    fn unhandled_escape(
        &mut self,
        _: &mut vt100::Screen,
        first: Option<u8>,
        second: Option<u8>,
        final_byte: u8,
    ) {
        increment(
            &mut self.counts,
            format!("ESC:{first:?}:{second:?}:{final_byte}"),
        );
    }
    fn unhandled_control(&mut self, _: &mut vt100::Screen, byte: u8) {
        increment(&mut self.counts, format!("CONTROL:{byte}"));
    }
    fn unhandled_char(&mut self, _: &mut vt100::Screen, ch: char) {
        increment(&mut self.counts, format!("CHAR:{}", ch as u32));
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        let selector = params
            .first()
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(|s| s.parse::<u32>().ok());
        increment(
            &mut self.counts,
            format!("OSC:selector={selector:?}:parameters={}", params.len()),
        );
        if params.last().is_some_and(|value| *value == b"?") {
            self.query_candidates += 1;
            increment(&mut self.counts, format!("OSC_QUERY:selector={selector:?}"));
        }
    }
    fn set_window_title(&mut self, _: &mut vt100::Screen, _: &[u8]) {
        increment(&mut self.counts, "window_title".into());
    }
    fn set_window_icon_name(&mut self, _: &mut vt100::Screen, _: &[u8]) {
        increment(&mut self.counts, "window_icon".into());
    }
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alt: bool) {
        increment(&mut self.counts, format!("scroll:alternate={alt}"));
    }
}

#[derive(Default)]
struct Damage {
    rows: Vec<bool>,
    actions: BTreeMap<String, usize>,
}
impl Observer for Damage {
    type Output = ();
    fn before(&mut self, _: &mut Observation<'_>, operation: &Operation<'_>) {
        let name = match operation {
            Operation::Resize { .. } => "resize".to_string(),
            Operation::Function(f) => match f {
                Function::Print(text) => {
                    *self.actions.entry("print_characters".into()).or_default() +=
                        text.chars().count();
                    "print_runs".into()
                }
                Function::Decset(modes) => format!("decset:{:?}", modes.as_slice()),
                Function::Decrst(modes) => format!("decrst:{:?}", modes.as_slice()),
                Function::Cup(_, _) => "cursor_position".into(),
                Function::Ed(_) => "erase_display".into(),
                Function::El(_) => "erase_line".into(),
                Function::Sgr(_) => "sgr".into(),
                Function::Osc(_) => "osc".into(),
                Function::Lf => "line_feed".into(),
                Function::Cr => "carriage_return".into(),
                Function::Xtwinops(_) => "window_operation".into(),
                _ => "other_supported_function".into(),
            },
        };
        increment(&mut self.actions, name);
    }
    fn resized(&mut self, _: usize, rows: usize) {
        self.rows.resize(rows, false);
    }
    fn dirty(&mut self, range: std::ops::Range<usize>) {
        for row in range {
            if let Some(dirty) = self.rows.get_mut(row) {
                *dirty = true;
            }
        }
    }
    fn end(&mut self, _: &mut Observation<'_>) {}
}

struct Models {
    avt: Terminal,
    vt: vt100::Parser<Controls>,
    damage: Damage,
    columns: usize,
    rows: usize,
}
impl Models {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            avt: Terminal::new(columns, rows).unwrap(),
            vt: vt100::Parser::new_with_callbacks(
                NonZeroU16::new(rows as u16).unwrap(),
                NonZeroU16::new(columns as u16).unwrap(),
                0,
                Controls::default(),
            ),
            damage: Damage {
                rows: vec![false; rows],
                actions: BTreeMap::new(),
            },
            columns,
            rows,
        }
    }
    fn output(&mut self, raw: &[u8], text: &str) {
        self.vt.process(raw);
        // Python's strict incremental decoder supplies only complete scalars.
        if !text.is_empty() {
            self.avt.feed_with(text, &mut self.damage);
        }
    }
    fn resize(&mut self, columns: usize, rows: usize) {
        self.avt.resize_with(columns, rows, &mut self.damage);
        self.vt.set_size(
            NonZeroU16::new(rows as u16).unwrap(),
            NonZeroU16::new(columns as u16).unwrap(),
        );
        self.columns = columns;
        self.rows = rows;
    }
    fn checkpoint(&mut self, index: u32, phase: &str, include_text: bool) -> Value {
        let a_cells: Vec<Vec<(String, u8)>> = self
            .avt
            .screen()
            .visible_lines()
            .map(|line| {
                line.cells()
                    .iter()
                    .map(|cell| {
                        (
                            if cell.width() == 0 {
                                String::new()
                            } else {
                                cell.char().to_string()
                            },
                            cell.width(),
                        )
                    })
                    .collect()
            })
            .collect();
        let v_cells: Vec<Vec<(String, u8)>> = (0..self.rows)
            .map(|row| {
                (0..self.columns)
                    .map(|col| {
                        let cell = self.vt.screen().cell(row as u16, col as u16).unwrap();
                        if cell.is_wide_continuation() {
                            (String::new(), 0)
                        } else {
                            (
                                if cell.contents().is_empty() {
                                    " ".into()
                                } else {
                                    cell.contents().into()
                                },
                                if cell.is_wide() { 2 } else { 1 },
                            )
                        }
                    })
                    .collect()
            })
            .collect();
        let text_rows = |cells: &Vec<Vec<(String, u8)>>| {
            cells
                .iter()
                .map(|row| {
                    row.iter()
                        .filter(|(_, width)| *width != 0)
                        .map(|(text, _)| text.as_str())
                        .collect::<String>()
                        .trim_end_matches(' ')
                        .to_string()
                })
                .collect::<Vec<_>>()
        };
        let a_rows = text_rows(&a_cells);
        let v_rows = text_rows(&v_cells);
        let a_cursor = self.avt.cursor();
        let v_cursor = self.vt.screen().cursor_position();
        let a_alternate = self.avt.cursor_position().screen == avt::ScreenKind::Alternate;
        let v_alternate = self.vt.screen().alternate_screen();
        let cell_differences = a_cells
            .iter()
            .zip(&v_cells)
            .map(|(a, v)| a.iter().zip(v).filter(|(a, v)| a != v).count())
            .sum::<usize>();
        let row_differences = a_rows.iter().zip(&v_rows).filter(|(a, v)| a != v).count();
        let dirty: Vec<usize> = self
            .damage
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, &dirty)| dirty.then_some(row))
            .collect();
        self.damage.rows.fill(false);
        let fingerprint = |cells: &Vec<Vec<(String, u8)>>| -> String {
            format!("{:x}", Sha256::digest(serde_json::to_vec(cells).unwrap()))
        };
        let first_cell = a_cells
            .iter()
            .zip(&v_cells)
            .enumerate()
            .find_map(|(row, (a, v))| {
                a.iter()
                    .zip(v)
                    .enumerate()
                    .find_map(|(col, (a, v))| (a != v).then_some([col, row]))
            });
        let mut result = json!({"event_index":index,"phase":phase,"columns":self.columns,"rows":self.rows,
            "avt":{"cells_sha256":fingerprint(&a_cells),"cursor":[a_cursor.col,a_cursor.row],"alternate":a_alternate,"dirty_rows_since_checkpoint":dirty},
            "vt100":{"cells_sha256":fingerprint(&v_cells),"cursor":[v_cursor.1,v_cursor.0],"alternate":v_alternate,"damage_available":false},
            "difference":{"cell_count":cell_differences,"first_cell":first_cell,"text_row_count":row_differences,"cursor_equal":a_cursor.col==v_cursor.1 as usize && a_cursor.row==v_cursor.0 as usize,"screen_equal":a_alternate==v_alternate}});
        if include_text {
            result["avt"]["text_rows"] = json!(a_rows);
            result["vt100"]["text_rows"] = json!(v_rows);
        }
        result
    }
}

struct Plan<'a> {
    bytes: &'a [u8],
    offset: usize,
}
impl<'a> Plan<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(n)
            .ok_or(io::ErrorKind::InvalidData)?;
        let result = self
            .bytes
            .get(self.offset..end)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        self.offset = end;
        Ok(result)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn blob(&mut self) -> io::Result<&'a [u8]> {
        let length = self.u32()? as usize;
        self.take(length)
    }
}
fn replay(bytes: &[u8]) -> io::Result<Value> {
    let mut plan = Plan { bytes, offset: 0 };
    if plan.take(8)? != b"PSRPLAN1" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut models: Option<Models> = None;
    let mut checkpoints = Vec::new();
    let mut output_events = Vec::new();
    let mut pending_output = None;
    let mut raw_bytes = 0;
    let mut records = 0;
    while plan.offset < bytes.len() {
        let kind = plan.take(1)?[0];
        let index = plan.u32()?;
        records += 1;
        if let Some(previous) = pending_output
            && (kind != 1 || index != previous)
        {
            output_events.push(
                models
                    .as_mut()
                    .ok_or(io::ErrorKind::InvalidData)?
                    .checkpoint(previous, "output_event", false),
            );
            pending_output = None;
        }
        match kind {
            1 => {
                let raw = plan.blob()?;
                let text =
                    std::str::from_utf8(plan.blob()?).map_err(|_| io::ErrorKind::InvalidData)?;
                raw_bytes += raw.len();
                if raw_bytes > 256 * 1024 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                models
                    .as_mut()
                    .ok_or(io::ErrorKind::InvalidData)?
                    .output(raw, text);
                pending_output = Some(index);
            }
            2 => {
                let columns = plan.u32()? as usize;
                let rows = plan.u32()? as usize;
                if columns == 0
                    || rows == 0
                    || columns > 65535
                    || rows > 65535
                    || columns.checked_mul(rows).is_none_or(|n| n > 20_000)
                    || checkpoints.len() > 16
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if let Some(m) = models.as_mut() {
                    checkpoints.push(m.checkpoint(index, "before_resize", true));
                    m.resize(columns, rows);
                } else {
                    models = Some(Models::new(columns, rows));
                }
                checkpoints.push(
                    models
                        .as_mut()
                        .unwrap()
                        .checkpoint(index, "after_resize", true),
                );
            }
            3 => {
                if checkpoints.len() > 16 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                checkpoints.push(
                    models
                        .as_mut()
                        .ok_or(io::ErrorKind::InvalidData)?
                        .checkpoint(index, "before_scripted_action", true),
                );
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    if let Some(previous) = pending_output {
        output_events.push(
            models
                .as_mut()
                .ok_or(io::ErrorKind::InvalidData)?
                .checkpoint(previous, "output_event", false),
        );
    }
    let mut models = models.ok_or(io::ErrorKind::InvalidData)?;
    checkpoints.push(models.checkpoint(u32::MAX, "final", true));
    Ok(
        json!({"schema_version":1,"prediction_only":true,"screen_present_verified":false,"region_authorized":false,"library_selected":false,
        "source_records":records,"output_bytes":raw_bytes,"initial_cells_known":false,"checkpoints":checkpoints,"output_event_summaries":output_events,
        "control_summary":{"vt100_callbacks":models.vt.callbacks().counts,"vt100_query_candidates":models.vt.callbacks().query_candidates,"avt_actions":models.damage.actions,"complete":false,
            "limitations":["unsupported APC/DCS and filtered controls are not all exposed","query candidates include known unhandled CSI DA/DSR/XTWINOPS/DECRQM/kitty-u and OSC ?; not a complete census","print operation counts vary with fragmentation","dirty rows are intermediate effects, not region authority","synthetic replies/actions were never fed"]}}),
    )
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: replay PLAN NEW_PRIVATE_REPORT",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&args[0])?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let result = replay(&bytes)?;
    let encoded = serde_json::to_vec_pretty(&result)?;
    if encoded.len() > 64 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(Path::new(&args[1]))?;
    file.write_all(&encoded)?;
    file.write_all(b"\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(text: &str) -> Vec<u8> {
        let mut result = b"PSRPLAN1".to_vec();
        result.push(2);
        result.extend_from_slice(&0u32.to_le_bytes());
        result.extend_from_slice(&20u32.to_le_bytes());
        result.extend_from_slice(&4u32.to_le_bytes());
        result.push(1);
        result.extend_from_slice(&1u32.to_le_bytes());
        for _ in 0..2 {
            result.extend_from_slice(&(text.len() as u32).to_le_bytes());
            result.extend_from_slice(text.as_bytes());
        }
        result
    }
    #[test]
    fn comparison_accepts_ascii_and_detects_known_combining_disagreement() {
        let good = replay(&plan("ABC")).unwrap();
        let good = good["checkpoints"].as_array().unwrap().last().unwrap();
        assert_eq!(good["difference"]["cell_count"], 0);
        assert_eq!(good["difference"]["cursor_equal"], true);
        let bad = replay(&plan("A\u{301}B")).unwrap();
        let bad = bad["checkpoints"].as_array().unwrap().last().unwrap();
        assert!(bad["difference"]["cell_count"].as_u64().unwrap() > 0);
        assert_eq!(bad["difference"]["cursor_equal"], false);
    }
    #[test]
    fn transient_output_event_is_checked_even_when_final_cells_return() {
        let mut bytes = plan("X");
        for (index, text) in [(2u32, "\x1b[1;1HY"), (3, "\x1b[1;1HX")] {
            bytes.push(1);
            bytes.extend_from_slice(&index.to_le_bytes());
            for _ in 0..2 {
                bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
                bytes.extend_from_slice(text.as_bytes());
            }
        }
        let result = replay(&bytes).unwrap();
        let events = result["output_event_summaries"].as_array().unwrap();
        assert_eq!(events.len(), 3);
        for model in ["avt", "vt100"] {
            assert_ne!(
                events[0][model]["cells_sha256"],
                events[1][model]["cells_sha256"]
            );
            assert_eq!(
                events[0][model]["cells_sha256"],
                events[2][model]["cells_sha256"]
            );
        }
    }

    #[test]
    fn malformed_plan_and_non_utf8_text_fail_closed() {
        assert!(replay(b"bad").is_err());
        let mut invalid = plan("A");
        *invalid.last_mut().unwrap() = 0xff;
        assert!(replay(&invalid).is_err());
        let mut unsupported = plan("A");
        unsupported[8] = 4;
        assert!(replay(&unsupported).is_err());
    }
}
