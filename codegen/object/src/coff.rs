//! Writes a COFF object for x86-64 Windows from finished functions: code, data, relocations, the `.pdata`/`.xdata`
//! unwind tables that the Windows unwinder needs, and CodeView line tables for `-Cdebuginfo=line-tables-only`.
use crate::*;
use std::borrow::Cow;
use std::sync::Arc;

const COFF_CODE: u32 = 0x0000_0020;
const COFF_IDATA: u32 = 0x0000_0040;
const COFF_UDATA: u32 = 0x0000_0080;
const COFF_EXEC: u32 = 0x2000_0000;
const COFF_READ: u32 = 0x4000_0000;
const COFF_WRITE: u32 = 0x8000_0000;
const COFF_COMDAT: u32 = 0x0000_1000;
const COFF_DISCARDABLE: u32 = 0x0200_0000;

const SELECT_NODUP: u8 = 1;
const SELECT_ANY: u8 = 2;
const SELECT_ASSOC: u8 = 5;

const STORAGE_EXTERNAL: u8 = 2;
const STORAGE_STATIC: u8 = 3;

const REL_ADDR64: u16 = 1;
const REL_ADDR32NB: u16 = 3;
const REL_REL32: u16 = 4;
const REL_SECTION: u16 = 10;
const REL_SECREL: u16 = 11;

const DEBUG_S_SYMBOLS: u32 = 0xf1;
const DEBUG_S_LINES: u32 = 0xf2;
const DEBUG_S_STRINGTABLE: u32 = 0xf3;
const DEBUG_S_FILECHKSMS: u32 = 0xf4;

const S_END: u16 = 0x0006;
const S_LPROC32: u16 = 0x110f;

const CHECKSUM_MD5: u8 = 1;
const CHECKSUM_SHA1: u8 = 2;
const CHECKSUM_SHA256: u8 = 3;

#[derive(Clone, Copy)]
enum CK {
    Addr64,
    Addr32Nb,
    Rel32,
    Section,
    Secrel,
}

#[derive(Clone, Copy)]
struct CRel {
    at: u32,
    kind: CK,
    sym: u32,
    add: i64,
}

struct Sec {
    name: String,
    chars: u32,
    align: u32,
    data: Vec<u8>,
    rels: Vec<CRel>,
    /// For COMDAT sections: the associated section's index (for ASSOCIATIVE) or our own, and the selection.
    selection: u8,
    assoc: u32,
    section_sym: u32,
    name_off: u32,
}

struct S {
    name: String,
    reach: Reach,
    /// Section index, value, size.
    defined: Option<(u32, u32, u32)>,
    /// A function symbol has type 0x20.
    func: bool,
    /// This symbol stands for a section; it has one aux record.
    section_of: Option<u32>,
}

struct DebugFunction {
    text: u32,
    name: Cow<'static, str>,
    size: u32,
    lines: Vec<Line>,
}

pub type Checksums = std::collections::HashMap<Arc<str>, Option<(u8, Vec<u8>)>>;

struct Debug {
    directory: String,
    files: Vec<Arc<str>>,
    file_of: std::collections::HashMap<Arc<str>, u32>,
    checksums: Checksums,
    routines: Vec<&'static str>,
    routine_of: std::collections::HashMap<usize, u32>,
    functions: Vec<DebugFunction>,
}

pub struct Object {
    secs: Vec<Sec>,
    syms: Vec<S>,
    data_defs: Vec<u32>,
    error: Option<String>,
    debug: Option<Debug>,
}

fn align_bits(align: u32) -> u32 {
    let a = align.max(1).next_power_of_two();
    let log = a.trailing_zeros().min(13);
    (log + 1) << 20
}

fn weak_reach(r: Reach) -> bool {
    matches!(r, Reach::Weak | Reach::WeakHidden | Reach::WeakProtected)
}

fn dwarf_to_win(d: u8) -> Option<u8> {
    const MAP: [u8; 16] = [0, 2, 1, 3, 6, 7, 5, 4, 8, 9, 10, 11, 12, 13, 14, 15];
    MAP.get(d as usize).copied()
}

fn unwind_info(f: &Function, fail: &mut dyn FnMut(&str)) -> Option<Vec<u8>> {
    let mut saved: Vec<(u32, u8)> = Vec::new();
    let mut total: u32 = 8;
    let mut prolog_end: u32 = 0;
    for &(at, ch) in f.frame {
        match ch {
            Change::Size(n) => {
                total = total.max(n);
                prolog_end = prolog_end.max(at);
            }
            Change::Saved(d, _far) => {
                match dwarf_to_win(d) {
                    Some(w) => saved.push((at, w)),
                    None => {
                        fail("an unknown saved register in unwind info");
                        return None;
                    }
                }
                prolog_end = prolog_end.max(at);
            }
            Change::Remember | Change::Restore => break,
            Change::Base(_) | Change::BaseAndSize(..) => {
                fail("a frame based on another register on Windows");
                return None;
            }
        }
    }
    let count = saved.len() as u32;
    let base = 8 + 8 * count;
    if total < base {
        fail("a frame smaller than its saved registers");
        return None;
    }
    let alloc = total - base;
    if alloc % 8 != 0 {
        fail("a frame that is not a multiple of 8 bytes");
        return None;
    }
    if prolog_end > 255 {
        fail("a prologue longer than 255 bytes");
        return None;
    }
    let mut slots: Vec<[u8; 2]> = Vec::new();
    if alloc > 0 {
        if alloc <= 128 {
            let info = (alloc / 8 - 1) as u8;
            slots.push([prolog_end as u8, (info << 4) | 2]);
        } else if alloc / 8 <= 0xffff {
            slots.push([prolog_end as u8, 0x01]);
            let n = (alloc / 8) as u16;
            slots.push([n as u8, (n >> 8) as u8]);
        } else {
            slots.push([prolog_end as u8, 0x11]);
            slots.push([alloc as u8, (alloc >> 8) as u8]);
            slots.push([(alloc >> 16) as u8, (alloc >> 24) as u8]);
        }
    }
    for &(at, reg) in saved.iter().rev() {
        if at > 255 {
            fail("a prologue longer than 255 bytes");
            return None;
        }
        slots.push([at as u8, reg << 4]);
    }
    if slots.len() > 255 {
        fail("too many unwind codes");
        return None;
    }
    let code_count = slots.len() as u8;
    if slots.len() % 2 == 1 {
        slots.push([0, 0]);
    }
    let mut out = vec![0x01, prolog_end as u8, code_count, 0];
    for s in slots {
        out.extend_from_slice(&s);
    }
    Some(out)
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn subsection(out: &mut Vec<u8>, kind: u32, payload: &[u8]) -> u32 {
    let len = (payload.len() + 3) & !3;
    push_u32(out, kind);
    push_u32(out, len as u32);
    let at = out.len() as u32;
    out.extend_from_slice(payload);
    out.resize(out.len() + (len - payload.len()), 0);
    at
}

fn record(kind: u16, payload: &[u8]) -> Vec<u8> {
    let len = (payload.len() + 4 + 3) & !3;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&((len - 2) as u16).to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(payload);
    out.resize(len, 0);
    out
}

fn push_debug_path(out: &mut Vec<u8>, path: &str, directory: &str) {
    let b = path.as_bytes();
    let absolute = path.starts_with('/') || path.starts_with('\\') || (b.len() >= 2 && b[1] == b':');
    if absolute || directory.is_empty() {
        out.extend_from_slice(b);
    } else {
        out.extend_from_slice(directory.trim_end_matches(['\\', '/']).as_bytes());
        out.push(b'\\');
        out.extend_from_slice(path.trim_start_matches(['\\', '/']).as_bytes());
    }
}

impl Object {
    pub fn new(debug: Option<(u8, [&str; 3])>) -> Object {
        Object {
            secs: Vec::new(),
            syms: Vec::new(),
            data_defs: Vec::new(),
            error: None,
            debug: debug.map(|(_, d)| Debug {
                directory: d[2].to_string(),
                files: Vec::new(),
                file_of: Default::default(),
                checksums: Default::default(),
                routines: Vec::new(),
                routine_of: Default::default(),
                functions: Vec::new(),
            }),
        }
    }
    pub fn error(&self) -> Option<String> {
        self.error.clone()
    }
    fn fail(&mut self, why: &str) {
        if self.error.is_none() {
            self.error = Some(why.to_string());
        }
    }
    fn add_sym_raw(&mut self, name: &str, reach: Reach) -> u32 {
        let n = self.syms.len() as u32;
        self.syms.push(S { name: name.to_string(), reach, defined: None, func: false, section_of: None });
        n
    }
    fn add_section_kind(&mut self, name: &str, chars: u32, align: u32, data: Vec<u8>, rels: Vec<CRel>, selection: u8, assoc: Option<u32>, comdat: bool) -> u32 {
        let idx = self.secs.len() as u32;
        let sym = self.add_sym_raw(name, Reach::Local);
        self.syms[sym as usize].section_of = Some(idx);
        let assoc = assoc.unwrap_or(idx);
        let comdat = if comdat { COFF_COMDAT } else { 0 };
        self.secs.push(Sec { name: name.to_string(), chars: chars | comdat | align_bits(align), align, data, rels, selection, assoc, section_sym: sym, name_off: 0 });
        idx
    }
    fn add_section(&mut self, name: &str, chars: u32, align: u32, data: Vec<u8>, rels: Vec<CRel>, selection: u8, assoc: Option<u32>) -> u32 {
        self.add_section_kind(name, chars, align, data, rels, selection, assoc, true)
    }
    fn add_plain_section(&mut self, name: &str, chars: u32, align: u32, data: Vec<u8>, rels: Vec<CRel>) -> u32 {
        self.add_section_kind(name, chars, align, data, rels, 0, None, false)
    }
    fn section_symbol(&self, idx: u32) -> Sym {
        Sym(self.secs[idx as usize].section_sym)
    }
    pub fn symbol(&mut self, name: &str, reach: Reach) -> Sym {
        Sym(self.add_sym_raw(name, reach))
    }
    pub fn thread_symbol(&mut self, name: &str, reach: Reach) -> Sym {
        self.fail("thread-local data on Windows");
        self.symbol(name, reach)
    }
    pub fn function_symbol(&mut self, reach: Reach) -> Sym {
        Sym(self.add_sym_raw("", reach))
    }
    pub fn another_name(&mut self, name: &str, reach: Reach, of: Sym) {
        if weak_reach(reach) {
            self.fail("a weak alias on Windows");
        }
        let (def, func) = {
            let o = &self.syms[of.0 as usize];
            (o.defined, o.func)
        };
        let Some(def) = def else {
            self.fail("an alias to an undefined symbol");
            return;
        };
        let s = self.symbol(name, reach);
        let e = &mut self.syms[s.0 as usize];
        e.defined = Some(def);
        e.func = func;
    }
    fn rels_from(&mut self, rels: &[Rel]) -> Vec<CRel> {
        rels.iter()
            .map(|r| {
                let kind = match r.kind {
                    Kind::Abs64 => CK::Addr64,
                    Kind::Pc32 | Kind::Plt32 => CK::Rel32,
                    _ => {
                        self.error = Some("an unsupported relocation kind on Windows".into());
                        CK::Rel32
                    }
                };
                CRel { at: r.at, kind, sym: r.sym.0, add: r.add }
            })
            .collect()
    }
    pub fn function(&mut self, f: &Function) {
        if f.calls.iter().any(|c| c.pad != Pad::None) {
            self.fail("exception landing pads on Windows");
        }
        let align = f.align.max(1);
        if align > 8192 || !align.is_power_of_two() {
            self.fail("a function alignment above 8192 bytes on Windows");
        }
        let reach = self.syms[f.sym.0 as usize].reach;
        let selection = if weak_reach(reach) { SELECT_ANY } else { SELECT_NODUP };
        let rels = self.rels_from(f.rels);
        let text = self.add_section(".text", COFF_CODE | COFF_EXEC | COFF_READ, align.min(8192), f.code.to_vec(), rels, selection, None);
        {
            let s = &mut self.syms[f.sym.0 as usize];
            if s.name.is_empty() {
                s.name = f.name.to_string();
            }
            s.defined = Some((text, 0, f.code.len() as u32));
            s.func = true;
        }
        if let Some(d) = &mut self.debug {
            if !f.lines.is_empty() {
                let name = f.routine.and_then(|r| d.routines.get(r as usize).copied()).map_or_else(|| Cow::Owned(f.name.to_string()), Cow::Borrowed);
                d.functions.push(DebugFunction { text, name, size: f.code.len() as u32, lines: f.lines.to_vec() });
            }
        }
        if f.frame.is_empty() && f.calls.is_empty() {
            return;
        }
        let mut fail_msg: Option<String> = None;
        let uw = unwind_info(f, &mut |m| {
            if fail_msg.is_none() {
                fail_msg = Some(m.to_string());
            }
        });
        let uw = match uw {
            Some(u) => u,
            None => {
                if let Some(m) = fail_msg {
                    self.fail(&m);
                }
                return;
            }
        };
        let xdata = self.add_section(".xdata", COFF_IDATA | COFF_READ, 4, uw, Vec::new(), SELECT_ASSOC, Some(text));
        let xsym = self.section_symbol(xdata).0;
        let tsym = self.section_symbol(text).0;
        let code_len = f.code.len() as i64;
        let prels = vec![
            CRel { at: 0, kind: CK::Addr32Nb, sym: tsym, add: 0 },
            CRel { at: 4, kind: CK::Addr32Nb, sym: tsym, add: code_len },
            CRel { at: 8, kind: CK::Addr32Nb, sym: xsym, add: 0 },
        ];
        self.add_section(".pdata", COFF_IDATA | COFF_READ, 4, vec![0u8; 12], prels, SELECT_ASSOC, Some(text));
    }
    pub fn set_checksums(&mut self, checksums: Checksums) {
        if let Some(debug) = &mut self.debug {
            debug.checksums = checksums;
        }
    }
    pub fn file(&mut self, path: &str) -> u32 {
        let Some(d) = &mut self.debug else { return 0 };
        if let Some(&i) = d.file_of.get(path) {
            return i;
        }
        let i = d.files.len() as u32;
        let path: Arc<str> = Arc::from(path);
        d.files.push(path.clone());
        d.file_of.insert(path, i);
        i
    }
    pub fn routine(&mut self, r: &std::sync::Arc<Routine>) -> u32 {
        let Some(d) = &mut self.debug else { return 0 };
        let key = std::sync::Arc::as_ptr(r) as usize;
        if let Some(&i) = d.routine_of.get(&key) {
            return i;
        }
        let i = d.routines.len() as u32;
        d.routines.push(r.short.text);
        d.routine_of.insert(key, i);
        i
    }
    pub fn global(&mut self, _g: Global, _sym: Sym) {}
    pub fn scripts(&mut self, _bytes: &[u8]) {
        self.fail("debug scripts on Windows");
    }
    pub fn personality(&mut self, _sym: Sym) {}
    pub fn keep(&mut self, _s: Section) {
        self.fail("a kept variable on Windows");
    }
    pub fn data(&mut self, sym: Sym, own: &str, place: Place, align: u32, bytes: &[u8], rels: &[Rel]) -> Section {
        if matches!(place, Place::ThreadLocal | Place::ThreadLocalZero) {
            self.fail("thread-local data on Windows");
            return Section(0);
        }
        let align = align.max(1);
        if align > 8192 || !align.is_power_of_two() {
            self.fail("an alignment above 8192 bytes on Windows");
        }
        let (name, chars) = match place {
            Place::ReadOnly | Place::ReadOnlyAfterLoad => (".rdata", COFF_IDATA | COFF_READ),
            Place::Writable | Place::Zero => (".data", COFF_IDATA | COFF_READ | COFF_WRITE),
            Place::ThreadLocal | Place::ThreadLocalZero => unreachable!(),
        };
        let reach = self.syms[sym.0 as usize].reach;
        let selection = if weak_reach(reach) { SELECT_ANY } else { SELECT_NODUP };
        let crels = self.rels_from(rels);
        let data = if matches!(place, Place::Zero) { vec![0u8; bytes.len()] } else { bytes.to_vec() };
        let sec = self.add_section(name, chars, align.min(8192), data, crels, selection, None);
        {
            let s = &mut self.syms[sym.0 as usize];
            if s.name.is_empty() {
                s.name = own.to_string();
            }
            s.defined = Some((sec, 0, bytes.len() as u32));
            s.func = false;
        }
        if reach != Reach::Local {
            self.data_defs.push(sym.0);
        }
        Section(sec)
    }
    pub fn data_in(&mut self, _sym: Sym, _name: &str, _section: &str, _writable: bool, _align: u32, _bytes: &[u8], _rels: &[Rel]) -> Section {
        self.fail("a variable in a named section on Windows");
        Section(0)
    }

    fn add_debug_sections(&mut self) {
        let Some(debug) = self.debug.take() else { return };
        if debug.functions.is_empty() && debug.files.is_empty() {
            return;
        }
        let mut strtab: Vec<u8> = vec![0];
        let mut checks: Vec<u8> = Vec::new();
        let mut check_off = vec![0u32; debug.files.len()];
        for (i, p) in debug.files.iter().enumerate() {
            let off = strtab.len() as u32;
            push_debug_path(&mut strtab, p, &debug.directory);
            strtab.push(0);
            check_off[i] = checks.len() as u32;
            checks.extend_from_slice(&off.to_le_bytes());
            let (kind, hash): (u8, &[u8]) = debug.checksums.get(p.as_ref()).and_then(|c| c.as_ref()).and_then(|(kind, bytes)| {
                let len = match *kind {
                    CHECKSUM_MD5 => 16,
                    CHECKSUM_SHA1 => 20,
                    CHECKSUM_SHA256 => 32,
                    _ => return None,
                };
                (bytes.len() == len).then(|| (*kind, bytes.as_slice()))
            }).unwrap_or((0, &[]));
            checks.push(hash.len() as u8);
            checks.push(kind);
            checks.extend_from_slice(hash);
            while checks.len() % 4 != 0 {
                checks.push(0);
            }
        }
        let mut global = Vec::new();
        global.extend_from_slice(&4u32.to_le_bytes());
        subsection(&mut global, DEBUG_S_FILECHKSMS, &checks);
        subsection(&mut global, DEBUG_S_STRINGTABLE, &strtab);
        self.add_plain_section(".debug$S", COFF_IDATA | COFF_READ | COFF_DISCARDABLE, 4, global, Vec::new());

        for f in debug.functions {
            if f.lines.is_empty() {
                continue;
            }
            let mut lines: Vec<(u32, u32, u32)> = f.lines.iter().filter_map(|l| {
                if l.line == 0 || l.at >= f.size || (l.file as usize) >= check_off.len() {
                    return None;
                }
                Some((l.file, l.at, l.line))
            }).collect();
            if lines.is_empty() {
                continue;
            }
            lines.sort_by_key(|&(file, at, _)| (file, at));
            lines.dedup_by_key(|x| (x.0, x.1));
            let earliest = lines.iter().map(|&(file, at, line)| (at, file, line)).min();
            if let Some((at, file, line)) = earliest {
                if at > 0 {
                    let pos = lines.partition_point(|x| x.0 < file);
                    lines.insert(pos, (file, 0, line));
                }
            }
            let mut rec = Vec::new();
            push_u32(&mut rec, 0);
            push_u32(&mut rec, 0);
            push_u32(&mut rec, 0);
            push_u32(&mut rec, f.size);
            push_u32(&mut rec, 0);
            push_u32(&mut rec, 0);
            push_u32(&mut rec, 0);
            push_u32(&mut rec, 0);
            rec.extend_from_slice(&0u16.to_le_bytes());
            rec.push(0);
            rec.extend_from_slice(f.name.as_bytes());
            rec.push(0);
            let mut syms = record(S_LPROC32, &rec);
            syms.extend_from_slice(&record(S_END, &[]));
            let mut body = Vec::new();
            push_u32(&mut body, 0);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&0u16.to_le_bytes());
            push_u32(&mut body, f.size);
            for group in lines.chunk_by(|a, b| a.0 == b.0) {
                let file = group[0].0;
                push_u32(&mut body, check_off[file as usize]);
                push_u32(&mut body, group.len() as u32);
                push_u32(&mut body, 12 + 8 * group.len() as u32);
                for &(_, at, line) in group {
                    push_u32(&mut body, at);
                    push_u32(&mut body, line);
                }
            }
            let mut data = Vec::new();
            data.extend_from_slice(&4u32.to_le_bytes());
            let sym_at = subsection(&mut data, DEBUG_S_SYMBOLS, &syms);
            let lines_at = subsection(&mut data, DEBUG_S_LINES, &body);
            let tsym = self.section_symbol(f.text).0;
            let rels = vec![
                CRel { at: sym_at + 32, kind: CK::Secrel, sym: tsym, add: 0 },
                CRel { at: sym_at + 36, kind: CK::Section, sym: tsym, add: 0 },
                CRel { at: lines_at, kind: CK::Secrel, sym: tsym, add: 0 },
                CRel { at: lines_at + 4, kind: CK::Section, sym: tsym, add: 0 },
            ];
            self.add_section(".debug$S", COFF_IDATA | COFF_READ | COFF_DISCARDABLE, 4, data, rels, SELECT_ASSOC, Some(f.text));
        }
    }

    pub fn finish(mut self, _types: &[(u32, std::sync::Arc<Type>)], _spaces: &[(u32, std::sync::Arc<Space>)]) -> Vec<u8> {
        if self.syms.iter().any(|s| weak_reach(s.reach) && s.defined.is_none() && s.section_of.is_none()) {
            self.fail("an undefined weak reference on Windows");
        }
        // Import pointers that other crates built by rustc/LLVM use for externally visible data.
        let defs = std::mem::take(&mut self.data_defs);
        for k in defs {
            let (name, reach) = (self.syms[k as usize].name.clone(), self.syms[k as usize].reach);
            if name.is_empty() || name.starts_with("__imp_") {
                continue;
            }
            let selection = if weak_reach(reach) { SELECT_ANY } else { SELECT_NODUP };
            let imp_name = format!("__imp_{name}");
            let sym = self.add_sym_raw(&imp_name, reach);
            let rel = vec![CRel { at: 0, kind: CK::Addr64, sym: k, add: 0 }];
            let sec = self.add_section(".data", COFF_IDATA | COFF_READ | COFF_WRITE, 8, vec![0u8; 8], rel, selection, None);
            self.syms[sym as usize].defined = Some((sec, 0, 8));
        }
        self.add_debug_sections();

        if self.error.is_none() {
            if let Some(sec) = self.secs.iter().find(|s| s.rels.len() > 0xffff) {
                self.error = Some(format!("more than 65535 relocations in section {}", sec.name));
            }
        }

        // Patch the addends into the data that COFF relocations modify.
        for s in &mut self.secs {
            for r in &s.rels {
                let at = r.at as usize;
                let ok = match r.kind {
                    CK::Addr64 => {
                        if at + 8 <= s.data.len() {
                            s.data[at..at + 8].copy_from_slice(&(r.add as u64).to_le_bytes());
                            true
                        } else {
                            false
                        }
                    }
                    CK::Addr32Nb => {
                        if at + 4 <= s.data.len() {
                            s.data[at..at + 4].copy_from_slice(&(r.add as u32).to_le_bytes());
                            true
                        } else {
                            false
                        }
                    }
                    CK::Rel32 => {
                        if at + 4 <= s.data.len() {
                            let v = (r.add + 4) as i32;
                            s.data[at..at + 4].copy_from_slice(&v.to_le_bytes());
                            true
                        } else {
                            false
                        }
                    }
                    CK::Secrel => {
                        if at + 4 <= s.data.len() {
                            s.data[at..at + 4].copy_from_slice(&(r.add as u32).to_le_bytes());
                            true
                        } else {
                            false
                        }
                    }
                    CK::Section => {
                        if at + 2 <= s.data.len() {
                            s.data[at..at + 2].copy_from_slice(&0u16.to_le_bytes());
                            true
                        } else {
                            false
                        }
                    }
                };
                if !ok && self.error.is_none() {
                    self.error = Some("a relocation outside its section on Windows".into());
                }
            }
        }

        // The C runtime wants this defined wherever an object uses floating point.
        if !self.syms.iter().any(|s| s.name == "_fltused") {
            self.add_sym_raw("_fltused", Reach::Global);
        }

        // Intern section names in the string table.
        let mut strtab: Vec<u8> = vec![0, 0, 0, 0];
        let intern = |strtab: &mut Vec<u8>, name: &str| -> u32 {
            let off = strtab.len() as u32;
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
            off
        };
        for s in &mut self.secs {
            if s.name.len() > 8 {
                s.name_off = intern(&mut strtab, &s.name);
            }
        }

        // Symbol order: locals first, then external symbols. Aux records count in the index.
        let n = self.syms.len();
        let storage: Vec<u8> = self
            .syms
            .iter()
            .map(|s| if s.section_of.is_some() || matches!(s.reach, Reach::Local) { STORAGE_STATIC } else { STORAGE_EXTERNAL })
            .collect();
        let mut order: Vec<usize> = (0..n).collect();
        // Section symbols come before the other local symbols of their sections.
        order.sort_by_key(|&i| (storage[i] != STORAGE_STATIC, self.syms[i].section_of.is_none(), i));
        let mut rec_index = vec![0u32; n];
        let mut next = 0u32;
        for &i in &order {
            rec_index[i] = next;
            next += 1 + self.syms[i].section_of.is_some() as u32;
        }
        let nsym = next;

        // Symbol table and its aux records.
        let mut symtab: Vec<u8> = Vec::with_capacity(nsym as usize * 18);
        for &i in &order {
            let s = &self.syms[i];
            let mut name = [0u8; 8];
            if s.name.len() <= 8 {
                name[..s.name.len()].copy_from_slice(s.name.as_bytes());
            } else {
                let off = intern(&mut strtab, &s.name);
                name[4..8].copy_from_slice(&off.to_le_bytes());
            }
            let (section_num, value, type_, class, aux) = if let Some(si) = s.section_of {
                (si as u16 + 1, 0u32, 0u16, STORAGE_STATIC, 1u8)
            } else {
                let (sec, val) = match s.defined {
                    Some((sec, val, _)) => (sec as u16 + 1, val),
                    None => (0u16, 0u32),
                };
                (sec, val, if s.func { 0x20 } else { 0 }, storage[i], 0)
            };
            let mut rec = [0u8; 18];
            rec[..8].copy_from_slice(&name);
            rec[8..12].copy_from_slice(&value.to_le_bytes());
            rec[12..14].copy_from_slice(&section_num.to_le_bytes());
            rec[14..16].copy_from_slice(&type_.to_le_bytes());
            rec[16] = class;
            rec[17] = aux;
            symtab.extend_from_slice(&rec);
            if let Some(si) = s.section_of {
                let sec = &self.secs[si as usize];
                let mut a = [0u8; 18];
                a[0..4].copy_from_slice(&(sec.data.len() as u32).to_le_bytes());
                a[4..6].copy_from_slice(&(sec.rels.len() as u16).to_le_bytes());
                a[6..8].copy_from_slice(&0u16.to_le_bytes());
                a[8..12].copy_from_slice(&0u32.to_le_bytes());
                a[12..14].copy_from_slice(&(sec.assoc as u16 + 1).to_le_bytes());
                a[14] = sec.selection;
                symtab.extend_from_slice(&a);
            }
        }

        // Relocation records.
        let mut relbytes: Vec<Vec<u8>> = Vec::with_capacity(self.secs.len());
        for s in &self.secs {
            let mut r = Vec::with_capacity(s.rels.len() * 10);
            for rel in &s.rels {
                let ty = match rel.kind {
                    CK::Addr64 => REL_ADDR64,
                    CK::Addr32Nb => REL_ADDR32NB,
                    CK::Rel32 => REL_REL32,
                    CK::Section => REL_SECTION,
                    CK::Secrel => REL_SECREL,
                };
                r.extend_from_slice(&rel.at.to_le_bytes());
                r.extend_from_slice(&rec_index[rel.sym as usize].to_le_bytes());
                r.extend_from_slice(&ty.to_le_bytes());
            }
            relbytes.push(r);
        }

        // Lay out the file.
        let align4 = |v: usize| (v + 3) & !3;
        let nsec = self.secs.len();
        let headers_end = 20 + 40 * nsec;
        let mut raw_ptr = vec![0u32; nsec];
        let mut rel_ptr = vec![0u32; nsec];
        let mut cur = align4(headers_end);
        for (i, s) in self.secs.iter().enumerate() {
            if !s.data.is_empty() {
                cur = align4(cur);
                raw_ptr[i] = cur as u32;
                cur += s.data.len();
            }
            if !relbytes[i].is_empty() {
                cur = align4(cur);
                rel_ptr[i] = cur as u32;
                cur += relbytes[i].len();
            }
        }
        cur = align4(cur);
        let symtab_ptr = cur as u32;
        cur += symtab.len();
        let strtab_off = cur;
        let strtab_len = strtab.len() as u32;
        strtab[0..4].copy_from_slice(&strtab_len.to_le_bytes());
        cur += strtab.len();
        let mut out = vec![0u8; cur];

        // File header.
        out[0..2].copy_from_slice(&0x8664u16.to_le_bytes());
        out[2..4].copy_from_slice(&(nsec as u16).to_le_bytes());
        // TimeDateStamp = 0.
        out[8..12].copy_from_slice(&symtab_ptr.to_le_bytes());
        out[12..16].copy_from_slice(&nsym.to_le_bytes());
        out[16..18].copy_from_slice(&0u16.to_le_bytes());
        out[18..20].copy_from_slice(&0u16.to_le_bytes());

        // Section headers.
        for (i, s) in self.secs.iter().enumerate() {
            let at = 20 + 40 * i;
            let h = &mut out[at..at + 40];
            if s.name.len() <= 8 {
                h[..s.name.len()].copy_from_slice(s.name.as_bytes());
            } else {
                let n = format!("/{}", s.name_off);
                h[..n.len()].copy_from_slice(n.as_bytes());
            }
            h[16..20].copy_from_slice(&(s.data.len() as u32).to_le_bytes());
            h[20..24].copy_from_slice(&raw_ptr[i].to_le_bytes());
            h[24..28].copy_from_slice(&rel_ptr[i].to_le_bytes());
            h[32..34].copy_from_slice(&(s.rels.len() as u16).to_le_bytes());
            h[36..40].copy_from_slice(&s.chars.to_le_bytes());
        }
        for (i, s) in self.secs.iter().enumerate() {
            if !s.data.is_empty() {
                let at = raw_ptr[i] as usize;
                out[at..at + s.data.len()].copy_from_slice(&s.data);
            }
            if !relbytes[i].is_empty() {
                let at = rel_ptr[i] as usize;
                out[at..at + relbytes[i].len()].copy_from_slice(&relbytes[i]);
            }
        }
        out[symtab_ptr as usize..symtab_ptr as usize + symtab.len()].copy_from_slice(&symtab);
        out[strtab_off..strtab_off + strtab.len()].copy_from_slice(&strtab);
        out
    }
}
