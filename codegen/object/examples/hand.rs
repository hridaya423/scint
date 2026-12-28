//! hand OUT.o UNWRAP_FAILED PANIC_IN_CLEANUP: three functions encoded by hand, for ../unwind/run.sh. FAULT=1..5 plants a mistake that the
//! test must notice. LINE, COL and CALL say where in made.rs the reference throws; DIR is the directory for the debug info.
use object::{Change::*, *};
use std::env;

#[derive(Default)]
struct Code { b: Vec<u8>, rels: Vec<Rel>, frame: Vec<(u32, Change)>, sites: Vec<(u32, u32, Option<usize>, bool)>, lines: Vec<Line>, fix: Vec<(usize, usize)>, labels: Vec<u32> }
impl Code {
    fn x(&mut self, b: &[u8]) { self.b.extend_from_slice(b) }
    fn cfi(&mut self, c: &[Change]) { self.frame.extend(c.iter().map(|&c| (self.b.len() as u32, c))) }
    fn label(&mut self) -> usize { self.labels.push(u32::MAX); self.labels.len() - 1 }
    fn here(&mut self, l: usize) { self.labels[l] = self.b.len() as u32 }
    fn line(&mut self, line: u32, column: u32) { self.lines.push(Line { at: self.b.len() as u32, file: 1, line, column }) }
    fn jump(&mut self, op: &[u8], l: usize) { self.x(op); self.fix.push((self.b.len(), l)); self.x(&[0; 4]) }
    fn addr(&mut self, op: &[u8], kind: Kind, sym: Sym) { self.x(op); self.rels.push(Rel { at: self.b.len() as u32, kind, sym, add: -4 }); self.x(&[0; 4]) }
    fn call(&mut self, sym: Option<Sym>, reg: &[u8], pad: Option<usize>, handler: bool) {
        let s = self.b.len() as u32;
        match sym { Some(y) => self.addr(&[0xe8], Kind::Plt32, y), None => self.x(reg) }
        self.sites.push((s, self.b.len() as u32, pad, handler));
    }
    fn finish(&mut self) { for &(p, l) in &self.fix { let d = self.labels[l] as i32 - p as i32 - 4; self.b[p..p + 4].copy_from_slice(&d.to_le_bytes()) } }
    fn put(&self, o: &mut Object, name: &str, sym: Sym, fault: u32) {
        let mut calls: Vec<Call> = self.sites.iter().map(|&(start, end, pad, handler)| Call { start, end, pad: match pad.map(|l| self.labels[l]) { None => Pad::None, Some(p) if handler => Pad::Handler(p), Some(p) => Pad::Cleanup(p) } }).collect();
        if fault == 1 { calls.remove(0); }
        if let (4, Pad::Cleanup(p)) = (fault, calls[0].pad) { calls[0].pad = Pad::Cleanup(p + 3) }
        let routine = o.routine(&std::sync::Arc::new(Routine { name: object::keep(name), short: name.into(), file: "made.rs".into(), line: 1, within: Within::Unit, result: None, params: Vec::new(), main: false, external: true }));
        o.function(&Function { sym, name, routine: Some(routine), blocks: &[], variables: &[], pieces: &[], places: &[], code: &self.b, align: 16, rels: &self.rels, calls: &calls, frame: &self.frame, lines: &self.lines });
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let number = |n: &str| env::var(n).ok().and_then(|s| s.parse().ok()).unwrap_or(0u32);
    let (fault, line, col, call) = (number("FAULT"), number("LINE"), number("COL"), number("CALL"));
    let mut o = Object::new(Some((number("DWARF").max(4) as u8, ["hand", "main.rs", &env::var("DIR").unwrap()])));
    assert_eq!(o.file("made.rs"), 1);
    let [drop, resume, failed, cleanup] = ["drop_local", "_Unwind_Resume", &a[2], &a[3]].map(|n| o.symbol(n, Reach::Global));
    let [ours, ours_call, ours_try] = [(); 3].map(|_| o.function_symbol(Reach::Global));
    let (name, loc) = (o.function_symbol(Reach::Local), o.function_symbol(Reach::Local));
    o.data(name, "file_name", Place::ReadOnly, 1, b"made.rs\0", &[]);
    let mut bytes = vec![0; 8];
    bytes.extend(7u64.to_le_bytes()); bytes.extend(line.to_le_bytes()); bytes.extend(col.to_le_bytes());
    o.data(loc, "location", Place::ReadOnlyAfterLoad, 8, &bytes, &[Rel { at: 0, kind: Kind::Abs64, sym: name, add: 0 }]);

    let mut f = Code::default(); // ours(id, _) -> 7
    let (pad, stop, ok) = (f.label(), f.label(), f.label());
    f.x(&[0x53]); f.cfi(&[Size(16)]); if fault != 2 { f.cfi(&[Saved(3, 16)]) }
    f.x(&[0x41, 0x56]); f.cfi(&[Size(24), Saved(14, 24)]);
    f.x(&[0x48, 0x83, 0xec, 24]); f.cfi(&[Size(if fault == 3 { 56 } else { 48 })]);
    f.x(&[0x48, 0x89, 0x3c, 0x24, 0x48, 0x89, 0x74, 0x24, 8]); // the local: id, second word
    f.x(&[0xbb, 0x34, 0x12, 0, 0, 0x41, 0xbe, 0x78, 0x56, 0, 0]); // the caller's rbx and r14 are gone from the registers
    f.x(&[0x48, 0x85, 0xff]); f.jump(&[0x0f, 0x84], ok);
    f.line(line, col); f.addr(&[0x48, 0x8d, 0x3d], Kind::Pc32, loc);
    f.call(Some(failed), &[], Some(pad), false); f.x(&[0x0f, 0x0b]);
    f.here(pad); f.x(&[0x48, 0x89, 0xc3, 0x48, 0x89, 0xe7]);
    f.call(Some(drop), &[], Some(stop), false); f.x(&[0x48, 0x89, 0xdf]);
    f.call(Some(resume), &[], None, false); f.x(&[0x0f, 0x0b]);
    f.here(stop); f.addr(&[0xe8], Kind::Plt32, cleanup); f.x(&[0x0f, 0x0b]);
    f.line(line + 2, 2); f.here(ok); f.x(&[0x48, 0x89, 0xe7]); f.call(Some(drop), &[], None, false);
    f.x(&[0xb8, 7, 0, 0, 0, 0x48, 0x83, 0xc4, 24]); f.cfi(&[Size(24)]);
    f.x(&[0x41, 0x5e]); f.cfi(&[Size(16)]); f.x(&[0x5b]); f.cfi(&[Size(8)]); f.x(&[0xc3]);
    f.finish();

    let mut g = Code::default(); // ours_call(f, data): a frame with rbp, holds a local with id 3 while f runs
    let (pad, stop) = (g.label(), g.label());
    g.x(&[0x55]); g.cfi(&[Size(16), Saved(6, 16)]); g.x(&[0x48, 0x89, 0xe5]); g.cfi(&[Base(6)]);
    g.x(&[0x53]); g.cfi(&[Saved(3, 24)]); g.x(&[0x48, 0x83, 0xec, 24]);
    g.x(&[0x48, 0xc7, 0x45, 0xe0, 3, 0, 0, 0, 0x48, 0x89, 0xf8, 0x48, 0x89, 0xf7, 0xbb, 0x78, 0x56, 0, 0]);
    g.line(call, 5); g.call(None, &[0xff, 0xd0], Some(pad), false);
    g.x(&[0x48, 0x89, 0xe7]); g.call(Some(drop), &[], None, false);
    g.x(&[0x48, 0x8d, 0x65, 0xf8, 0x5b, 0x5d]); g.cfi(&[Remember, BaseAndSize(7, 8)]); g.x(&[0xc3]); g.cfi(&[Restore]);
    g.here(pad); g.x(&[0x48, 0x89, 0xc3, 0x48, 0x8d, 0x7d, 0xe0]);
    g.call(Some(drop), &[], Some(stop), false); g.x(&[0x48, 0x89, 0xdf]);
    g.call(Some(resume), &[], None, false); g.x(&[0x0f, 0x0b]);
    g.here(stop); g.addr(&[0xe8], Kind::Plt32, cleanup); g.x(&[0x0f, 0x0b]);
    g.finish();

    let mut h = Code::default(); // ours_try(f, data, catch) -> 0 or 1, as the intrinsic catch_unwind
    let (pad, out) = (h.label(), h.label());
    h.x(&[0x53]); h.cfi(&[Size(16), Saved(3, 16)]); h.x(&[0x41, 0x56]); h.cfi(&[Size(24), Saved(14, 24)]); h.x(&[0x48, 0x83, 0xec, 8]); h.cfi(&[Size(32)]);
    h.x(&[0x48, 0x89, 0xf3, 0x49, 0x89, 0xd6, 0x48, 0x89, 0xf8, 0x48, 0x89, 0xf7]);
    h.line(number("TRY"), 5); h.call(None, &[0xff, 0xd0], Some(pad), fault != 5);
    h.x(&[0x31, 0xc0]); h.here(out); h.x(&[0x48, 0x83, 0xc4, 8]); h.cfi(&[Remember, Size(24)]);
    h.x(&[0x41, 0x5e]); h.cfi(&[Size(16)]); h.x(&[0x5b]); h.cfi(&[Size(8)]); h.x(&[0xc3]); h.cfi(&[Restore]);
    h.here(pad); h.x(&[0x48, 0x89, 0xdf, 0x48, 0x89, 0xc6]); h.call(None, &[0x41, 0xff, 0xd6], None, false);
    h.x(&[0xb8, 1, 0, 0, 0]); h.jump(&[0xe9], out);
    h.finish();

    f.put(&mut o, "ours", ours, fault);
    g.put(&mut o, "ours_call", ours_call, 0);
    h.put(&mut o, "ours_try", ours_try, 0);
    std::fs::write(&a[1], o.finish(&[], &[])).unwrap();
}
