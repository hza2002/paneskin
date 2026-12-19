//! Deterministic work limits. The allocator belongs only to this test binary.
#![cfg(feature = "graphics-lab")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Duration;

use paneskin_runtime::graphics::input::{INPUT_BATCH_BYTES, ReplyStream};

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct CountingAllocator;

fn count() {
    // Const, non-dropping TLS keeps other test threads out of the measurement.
    let _ = CALLS.try_with(|calls| calls.set(calls.get().saturating_add(1)));
}

// SAFETY: counting never allocates or panics. All operations delegate to
// System with the caller's original pointer, layout and size.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller supplied a valid nonzero layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller supplied a valid nonzero layout.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        // SAFETY: ptr belongs to System and the layout and new size are unchanged.
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr belongs to System with this same layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn allocations(run: impl FnOnce()) -> usize {
    CALLS.set(0);
    run();
    CALLS.get()
}

#[test]
fn input_work_scales_with_fragments_without_allocating() {
    let text = vec![b'x'; 2 * INPUT_BATCH_BYTES];
    let paste = [b"\x1b[200~".as_slice(), &text, b"\x1b[201~"].concat();
    for (input, prefix_cost) in [(&text, 0), (&paste, 1)] {
        for width in [1, 257, INPUT_BATCH_BYTES] {
            let mut stream = ReplyStream::default();
            let mut forwarded = 0;
            let mut calls = 0;
            let allocs = allocations(|| {
                for chunk in input.chunks(width) {
                    let used = stream.advance(
                        chunk,
                        Duration::ZERO,
                        true,
                        |_| panic!("ordinary input must not produce a graphics reply"),
                        |bytes| {
                            assert_eq!(bytes, &input[forwarded..forwarded + bytes.len()]);
                            forwarded += bytes.len();
                            calls += 1;
                        },
                    );
                    assert_eq!(used, chunk.len());
                }
            });
            assert_eq!(forwarded, input.len());
            let fragments = input.len().div_ceil(width);
            eprintln!("{fragments} fragments, {calls} forwards, {allocs} allocations");
            assert_eq!(allocs, 0, "fragment width {width}");
            // A possible graphics prefix at paste start can split one batch.
            assert!(
                calls <= fragments + prefix_cost,
                "{calls} callbacks at width {width}"
            );
        }
    }
}

#[cfg(feature = "inline-chunk-headers")]
#[test]
fn frame_upload_allocations_do_not_grow_with_chunk_count() {
    use paneskin_runtime::graphics::{
        Encoder, HeaderCheckedPng, Image, ImageId, ImageKind, PlacementId, Transport,
    };

    // Only the header is used by the encoder. Never submit these synthetic bytes.
    let mut bytes = include_bytes!("../../../tests/fixtures/graphics/red.png").to_vec();
    bytes.resize(64 * 3072, 0);
    for transport in [Transport::Direct, Transport::Tmux] {
        let encoder = Encoder::new(transport, 1024 * 1024).unwrap();
        let calls = [1, 2, 64].map(|chunks| {
            let png = HeaderCheckedPng::new(&bytes[..chunks * 3072]).unwrap();
            let mut image = Image::from_uploaded(
                ImageId::new(7).unwrap(),
                PlacementId::new(9).unwrap(),
                png.size(),
                ImageKind::Animated,
            );
            allocations(|| {
                let frame = image.stage_frame(&encoder, png).unwrap();
                assert!(frame.transaction().bytes().len() > chunks * 4096);
            })
        });
        eprintln!("{transport:?} allocations for 1, 2 and 64 chunks: {calls:?}");
        // One controls string and one wire buffer for the entire edit.
        assert!(calls.iter().all(|&n| n <= 2), "{transport:?} {calls:?}");
    }
}
