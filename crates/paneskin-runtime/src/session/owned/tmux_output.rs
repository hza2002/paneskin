//! Prepare tmux pane-local graphics without terminal replies.
//!
//! The session owns admission and cell provenance. These methods do not write
//! output or commit state. The caller must serialize their bytes with application
//! output and hold the image lease until output using its ID has drained.

use crate::session::OwnedCopyLine;
use std::fmt::Write as _;

use super::super::output::{
    BEGIN_UPDATE, MAX_CUP_BYTES, MAX_RGB_BYTES, ROW_GROUP_BYTES, UPDATE_END, UPDATE_START, cup,
    finish_at_cursor, return_to_anchor,
};
use super::super::owned_trust::{Anchor, Backup, Rendition};
use crate::graphics::{
    Encoder, Error, FilePng, HeaderCheckedPng, ImageId, Slot, Transaction, Transport, placeholder,
};
use crate::presentation::CellRegion;

const TRAILER: usize = MAX_CUP_BYTES + UPDATE_END.len() + MAX_RGB_BYTES;
// A styled cell can set a new RGB background. The trailer must also
// restore the application's background and inverse mode.
const STYLED_EXTRA: usize = 2 * MAX_RGB_BYTES + b"\x1b[27m".len();

const MAX_ECH_BYTES: usize = b"\x1b[65535X".len();

/// A replacement upload may share its transaction with the old erase,
/// a copy change and the new placement. Bound literal rows even with REP.
pub(super) fn relayout_reserve(
    region: CellRegion,
    previous: CellRegion,
    copy_rows: u16,
    previous_copy: Option<CellRegion>,
) -> usize {
    const HEADER: usize = BEGIN_UPDATE.len() + MAX_RGB_BYTES;
    // The first cell also carries row, column and high image ID marks.
    const MARKS: usize = 3 * char::MAX.len_utf8();
    const MOVES: usize = 2 * MAX_CUP_BYTES;
    const COLUMNS: usize = (ROW_GROUP_BYTES - HEADER - MARKS - MOVES - TRAILER) / GLYPH_BYTES;
    let erase = |rows: u16| HEADER + usize::from(rows) * (MOVES + MAX_ECH_BYTES) + TRAILER;
    let width = usize::from(region.width);
    let row = width * GLYPH_BYTES + MARKS + width.div_ceil(COLUMNS) * MOVES;
    let cells = row.saturating_mul(usize::from(region.height));
    let copy = if copy_rows == 0 {
        0
    } else {
        super::Draw::tmux_text_bound(region.width, copy_rows)
    };
    let clear = erase(previous.height) + previous_copy.map_or(0, |area| erase(area.height));
    cells.saturating_add(HEADER + TRAILER + copy + clear)
}

pub(super) struct TmuxOutput {
    id: ImageId,
    encoder: Encoder,
    limit: usize,
    unicode_repeat: bool,
}

impl TmuxOutput {
    pub fn new(id: ImageId, limit: usize) -> Self {
        Self {
            id,
            encoder: Encoder::new(Transport::Tmux, limit).expect("nonzero writer limit"),
            limit,
            unicode_repeat: false,
        }
    }

    pub fn with_unicode_repeat(mut self, enabled: bool) -> Self {
        self.unicode_repeat = enabled;
        self
    }

    /// Upload a fresh root frame for all clients. Slot two must be allocated
    /// again after this operation. Existing placeholders need not be rewritten.
    pub fn upload(
        &self,
        region: CellRegion,
        png: HeaderCheckedPng<'_>,
    ) -> Result<Transaction, Error> {
        self.encoder
            .virtual_upload(self.id, region.width, region.height, png)
    }

    pub fn upload_file(&self, region: CellRegion, png: FilePng<'_>) -> Result<Transaction, Error> {
        self.encoder
            .virtual_upload_file(self.id, region.width, region.height, png)
    }

    /// Paint a quiet overlay in the pane grid. A transparent badge supplies a
    /// proved effective background for every cell. An opaque overlay uses the
    /// foreground only and leaves unrelated rendition components untouched.
    pub fn overlay_initial(
        &self,
        region: CellRegion,
        png: HeaderCheckedPng<'_>,
        anchor: Anchor,
        rendition: Rendition,
        backdrop: Option<&Backup>,
    ) -> Result<Vec<u8>, Error> {
        let mut bytes = self.upload(region, png)?.into_bytes();
        let cells = self.placement_bytes(region, anchor, rendition, backdrop)?;
        if cells.len() > self.limit - bytes.len() {
            return Err(Error::TransactionTooLarge);
        }
        bytes.extend(cells);
        Ok(bytes)
    }

    /// Text uses the pane's default foreground and the backed-up cell
    /// backgrounds. Spans of wide glyphs require a uniform background.
    pub fn title(
        &self,
        title: &str,
        backup: &Backup,
        anchor: Anchor,
        rendition: Rendition,
    ) -> Result<Vec<u8>, Error> {
        let area = backup.area;
        if area.height != 1 || title.is_empty() || !backup.has_proven_backgrounds() {
            return Err(Error::InvalidState);
        }
        let mut output = String::from(BEGIN_UPDATE);
        output.push_str("\x1b[27m\x1b[39m");
        cup(&mut output, area.row, area.column);
        let mut group = 0;
        let mut append = |column: u16, glyph: char| {
            if checkpoint(
                &mut output,
                &mut group,
                anchor,
                glyph.len_utf8() + STYLED_EXTRA,
            ) {
                cup(&mut output, area.row, area.column + column);
            }
            backup
                .append_background(&mut output, 0, column)
                .ok_or(Error::InvalidState)?;
            output.push(glyph);
            Ok::<_, Error>(())
        };
        let mut column = 0u16;
        for glyph in title.chars() {
            let width = OwnedCopyLine::glyph_columns(glyph).ok_or(Error::InvalidState)?;
            if !backup.uniform_background_span(0, column, width) {
                return Err(Error::InvalidGeometry);
            }
            append(column, glyph)?;
            column += width;
        }
        for column in column..area.width {
            append(column, ' ')?;
        }
        rendition.restore_fg(&mut output);
        rendition.restore_bg(&mut output);
        rendition.restore_inverse(&mut output);
        self.finish(output, anchor)
    }

    /// Edit only the noncurrent frame. The caller may select the frame after
    /// the upload has drained and the frame deadline has arrived.
    pub fn prepare_frame(
        &self,
        png: HeaderCheckedPng<'_>,
        destination: Slot,
        append: bool,
    ) -> Result<Transaction, Error> {
        let controls = self.edit_frame(destination, append, ",t=d,f=100")?;
        self.encoder.transfer(&controls, true, png)
    }

    pub fn prepare_file_frame(
        &self,
        png: FilePng<'_>,
        destination: Slot,
        append: bool,
    ) -> Result<Transaction, Error> {
        let controls = self.edit_frame(destination, append, "")?;
        self.encoder.transfer_file(&controls, png)
    }

    fn edit_frame(&self, destination: Slot, append: bool, medium: &str) -> Result<String, Error> {
        let id = self.id.get();
        let slot = match destination {
            Slot::First if append => return Err(Error::InvalidState),
            Slot::First => 1,
            Slot::Second => 2,
        };
        Ok(if append {
            format!("a=f{medium},i={id},X=1,q=2")
        } else {
            format!("a=f{medium},i={id},r={slot},X=1,q=2")
        })
    }

    pub fn select_frame(&self, destination: Slot) -> Result<Transaction, Error> {
        let id = self.id.get();
        let slot = match destination {
            Slot::First => 1,
            Slot::Second => 2,
        };
        self.encoder
            .control(&format!("a=a,i={id},s=1,c={slot},q=2"))
    }

    /// The caller proves the cells are writable blank cells and that printing
    /// cannot wrap. The anchor is an explicit application CUP boundary. tmux
    /// clears its REP source on CSI dispatch, including the restoration CUP.
    pub fn placement(
        &self,
        region: CellRegion,
        anchor: Anchor,
        rendition: Rendition,
    ) -> Result<Vec<u8>, Error> {
        self.placement_bytes(region, anchor, rendition, None)
    }

    /// Keep the former image until the replacement frame is ready to transmit.
    /// Group the pane grid changes as one synchronized update.
    pub fn relayout(
        &self,
        old: CellRegion,
        new: CellRegion,
        png: Option<HeaderCheckedPng<'_>>,
        anchor: Anchor,
        rendition: Rendition,
        copy: Option<&[u8]>,
    ) -> Result<Vec<u8>, Error> {
        let bytes = match png {
            Some(png) => self.upload(new, png)?.into_bytes(),
            None if (old.width, old.height) == (new.width, new.height) => Vec::new(),
            None => self
                .encoder
                .control(&format!(
                    "a=p,U=1,i={},p=1,c={},r={},q=2",
                    self.id.get(),
                    new.width,
                    new.height
                ))?
                .into_bytes(),
        };
        self.relayout_cells(bytes, old, new, anchor, rendition, copy)
    }

    pub fn relayout_file(
        &self,
        old: CellRegion,
        new: CellRegion,
        png: FilePng<'_>,
        anchor: Anchor,
        rendition: Rendition,
        copy: Option<&[u8]>,
    ) -> Result<Vec<u8>, Error> {
        let bytes = self.upload_file(new, png)?.into_bytes();
        self.relayout_cells(bytes, old, new, anchor, rendition, copy)
    }

    fn relayout_cells(
        &self,
        mut bytes: Vec<u8>,
        old: CellRegion,
        new: CellRegion,
        anchor: Anchor,
        rendition: Rendition,
        copy: Option<&[u8]>,
    ) -> Result<Vec<u8>, Error> {
        let erase = self.erase(old, anchor, rendition)?;
        let place = self.placement(new, anchor, rendition)?;
        let grid_start = bytes.len();
        bytes.extend_from_slice(UPDATE_START);
        // Compression can make a multi-group placement fit on the wire
        // alongside the erase. Preserve the same yield before its first row.
        for (change, minimum_work) in [
            (Some(erase.as_slice()), 0),
            (copy, 0),
            (Some(place.as_slice()), glyph_bytes(new)),
        ] {
            let Some(change) = change else { continue };
            let body = change
                .strip_prefix(UPDATE_START)
                .and_then(|inner| inner.strip_suffix(UPDATE_END))
                .ok_or(Error::InvalidState)?;
            if bytes.len() + body.len() + UPDATE_END.len() > self.limit {
                return Err(Error::TransactionTooLarge);
            }
            let work = body.len().max(minimum_work);
            if bytes.len() > grid_start + UPDATE_START.len()
                && bytes.len() - grid_start + work + UPDATE_END.len() > ROW_GROUP_BYTES
            {
                // Only split after a complete restoration to this anchor.
                let mut restore = String::new();
                cup(&mut restore, anchor.row, anchor.column);
                if bytes.ends_with(restore.as_bytes()) {
                    *bytes.last_mut().unwrap() = b'f';
                }
            }
            bytes.extend_from_slice(body);
        }
        bytes.extend_from_slice(UPDATE_END);
        Ok(bytes)
    }

    fn placement_bytes(
        &self,
        region: CellRegion,
        anchor: Anchor,
        rendition: Rendition,
        backdrop: Option<&Backup>,
    ) -> Result<Vec<u8>, Error> {
        if backdrop.is_some_and(|backup| backup.area != region || !backup.has_proven_backgrounds())
        {
            return Err(Error::InvalidState);
        }
        let rows = self.rows(region)?;
        let [_, r, g, b] = self.id.get().to_be_bytes();
        // Formatting repeats can cost more than writing a small grid.
        // Fold only plain rows whose combined glyphs exceed one group.
        let glyph_bytes = glyph_bytes(region);
        let repeat = self.unicode_repeat && backdrop.is_none() && glyph_bytes > ROW_GROUP_BYTES;
        // At least one literal cell per repeated row. Check the actual
        // cursor, styles, marks and run lengths as we build the transaction.
        let minimum = if repeat {
            GLYPH_BYTES * usize::from(region.height)
        } else {
            glyph_bytes
        };
        if minimum > self.limit {
            return Err(Error::TransactionTooLarge);
        }
        let mut output = String::with_capacity(glyph_bytes.min(self.limit));
        output.push_str(BEGIN_UPDATE);
        if backdrop.is_some() {
            // The actual background must remain behind the badge's alpha,
            // and SGR foreground must carry the image ID even on inverse cells.
            output.push_str("\x1b[27m");
        }
        write!(output, "\x1b[38;2;{r};{g};{b}m").expect("String writes succeed");
        let mut group = 0;
        let extra = if backdrop.is_some() { STYLED_EXTRA } else { 0 };
        // Charge the expanded cells against the same per-write budget as
        // literal rows. REP must never increase non-preemptible grid work.
        let mut saved = 0;
        for row in rows {
            if output.len() >= self.limit {
                return Err(Error::TransactionTooLarge);
            }
            let relative_row = row - region.row;
            let first = placeholder::first_cell(self.id, relative_row)?;
            let mut rest = usize::from(region.width - 1);
            let row_bytes = first.iter().map(|c| c.len_utf8()).sum::<usize>() + rest * GLYPH_BYTES;
            if relative_row != 0
                && checkpoint(&mut output, &mut group, anchor, row_bytes + extra + saved)
            {
                saved = 0;
            }
            cup(&mut output, row, region.column);
            if let Some(backdrop) = backdrop {
                backdrop
                    .append_background(&mut output, relative_row, 0)
                    .ok_or(Error::InvalidState)?;
                output.extend(first);
                for column in 1..region.width {
                    if checkpoint(&mut output, &mut group, anchor, GLYPH_BYTES + extra) {
                        cup(&mut output, row, region.column + column);
                    }
                    backdrop
                        .append_background(&mut output, relative_row, column)
                        .ok_or(Error::InvalidState)?;
                    output.push(placeholder::GLYPH);
                }
                continue;
            }
            output.extend(first);
            let fits = fits_plain_row(
                output.len() - group + saved + rest * GLYPH_BYTES,
                relative_row + 1 == region.height,
                anchor,
                rendition,
            );
            while rest > 0 {
                let used = output.len() - group + saved;
                let count = if fits {
                    rest
                } else {
                    rest.min(
                        ROW_GROUP_BYTES.saturating_sub(used + MAX_CUP_BYTES + TRAILER)
                            / GLYPH_BYTES,
                    )
                };
                saved += unmarked_cells(&mut output, count, repeat);
                rest -= count;
                if rest != 0 {
                    return_to_anchor(&mut output, anchor);
                    group = output.len();
                    saved = 0;
                    cup(&mut output, row, region.column + region.width - rest as u16);
                }
            }
        }
        rendition.restore_fg(&mut output);
        if backdrop.is_some() {
            rendition.restore_bg(&mut output);
            rendition.restore_inverse(&mut output);
        }
        self.finish(output, anchor)
    }

    /// Erase only cells still owned by this decoration, at the prior committed
    /// cursor. The caller withdraws before forwarding revoking app output.
    pub fn erase(
        &self,
        region: CellRegion,
        anchor: Anchor,
        rendition: Rendition,
    ) -> Result<Vec<u8>, Error> {
        let mut output = String::from(BEGIN_UPDATE);
        output.push_str("\x1b[49m");
        let mut group = 0;
        for row in self.rows(region)? {
            checkpoint(&mut output, &mut group, anchor, MAX_ECH_BYTES);
            cup(&mut output, row, region.column);
            write!(output, "\x1b[{}X", region.width).expect("String writes succeed");
        }
        rendition.restore_bg(&mut output);
        self.finish(output, anchor)
    }

    pub fn delete(&self) -> Result<Vec<u8>, Error> {
        Ok(self
            .encoder
            .control(&format!("a=d,d=I,i={},q=2", self.id.get()))?
            .into_bytes())
    }

    fn rows(&self, region: CellRegion) -> Result<std::ops::Range<u16>, Error> {
        let bottom = region
            .row
            .checked_add(region.height)
            .filter(|&end| end > region.row)
            .ok_or(Error::InvalidGeometry)?;
        region
            .column
            .checked_add(region.width)
            .filter(|&end| end > region.column)
            .ok_or(Error::InvalidGeometry)?;
        // Validate the final protocol row before allocating output.
        placeholder::first_cell(self.id, region.height - 1)?;
        Ok(region.row..bottom)
    }

    fn finish(&self, output: String, anchor: Anchor) -> Result<Vec<u8>, Error> {
        let output = finish_at_cursor(output, anchor);
        if output.len() > self.limit {
            return Err(Error::TransactionTooLarge);
        }
        Ok(output)
    }
}

const GLYPH_BYTES: usize = placeholder::GLYPH.len_utf8();
const _: () = assert!(ROW_GROUP_BYTES > 2 * MAX_CUP_BYTES + TRAILER + GLYPH_BYTES);

fn glyph_bytes(region: CellRegion) -> usize {
    usize::from(region.width) * GLYPH_BYTES * usize::from(region.height)
}

/// Repeat only a fresh unmarked cell. Repeating the first cell could copy
/// its explicit row, column and image marks. A single REP costs one glyph.
fn unmarked_cells(output: &mut String, count: usize, repeat: bool) -> usize {
    let copies = count.saturating_sub(1);
    if repeat && copies * GLYPH_BYTES > b"\x1b[1b".len() {
        let start = output.len();
        output.push(placeholder::GLYPH);
        write!(output, "\x1b[{copies}b").expect("String writes succeed");
        count * GLYPH_BYTES - (output.len() - start)
    } else {
        output.extend(std::iter::repeat_n(placeholder::GLYPH, count));
        0
    }
}

// Near the group limit, measure the actual return sequence. A short
// anchor and default pen often let the whole row fit in one write.
fn fits_plain_row(end: usize, last: bool, anchor: Anchor, rendition: Rendition) -> bool {
    if end + TRAILER <= ROW_GROUP_BYTES {
        return true;
    }
    if end >= ROW_GROUP_BYTES {
        return false;
    }
    let mut tail = String::with_capacity(TRAILER);
    if last {
        rendition.restore_fg(&mut tail);
    }
    cup(&mut tail, anchor.row, anchor.column);
    end + tail.len() + if last { UPDATE_END.len() } else { 0 } <= ROW_GROUP_BYTES
}

fn checkpoint(output: &mut String, group: &mut usize, anchor: Anchor, next_bytes: usize) -> bool {
    if output.len() - *group + MAX_CUP_BYTES + next_bytes + TRAILER <= ROW_GROUP_BYTES {
        return false;
    }
    return_to_anchor(output, anchor);
    *group = output.len();
    true
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::output::discard_grid;

    const LIMIT: usize = 256 * 1024;

    fn png() -> HeaderCheckedPng<'static> {
        HeaderCheckedPng::new(include_bytes!(
            "../../../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap()
    }

    #[test]
    fn resize_at_every_byte_preserves_framing_and_drops_unsent_grid_edits() {
        use crate::framing::{StreamBoundary, SynchronizedUpdate};

        let output = TmuxOutput::new(ImageId::new(42).unwrap(), LIMIT);
        let area = CellRegion {
            row: 2,
            column: 5,
            width: 3,
            height: 1,
        };
        let old = CellRegion { row: 1, ..area };
        let anchor = Anchor { row: 0, column: 0 };
        let pen = Rendition::default();
        let upload = output.upload(area, png()).unwrap().into_bytes();
        let relayout = output
            .relayout(old, area, Some(png()), anchor, pen, None)
            .unwrap();
        let erase = output.erase(area, anchor, pen).unwrap();
        let delete = output.delete().unwrap();
        let removal = [erase.as_slice(), &erase, &delete].concat();
        for (transaction, prefix, suffix) in [
            (&relayout, upload.as_slice(), &[][..]),
            (&removal, &[][..], delete.as_slice()),
        ] {
            for sent in 1..transaction.len() {
                let mut bytes = transaction.clone();
                let end = discard_grid(&mut bytes, sent);
                let mut repeated = bytes[..end].to_vec();
                assert_eq!(discard_grid(&mut repeated, sent), end);
                assert_eq!(repeated, bytes[..end]);
                let bytes = &bytes[..end];
                assert_eq!(&bytes[..sent], &transaction[..sent]);
                let grid = bytes
                    .strip_prefix(prefix)
                    .unwrap()
                    .strip_suffix(suffix)
                    .unwrap();
                let mut boundary = StreamBoundary::with_sync_disabled();
                boundary.advance(grid);
                assert!(boundary.is_ground(), "offset {sent}");
                assert_eq!(boundary.synchronized_update(), SynchronizedUpdate::Disabled);
                assert!(std::str::from_utf8(grid).is_ok());
                if sent <= prefix.len() {
                    assert!(grid.is_empty());
                } else if let Some(tail) = grid.get(sent - prefix.len()..) {
                    assert!(!tail.iter().any(|&b| matches!(b, b'X' | 0xc0..=0xff)));
                    if tail.contains(&b'H') {
                        assert_eq!(tail.iter().filter(|&&b| b == b'H').count(), 1);
                        assert!(grid.ends_with(b"\x1b[1;1H\x1b[?2026l"));
                    }
                }
            }
        }
    }

    #[test]
    fn resize_restores_the_anchor_only_after_a_completed_move_in_this_update() {
        let output = TmuxOutput::new(ImageId::new(42).unwrap(), LIMIT);
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 2,
            height: 1,
        };
        let anchor = Anchor {
            row: 14,
            column: 20,
        };
        let erase = output.erase(area, anchor, Rendition::default()).unwrap();
        let moved = b"\x1b[?2026h\x1b[49m\x1b[2;2H".len();
        let restore = b"\x1b[15;21H\x1b[?2026l";
        for prefix in [&[][..], erase.as_slice()] {
            for split in 1..erase.len() {
                let mut bytes = [prefix, &erase, &erase].concat();
                let end = discard_grid(&mut bytes, prefix.len() + split);
                let update = &bytes[prefix.len()..end];
                if split < moved {
                    assert!(!update.contains(&b'H'), "offset {split}");
                } else {
                    assert!(update.ends_with(restore), "offset {split}");
                    assert_eq!(update.iter().filter(|&&b| b == b'H').count(), 2);
                }
            }
        }
    }

    #[test]
    fn placement_and_erase_restore_the_application_anchor() {
        let output = TmuxOutput::new(ImageId::new(0x0201_0203).unwrap(), LIMIT);
        let region = CellRegion {
            row: 9,
            column: 12,
            width: 2,
            height: 2,
        };
        let anchor = Anchor { row: 2, column: 3 };
        let placement = output
            .placement(region, anchor, Rendition::default())
            .unwrap();
        assert_eq!(
            placement,
            concat!(
                "\x1b[?2026h\x1b[38;2;1;2;3m",
                "\x1b[10;13H\u{10eeee}\u{0305}\u{0305}\u{030e}\u{10eeee}",
                "\x1b[11;13H\u{10eeee}\u{030d}\u{0305}\u{030e}\u{10eeee}",
                "\x1b[39m\x1b[3;4H\x1b[?2026l"
            )
            .as_bytes()
        );
        assert_eq!(
            output.erase(region, anchor, Rendition::default()).unwrap(),
            b"\x1b[?2026h\x1b[49m\x1b[10;13H\x1b[2X\x1b[11;13H\x1b[2X\x1b[49m\x1b[3;4H\x1b[?2026l"
        );
        let opaque = output
            .overlay_initial(region, png(), anchor, Rendition::default(), None)
            .unwrap();
        let upload = output.upload(region, png()).unwrap().into_bytes();
        assert!(opaque.starts_with(&upload));
        assert_eq!(&opaque[upload.len()..], placement);
    }

    #[test]
    fn relayout_transmits_new_geometry_before_a_single_grid_update() {
        let output = TmuxOutput::new(ImageId::new(42).unwrap(), LIMIT);
        let old = CellRegion {
            row: 1,
            column: 10,
            width: 2,
            height: 2,
        };
        let new = CellRegion {
            row: 2,
            column: 8,
            width: 4,
            height: 3,
        };
        let anchor = Anchor { row: 0, column: 0 };
        let rendition = Rendition::default();
        let copy = output
            .erase(CellRegion { row: 6, ..old }, anchor, rendition)
            .unwrap();
        let upload = output.upload(new, png()).unwrap().into_bytes();
        let replacement = output
            .relayout(old, new, Some(png()), anchor, rendition, Some(&copy))
            .unwrap();
        let grid = replacement.strip_prefix(upload.as_slice()).unwrap();
        assert_eq!(
            grid.windows(UPDATE_START.len())
                .filter(|bytes| *bytes == UPDATE_START)
                .count(),
            1
        );
        assert_eq!(
            grid.windows(UPDATE_END.len())
                .filter(|bytes| *bytes == UPDATE_END)
                .count(),
            1
        );
        assert!(grid.starts_with(b"\x1b[?2026h\x1b[49m\x1b[2;11H\x1b[2X"));
        assert!(grid.ends_with(b"\x1b[1;1H\x1b[?2026l"));
        assert!(grid.windows(7).any(|bytes| bytes == b"\x1b[7;11H"));
        let resized = output
            .relayout(old, new, None, anchor, rendition, None)
            .unwrap();
        let resize_command = b"a=p,U=1,i=42,p=1,c=4,r=3,q=2";
        assert!(
            resized
                .windows(resize_command.len())
                .any(|s| s == resize_command)
        );
        assert!(!resized.windows(3).any(|s| s == b"a=T"));
        let moved = output
            .relayout(
                old,
                CellRegion { row: 3, ..old },
                None,
                anchor,
                rendition,
                None,
            )
            .unwrap();
        assert!(moved.starts_with(UPDATE_START));
    }

    #[test]
    fn badge_uses_captured_backgrounds_and_restores_only_proved_pen_components() {
        use crate::TmuxCapturedCell;
        use crate::observation::TerminalObservation;
        use crate::session::owned_trust::OwnedTrust;

        let mut trust = OwnedTrust::new_tmux(8, 20);
        let mut app = TerminalObservation::new_tmux(8, 20);
        trust.enable_tmux_badge_backup();
        let bytes = concat!(
            "\x1b[?1049h\x1b[39;49;27m\x1b[2;3H\x1b[48;2;12;34;56m▐",
            "\x1b[38;5;17;7m▛",
            "\x1b[38;5;4;48;2;67;89;123m\x1b[4;2H"
        )
        .as_bytes();
        trust.advance(bytes);
        app.advance(bytes);
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        let view = app.view().unwrap();
        assert!(trust.adopt_tmux_overlay_capture(
            &view,
            area,
            &[
                TmuxCapturedCell {
                    glyph: '▐',
                    sgr: vec![48, 2, 12, 34, 56],
                },
                TmuxCapturedCell {
                    glyph: '▛',
                    sgr: vec![7, 38, 5, 17, 48, 2, 12, 34, 56],
                },
            ]
        ));
        let backup = trust.tmux_backup(&view, area).unwrap();
        let (anchor, rendition) = trust.tmux_cursor().unwrap();
        assert_eq!(
            backup.restore(anchor, rendition),
            concat!(
                "\x1b[?2026h\x1b[2;3H\x1b[27m\x1b[39m\x1b[48;2;12;34;56m▐",
                "\x1b[2;4H\x1b[7m\x1b[38;5;17m\x1b[48;2;12;34;56m▛",
                "\x1b[7m\x1b[38;5;4m\x1b[48;2;67;89;123m\x1b[4;2H\x1b[?2026l"
            )
            .as_bytes()
        );
        let output = TmuxOutput::new(ImageId::new(0x0201_0203).unwrap(), LIMIT);
        let badge = output
            .overlay_initial(area, png(), anchor, rendition, Some(&backup))
            .unwrap();
        let upload = output.upload(area, png()).unwrap().into_bytes();
        assert_eq!(
            &badge[upload.len()..],
            concat!(
                "\x1b[?2026h\x1b[27m\x1b[38;2;1;2;3m",
                "\x1b[2;3H\x1b[48;2;12;34;56m\u{10eeee}\u{0305}\u{0305}\u{030e}",
                "\x1b[48;5;17m\u{10eeee}",
                "\x1b[38;5;4m\x1b[48;2;67;89;123m\x1b[7m\x1b[4;2H\x1b[?2026l"
            )
            .as_bytes()
        );
        assert_eq!(
            output.title("盤", &backup, anchor, rendition),
            Err(Error::InvalidGeometry)
        );
        assert_eq!(
            output.title("T", &backup, anchor, rendition).unwrap(),
            b"\x1b[?2026h\x1b[27m\x1b[39m\x1b[2;3H\x1b[48;2;12;34;56mT\x1b[48;5;17m \x1b[38;5;4m\x1b[48;2;67;89;123m\x1b[7m\x1b[4;2H\x1b[?2026l"
        );
    }

    #[test]
    fn edits_and_selects_only_the_requested_slots_without_replies() {
        let output = TmuxOutput::new(ImageId::new(42).unwrap(), LIMIT);
        for (slot, append, header, tail) in [
            (Slot::Second, true, "a=f,t=d,f=100,i=42,X=1,q=2,m=0;", 2),
            (Slot::First, false, "a=f,t=d,f=100,i=42,r=1,X=1,q=2,m=0;", 1),
            (
                Slot::Second,
                false,
                "a=f,t=d,f=100,i=42,r=2,X=1,q=2,m=0;",
                2,
            ),
        ] {
            let frame = output.prepare_frame(png(), slot, append).unwrap();
            assert!(frame.is_image_only());
            let bytes = std::str::from_utf8(frame.bytes()).unwrap();
            assert!(bytes.starts_with(&format!("\x1bPtmux;\x1b\x1b_G{header}")));
            assert!(!bytes.contains("a=a"));
            let select = output.select_frame(slot).unwrap();
            assert!(select.is_image_only());
            assert_eq!(
                select.bytes(),
                format!("\x1bPtmux;\x1b\x1b_Ga=a,i=42,s=1,c={tail},q=2\x1b\x1b\\\x1b\\").as_bytes()
            );
        }
        let pack = std::path::Path::new("/tmp/frames.bin");
        let range = FilePng::new(pack, 1024, 1_500_000).unwrap();
        let frame = output
            .prepare_file_frame(range, Slot::First, false)
            .unwrap();
        assert!(frame.is_image_only());
        assert_eq!(
            frame.bytes(),
            b"\x1bPtmux;\x1b\x1b_Ga=f,i=42,r=1,X=1,q=2,f=100,t=f,O=1024,S=1500000;L3RtcC9mcmFtZXMuYmlu\x1b\x1b\\\x1b\\"
        );
        assert!(matches!(
            output.prepare_file_frame(range, Slot::First, true),
            Err(Error::InvalidState)
        ));
        assert!(matches!(
            output.prepare_frame(png(), Slot::First, true),
            Err(Error::InvalidState)
        ));
        assert_eq!(
            output.delete().unwrap(),
            b"\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=42,q=2\x1b\x1b\\\x1b\\"
        );
    }
}
