use super::*;
use crate::graphics::{Encoder, HeaderCheckedPng, ImageId, Transport};

#[test]
fn resize_finishes_a_started_upload_without_starting_grid_edits() {
    let id = ImageId::new(42).unwrap();
    let png = HeaderCheckedPng::new(include_bytes!(
        "../../../../../tests/fixtures/graphics/red.png"
    ))
    .unwrap();
    let upload = Encoder::new(Transport::Tmux, 8192)
        .unwrap()
        .virtual_upload(id, 3, 1, png)
        .unwrap();
    let grid = b"\x1b[?2026h\x1b[2;5H\x1b[3X\x1b[1;1H\x1b[?2026l";
    for cut in 1..=upload.bytes().len() {
        let sent = revoke_after(id, [upload.bytes(), grid].concat(), cut);
        assert_eq!(sent, upload.bytes(), "cut={cut}");
    }
}

fn revoke_after(id: ImageId, bytes: Vec<u8>, cut: usize) -> Vec<u8> {
    let request = EncodedRequest::quiet(bytes, id, false);
    let mut writer = TransactionWriter::default();
    writer
        .submit(
            request,
            RequestToken {
                generation: 3,
                sequence: 1,
            },
        )
        .unwrap();
    let mut sent = Vec::new();
    assert!(matches!(
        writer.write_once(|_| Ok(cut), |b| sent.extend_from_slice(b)),
        Outcome::Pending
    ));
    assert!(matches!(writer.revoke(3), Revocation::Finishing));
    writer.discard_revoked_grid();
    let outcome = writer.write_once(|b| Ok(b.len()), |b| sent.extend_from_slice(b));
    assert!(matches!(outcome,Outcome::Sent(operation) if operation.stale));
    sent
}

#[test]
fn revocation_only_completes_the_current_scalar_and_restores_the_cursor() {
    let id = ImageId::new(42).unwrap();
    let start = "\x1b[?2026h";
    let move_to = "\x1b[2;5H";
    let restore = "\x1b[1;1H\x1b[?2026l";
    for glyph in ['A', 'é', '▐', '\u{10eeee}'] {
        let grid = format!("{start}{move_to}{glyph}Z{restore}");
        for offset in 1..move_to.len() {
            let sent = revoke_after(id, grid.as_bytes().to_vec(), start.len() + offset);
            assert_eq!(
                sent,
                format!("{start}{}\x18\x1b[?2026l", &move_to[..offset]).as_bytes()
            );
        }
        for offset in 0..=glyph.len_utf8() {
            let cut = start.len() + move_to.len() + offset;
            let sent = revoke_after(id, grid.as_bytes().to_vec(), cut);
            let completed = if offset == 0 {
                String::new()
            } else {
                glyph.to_string()
            };
            assert_eq!(
                sent,
                format!("{start}{move_to}{completed}{restore}").as_bytes()
            );
        }
    }
}
