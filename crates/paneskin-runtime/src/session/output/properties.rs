use super::*;
use crate::graphics::{Encoder, HeaderCheckedPng, ImageId, Transaction, Transport};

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
    let request = EncodedRequest::quiet(Transaction::raw(bytes), id, false);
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

#[test]
fn grid_updates_get_a_fresh_write_after_an_upload() {
    let id = ImageId::new(42).unwrap();
    let grid = b"\x1b[?2026h\x1b[49m\x1b[2;2H\x1b[2X\x1b[49m\x1b[15;21H\x1b[?2026l";
    // Vary the preceding upload length so every byte of the erase, including
    // both markers and the restoring CUP, falls on the write boundary.
    for len in (WRITE_BYTES - grid.len()..=WRITE_BYTES).chain([1, 128, 4096]) {
        let prefix = vec![b'x'; len];
        for resize in [false, true] {
            let bytes = [prefix.as_slice(), grid].concat();
            let mut writer = TransactionWriter::default();
            let token = RequestToken {
                generation: 2,
                sequence: 1,
            };
            writer
                .submit(
                    EncodedRequest::quiet(Transaction::raw(bytes), id, false),
                    token,
                )
                .unwrap();
            let first = writer.write_once(
                |part| {
                    assert_eq!(part.len(), len, "upload length={len}");
                    assert_eq!(part, prefix);
                    Ok(part.len())
                },
                |_| {},
            );
            assert!(matches!(first, Outcome::Pending));
            if resize {
                assert!(matches!(writer.revoke(2), Revocation::Finishing));
                writer.discard_revoked_grid();
            }
            let mut sent = Vec::new();
            let last =
                writer.write_once(|part| Ok(part.len()), |part| sent.extend_from_slice(part));
            assert!(matches!(last, Outcome::Sent(op) if op.stale == resize));
            assert_eq!(sent, if resize { &[][..] } else { grid.as_slice() });
        }
    }
}

#[test]
fn a_short_write_cannot_skip_the_next_complete_anchor_checkpoint() {
    let first = "\x1b[?2026h\x1b[10;11H\u{10eeee}ff\x1b[39m\x1b[55;131f";
    let second = "\x1b[11;11Hq\x1b[55;131f";
    let last = "\x1b[12;11Hr\x1b[55;131H\x1b[?2026l";
    let wire = [first, second, last].concat();
    let mut start = 0;
    for group in [first, second, last] {
        for cut in start..start + group.len() {
            assert_eq!(
                write_slice(wire.as_bytes(), cut),
                &wire.as_bytes()[cut..start + group.len()]
            );
        }
        start += group.len();
    }
}

#[test]
fn printing_at_the_anchor_still_requires_restoration_on_cancel() {
    let mut grid = *b"\x1b[?2026h\x1b[2;5HAB\x1b[2;5H\x1b[?2026l";
    let cut = b"\x1b[?2026h\x1b[2;5H".len();
    let mut before = grid;
    let end = discard_grid(&mut before, cut);
    assert_eq!(&before[cut..end], UPDATE_END);
    let end = discard_grid(&mut grid, cut + 1);
    assert_eq!(&grid[cut + 1..end], b"\x1b[2;5H\x1b[?2026l");
}

#[test]
fn revoked_cells_drop_whole_style_runs_and_erase_backgrounds() {
    let prefix = b"\x1b[?2026h\x1b[2;5H";
    let styles = b"\x1b[22m\x1b[1m\x1b[27m\x1b[38;2;201;202;203m\x1b[48;2;200;201;202m";
    let restore = b"\x1b[22m\x1b[7m\x1b[31m\x1b[44m\x1b[1;1H\x1b[?2026l";
    for cell in [b"A".as_slice(), b"\x1b[X"] {
        let edit = [styles.as_slice(), cell, b"\x1b[3;5H"].concat();
        let wire = [prefix.as_slice(), &edit.repeat(64), restore].concat();
        for split in 0..=styles.len() {
            let cut = prefix.len() + split;
            let mut bytes = wire.clone();
            let end = discard_grid(&mut bytes, cut);
            let split_sgr = if split == 0 || styles[split - 1] == b'm' {
                &[][..]
            } else {
                &styles[split..=split + styles[split..].iter().position(|&b| b == b'm').unwrap()]
            };
            assert_eq!(
                &bytes[cut..end],
                [split_sgr, restore].concat(),
                "split {split}"
            );
        }
    }
}

#[test]
fn revocation_omits_unstarted_glyph_colors_but_finishes_split_sgr_and_restore_controls() {
    let prefix = b"\x1b[?2026h\x1b[2;5H";
    let color = b"\x1b[22;1;38;2;211;212;213m";
    let restore = b"\x1b[22m\x1b[7m\x1b[31m\x1b[44m\x1b[1;1H\x1b[?2026l";
    let edit = [color.as_slice(), b"X"].concat();
    let wire = [prefix.as_slice(), &edit.repeat(64), restore].concat();
    for accepted in 0..=color.len() {
        let cut = prefix.len() + accepted;
        let mut bytes = wire.clone();
        let end = discard_grid(&mut bytes, cut);
        let rest = if accepted == 0 {
            &[][..]
        } else {
            &color[accepted..]
        };
        assert_eq!(&bytes[cut..end], [rest, restore].concat());
        for next in cut..end {
            let mut repeated = bytes[..end].to_vec();
            assert_eq!(discard_grid(&mut repeated, next), end);
            assert_eq!(repeated, bytes[..end]);
        }
    }
}

#[test]
fn private_grid_waits_for_its_own_write_and_cancels_at_every_prefix() {
    // The payload is opaque to the writer. The deletion remains independent.
    for grid in [
        b"\x1b[=1;7;23;80;24;2;9;2+!!//g",
        b"\x1b[=1;7;23;80;24;2;9;2+!!//r",
    ] {
        let deletion = b"\x1bPtmux;\x1b\x1b_Ga=d,d=I,i=42,q=2\x1b\x1b\\\x1b\\";
        for offset in (WRITE_BYTES - grid.len()..=WRITE_BYTES + grid.len()).chain([1, 2]) {
            let upload = vec![b'x'; offset];
            let bytes = [&upload[..], grid, deletion].concat();
            let first = write_slice(&bytes, 0);
            assert_eq!(first.len(), offset.min(WRITE_BYTES), "upload={offset}");
            assert_eq!(first, &upload[..first.len()]);
            if offset > WRITE_BYTES {
                assert_eq!(write_slice(&bytes, WRITE_BYTES), &upload[WRITE_BYTES..]);
            }
            for cut in [0, offset - 1].into_iter().chain(offset..=bytes.len()) {
                let mut cancelled = bytes.clone();
                let end = discard_grid(&mut cancelled, cut);
                cancelled.truncate(end);
                assert_eq!(&cancelled[..cut], &bytes[..cut]);
                let part = cut.saturating_sub(offset);
                let expected = match part {
                    0 => [&upload[..], deletion].concat(),
                    n if n < grid.len() => {
                        let tail = match n {
                            1 => b"[=~".as_slice(),
                            2 => b"=~",
                            _ => b"~",
                        };
                        [&bytes[..cut], tail, deletion].concat()
                    }
                    _ => bytes.clone(),
                };
                assert_eq!(cancelled, expected, "upload={offset}, cut={cut}");
                let kept = discard_grid(&mut cancelled, cut);
                assert_eq!(&cancelled[..kept], expected);
            }
        }
    }
}

// Feed the same accepted prefixes to an encoded request and an unclassified
// copy. The latter must always use the full grid and checkpoint scanner.
fn compare_writes(request: EncodedRequest, image_only: bool, revoke: bool) {
    let original = request.transaction().bytes().to_vec();
    assert_eq!(request.transaction().is_image_only(), image_only);
    let reference = EncodedRequest::quiet(
        Transaction::raw(original.clone()),
        ImageId::new(7).unwrap(),
        false,
    );
    assert!(!reference.transaction().is_image_only());
    let token = RequestToken {
        generation: 3,
        sequence: 4,
    };
    let drain = |request| {
        let mut writer = TransactionWriter::default();
        writer.submit(request, token).unwrap();
        let mut wire = Vec::new();
        let mut attempts = Vec::new();
        let mut observed = Vec::new();
        for attempt in 0.. {
            let result = writer.write_once(
                |part| {
                    assert!(part.len() <= WRITE_BYTES);
                    // Record even blocked attempts at the accepted prefix.
                    attempts.push((wire.len(), part.to_vec()));
                    match attempt {
                        0 | 3 => return Err(io::ErrorKind::WouldBlock.into()),
                        1 | 4 => return Err(io::ErrorKind::Interrupted.into()),
                        _ => {}
                    }
                    let count = part.len().min(match attempt {
                        2 => 1,
                        5 => 513,
                        6 => WRITE_BYTES - 1,
                        _ => WRITE_BYTES,
                    });
                    wire.extend_from_slice(&part[..count]);
                    Ok(count)
                },
                |part| observed.extend_from_slice(part),
            );
            if attempt < 2 {
                assert!(!writer.is_started());
            }
            if attempt == 2 && revoke {
                assert!(matches!(writer.revoke(3), Revocation::Finishing));
                assert_eq!(
                    writer.discard_unstarted_grid(),
                    grid::start(&original).is_some_and(|start| start >= wire.len())
                );
                writer.discard_revoked_grid();
            }
            match result {
                Outcome::Pending => continue,
                Outcome::Sent(op) => {
                    assert_eq!(
                        op,
                        Operation {
                            token,
                            stale: revoke
                        }
                    );
                    break;
                }
                _ => panic!("unexpected writer outcome {result:?}"),
            }
        }
        assert_eq!(observed, wire);
        assert!(!writer.has_pending());
        (wire, attempts)
    };
    let actual = drain(request);
    assert_eq!(actual, drain(reference));
    if image_only || !revoke {
        assert_eq!(actual.0, original);
    }
}

#[test]
fn image_writes_match_scanning_with_short_writes_interrupts_and_revocation() {
    use crate::graphics::{FilePng, Image, ImageKind, PlacementId};
    let id = ImageId::new(7).unwrap();
    let probe = include_bytes!("../../../../../tests/fixtures/graphics/red.png");
    let mut data = probe.to_vec();
    data.resize(3 * WRITE_BYTES, 0xff);
    let png = HeaderCheckedPng::new(&data).unwrap();
    let file = FilePng::new(std::path::Path::new("/frames.bin"), 4096, data.len() as u64).unwrap();
    let probe = HeaderCheckedPng::new(probe).unwrap();
    for revoke in [false, true] {
        let encoder = Encoder::new(Transport::Direct, MAX_TRANSACTION_BYTES).unwrap();
        for from_file in [false, true] {
            let mut image = Image::from_uploaded(
                id,
                PlacementId::new(1).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            let prepared = if from_file {
                image.stage_file_frame(&encoder, png, file)
            } else {
                image.stage_frame(&encoder, png)
            }
            .unwrap();
            let request = prepared
                .into_request()
                .1
                .with_barrier(&encoder, id, probe)
                .unwrap();
            compare_writes(request, true, revoke);
        }
        let tmux = Encoder::new(Transport::Tmux, MAX_TRANSACTION_BYTES).unwrap();
        for upload in [
            tmux.virtual_upload(id, 5, 2, png).unwrap(),
            tmux.virtual_upload_file(id, 5, 2, file).unwrap(),
        ] {
            compare_writes(EncodedRequest::quiet(upload, id, false), true, revoke);
        }
    }
}

#[test]
fn mixing_text_or_grid_edits_cannot_inherit_an_image_shortcut() {
    let id = ImageId::new(7).unwrap();
    let png = HeaderCheckedPng::new(include_bytes!(
        "../../../../../tests/fixtures/graphics/red.png"
    ))
    .unwrap();
    let direct = Encoder::new(Transport::Direct, MAX_TRANSACTION_BYTES).unwrap();
    let tmux = Encoder::new(Transport::Tmux, MAX_TRANSACTION_BYTES).unwrap();
    let grid = b"\x1b[?2026h\x1b[2;2Habc\x1b[1;1f\x1b[3;2Hxyz\x1b[1;1H\x1b[?2026l";
    for revoke in [false, true] {
        let text = direct
            .query(id, png)
            .unwrap()
            .with_owned_text(&direct, grid.to_vec(), false)
            .unwrap()
            .with_barrier(&direct, id, png)
            .unwrap();
        compare_writes(text, false, revoke);
        for edit in [grid.as_slice(), b"\x1b[=1;7;23;80;24;2;9;2+!!//g"] {
            let mut mixed = tmux.virtual_upload(id, 5, 2, png).unwrap();
            mixed.bytes_mut().extend_from_slice(edit);
            compare_writes(EncodedRequest::quiet(mixed, id, false), false, revoke);
        }
    }
    let unexpected = direct.control("a=a\x1b[1;1f\x1b[2;2H").unwrap();
    assert!(!unexpected.is_image_only());
}
