use avt::{Observation, Observer, Operation, Terminal};
use std::alloc::{GlobalAlloc, Layout, System};
use std::num::NonZeroU16 as Nz;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
struct Track;
unsafe impl GlobalAlloc for Track {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let n = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(n, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            let live = if n >= l.size() {
                LIVE.fetch_add(n - l.size(), Ordering::Relaxed) + n - l.size()
            } else {
                LIVE.fetch_sub(l.size() - n, Ordering::Relaxed) - (l.size() - n)
            };
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        q
    }
}
#[global_allocator]
static ALLOC: Track = Track;

fn snap(t: &Terminal) -> String {
    format!(
        "screen={:?} cursor={:?} rows={:?}",
        t.cursor_position().screen,
        t.cursor().position(),
        t.screen()
            .visible_lines()
            .map(|l| l.text())
            .collect::<Vec<_>>()
    )
}
fn vt(rows: u16, cols: u16) -> vt100::Parser {
    vt100::Parser::new(Nz::new(rows).unwrap(), Nz::new(cols).unwrap(), 0)
}
fn vsnap(t: &vt100::Parser) -> String {
    format!(
        "alt={} cursor={:?} content={:?}",
        t.screen().alternate_screen(),
        t.screen().cursor_position(),
        t.screen().contents()
    )
}
#[derive(Default)]
struct Trace {
    dirty: Vec<Range<usize>>,
    snapshots: Vec<String>,
    actions: Vec<String>,
}
impl Observer for Trace {
    type Output = ();
    fn dirty(&mut self, rows: Range<usize>) {
        self.dirty.push(rows);
    }
    fn after(&mut self, c: &mut Observation<'_>, o: &Operation<'_>) {
        self.actions.push(format!("{o:?}"));
        self.snapshots.push(snap(c.terminal()));
    }
    fn end(&mut self, _: &mut Observation<'_>) {}
}
fn memory(name: &str, op: impl FnOnce()) {
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    op();
    println!(
        "MEMORY {name} retained_delta={} peak_delta={}",
        LIVE.load(Ordering::Relaxed).saturating_sub(base),
        PEAK.load(Ordering::Relaxed).saturating_sub(base)
    );
}
fn main() {
    println!("VERSIONS avt=0.20.0 vt100=0.18.1 unicode_width=0.2.3; synthetic only");
    println!(
        "SIZE avt_cell={} vt100_cell={} avt_terminal={}",
        std::mem::size_of::<avt::Cell>(),
        std::mem::size_of::<vt100::Cell>(),
        std::mem::size_of::<Terminal>()
    );
    for (name, input) in [
        ("combining", "A\u{301}B"),
        ("cjk", "A中B"),
        ("zwj", "👩\u{200d}💻X"),
        ("variation", "✳\u{fe0f}B"),
    ] {
        let mut a = Terminal::new(20, 4).unwrap();
        a.feed(input);
        let mut v = vt(4, 20);
        v.process(input.as_bytes());
        println!(
            "UNICODE {name} avt={} cells={:?} vt100={}",
            snap(&a),
            a.screen()
                .line(0)
                .unwrap()
                .cells()
                .iter()
                .take(7)
                .map(|c| (c.char(), c.width()))
                .collect::<Vec<_>>(),
            vsnap(&v)
        );
    }
    let cases = [
        "A中B",
        "A\x1b[2;3HZZ",
        "A\x1b]2;title\x1b\\B",
        "A\x1b_Ga=t;ignored\x1b\\B",
        "A\x1bPqignored\x1b\\B",
        "A\x1b[?2026hB\x1b[?2026lC",
    ];
    for input in cases {
        let mut all = Terminal::new(12, 5).unwrap();
        all.feed(input);
        let expected = snap(&all);
        for split in (0..=input.len()).filter(|&n| input.is_char_boundary(n)) {
            let mut t = Terminal::new(12, 5).unwrap();
            t.feed(&input[..split]);
            t.feed(&input[split..]);
            assert_eq!(snap(&t), expected);
        }
        println!("SPLIT valid_utf8_boundaries input={input:?} avt={expected}");
    }
    for mode in [7, 1047, 1048, 1049, 2026] {
        let mut a = Terminal::new(12, 5).unwrap();
        let mut v = vt(5, 12);
        let prefix = "MAIN\x1b[2;3H";
        a.feed(prefix);
        v.process(prefix.as_bytes());
        let set = format!("\x1b[?{mode}h");
        a.feed(set.as_str());
        v.process(set.as_bytes());
        println!("MODE {mode} SET avt={} vt100={}", snap(&a), vsnap(&v));
        a.feed("X\x1b[4;6H");
        v.process(b"X\x1b[4;6H");
        let reset = format!("\x1b[?{mode}l");
        a.feed(reset.as_str());
        v.process(reset.as_bytes());
        println!("MODE {mode} RESET avt={} vt100={}", snap(&a), vsnap(&v));
    }
    for input in ["ABCDE", "\x1b[?7lABCDE"] {
        let mut a = Terminal::new(4, 3).unwrap();
        a.feed(input);
        println!("WRAP {input:?} {}", snap(&a));
    }
    for alt in [false, true] {
        let mut a = Terminal::new(8, 3).unwrap();
        let mut v = vt(3, 8);
        if alt {
            a.feed("\x1b[?1049h");
            v.process(b"\x1b[?1049h");
        }
        a.feed("ABCDEFGH1234");
        v.process(b"ABCDEFGH1234");
        println!(
            "RESIZE alt={alt} before avt={} vt100={}",
            snap(&a),
            vsnap(&v)
        );
        a.resize(4, 3);
        v.set_size(Nz::new(3).unwrap(), Nz::new(4).unwrap());
        println!(
            "RESIZE alt={alt} narrow avt={} vt100={}",
            snap(&a),
            vsnap(&v)
        );
        a.resize(8, 3);
        v.set_size(Nz::new(3).unwrap(), Nz::new(8).unwrap());
        println!("RESIZE alt={alt} wide avt={} vt100={}", snap(&a), vsnap(&v));
    }
    let mut a = Terminal::new(8, 3).unwrap();
    a.feed("X");
    let before = snap(&a);
    let mut trace = Trace::default();
    a.feed_with("\x1b[1;1HY\x1b[1;1HX", &mut trace);
    println!(
        "DAMAGE final_equal={} dirty={:?} intermediate={:?}",
        before == snap(&a),
        trace.dirty,
        trace.snapshots
    );
    let mut dirty = avt::observer::DirtyRows::new();
    a.feed_with("", &mut dirty);
    let rows = a.feed_with("\x1b[1;1HY\x1b[1;1HX", &mut dirty);
    println!("DIRTY_ROWS final_same={}", rows == [0]);
    let mut trace = Trace::default();
    a.feed_with("\x1b[?2026hINSIDE", &mut trace);
    println!("SYNC2026 actions={:?} model={}", trace.actions, snap(&a));
    let mut trace = Trace::default();
    a.feed_with("\x1b[?9999h\x1b_Ga=t;raw\x1b\\", &mut trace);
    println!("UNKNOWN_MODE_APC actions={:?}", trace.actions);
    let mut a = Terminal::new(500, 400).unwrap();
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    a.feed("\x1b[?1049h");
    println!(
        "AVT_ALT_INIT retained_delta={} peak_delta={}",
        LIVE.load(Ordering::Relaxed) - base,
        PEAK.load(Ordering::Relaxed) - base
    );
    drop(a);
    let base = LIVE.load(Ordering::Relaxed);
    let a = Terminal::new(500, 400).unwrap();
    println!("AVT_200K_MAIN_HEAP={}", LIVE.load(Ordering::Relaxed) - base);
    drop(a);
    let lines = "\r\n".repeat(8192);
    let mut a = Terminal::new(80, 24).unwrap();
    memory("avt_zero_history_16KiB_newlines_one_call", || {
        a.feed(lines.as_str())
    });
    let mut a = Terminal::new(80, 24).unwrap();
    memory("avt_zero_history_16KiB_newlines_char_calls", || {
        for ch in lines.chars() {
            a.feed(ch);
        }
    });
    let huge = "x".repeat(4 * 1024 * 1024);
    for prefix in ["\x1b]2;", "\x1b_", "\x1bPq"] {
        let mut a = Terminal::new(80, 24).unwrap();
        a.feed(prefix);
        memory(&format!("avt_unclosed_string_{prefix:?}"), || {
            a.feed(huge.as_str())
        });
    }
    let mut a = Terminal::new(500, 400).unwrap();
    memory("avt_zero_history_500cols_16KiB_newlines_one_call", || {
        a.feed(lines.as_str())
    });
    let mut a = Terminal::new(500, 400).unwrap();
    memory("avt_zero_history_500cols_16KiB_newlines_256B_calls", || {
        for chunk in lines.as_bytes().chunks(256) {
            a.feed(std::str::from_utf8(chunk).unwrap());
        }
    });
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut a = Terminal::new(500, 400).unwrap();
    let mut b = Terminal::new(500, 400).unwrap();
    let initial = LIVE.load(Ordering::Relaxed) - base;
    a.feed("\x1b[?1049h");
    b.feed("\x1b[?1049h");
    println!(
        "AVT_TWO_MODELS_200K_EACH retained={} initial={} peak={}",
        LIVE.load(Ordering::Relaxed) - base,
        initial,
        PEAK.load(Ordering::Relaxed) - base
    );
    drop((a, b));
    let marks = "\u{301}".repeat(100_000);
    let mut a = Terminal::new(80, 24).unwrap();
    a.feed("A");
    memory("avt_combining100K", || a.feed(marks.as_str()));
    println!("COMBINING100K cursor={:?}", a.cursor().position());
    println!("DONE no real-terminal equivalence or adapter recognition claim");
}
