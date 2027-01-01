//! The arm64 Darwin backend: the baseline AArch64 machine code generator and the Mach-O writer.
use std::collections::HashMap;

use form::Body;
use machine::arm64::Fix as AFix;
use machine::arm64_compile;
use machine::compile::Unit as Around;
use object::macho::{self, Fix as MFix, FunctionDebug, MachO, Reloc as MReloc, SymKind};
use object::{Call, Change, Global, Place, Reach, Routine, Space, Type};

use crate::emit::{Backend, Checks, Compiled, DebugOut, Fix, OutKind, RelocParts, RowOut, Writer};

#[derive(Default)]
pub(crate) struct Arm64 {
    compiler: arm64_compile::Compiler,
}

impl Backend for Arm64 {
    type Reloc = machine::arm64::Reloc;
    type Out = MachWriter;

    fn configure(&mut self, _step: u32, _checks: Checks) {}

    fn compile(&mut self, body: &Body, near: &[bool], _name: &str) -> Result<Compiled<Self::Reloc>, String> {
        let around = Around { is_local: &|g| near.get(g as usize).is_none_or(|n| *n) };
        let begin = self.compiler.compile(body, &around).map_err(|e| e.to_string())?;
        Ok(Compiled {
            begin,
            code: self.compiler.asm.code[..].into(),
            relocs: self.compiler.asm.relocs[..].into(),
            rows: self.compiler.rows.iter().map(|r| RowOut { start: r.start, end: r.end, pad: r.pad }).collect::<Vec<_>>().into(),
            frame: self.compiler.frame[..].into(),
            lines: self.compiler.lines[..].into(),
            registers: Box::default(),
            slots: self.compiler.slot_at[..].into(),
            debug_size: Some(self.compiler.frame_size + if self.compiler.frameless { 0 } else { 16 }),
            prologue: Some(self.compiler.prologue),
        })
    }

    fn plain(&mut self, _body: &Body, _near: &[bool]) -> Result<Compiled<Self::Reloc>, String> {
        Err("the simple generator on arm64-darwin".into())
    }

    fn reloc_parts(r: &Self::Reloc) -> RelocParts {
        let fix = match r.fix {
            AFix::Branch26 => Fix::ArmBranch26,
            AFix::Page21 => Fix::ArmPage21,
            AFix::PageOff12 => Fix::ArmPageOff12,
            AFix::GotPage21 => Fix::ArmGotPage21,
            AFix::GotPageOff12 => Fix::ArmGotPageOff12,
            AFix::TlvPage21 => Fix::ArmTlvPage21,
            AFix::TlvPageOff12 => Fix::ArmTlvPageOff12,
            AFix::Abs64 => Fix::Abs64,
        };
        RelocParts { at: r.at, sym: r.sym, add: r.add as i64, fix }
    }

    fn libs() -> &'static [&'static str; 5] {
        &arm64_compile::LIBS
    }
}

/// The adapter from the shared emitter to the ARM64 Mach-O writer.
pub(crate) struct MachWriter {
    o: MachO,
    next: u32,
    reaches: Vec<Reach>,
}

impl MachWriter {
    fn key(&mut self, reach: Reach) -> Result<u32, String> {
        let k = self.next;
        let next = k.checked_add(1).ok_or("too many symbols in a Mach-O object")?;
        if next >= macho::LIB {
            return Err("too many symbols in a Mach-O object".into());
        }
        self.next = next;
        self.reaches.push(reach);
        Ok(k)
    }
    fn reach(&self, k: u32) -> Result<Reach, String> {
        self.reaches.get(k as usize).copied().ok_or_else(|| format!("unknown symbol key {k}"))
    }
}

impl Writer for MachWriter {
    type Sym = u32;
    type OutReloc = MReloc;
    type Section = u32;

    fn new(debug: Option<(u8, [&str; 3])>) -> Result<Self, String> {
        let mut o = MachO::new();
        if let Some((version, [producer, name, directory])) = debug {
            o.set_debug(version, producer, name, directory)?;
        }
        Ok(MachWriter { o, next: 0, reaches: Vec::new() })
    }

    #[cfg(feature = "native-only")]
    fn embed(&mut self, bytes: &[u8]) {
        self.o.set_form(bytes);
    }

    #[cfg(feature = "native-only")]
    fn coverage(&mut self, _: u32, _: &str, _: &str, _: &[u8], _: &mut [MReloc]) -> Result<u32, String> {
        Err("coverage maps on Apple Silicon".into())
    }

    fn set_personality(&mut self, _sym: Self::Sym, name: &str) -> Result<(), String> {
        self.o.set_personality(name);
        Ok(())
    }

    fn symbol(&mut self, name: &str, reach: Reach, kind: OutKind) -> Result<Self::Sym, String> {
        let k = self.key(reach)?;
        let kind = match kind {
            OutKind::Function => SymKind::Function,
            OutKind::Data => SymKind::Data,
            OutKind::Thread => SymKind::Tls,
        };
        self.o.extern_symbol(k, name, kind);
        Ok(k)
    }

    fn thread_symbol(&mut self, name: &str, reach: Reach) -> Result<Self::Sym, String> {
        let k = self.key(reach)?;
        self.o.extern_symbol(k, name, SymKind::Tls);
        Ok(k)
    }

    fn function_symbol(&mut self, reach: Reach) -> Result<Self::Sym, String> {
        self.key(reach)
    }

    fn another_name(&mut self, _name: &str, _reach: Reach, _of: Self::Sym) -> Result<(), String> {
        Err("another name for a function on arm64-darwin".into())
    }

    fn data(&mut self, sym: Self::Sym, name: &str, place: Place, align: u32, bytes: &[u8], size: u64, rels: &[Self::OutReloc]) -> Result<Self::Section, String> {
        let reach = self.reach(sym)?;
        self.o.data(sym, name, reach, place, align, bytes, size, rels)?;
        Ok(sym)
    }

    fn data_in(&mut self, sym: Self::Sym, name: &str, section: &str, _writable: bool, align: u32, bytes: &[u8], rels: &[Self::OutReloc]) -> Result<Self::Section, String> {
        match section {
            "__DATA,__mod_init_func" | "__DATA,__mod_init_func,mod_init_funcs" => {
                self.o.initializer(sym, name, self.reach(sym)?, align, bytes, rels)?;
                Ok(sym)
            }
            _ => Err(format!("unsupported data section {section:?} on arm64-darwin")),
        }
    }

    fn keep(&mut self, sym: Self::Section) -> Result<(), String> {
        self.o.keep(sym)
    }

    fn function(&mut self, sym: Self::Sym, name: &str, section: Option<&str>, align: u32, code: &[u8], rels: &[Self::OutReloc], calls: &[Call], frame: &[(u32, Change)], debug: Option<DebugOut<'_>>) -> Result<(), String> {
        if section.is_some() {
            return Err("a function in a section of its own on arm64-darwin".into());
        }
        let reach = self.reach(sym)?;
        self.o.function(sym, name, reach, align, code, rels, calls)?;
        if let [(_, Change::Size(size))] = frame {
            self.o.frameless(sym, *size)?;
        } else {
            for (k, &(_, change)) in frame.iter().enumerate() {
                if !matches!(change, Change::Saved(r, n) if r as usize == k + 19 && n as usize == 24 + 8 * k) {
                    return Err("unsupported frame on arm64-darwin".into());
                }
            }
            self.o.saved_integers(sym, frame.len())?;
        }
        if let Some(d) = debug {
            self.o.set_function_debug(sym, FunctionDebug {
                routine: d.routine,
                lines: d.lines.to_vec(),
                blocks: d.blocks.to_vec(),
                variables: d.variables.to_vec(),
                pieces: d.pieces.to_vec(),
                places: d.places.to_vec(),
            })?;
        }
        Ok(())
    }

    fn reloc(&self, at: u32, sym: Self::Sym, add: i64, fix: Fix, _code: &[u8]) -> Result<Self::OutReloc, String> {
        let fix = match fix {
            Fix::Abs64 => MFix::Abs64,
            Fix::ArmBranch26 => MFix::Branch26,
            Fix::ArmPage21 => MFix::Page21,
            Fix::ArmPageOff12 => MFix::PageOff12,
            Fix::ArmGotPage21 => MFix::GotPage21,
            Fix::ArmGotPageOff12 => MFix::GotPageOff12,
            Fix::ArmTlvPage21 => MFix::TlvPage21,
            Fix::ArmTlvPageOff12 => MFix::TlvPageOff12,
            other => return Err(format!("an {other:?} relocation on arm64-darwin")),
        };
        Ok(MReloc { at, sym, add, fix })
    }

    fn file(&mut self, path: &str) -> u32 {
        self.o.file(path)
    }

    fn routine(&mut self, r: &std::sync::Arc<Routine>) -> u32 {
        self.o.routine(r)
    }

    fn global(&mut self, g: Global, sym: Self::Sym) -> Result<(), String> {
        self.o.global(g, sym)
    }

    fn scripts(&mut self, _bytes: &[u8]) -> Result<(), String> {
        Err("debug scripts in the object on arm64-darwin".into())
    }

    fn finish(self, types: &[(u32, std::sync::Arc<Type>)], spaces: &[(u32, std::sync::Arc<Space>)]) -> Result<Vec<u8>, String> {
        self.o.finish_with(types, spaces)
    }
}

/// Emits an ARM64 Mach-O object for a filled unit. Unsupported units return an error so the caller falls back to LLVM.
pub(crate) fn object(unit: crate::Unit, hidden: bool, level: rustc_session::config::OptLevel, _merge: bool, _alone: bool, cost: Option<&mut crate::cost::Cost>) -> Result<Vec<u8>, String> {
    // Mach-O has no alias emitter or secondary backend. A refusal must
    // propagate even when this is the final LTO output.
    crate::emit::object_with::<Arm64>(unit, hidden, level, false, false, cost)
}

/// ARM64 allocator stubs: a direct branch to the default implementation, and a `ret` for the no-op shim.
pub(crate) fn allocator(functions: &[(String, Option<String>)], reach: Reach) -> Result<Vec<u8>, String> {
    let mut o = MachO::new();
    let mut keys: HashMap<&str, u32> = HashMap::new();
    for (i, (name, _)) in functions.iter().enumerate() {
        keys.insert(name.as_str(), u32::try_from(i).map_err(|_| "too many allocator functions")?);
    }
    let mut next = functions.len() as u32;
    let mut externs: Vec<(u32, String)> = vec![];
    let mut bodies = vec![];
    for (i, (name, to)) in functions.iter().enumerate() {
        let key = i as u32;
        let mut rels = vec![];
        let code: &[u8] = if let Some(to) = to {
            let target = match keys.get(to.as_str()).copied() {
                Some(t) => t,
                None => {
                    let k = next;
                    next = next.checked_add(1).ok_or("too many allocator symbols")?;
                    externs.push((k, to.strip_prefix('\u{1}').unwrap_or(to).to_string()));
                    k
                }
            };
            rels.push(MReloc { at: 0, sym: target, add: 0, fix: MFix::Branch26 });
            &[0x00, 0x00, 0x00, 0x14]
        } else {
            &[0xc0, 0x03, 0x5f, 0xd6]
        };
        bodies.push((key, name, code, rels));
    }
    for (k, name) in externs {
        o.extern_symbol(k, &name, SymKind::Function);
    }
    for (key, name, code, rels) in bodies {
        let name = name.strip_prefix('\u{1}').unwrap_or(name);
        o.function(key, name, reach, 4, code, &rels, &[])?;
    }
    o.finish()
}
