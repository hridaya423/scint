//! Common x86-64 code generation with ELF on Linux and COFF on Windows.
use form::Body;
use machine::compile::{Frame, RegisterRange, Row, Unit as Around};
use machine::x64::{Fix as XFix, Reloc as XReloc};
use object::{Block, Call, Change, Function as Finished, Global, Line, Object, Place, Reach, Rel, Routine, Section, Space, Sym, Type, Variable};

use crate::emit::{Backend, Checks, Compiled, DebugOut, Fix, OutKind, RelocParts, RowOut, Writer};

#[derive(Default)]
pub(crate) struct X86 {
    plain: plain::Compiler,
    machine: machine::compile::Compiler,
    checks: Checks,
}

fn compiled<Rel>(begin: u32, code: Box<[u8]>, relocs: Box<[Rel]>, rows: &[Row], frame: &[(u32, Frame)], lines: &[(u32, u32)], registers: &[RegisterRange], slots: &[u32], debug_size: Option<u32>, prologue: Option<u32>) -> Compiled<Rel> {
    Compiled {
        begin,
        code,
        relocs,
        rows: rows.iter().map(|r| RowOut { start: r.start, end: r.end, pad: r.pad }).collect::<Vec<_>>().into(),
        frame: frame.into(),
        lines: lines.into(),
        registers: registers.into(),
        slots: slots.into(),
        debug_size,
        prologue,
    }
}

impl Backend for X86 {
    type Reloc = XReloc;
    type Out = Object;

    fn configure(&mut self, step: u32, checks: Checks) {
        self.checks = checks;
        self.machine.tight = step > 0;
        #[cfg(feature = "check")]
        {
            self.machine.keep_loose = checks == Checks::Cheap;
        }
    }

    fn compile(&mut self, body: &Body, near: &[bool], name: &str) -> Result<Compiled<Self::Reloc>, String> {
        self.machine.asm.clear();
        let around = Around { is_local: &|g| near.get(g as usize).is_none_or(|n| *n) };
        let begin = self.machine.compile(body, &around).map_err(|e| e.to_string())?;
        #[cfg(feature = "check")]
        if self.checks != Checks::None {
            let r = if self.checks == Checks::All {
                self.machine.check_both(body, &around, begin, 0).map(|_| ())
            } else {
                self.machine.check_merged(begin, 0)
            };
            if let Err(e) = r {
                panic!("wrong machine code in {name}: {e}");
            }
        }
        Ok(compiled(
            begin,
            self.machine.asm.code[..].into(),
            self.machine.asm.relocs[..].into(),
            &self.machine.rows,
            &self.machine.frame,
            &self.machine.lines,
            &self.machine.registers,
            &self.machine.slot_at,
            None,
            None,
        ))
    }

    fn plain(&mut self, body: &Body, near: &[bool]) -> Result<Compiled<Self::Reloc>, String> {
        self.plain.asm.clear();
        let around = Around { is_local: &|g| near.get(g as usize).is_none_or(|n| *n) };
        let begin = self.plain.compile(body, &around).map_err(|e| e.to_string())?;
        Ok(compiled(
            begin,
            self.plain.asm.code[..].into(),
            self.plain.asm.relocs[..].into(),
            &self.plain.rows,
            &self.plain.frame,
            &self.plain.lines,
            &[],
            &self.plain.slot_at,
            None,
            None,
        ))
    }

    fn reloc_parts(r: &Self::Reloc) -> RelocParts {
        let fix = match r.fix {
            XFix::Rel => Fix::X86Rel,
            XFix::Call => Fix::X86Call,
            XFix::Got => Fix::X86Got,
            XFix::TpOff => Fix::X86TpOff,
            XFix::GotTpOff => Fix::X86GotTpOff,
            XFix::TlsGd => Fix::X86TlsGd,
        };
        RelocParts { at: r.at, sym: r.sym, add: r.add as i64, fix }
    }

    fn libs() -> &'static [&'static str; 5] {
        &machine::compile::LIBS
    }
}

impl Writer for Object {
    #[cfg(feature = "native-only")]
    fn embed(&mut self, bytes: &[u8]) {
        self.excluded(crate::lto::SECTION, bytes);
    }
    #[cfg(feature = "native-only")]
    fn split(&mut self, output: std::sync::Arc<object::Split>) {
        Object::split(self, output);
    }
    type Sym = Sym;
    type OutReloc = Rel;
    type Section = Section;

    fn new(debug: Option<(u8, [&str; 3])>) -> Result<Self, String> {
        Ok(Object::new(debug))
    }
    #[cfg(windows)]
    fn set_checksums(&mut self, checksums: object::Checksums) {
        Object::set_checksums(self, checksums);
    }
    fn set_personality(&mut self, sym: Self::Sym, _name: &str) -> Result<(), String> {
        Object::personality(self, sym);
        Ok(())
    }
    fn symbol(&mut self, name: &str, reach: Reach, _kind: OutKind) -> Result<Self::Sym, String> {
        Ok(Object::symbol(self, name, reach))
    }
    fn thread_symbol(&mut self, name: &str, reach: Reach) -> Result<Self::Sym, String> {
        Ok(Object::thread_symbol(self, name, reach))
    }
    fn function_symbol(&mut self, reach: Reach) -> Result<Self::Sym, String> {
        Ok(Object::function_symbol(self, reach))
    }
    fn another_name(&mut self, name: &str, reach: Reach, of: Self::Sym) -> Result<(), String> {
        Object::another_name(self, name, reach, of);
        Ok(())
    }
    fn data(&mut self, sym: Self::Sym, name: &str, place: Place, align: u32, bytes: &[u8], _size: u64, rels: &[Self::OutReloc]) -> Result<Self::Section, String> {
        Ok(Object::data(self, sym, name, place, align, bytes, rels))
    }
    fn data_in(&mut self, sym: Self::Sym, name: &str, section: &str, writable: bool, align: u32, bytes: &[u8], rels: &[Self::OutReloc]) -> Result<Self::Section, String> {
        Ok(Object::data_in(self, sym, name, section, writable, align, bytes, rels))
    }
    #[cfg(feature = "native-only")]
    fn coverage(&mut self, sym: Self::Sym, name: &str, section: &str, bytes: &[u8], rels: &mut [Self::OutReloc]) -> Result<Self::Section, String> {
        Object::coverage(self, sym, name, section, bytes, rels)
    }
    fn keep(&mut self, section: Self::Section) -> Result<(), String> {
        Object::keep(self, section);
        Ok(())
    }
    fn function(&mut self, sym: Self::Sym, name: &str, section: Option<&str>, align: u32, code: &[u8], rels: &[Self::OutReloc], calls: &[Call], frame: &[(u32, Change)], debug: Option<DebugOut<'_>>) -> Result<(), String> {
        let (routine, lines, blocks, variables, pieces, places): (Option<u32>, &[Line], &[Block], &[Variable], &[(u32, u32)], &[u8]) = match &debug {
            Some(d) => (d.routine, d.lines, d.blocks, d.variables, d.pieces, d.places),
            None => (None, &[], &[], &[], &[], &[]),
        };
        let f = Finished { sym, name, routine, code, align, rels, calls, frame, lines, blocks, variables, pieces, places };
        #[cfg(not(windows))]
        Object::function_in(self, &f, section);
        #[cfg(windows)]
        {
            if section.is_some() {
                return Err("a function in a section of its own on Windows".into());
            }
            Object::function(self, &f);
        }
        Ok(())
    }
    fn reloc(&self, at: u32, sym: Self::Sym, add: i64, fix: Fix, code: &[u8]) -> Result<Self::OutReloc, String> {
        let kind = match fix {
            Fix::X86Rel => object::Kind::Pc32,
            Fix::X86Call => object::Kind::Plt32,
            // The byte before the opcode says whether the instruction has a REX prefix.
            Fix::X86Got if at >= 3 && code[at as usize - 3] & 0xf0 == 0x40 => object::Kind::RexGotPcRelX,
            Fix::X86Got => object::Kind::GotPcRelX,
            Fix::X86TpOff => object::Kind::TpOff32,
            Fix::X86GotTpOff => object::Kind::GotTpOff,
            Fix::X86TlsGd => object::Kind::TlsGd,
            Fix::Abs64 => object::Kind::Abs64,
            other => return Err(format!("an {other:?} relocation on x86-64")),
        };
        Ok(Rel { at, kind, sym, add })
    }
    fn file(&mut self, path: &str) -> u32 {
        Object::file(self, path)
    }
    fn routine(&mut self, r: &std::sync::Arc<Routine>) -> u32 {
        Object::routine(self, r)
    }
    fn global(&mut self, g: Global, sym: Self::Sym) -> Result<(), String> {
        Object::global(self, g, sym);
        Ok(())
    }
    fn scripts(&mut self, bytes: &[u8]) -> Result<(), String> {
        Object::scripts(self, bytes);
        Ok(())
    }
    #[cfg(target_os = "windows")]
    fn error(&self) -> Option<String> {
        Object::error(self)
    }
    fn finish(self, types: &[(u32, std::sync::Arc<Type>)], spaces: &[(u32, std::sync::Arc<Space>)]) -> Result<Vec<u8>, String> {
        Ok(Object::finish(self, types, spaces))
    }
}

/// The functions through which a program reaches its allocator, as stock makes them at every opt-level: each jumps to the function
/// beside it, and the last one, without a target, does nothing.
pub fn allocator(functions: &[(String, Option<String>)], reach: Reach) -> Result<Vec<u8>, String> {
    let mut o = Object::new(None);
    for (name, to) in functions {
        let sym = o.function_symbol(reach);
        let rels: Vec<Rel> = to.iter().map(|t| Rel { at: 1, kind: object::Kind::Plt32, sym: o.symbol(t, Reach::Hidden), add: -4 }).collect();
        let (code, align): (&[u8], u32) = if to.is_some() { (&[0xe9, 0, 0, 0, 0], 8) } else { (&[0xc3], 1) };
        o.function(&Finished { sym, name, routine: None, code, align, rels: &rels, calls: &[], frame: &[], lines: &[], blocks: &[], variables: &[], pieces: &[], places: &[] });
    }
    Ok(o.finish(&[], &[]))
}
