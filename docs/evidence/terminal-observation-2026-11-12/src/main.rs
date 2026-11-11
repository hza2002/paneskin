//! Separate-process measurements of the exact private runtime source files.
//! Requested allocator bytes are not RSS; elapsed timings are observations.
use base64::Engine;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[allow(dead_code)]
#[path = "../../../../crates/paneskin-runtime/src/framing.rs"]
mod framing;
#[allow(dead_code)]
#[path = "../../../../crates/paneskin-runtime/src/observation.rs"]
mod observation;
use observation::TerminalObservation;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
struct Tracked;
unsafe impl GlobalAlloc for Tracked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let result = unsafe { System.realloc(pointer, layout, size) };
        if !result.is_null() {
            let live = if size >= layout.size() {
                LIVE.fetch_add(size - layout.size(), Ordering::Relaxed) + size - layout.size()
            } else {
                LIVE.fetch_sub(layout.size() - size, Ordering::Relaxed) - (layout.size() - size)
            };
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        result
    }
}
#[global_allocator]
static ALLOCATOR: Tracked = Tracked;

fn measure<T>(label: &str, operation: impl FnOnce() -> T) -> T {
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let start = Instant::now();
    let value = operation();
    let elapsed = start.elapsed().as_secs_f64() * 1_000_000.0;
    let retained = LIVE.load(Ordering::Relaxed) as i64 - base as i64;
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    println!(
        "{{\"case\":\"{label}\",\"elapsed_us\":{elapsed:.3},\"retained_delta\":{retained},\"peak_delta\":{peak}}}"
    );
    value
}
fn pair(rows: u16, columns: u16) -> [TerminalObservation; 2] {
    [
        TerminalObservation::new(rows, columns),
        TerminalObservation::new(rows, columns),
    ]
}
fn feed(models: &mut [TerminalObservation; 2], bytes: &[u8]) {
    for model in models.iter_mut() {
        model.advance(bytes);
    }
    std::hint::black_box(models);
}
fn release(models: [TerminalObservation; 2]) {
    let [received, committed] = models;
    measure("drop_received", || drop(received));
    measure("drop_committed", || drop(committed));
}

fn main() {
    println!(
        "{{\"measurement\":\"requested heap bytes, two models; not RSS or terminal latency\",\"build\":\"release recommended\"}}"
    );
    for (rows, columns) in [(30, 100), (40, 500)] {
        let mut models = measure("construct_pair", || pair(rows, columns));
        measure("enter_alternate_pair", || feed(&mut models, b"\x1b[?1049h"));
        measure("resize_capacity_pair", || {
            for _ in 0..20 {
                for model in &mut models {
                    model.resize(200, 100);
                    model.resize(40, 500);
                }
            }
        });
        release(models);
    }
    let chunk = [b'x'; 16 * 1024];
    for (name, prefix) in [
        ("osc_4MiB_pair", b"\x1b]2;".as_slice()),
        ("apc_4MiB_pair", b"\x1b_"),
        ("dcs_4MiB_pair", b"\x1bPq"),
    ] {
        let mut models = pair(40, 500);
        feed(&mut models, prefix);
        measure(name, || {
            for _ in 0..256 {
                feed(&mut models, &chunk);
            }
        });
        feed(&mut models, b"\x1b\\");
        release(models);
    }
    // Construct adversarial bytes before the measurement, not inside its heap count.
    let clear = b"\x1b[2J".repeat(4096);
    let reset = b"\x1bc".repeat(8192);
    let mut repeats = Vec::new();
    for _ in 0..64 {
        let start = repeats.len();
        repeats.extend_from_slice(&b"\x1b[256b".repeat(16));
        repeats.resize(start + 256, b' ');
    }
    for (name, input) in [
        ("clear_16KiB_pair", clear.as_slice()),
        ("reset_16KiB_pair", reset.as_slice()),
        ("repeat_16KiB_pair", repeats.as_slice()),
        ("broken_UTF8_repeat_pair", b"A\xc2\x1b[65535b"),
    ] {
        let mut models = pair(40, 500);
        feed(&mut models, b"A");
        measure(name, || feed(&mut models, input));
        release(models);
    }
    // Review-only source fixtures: input arrays are allocated before measurement.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../cli-observation-fixtures");
    for (app, name) in [
        ("claude", "main-resize-exit"),
        ("codex", "main-menu-resize-exit"),
    ] {
        let source = std::fs::read(root.join(app).join(format!("{name}.events.json"))).unwrap();
        let events: Vec<serde_json::Value> = serde_json::from_slice(&source).unwrap();
        let data: Vec<(u16, u16, Vec<u8>)> = events
            .iter()
            .map(|event| {
                if event["kind"] == "resize" {
                    (
                        event["rows"].as_u64().unwrap() as u16,
                        event["columns"].as_u64().unwrap() as u16,
                        vec![],
                    )
                } else {
                    (
                        0,
                        0,
                        base64::engine::general_purpose::STANDARD
                            .decode(event["base64"].as_str().unwrap())
                            .unwrap(),
                    )
                }
            })
            .collect();
        let mut models = pair(data[0].0, data[0].1);
        measure(name, || {
            for (rows, columns, bytes) in &data[1..] {
                if *rows != 0 {
                    for model in &mut models {
                        model.resize(*rows, *columns);
                    }
                } else {
                    feed(&mut models, bytes);
                }
            }
        });
        release(models);
    }
}
