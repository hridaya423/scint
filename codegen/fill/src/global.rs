//! Linux global, naked and inline assembly. Relocatable linking keeps both halves in one codegen unit,
//! including when rustc saves an object for incremental compilation or --emit=obj.
use crate::cx::{Assembly, Cx, Raw};
use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_codegen_ssa::back::symbol_export::escape_symbol_name;
use rustc_codegen_ssa::common::asm_const_to_str;
use rustc_codegen_ssa::traits::GlobalAsmOperandRef;
use rustc_fs_util::TempDirBuilder;
use rustc_hir::attrs::Linkage;
use rustc_middle::mir::interpret::{GlobalAlloc, PointerArithmetic, Scalar};
use rustc_middle::mono::Visibility;
use rustc_middle::ty::Instance;
use rustc_middle::ty::layout::LayoutOf;
use std::fmt::Write;
use std::fs;
use std::io;
use std::process::Command;

impl<'tcx> Cx<'tcx> {
    pub fn append_assembly(&mut self, template: &[InlineAsmTemplatePiece], operands: &[GlobalAsmOperandRef<'tcx>], options: InlineAsmOptions) {
        let tcx = self.tcx;
        let mut text = String::new();
        for part in template {
            let (operand_idx, span) = match *part {
                InlineAsmTemplatePiece::String(ref s) => {
                    text.push_str(s);
                    continue;
                }
                InlineAsmTemplatePiece::Placeholder { operand_idx, span, .. } => (operand_idx, span),
            };
            let (instance, add) = match operands[operand_idx] {
                GlobalAsmOperandRef::Const { value: Scalar::Int(n), ty } => {
                    text.push_str(&asm_const_to_str(tcx, span, n, self.layout_of(ty)));
                    continue;
                }
                GlobalAsmOperandRef::Const { value: Scalar::Ptr(p, _), .. } => {
                    let (prov, offset) = p.prov_and_relative_offset();
                    let instance = match tcx.global_alloc(prov.alloc_id()) {
                        GlobalAlloc::Function { instance, .. } => instance,
                        GlobalAlloc::Static(id) => Instance::mono(tcx, id),
                        _ => tcx.dcx().span_fatal(span, "unsupported pointer in global assembly"),
                    };
                    (instance, tcx.sign_extend_to_target_isize(offset.bytes()))
                }
                GlobalAsmOperandRef::SymThreadLocalStatic { def_id } => (Instance::mono(tcx, def_id), 0),
            };
            let name = tcx.symbol_name(instance).name;
            let spelling = name.strip_prefix('\u{1}').unwrap_or(name);
            // A local Rust definition must be visible to the assembler's object only until ld -r.
            if let Some(&id) = self.by_name.borrow().get(name) {
                let symbol = &mut self.symbols.borrow_mut()[id as usize];
                if matches!(symbol.linkage, Some((Linkage::Internal, _))) {
                    symbol.linkage = Some((Linkage::External, Visibility::Hidden));
                    self.assembly.get_mut().local.push(spelling.to_owned());
                }
            }
            text.push_str(&escape_symbol_name(tcx, spelling, span));
            if add != 0 {
                write!(text, "{add:+}").unwrap();
            }
        }
        self.assembly.get_mut().append_text(&text, options);
    }
}

impl Assembly {
    // Let as resolve labels, directives and relocations in one pass per codegen unit.
    // ld -r joins the wrapper to its callers before its symbol becomes local.
    pub fn inline(&mut self, unit: &str, text: &str, options: InlineAsmOptions, wrapper: Raw, at: usize) -> String {
        let name = format!("__scint_inline.{unit}.{}", self.count);
        self.count += 1;
        self.local.push(name.clone());
        writeln!(self.source, ".pushsection \".text.{name}\",\"ax\",@progbits\n.p2align 4").unwrap();
        writeln!(self.source, ".globl \"{name}\"\n.hidden \"{name}\"\n.type \"{name}\",@function\n\"{name}\":\n.cfi_startproc").unwrap();
        let mut frame = wrapper.frame.into_iter().peekable();
        for (i, byte) in wrapper.code.into_iter().enumerate() {
            if i == at {
                self.append_text(text, options);
            }
            writeln!(self.source, ".byte {byte}").unwrap();
            if let Some((_, size)) = frame.next_if(|&(end, _)| end as usize == i + 1) {
                writeln!(self.source, ".cfi_def_cfa_offset {size}").unwrap();
            }
        }
        writeln!(self.source, ".cfi_endproc\n.size \"{name}\",.-\"{name}\"\n.popsection").unwrap();
        name
    }

    fn append_text(&mut self, text: &str, options: InlineAsmOptions) {
        let source = &mut self.source;
        source.push_str(if options.contains(InlineAsmOptions::ATT_SYNTAX) { "\n.att_syntax\n" } else { "\n.intel_syntax noprefix\n" });
        // GNU as expects # comments. Keep literal slashes in quoted names, data and paths.
        for line in text.lines() {
            let mut quoted = false;
            let mut chars = line.char_indices().peekable();
            let mut end = line.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' if quoted => { chars.next(); }
                    '"' => quoted = !quoted,
                    '#' if !quoted => break,
                    '/' if !quoted && chars.peek().is_some_and(|x| x.1 == '/') => { end = i; break; }
                    _ => {}
                }
            }
            source.push_str(&line[..end]);
            source.push('\n');
        }
        source.push_str(".att_syntax\n");
    }
}

fn run(command: &mut Command) -> io::Result<()> {
    let tool = command.get_program().to_string_lossy().into_owned();
    let output = command.output().map_err(|e| io::Error::new(e.kind(), format!("cannot launch {tool}: {e}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!("{tool} exited with {}: {}", output.status, String::from_utf8_lossy(&output.stderr))));
    }
    Ok(())
}

impl Assembly {
    // An rlib can need both a linkable object and a copy in its LTO form. The two
    // must see the same file contents even if an input changes during compilation.
    pub fn object(&mut self) -> io::Result<&[u8]> {
        if self.assembled.is_none() {
            self.assembled = Some(self.assemble()?);
        }
        Ok(self.assembled.as_deref().unwrap())
    }

    fn assemble(&self) -> io::Result<Vec<u8>> {
        let scratch = TempDirBuilder::new().prefix("scint-asm-").tempdir_in(std::env::temp_dir())?;
        let dir = scratch.path();
        let (source, asm) = (dir.join("global.s"), dir.join("global.o"));
        fs::write(&source, &self.source)?;
        run(Command::new("as").args(["--64", "--fatal-warnings", "--noexecstack", "-o"]).arg(&asm).arg(source))?;
        fs::read(asm)
    }

    pub fn combine(mut self, code: &[u8]) -> io::Result<Vec<u8>> {
        let local = std::mem::take(&mut self.local);
        combine(code, &[self.object()?], local.iter().map(String::as_str))
    }
}

pub fn combine<'a>(code: &[u8], objects: &[&[u8]], local: impl Iterator<Item = &'a str>) -> io::Result<Vec<u8>> {
    let scratch = TempDirBuilder::new().prefix("scint-link-").tempdir_in(std::env::temp_dir())?;
    let dir = scratch.path();
    let (rust, out) = (dir.join("rust.o"), dir.join("unit.o"));
    fs::write(&rust, code)?;
    let mut link = Command::new("ld");
    link.args(["-r", "-o"]).arg(&out).arg(rust);
    for (i, object) in objects.iter().enumerate() {
        let file = dir.join(format!("{i}.o"));
        fs::write(&file, object)?;
        link.arg(file);
    }
    run(&mut link)?;
    let mut names = local.peekable();
    if names.peek().is_some() {
        run(Command::new("objcopy").args(names.map(|s| format!("--localize-symbol={s}"))).arg(&out))?;
    }
    fs::read(out)
}
