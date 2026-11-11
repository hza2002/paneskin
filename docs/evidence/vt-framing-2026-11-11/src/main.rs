
use std::num::NonZeroU16 as Nz;
use std::alloc::{GlobalAlloc,Layout,System};
use std::sync::atomic::{AtomicUsize,Ordering};
static LIVE:AtomicUsize=AtomicUsize::new(0);static PEAK:AtomicUsize=AtomicUsize::new(0);
struct Track;
unsafe impl GlobalAlloc for Track {
 unsafe fn alloc(&self,l:Layout)->*mut u8{let p=unsafe{System.alloc(l)};if !p.is_null(){let n=LIVE.fetch_add(l.size(),Ordering::Relaxed)+l.size();PEAK.fetch_max(n,Ordering::Relaxed);}p}
 unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)};LIVE.fetch_sub(l.size(),Ordering::Relaxed);}
 unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8{let q=unsafe{System.realloc(p,l,n)};if !q.is_null(){let live=if n>=l.size(){LIVE.fetch_add(n-l.size(),Ordering::Relaxed)+n-l.size()}else{LIVE.fetch_sub(l.size()-n,Ordering::Relaxed)-(l.size()-n)};PEAK.fetch_max(live,Ordering::Relaxed);}q}
}
#[global_allocator]static ALLOC:Track=Track;
#[derive(Default,Debug,Clone,PartialEq)]struct Cb{events:Vec<String>}
impl vt100::Callbacks for Cb {
 fn unhandled_control(&mut self,_:&mut vt100::Screen,c:u8){self.events.push(format!("UNHANDLED_CONTROL:{c}"));}
 fn unhandled_char(&mut self,_:&mut vt100::Screen,c:char){self.events.push(format!("UNHANDLED_CHAR:{c:?}"));}
 fn unhandled_csi(&mut self,_:&mut vt100::Screen,a:Option<u8>,b:Option<u8>,p:&[&[u16]],c:char){self.events.push(format!("CSI:{a:?}:{b:?}:{p:?}:{c}"));}
 fn unhandled_escape(&mut self,_:&mut vt100::Screen,a:Option<u8>,b:Option<u8>,c:u8){self.events.push(format!("ESC:{a:?}:{b:?}:{c}"));}
 fn unhandled_osc(&mut self,_:&mut vt100::Screen,p:&[&[u8]]){self.events.push(format!("OSC:{p:?}"));}
 fn set_window_title(&mut self,_:&mut vt100::Screen,title:&[u8]){self.events.push(format!("TITLELEN:{}",title.len()));}
 fn on_scroll(&mut self,_:vt100::capture::RowContents<'_>,alt:bool){self.events.push(format!("SCROLL:{alt}"));}
}
fn parser(rows:u16,cols:u16)->vt100::Parser<Cb>{vt100::Parser::new_with_callbacks(Nz::new(rows).unwrap(),Nz::new(cols).unwrap(),0,Cb::default())}
fn snap(p:&vt100::Parser<Cb>)->String{format!("content={:?} cursor={:?} alt={} callbacks={:?}",p.screen().contents(),p.screen().cursor_position(),p.screen().alternate_screen(),p.callbacks().events)}
#[derive(Default,Debug,PartialEq)]struct Trace(Vec<String>);
impl vte::Perform for Trace {
 fn print(&mut self,c:char){self.0.push(format!("print:{c}"));}
 fn execute(&mut self,b:u8){self.0.push(format!("execute:{b}"));}
 fn esc_dispatch(&mut self,i:&[u8],ignore:bool,b:u8){self.0.push(format!("esc:{i:?}:{ignore}:{b}"));}
 fn csi_dispatch(&mut self,p:&vte::Params,i:&[u8],ignore:bool,c:char){self.0.push(format!("csi:{p:?}:{i:?}:{ignore}:{c}"));}
 fn osc_dispatch(&mut self,p:&[&[u8]],bell:bool){self.0.push(format!("osc:{p:?}:{bell}"));}
 fn hook(&mut self,p:&vte::Params,i:&[u8],ignore:bool,c:char){self.0.push(format!("hook:{p:?}:{i:?}:{ignore}:{c}"));}
 fn put(&mut self,b:u8){self.0.push(format!("put:{b}"));}
 fn unhook(&mut self){self.0.push("unhook".into());}
}
fn trace(bytes:&[u8],split:usize)->Trace{let mut p=vte::Parser::new();let mut t=Trace::default();p.advance(&mut t,&bytes[..split]);p.advance(&mut t,&bytes[split..]);t}
#[derive(Default,Debug,PartialEq)]struct VtTrace(Vec<String>);
impl vtparse::VTActor for VtTrace {
 fn print(&mut self,c:char){self.0.push(format!("print:{c}"));}
 fn execute_c0_or_c1(&mut self,c:u8){self.0.push(format!("execute:{c}"));}
 fn dcs_hook(&mut self,m:u8,p:&[i64],i:&[u8],truncated:bool){self.0.push(format!("hook:{m}:{p:?}:{i:?}:{truncated}"));}
 fn dcs_put(&mut self,c:u8){self.0.push(format!("put:{c}"));}
 fn dcs_unhook(&mut self){self.0.push("unhook".into());}
 fn esc_dispatch(&mut self,p:&[i64],i:&[u8],t:bool,c:u8){self.0.push(format!("esc:{p:?}:{i:?}:{t}:{c}"));}
 fn csi_dispatch(&mut self,p:&[vtparse::CsiParam],t:bool,c:u8){self.0.push(format!("csi:{p:?}:{t}:{c}"));}
 fn osc_dispatch(&mut self,p:&[&[u8]]){self.0.push(format!("osc_lengths:{:?}",p.iter().map(|p|p.len()).collect::<Vec<_>>()));}
 #[cfg(feature="std-parser")]
 fn apc_dispatch(&mut self,data:Vec<u8>){self.0.push(format!("apc_len:{}",data.len()));}
}
fn vt_trace(bytes:&[u8],split:usize)->(VtTrace,bool){let mut p=vtparse::VTParser::new();let mut t=VtTrace::default();p.parse(&bytes[..split],&mut t);p.parse(&bytes[split..],&mut t);(t,p.is_ground())}
fn vtparse_probe(){
 println!("VTPARSE size={}",std::mem::size_of::<vtparse::VTParser>());
 for (name,bytes) in [("utf8","A中🙂B".as_bytes()),("csi",b"A\x1b[2;3HB".as_slice()),("osc",b"A\x1b]2;title\x1b\\B".as_slice()),("apc",b"A\x1b_Ga=t;ABC\x1b\\B".as_slice()),("dcs",b"A\x1bP1;2qABC\x1b\\B".as_slice()),("apc_cancel",b"A\x1b_GABC\x18B".as_slice()),("utf8_c1_csi",b"A\xc2\x9b2;3HB".as_slice())]{let expected=vt_trace(bytes,0);for split in 0..=bytes.len(){assert_eq!(vt_trace(bytes,split),expected,"vtparse {name} split {split}");}println!("VTPARSE_SPLIT {name} {expected:?}");}
 for (name,bytes) in [("bare_esc",b"\x1b".as_slice()),("utf8_partial",b"\xe4\xb8".as_slice()),("csi_partial",b"\x1b[12;".as_slice()),("osc_partial",b"\x1b]2;X".as_slice()),("apc_partial",b"\x1b_GX".as_slice()),("dcs_partial",b"\x1bPqX".as_slice()),("pm_partial",b"\x1b^X".as_slice()),("sos_partial",b"\x1bXX".as_slice())]{let result=vt_trace(bytes,0);assert!(!result.1);println!("VTPARSE_PENDING {name} {result:?}");}
 for intro in [b"\x1b]2;".as_slice(),b"\x1b_".as_slice()]{let mut input=intro.to_vec();input.extend(std::iter::repeat_n(b'x',4*1024*1024));let mut p=vtparse::VTParser::new();let mut actor=VtTrace::default();let base=LIVE.load(Ordering::Relaxed);PEAK.store(base,Ordering::Relaxed);p.parse(&input,&mut actor);let live=LIVE.load(Ordering::Relaxed)-base;let peak=PEAK.load(Ordering::Relaxed)-base;assert!(!p.is_ground());println!("VTPARSE_LONG intro={intro:?} heap_retained_delta={live} heap_peak_delta={peak}");p.parse(b"\x1b\\",&mut actor);assert!(p.is_ground());println!("VTPARSE_LONG_END actor={actor:?}");}
}

fn main(){
 vtparse_probe();
 println!("std-parser={} cell_size={} parser_size={}",cfg!(feature="std-parser"),std::mem::size_of::<vt100::Cell>(),std::mem::size_of::<vt100::Parser<()>>());
 let cases:[(&str,&[u8]);9]=[
 ("utf8","A中e\u{301}🙂Z".as_bytes()),("csi",b"ab\x1b[2;3HZ\x1b[31mR"),("osc",b"A\x1b]2;title\x07B"),("osc_st",b"A\x1b]777;unknown\x1b\\B"),("apc",b"A\x1b_Ga=t;ABC\x1b\\B"),("dcs",b"A\x1bP1;2qABC\x1b\\B"),("dcs_cancel",b"A\x1bPqABC\x18B"),("apc_cancel",b"A\x1b_GABC\x18B"),("sync",b"A\x1b[?2026hB\x1b[?2026lC")];
 for (name,bytes) in cases{let mut baseline=parser(5,12);baseline.process(bytes);let expected=snap(&baseline);let etrace=trace(bytes,0);for split in 0..=bytes.len(){let mut p=parser(5,12);p.process(&bytes[..split]);p.process(&bytes[split..]);assert_eq!(snap(&p),expected,"{name}:split{split}");assert_eq!(trace(bytes,split),etrace,"trace:{name}:split{split}");}println!("SPLIT {name} all_{}_boundaries_match {expected} vte={etrace:?}",bytes.len()+1);}

 let c1=b"A\xc2\x9b2;3HB";for split in 0..=c1.len(){let mut p=parser(5,12);p.process(&c1[..split]);p.process(&c1[split..]);println!("VT100_C1 split={split} {} vte={:?}",snap(&p),trace(c1,split));}
 for mode in [47,1047,1048,1049,2026,7]{let mut p=parser(5,12);p.process(b"MAIN\x1b[2;3H");p.process(format!("\x1b[?{mode}h").as_bytes());println!("MODE{mode} set {}",snap(&p));p.process(b"X");p.process(format!("\x1b[?{mode}l").as_bytes());println!("MODE{mode} reset {}",snap(&p));}
 for (name,bytes) in [("wrap_default",&b"ABCDE"[..]),("wrap_disabled",&b"\x1b[?7lABCDE"[..]),("wrap_enabled",&b"\x1b[?7hABCDE"[..])]{let mut p=parser(3,4);p.process(bytes);println!("{name} {}",snap(&p));}
 let mut p=parser(5,8);p.process(b"\x1b[2;4r\x1b[?6h\x1b[1;1HX\x1b[3;1HY\nZ");println!("origin_margins {}",snap(&p));p.process(b"\x1b[?6l\x1b[1;1HT");println!("origin_reset {}",snap(&p));
 let mut p=parser(3,8);p.process(b"ABCDEFGH1234");println!("resize_before {}",snap(&p));p.set_size(Nz::new(3).unwrap(),Nz::new(4).unwrap());println!("resize_narrow {}",snap(&p));p.set_size(Nz::new(3).unwrap(),Nz::new(8).unwrap());println!("resize_wide {}",snap(&p));
 let mut p=parser(3,8);p.process(b"X");let before=snap(&p);p.process(b"\x1b[1;1HY\x1b[1;1HX");println!("damage_final_equal={} callbacks={:?}",p.screen().contents()=="X",p.callbacks().events);println!("damage_before={before} after={}",snap(&p));
 let mut p=parser(3,8);p.process(b"\x1b[?2026h");println!("sync_open {}",snap(&p));p.process(b"INSIDE");println!("sync_inside_visible_in_model {}",snap(&p));
 let mut p=parser(3,8);p.process(b"\x1b[1;1Ha");let marks="\u{301}".repeat(100);p.process(marks.as_bytes());println!("combining_len={} cell={:?}",p.screen().cell(0,0).unwrap().contents().len(),p.screen().cell(0,0).unwrap().contents());

 let marks="\u{301}".repeat(1_000_000);let mut p=vt100::Parser::default();p.process(b"A");let base=LIVE.load(Ordering::Relaxed);PEAK.store(base,Ordering::Relaxed);p.process(marks.as_bytes());let live=LIVE.load(Ordering::Relaxed)-base;let peak=PEAK.load(Ordering::Relaxed)-base;println!("combining1M retained_delta={live} peak_delta={peak} cell_len={} cell={:?}",p.screen().cell(0,0).unwrap().contents().len(),p.screen().cell(0,0).unwrap().contents());drop(p);
 // All inputs are allocated before each measurement, and callbacks retain no payloads.
 let mut input=b"\x1b]2;".to_vec();input.extend(std::iter::repeat_n(b'x',4*1024*1024));
 let mut p=vt100::Parser::default();let base=LIVE.load(Ordering::Relaxed);PEAK.store(base,Ordering::Relaxed);p.process(&input);let retained=LIVE.load(Ordering::Relaxed)-base;let peak=PEAK.load(Ordering::Relaxed)-base;println!("osc_unclosed4MiB heap_retained_delta={retained} heap_peak_delta={peak}");drop(p);
 let mut p=parser(3,8);p.process(&input);p.process(b"\x07");println!("osc_terminated4MiB callbacks={:?}",p.callbacks().events);
 for intro in [b"\x1bPq".as_slice(),b"\x1b_".as_slice()]{let mut p=vt100::Parser::default();let base=LIVE.load(Ordering::Relaxed);PEAK.store(base,Ordering::Relaxed);p.process(intro);p.process(&input[4..]);println!("string_intro={intro:?} retained_delta={} peak_delta={}",LIVE.load(Ordering::Relaxed)-base,PEAK.load(Ordering::Relaxed)-base);}
 let base=LIVE.load(Ordering::Relaxed);let mut p=vt100::Parser::new(Nz::new(400).unwrap(),Nz::new(500).unwrap(),0);let main=LIVE.load(Ordering::Relaxed)-base;p.process(b"\x1b[?1049h");let both=LIVE.load(Ordering::Relaxed)-base;println!("viewport200000cells main_heap={main} main_plus_alt_heap={both}");drop(p);
 println!("DONE synthetic only; no terminal rendering equivalence claim");
}
