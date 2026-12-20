//! Pane-local Kitty Unicode placeholder glyphs. The caller owns the cursor,
//! foreground color (low 24 bits of the ID) and restoration of cell styles.
use super::{Error, ImageId};
use std::num::NonZeroU16;

/// A terminal must allocate exactly one cell for this base character.
pub const GLYPH: char = '\u{10eeee}';

pub(crate) fn first_cell(image: ImageId, index: u16) -> Result<[char; 4], Error> {
    let row = *MARKS
        .get(usize::from(index))
        .ok_or(Error::InvalidGeometry)?;
    let [high, ..] = image.get().to_be_bytes();
    Ok([GLYPH, row, MARKS[0], MARKS[usize::from(high)]])
}

/// One row starting at image column zero. A row can be emitted independently
/// on resize or redraw. Subsequent cells inherit the image row and high ID.
pub fn row(image: ImageId, index: u16, columns: NonZeroU16) -> Result<String, Error> {
    let first = first_cell(image, index)?;
    let rest = usize::from(columns.get() - 1);
    let prefix: usize = first.iter().map(|c| c.len_utf8()).sum();
    let mut cells = String::with_capacity(prefix + rest * GLYPH.len_utf8());
    cells.extend(first);
    cells.extend(std::iter::repeat_n(GLYPH, rest));
    Ok(cells)
}

/// Zero-width marks in protocol order, used for row, column and image ID.
// From Kitty's rowcolumn-diacritics.txt:
// https://sw.kovidgoyal.net/kitty/_downloads/f0a0de9ec8d9ff4456206db8e0814937/rowcolumn-diacritics.txt
// Expand contiguous code points at compile time to keep row and ID lookup constant-time.
pub const MARKS: &[char] = &{
    let ranges = [
        (0x0305, 0x0305),
        (0x030D, 0x030E),
        (0x0310, 0x0310),
        (0x0312, 0x0312),
        (0x033D, 0x033F),
        (0x0346, 0x0346),
        (0x034A, 0x034C),
        (0x0350, 0x0352),
        (0x0357, 0x0357),
        (0x035B, 0x035B),
        (0x0363, 0x036F),
        (0x0483, 0x0487),
        (0x0592, 0x0595),
        (0x0597, 0x0599),
        (0x059C, 0x05A1),
        (0x05A8, 0x05A9),
        (0x05AB, 0x05AC),
        (0x05AF, 0x05AF),
        (0x05C4, 0x05C4),
        (0x0610, 0x0617),
        (0x0657, 0x065B),
        (0x065D, 0x065E),
        (0x06D6, 0x06DC),
        (0x06DF, 0x06E2),
        (0x06E4, 0x06E4),
        (0x06E7, 0x06E8),
        (0x06EB, 0x06EC),
        (0x0730, 0x0730),
        (0x0732, 0x0733),
        (0x0735, 0x0736),
        (0x073A, 0x073A),
        (0x073D, 0x073D),
        (0x073F, 0x0741),
        (0x0743, 0x0743),
        (0x0745, 0x0745),
        (0x0747, 0x0747),
        (0x0749, 0x074A),
        (0x07EB, 0x07F1),
        (0x07F3, 0x07F3),
        (0x0816, 0x0819),
        (0x081B, 0x0823),
        (0x0825, 0x0827),
        (0x0829, 0x082D),
        (0x0951, 0x0951),
        (0x0953, 0x0954),
        (0x0F82, 0x0F83),
        (0x0F86, 0x0F87),
        (0x135D, 0x135F),
        (0x17DD, 0x17DD),
        (0x193A, 0x193A),
        (0x1A17, 0x1A17),
        (0x1A75, 0x1A7C),
        (0x1B6B, 0x1B6B),
        (0x1B6D, 0x1B73),
        (0x1CD0, 0x1CD2),
        (0x1CDA, 0x1CDB),
        (0x1CE0, 0x1CE0),
        (0x1DC0, 0x1DC1),
        (0x1DC3, 0x1DC9),
        (0x1DCB, 0x1DCC),
        (0x1DD1, 0x1DE6),
        (0x1DFE, 0x1DFE),
        (0x20D0, 0x20D1),
        (0x20D4, 0x20D7),
        (0x20DB, 0x20DC),
        (0x20E1, 0x20E1),
        (0x20E7, 0x20E7),
        (0x20E9, 0x20E9),
        (0x20F0, 0x20F0),
        (0x2CEF, 0x2CF1),
        (0x2DE0, 0x2DFF),
        (0xA66F, 0xA66F),
        (0xA67C, 0xA67D),
        (0xA6F0, 0xA6F1),
        (0xA8E0, 0xA8F1),
        (0xAAB0, 0xAAB0),
        (0xAAB2, 0xAAB3),
        (0xAAB7, 0xAAB8),
        (0xAABE, 0xAABF),
        (0xAAC1, 0xAAC1),
        (0xFE20, 0xFE26),
        (0x10A0F, 0x10A0F),
        (0x10A38, 0x10A38),
        (0x1D185, 0x1D189),
        (0x1D1AA, 0x1D1AD),
        (0x1D242, 0x1D244),
    ];
    let mut marks = ['\0'; 297];
    let mut index = 0;
    let mut range = 0;
    while range < ranges.len() {
        let (mut code, end) = ranges[range];
        while code <= end {
            marks[index] = char::from_u32(code).unwrap();
            index += 1;
            code += 1;
        }
        range += 1;
    }
    assert!(index == marks.len());
    marks
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_ids_with_the_same_rgb_have_distinct_first_cells() {
        let mut cells = std::collections::HashSet::new();
        for high in u8::MIN..=u8::MAX {
            let id = ImageId::new(u32::from_be_bytes([high, 1, 2, 3])).unwrap();
            let first = row(id, 0, NonZeroU16::MIN).unwrap();
            assert!(cells.insert(first), "duplicate high byte {high}");
        }
    }

    #[test]
    fn row_carries_full_id_and_advances_columns() {
        assert!(MARKS.windows(2).all(|pair| pair[0] < pair[1]));
        for high in 0..=u8::MAX {
            let id = ImageId::new((u32::from(high) << 24) | 1).unwrap();
            for (index, &mark) in MARKS.iter().enumerate() {
                let cells = row(id, index as u16, NonZeroU16::MIN).unwrap();
                assert!(
                    cells
                        .chars()
                        .eq(['\u{10eeee}', mark, MARKS[0], MARKS[usize::from(high)]])
                );
            }
        }
        let id = ImageId::new(0x0201_0203).unwrap();
        assert_eq!(
            row(id, 1, NonZeroU16::new(3).unwrap()).unwrap(),
            "\u{10eeee}\u{030d}\u{0305}\u{030e}\u{10eeee}\u{10eeee}"
        );
        assert_eq!(
            row(id, MARKS.len() as u16, NonZeroU16::MIN),
            Err(Error::InvalidGeometry)
        );
    }
}
