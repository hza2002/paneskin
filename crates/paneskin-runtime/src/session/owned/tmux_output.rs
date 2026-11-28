//! Prepare tmux pane-local graphics without terminal replies.
//!
//! The session owns admission and cell provenance. These methods do not write
//! output or commit state. The caller must serialize their bytes with application
//! output and hold the image lease until output using its ID has drained.

use std::fmt::Write as _;
use std::num::NonZeroU16;

use super::super::owned_trust::{Anchor, Rendition};
use crate::graphics::{Encoder, Error, HeaderCheckedPng, ImageId, Slot, Transport, placeholder};
use crate::presentation::CellRegion;

pub(super) struct TmuxOutput {
    id: ImageId,
    encoder: Encoder,
    limit: usize,
}

impl TmuxOutput {
    pub fn new(id: ImageId, limit: usize) -> Self {
        Self {
            id,
            encoder: Encoder::new(Transport::Tmux, limit).expect("nonzero writer limit"),
            limit,
        }
    }

    /// Upload a fresh root frame for all clients. Slot two must be allocated
    /// again after this operation. Existing placeholders need not be rewritten.
    pub fn upload(&self, region: CellRegion, png: HeaderCheckedPng<'_>) -> Result<Vec<u8>, Error> {
        Ok(self
            .encoder
            .virtual_upload(self.id, region.width, region.height, png)?
            .bytes()
            .to_vec())
    }

    /// Place an overlay and restore every component this operation changes.
    /// A fully proved pen permits a neutral SGR reset. An opaque overlay can
    /// keep inherited attributes and change only the known foreground.
    pub fn overlay_initial(
        &self,
        region: CellRegion,
        png: HeaderCheckedPng<'_>,
        anchor: Anchor,
        rendition: Rendition,
        neutral_pen: bool,
    ) -> Result<Vec<u8>, Error> {
        let mut bytes = self.upload(region, png)?;
        let cells = self.placement_bytes(region, anchor, rendition, neutral_pen)?;
        if cells.len() > self.limit - bytes.len() {
            return Err(Error::TransactionTooLarge);
        }
        bytes.extend(cells);
        Ok(bytes)
    }

    /// Edit only the noncurrent frame, then select it. The caller owns slot
    /// state and must mark the frame current only after complete submission.
    pub fn frame(
        &self,
        png: HeaderCheckedPng<'_>,
        destination: Slot,
        append: bool,
    ) -> Result<Vec<u8>, Error> {
        let id = self.id.get();
        let slot = match destination {
            Slot::First if append => return Err(Error::InvalidState),
            Slot::First => 1,
            Slot::Second => 2,
        };
        let controls = if append {
            format!("a=f,t=d,f=100,i={id},X=1,q=2")
        } else {
            format!("a=f,t=d,f=100,i={id},r={slot},X=1,q=2")
        };
        let transfer = self.encoder.transfer(&controls, true, png)?;
        let select = self
            .encoder
            .control(&format!("a=a,i={id},s=1,c={slot},q=2"))?;
        if select.bytes().len() > self.limit - transfer.bytes().len() {
            return Err(Error::TransactionTooLarge);
        }
        let mut bytes = transfer.bytes().to_vec();
        bytes.extend_from_slice(select.bytes());
        Ok(bytes)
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
        self.placement_bytes(region, anchor, rendition, false)
    }

    fn placement_bytes(
        &self,
        region: CellRegion,
        anchor: Anchor,
        rendition: Rendition,
        default_cells: bool,
    ) -> Result<Vec<u8>, Error> {
        let rows = self.rows(region)?;
        let columns = NonZeroU16::new(region.width).ok_or(Error::InvalidGeometry)?;
        let [_, r, g, b] = self.id.get().to_be_bytes();
        // One row serves as the bound for the rest. Row mark byte lengths may
        // vary by at most three more bytes in UTF-8.
        let first = placeholder::row(self.id, 0, columns)?;
        if (first.len() + 24) * usize::from(region.height) > self.limit {
            return Err(Error::TransactionTooLarge);
        }
        let mut output = String::from("\x1b[?2026h");
        if default_cells {
            // Inverse and a nondefault cursor background would otherwise
            // show through a transparent image instead of the pane backdrop.
            output.push_str("\x1b[0m");
        }
        write!(output, "\x1b[38;2;{r};{g};{b}m").expect("String writes succeed");
        for row in rows {
            cup(&mut output, row, region.column);
            output.push_str(&placeholder::row(self.id, row - region.row, columns)?);
        }
        if default_cells {
            rendition.restore(&mut output);
        } else {
            rendition.restore_fg(&mut output);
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
        let mut output = String::from("\x1b[?2026h\x1b[49m");
        for row in self.rows(region)? {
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
            .bytes()
            .to_vec())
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
        placeholder::row(self.id, region.height - 1, NonZeroU16::MIN)?;
        Ok(region.row..bottom)
    }

    fn finish(&self, mut output: String, anchor: Anchor) -> Result<Vec<u8>, Error> {
        cup(&mut output, anchor.row, anchor.column);
        output.push_str("\x1b[?2026l");
        if output.len() > self.limit {
            return Err(Error::TransactionTooLarge);
        }
        Ok(output.into_bytes())
    }
}

fn cup(output: &mut String, row: u16, column: u16) {
    write!(
        output,
        "\x1b[{};{}H",
        u32::from(row) + 1,
        u32::from(column) + 1
    )
    .expect("String writes succeed");
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 256 * 1024;

    fn png() -> HeaderCheckedPng<'static> {
        HeaderCheckedPng::new(include_bytes!(
            "../../../../../tests/fixtures/graphics/red.png"
        ))
        .unwrap()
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
        let initial = output
            .overlay_initial(region, png(), anchor, Rendition::default(), true)
            .unwrap();
        let upload = output.upload(region, png()).unwrap();
        assert!(initial.starts_with(&upload));
        assert_eq!(
            &initial[upload.len()..],
            concat!(
                "\x1b[?2026h\x1b[0m\x1b[38;2;1;2;3m",
                "\x1b[10;13H\u{10eeee}\u{0305}\u{0305}\u{030e}\u{10eeee}",
                "\x1b[11;13H\u{10eeee}\u{030d}\u{0305}\u{030e}\u{10eeee}",
                "\x1b[0m\x1b[3;4H\x1b[?2026l"
            )
            .as_bytes()
        );
        let opaque = output
            .overlay_initial(region, png(), anchor, Rendition::default(), false)
            .unwrap();
        assert!(opaque.starts_with(&upload));
        assert_eq!(&opaque[upload.len()..], placement);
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
            let bytes = String::from_utf8(output.frame(png(), slot, append).unwrap()).unwrap();
            assert!(bytes.starts_with(&format!("\x1bPtmux;\x1b\x1b_G{header}")));
            assert!(bytes.ends_with(&format!(
                "\x1bPtmux;\x1b\x1b_Ga=a,i=42,s=1,c={tail},q=2\x1b\x1b\\\x1b\\"
            )));
        }
        assert_eq!(
            output.frame(png(), Slot::First, true),
            Err(Error::InvalidState)
        );
        assert_eq!(
            output.delete().unwrap(),
            b"\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=42,q=2\x1b\x1b\\\x1b\\"
        );
    }
}
