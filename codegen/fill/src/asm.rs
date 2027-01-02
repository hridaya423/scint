//! Inline assembly and instructions that Rust calls by their LLVM name. Each text becomes a function of its own whose only argument
//! points to the operands, 16 bytes apart: it loads the registers, runs the instructions and stores the results. When LLVM is available,
//! prefer it for optimized code if the call would cost more than the instructions.
use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_codegen_ssa::MemFlags;
use rustc_codegen_ssa::common::IntPredicate;
use rustc_codegen_ssa::mir::operand::OperandRef;
#[cfg(not(target_arch = "aarch64"))]
use rustc_codegen_ssa::mir::place::PlaceRef;
use rustc_codegen_ssa::traits::*;
use rustc_abi::{Align, Size};
#[cfg(not(target_arch = "aarch64"))]
use rustc_abi::BackendRepr;
use rustc_hir::attrs::Linkage;
#[cfg(not(target_arch = "aarch64"))]
use rustc_middle::mir::interpret::Scalar;
use rustc_middle::mono::Visibility;
#[cfg(not(target_arch = "aarch64"))]
use rustc_middle::ty::layout::LayoutOf;
#[cfg(not(target_arch = "aarch64"))]
use rustc_target::asm::{InlineAsmReg, InlineAsmRegClass, InlineAsmRegOrRegClass, X86InlineAsmRegClass as Class};

use crate::assembler::{KEPT, R, access, assemble};
#[cfg(not(target_arch = "aarch64"))]
use crate::assembler::{Arg, GENERAL, argument};
use crate::bx::Bx;
use crate::cx::{Kind, Raw};
use crate::value::{T, Val};

/// The function around the instructions: loads `ins`, runs `body`, stores `outs`. `used` are all registers that may change.
/// Also returns the body offset for assembly that must stay as text until the assembler runs.
fn wrap(body: &[u8], ins: &[(R, u32)], outs: &[(R, u32)], used: u32) -> Option<(Raw, usize)> {
    const RDI: R = 7;
    let mut o = Vec::new();
    let mut frame = Vec::new();
    let mut size = 8;
    let push = |o: &mut Vec<u8>, r: R| {
        if r >= 8 {
            o.push(0x41);
        }
        o.push(0x50 | r & 7);
    };
    let kept: Vec<R> = (0..16).filter(|r| (used & KEPT) >> r & 1 != 0).collect();
    for &r in kept.iter().chain([&RDI]) {
        push(&mut o, r);
        size += 8;
        frame.push((o.len() as u32, size));
    }
    // The stack is aligned as in any function that calls.
    let gap = size % 16 != 0;
    if gap {
        o.extend([0x48, 0x8d, 0x64, 0x24, 0xf8]);
        size += 8;
        frame.push((o.len() as u32, size));
    }
    for &(r, at) in ins.iter().filter(|x| x.0 != RDI).chain(ins.iter().filter(|x| x.0 == RDI)) {
        access(&mut o, r, RDI, at, false);
    }
    let at = o.len();
    o.extend_from_slice(body);
    // The operands' address goes into a register that holds no result.
    let free = [11, 10, 9, 8, 7, 6, 2, 1, 0].into_iter().find(|r| outs.iter().all(|x| x.0 != *r))?;
    if gap {
        o.extend([0x48, 0x8d, 0x64, 0x24, 0x08]);
        size -= 8;
        frame.push((o.len() as u32, size));
    }
    let pop = |o: &mut Vec<u8>, r: R| {
        if r >= 8 {
            o.push(0x41);
        }
        o.push(0x58 | r & 7);
    };
    pop(&mut o, free);
    size -= 8;
    frame.push((o.len() as u32, size));
    for &(r, at) in outs {
        access(&mut o, r, free, at, true);
    }
    for &r in kept.iter().rev() {
        pop(&mut o, r);
        size -= 8;
        frame.push((o.len() as u32, size));
    }
    o.push(0xc3);
    Some((Raw { sym: 0, code: o, frame }, at))
}

impl<'tcx> Bx<'_, 'tcx> {
    /// Calls the function for these instructions with the address of its operands.
    fn run(&mut self, body: &[u8], ins: &[(R, u32)], outs: &[(R, u32)], used: u32, operands: Val) -> bool {
        let Some((raw, _)) = wrap(body, ins, outs, used) else { return false };
        self.raw_call(raw, operands)
    }

    pub(crate) fn raw_name(&mut self, mut raw: Raw) -> String {
        let known = self.cx.raw.borrow().iter().find(|r| r.code == raw.code).map(|r| r.sym);
        let sym = known.unwrap_or_else(|| {
            let name = format!(".Lasm.{}", self.cx.raw.borrow().len());
            raw.sym = self.cx.outside(&name, Kind::Function);
            self.cx.symbols.borrow_mut()[raw.sym as usize].linkage = Some((Linkage::Internal, Visibility::Default));
            let s = raw.sym;
            self.cx.raw.borrow_mut().push(raw);
            s
        });
        self.cx.symbols.borrow()[sym as usize].name.clone()
    }
    fn raw_call(&mut self, raw: Raw, operands: Val) -> bool {
        let name = self.raw_name(raw);
        self.runtime(&name, &[operands], T::Void);
        true
    }
    #[cfg(target_arch = "aarch64")]
    pub fn arm_register_call(&mut self, op: &str, args: &[OperandRef<'tcx, Val>], result: T) -> Option<Val> {
        use rustc_codegen_ssa::mir::operand::OperandValue;
        if op == "neon.uaddlv.i32.v16i8" {
            let [arg] = args else { return None };
            let OperandValue::Immediate(v) = arg.val else { return None };
            if v.ty.machine() != Some(form::Ty::V128) || result.machine() != Some(form::Ty::I32) {
                return None;
            }
            // UADDLV produces a halfword in h0. Return it zero-extended in w0.
            return Some(self.arm_leaf(&[0x6e303800, 0x0e023c00], &[v], result));
        }
        if op == "neon.pmull64" {
            let [a, b] = args else { return None };
            let (OperandValue::Immediate(x), OperandValue::Immediate(y)) = (a.val, b.val) else {
                return None;
            };
            if x.ty != T::I64 || y.ty != T::I64 || !matches!(result, T::Vector(_)) {
                return None;
            }
            // PMULL takes two scalar inputs in vector registers and returns all of v0.
            return Some(self.arm_leaf(&[0x9e670000, 0x9e670021, 0x0ee1e000], &[x, y], result));
        }
        if let Some(kind) = op.strip_prefix("crc32") {
            use form::Ty::{I32, I64};

            // The byte and halfword instructions also take a full W register.
            let (word, data) = match kind {
                "b" => (0x1ac14000, I32),
                "h" => (0x1ac14400, I32),
                "w" => (0x1ac14800, I32),
                "x" => (0x9ac14c00, I64),
                "cb" => (0x1ac15000, I32),
                "ch" => (0x1ac15400, I32),
                "cw" => (0x1ac15800, I32),
                "cx" => (0x9ac15c00, I64),
                _ => return None,
            };
            let [a, b] = args else { return None };
            let (OperandValue::Immediate(x), OperandValue::Immediate(y)) = (a.val, b.val) else {
                return None;
            };
            if result.machine() != Some(I32) || x.ty.machine() != Some(I32) || y.ty.machine() != Some(data) {
                return None;
            }
            return Some(self.arm_leaf(&[word], &[x, y], result));
        }
        // The AArch64 vector calling convention places operands in v0..v2
        // and returns v0, matching the destructive first operand.
        let word = match (op, args.len()) {
            ("neon.addp.v2i32", 2) => 0x0ea1bc00,
            ("neon.uaddlp.v8i16.v16i8", 1) => 0x6e202800,
            ("neon.uaddlp.v4i32.v8i16", 1) => 0x6e602800,
            ("neon.uaddlp.v2i64.v4i32", 1) => 0x6ea02800,
            ("crypto.sha256h", 3) => 0x5e024020,
            ("crypto.sha256h2", 3) => 0x5e025020,
            ("crypto.sha256su0", 2) => 0x5e282820,
            ("crypto.sha256su1", 3) => 0x5e026020,
            ("crypto.sha512h", 3) => 0xce628020,
            ("crypto.sha512h2", 3) => 0xce628420,
            ("crypto.sha512su0", 2) => 0xcec08020,
            ("crypto.sha512su1", 3) => 0xce628820,
            _ => return None,
        };
        if result.machine() != Some(form::Ty::V128) {
            return None;
        }
        let mut regs = [Val::undef(T::Void); 3];
        for (arg, r) in args.iter().zip(&mut regs) {
            let OperandValue::Immediate(v) = arg.val else { return None };
            if v.ty.machine() != Some(form::Ty::V128) {
                return None;
            }
            *r = v;
        }
        Some(self.arm_leaf(&[word], &regs[..args.len()], result))
    }

    #[cfg(target_arch = "aarch64")]
    fn arm_leaf(&mut self, words: &[u32], args: &[Val], result: T) -> Val {
        let code = [0xa9bf7bfd, 0x910003fd].into_iter()
            .chain(words.iter().copied()).chain([0xa8c17bfd, 0xd65f03c0])
            .flat_map(u32::to_le_bytes).collect();
        let name = self.raw_name(Raw { sym: 0, code, frame: Vec::new() });
        self.runtime(&name, args, result)
    }

    fn room(&mut self, operands: usize) -> Val {
        self.alloca(Size::from_bytes(16 * operands.max(1)), Align::from_bytes(16).unwrap())
    }

    /// Runs assembly. Says no, without having made anything that matters, if a part of it is not known here.
    pub fn assembly(&mut self, template: &[InlineAsmTemplatePiece], operands: &[InlineAsmOperandRef<'tcx, Self>], options: InlineAsmOptions) -> bool {
        #[cfg(target_arch = "aarch64")]
        return self.arm_assembly(template, operands, options);
        #[cfg(not(target_arch = "aarch64"))]
        self.x86_assembly(template, operands, options)
    }

    #[cfg(target_arch = "aarch64")]
    fn arm_assembly(&mut self, template: &[InlineAsmTemplatePiece], operands: &[InlineAsmOperandRef<'tcx, Self>], options: InlineAsmOptions) -> bool {
        use InlineAsmOperandRef as Op;
        if options.intersects(InlineAsmOptions::MAY_UNWIND | InlineAsmOptions::NORETURN) {
            return false;
        }
        let rendered: String = template.iter().map(|p| p.to_string()).collect();
        let text = rendered.trim();
        let empty = text.is_empty() || text.strip_prefix("/*").and_then(|s| s.strip_suffix("*/"))
            .is_some_and(|s| !s.contains("*/") && !s.contains("/*"));
        let output = |op: &InlineAsmOperandRef<'tcx, Self>, n| matches!(op, Op::Out { place: Some(p), .. } if p.layout.size.bytes() == n);
        let input = |op: &InlineAsmOperandRef<'tcx, Self>, n| matches!(op, Op::In { value: v, .. } if v.layout.size.bytes() == n);
        // The opaque call keeps operations written in asm out of the optimizer.
        // x0 points to 16-byte slots in template operand order.
        let mut code: Vec<u32> = vec![0xa9bf7bfd, 0x910003fd];
        match (text, operands) {
            // Apple's autorelease marker is a no-op. Keep the operand in x0 for
            // assembly which names it explicitly, even in an out-of-line thunk.
            ("mov fp, fp" | "mov x29, x29", []) => code.push(0xaa1d03fd),
            ("mov fp, fp" | "mov x29, x29",
                [x @ Op::In { reg: rustc_target::asm::InlineAsmRegOrRegClass::Reg(r), .. }])
                if input(x, 8) && r.name() == "x0" =>
            {
                code.extend([0xf9400000, 0xaa1d03fd]);
            }
            (s, [Op::InOut { in_value, out_place: Some(place), .. }])
                if !empty && in_value.layout.size == place.layout.size =>
            {
                code.extend(match (s, place.layout.size.bytes()) {
                    ("fsqrt {0:h}, {0:h}", 2) => [0x7d400000, 0x1ee1c000, 0x7d000000],
                    ("fsqrt {0:s}, {0:s}", 4) => [0xbd400000, 0x1e21c000, 0xbd000000],
                    ("fsqrt {0:d}, {0:d}", 8) => [0xfd400000, 0x1e61c000, 0xfd000000],
                    ("frintn {0:h}, {0:h}", 2) => [0x7d400000, 0x1ee44000, 0x7d000000],
                    ("frintn {0:s}, {0:s}", 4) => [0xbd400000, 0x1e244000, 0xbd000000],
                    ("frintn {0:d}, {0:d}", 8) => [0xfd400000, 0x1e644000, 0xfd000000],
                    _ => return false,
                });
            }
            ("nop", []) => code.push(0xd503201f),
            ("msr dit, #1", []) => code.push(0xd503415f),
            ("msr dit, #0", []) => code.push(0xd503405f),
            ("sb", []) => code.push(0xd50330ff),
            ("isb sy" | "isb", []) => code.push(0xd5033fdf),
            ("dsb nsh\nisb sy", []) => code.extend([0xd503379f, 0xd5033fdf]),
            ("mrs {0}, dit", [dst]) if output(dst, 8) => code.extend([0xd53b42a9, 0xf9000009]),
            ("msr dit, {0}", [x]) if input(x, 8) => code.extend([0xf9400009, 0xd51b42a9]),
            (s, [dst, x]) if s.starts_with("fcvt") => {
                code.extend(match s {
                    "fcvt {0:s}, {1:h}" if output(dst, 4) && input(x, 2) => [0x7d402001, 0x1ee24020, 0xbd000000],
                    "fcvt {0:d}, {1:h}" if output(dst, 8) && input(x, 2) => [0x7d402001, 0x1ee2c020, 0xfd000000],
                    "fcvt {0:h}, {1:s}" if output(dst, 2) && input(x, 4) => [0xbd401001, 0x1e23c020, 0x7d000000],
                    "fcvt {0:h}, {1:d}" if output(dst, 2) && input(x, 8) => [0xfd400801, 0x1e63c020, 0x7d000000],
                    "fcvtl {0:v}.4s, {1:v}.4h" if output(dst, 16) && input(x, 8) => [0xfd400801, 0x0e217820, 0x3d800000],
                    "fcvtn {0:v}.4h, {1:v}.4s" if output(dst, 8) && input(x, 16) => [0x3dc00401, 0x0e216820, 0xfd000000],
                    _ => return false,
                });
            }
            ("fcvtl {2:v}.4s, {3:v}.4h\nfcvtl {0:v}.2d, {2:v}.2s\nfcvtl2 {1:v}.2d, {2:v}.4s",
                [lo, hi, Op::Out { place: None, .. }, x]) if output(lo, 16) && output(hi, 16) && input(x, 8) =>
            {
                code.extend([0xfd401803, 0x0e217862, 0x0e617840, 0x4e617841, 0x3d800000, 0x3d800401]);
            }
            ("fcvtn {1:v}.2s, {2:v}.2d\nfcvtn2 {1:v}.4s, {3:v}.2d\nfcvtn {0:v}.4h, {1:v}.4s",
                [dst, Op::Out { place: None, .. }, lo, hi]) if output(dst, 8) && input(lo, 16) && input(hi, 16) =>
            {
                // Narrow through f32 in the specified order. A direct f64-to-f16
                // conversion can round differently at a half-precision midpoint.
                code.extend([0x3dc00802, 0x3dc00c03, 0x0e616841, 0x4e616861, 0x0e216820, 0xfd000000]);
            }
            (s, [dst, a, b]) if output(dst, 2) && input(a, 2) && input(b, 2) => {
                let word = match s.strip_suffix(" {0:h}, {1:h}, {2:h}") {
                    Some("fadd") => 0x1ee22820,
                    Some("fsub") => 0x1ee23820,
                    Some("fmul") => 0x1ee20820,
                    Some("fdiv") => 0x1ee21820,
                    _ => return false,
                };
                code.extend([0x7d402001, 0x7d404002, word, 0x7d000000]);
            }
            ("shrn {0:v}.8b, {1:v}.8h, #4", [dst, x]) if output(dst, 8) && input(x, 16) => {
                code.extend([0x3dc00400, 0x0f0c8400, 0xfd000000]);
            }
            (s, [dst, x, y]) if output(dst, 16) && input(x, 16) && input(y, 16) => {
                let op = match s.strip_suffix(" {0:v}.16b, {1:v}.16b, {2:v}.16b") {
                    Some("cmeq") => 0x6e218c00,
                    Some("and") => 0x4e211c00,
                    Some("orr") => 0x4ea11c00,
                    Some("eor") => 0x6e211c00,
                    _ => return false,
                };
                code.extend([0x3dc00400, 0x3dc00801, op, 0x3d800000]);
            }
            (s, [Op::Out { place: None, .. }, a, b, Op::InOut { in_value, out_place: Some(p), .. }, yes, no])
                if input(yes, 2) && input(no, 2) && in_value.layout.size.bytes() == 2
                    && p.layout.size.bytes() == 2 =>
            {
                // Keep the branch-free select. The comparison width varies but
                // only the low halfword of the chosen value is observable.
                let Some((body, cond)) = s.rsplit_once(", ") else { return false };
                let ne = match cond { "EQ" => 0, "NE" => 1 << 12, _ => return false };
                let (load_a, load_b, xor, test, select) = match body {
                    "eor {0:w}, {1:w}, {2:w}\ntst {0:w}, 0xffff\ncsel {3:w}, {4:w}, {5:w}"
                        if input(a, 2) && input(b, 2) =>
                        (0x79402009, 0x7940400a, 0x4a0a0129, 0x72003d3f, 0x1a8c016b),
                    "eor {0:w}, {1:w}, {2:w}\ncmp {0:w}, 0\ncsel {3:w}, {4:w}, {5:w}"
                        if input(a, 4) && input(b, 4) =>
                        (0xb9401009, 0xb940200a, 0x4a0a0129, 0x7100013f, 0x1a8c016b),
                    "eor {0:x}, {1:x}, {2:x}\ncmp {0:x}, 0\ncsel {3:x}, {4:x}, {5:x}"
                        if input(a, 8) && input(b, 8) =>
                        (0xf9400809, 0xf940100a, 0xca0a0129, 0xf100013f, 0x9a8c016b),
                    _ => return false,
                };
                code.extend([load_a, load_b, 0x7940800b, 0x7940a00c, xor, test, select | ne, 0x7900600b]);
            }
            ("# {0}", [Op::In { .. }]) => {}
            _ if empty && operands.iter().all(|op| matches!(op, Op::In { .. } | Op::InOut { .. })) => {}
            _ => return false,
        }
        let align = Align::from_bytes(16).unwrap();
        let room = self.room(operands.len());
        for (k, op) in operands.iter().enumerate() {
            if let Op::In { value: v, .. } | Op::InOut { in_value: v, .. } = op {
                if v.layout.size.bytes() > 16 || !matches!(v.val, rustc_codegen_ssa::mir::operand::OperandValue::Immediate(_)) {
                    return false;
                }
                let at = self.step(room, 16 * k as i64);
                let x = self.from_immediate(v.immediate());
                self.store_with_flags(x, at, align, MemFlags::VOLATILE);
            }
        }
        if empty {
            self.fence(form::order::SEQ_CST | form::Atomic::WEAK);
        } else {
            code.extend([0xa8c17bfd, 0xd65f03c0]);
            let raw = Raw { sym: 0, code: code.into_iter().flat_map(u32::to_le_bytes).collect(), frame: vec![] };
            self.raw_call(raw, room);
        }
        for (k, op) in operands.iter().enumerate() {
            if let Op::Out { place: Some(p), .. } | Op::InOut { out_place: Some(p), .. } = op {
                if let Op::InOut { in_value: v, .. } = op && p.layout.size != v.layout.size { return false; }
                let at = self.step(room, 16 * k as i64);
                let n = self.const_usize(p.layout.size.bytes());
                self.memcpy(p.val.llval, p.val.align, at, align, n, MemFlags::VOLATILE, None);
            }
        }
        true
    }

    #[cfg(not(target_arch = "aarch64"))]
    fn x86_assembly(&mut self, template: &[InlineAsmTemplatePiece], operands: &[InlineAsmOperandRef<'tcx, Self>], options: InlineAsmOptions) -> bool {
        use InlineAsmOperandRef as Op;
        let att = options.contains(InlineAsmOptions::ATT_SYNTAX);
        if options.contains(InlineAsmOptions::MAY_UNWIND) || att && !cfg!(feature = "native-only") {
            return false;
        }
        // Registers that are named come first, then each class takes what is left.
        let mut taken = 1 << 4 | 1 << 5u32;
        let number = |r: InlineAsmReg| match argument(&r.name()) {
            Some(Arg::Reg(r, _)) => Some(r),
            _ => None,
        };
        let mut regs: Vec<Option<R>> = Vec::new();
        for op in operands {
            regs.push(match op {
                Op::In { reg: InlineAsmRegOrRegClass::Reg(r), .. } | Op::InOut { reg: InlineAsmRegOrRegClass::Reg(r), .. } => match number(*r) {
                    None => return false,
                    r => r,
                },
                // What is only lost is of no interest if a call may lose it anyway.
                Op::Out { reg: InlineAsmRegOrRegClass::Reg(r), place, .. } => match number(*r) {
                    None if place.is_some() => return false,
                    r => r,
                },
                _ => None,
            });
            if let Some(Some(r)) = regs.last() {
                taken |= 1 << r;
            }
        }
        for (k, op) in operands.iter().enumerate() {
            let (Op::In { reg: InlineAsmRegOrRegClass::RegClass(c), .. } | Op::Out { reg: InlineAsmRegOrRegClass::RegClass(c), .. } | Op::InOut { reg: InlineAsmRegOrRegClass::RegClass(c), .. }) = op else { continue };
            let from: &[R] = match c {
                InlineAsmRegClass::X86(Class::reg | Class::reg_byte) => &[1, 6, 8, 9, 10, 11, 2, 0, 7, 12, 13, 14, 15],
                InlineAsmRegClass::X86(Class::reg_abcd) => &[1, 2, 0, 3],
                InlineAsmRegClass::X86(Class::xmm_reg) => &[16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31],
                _ => return false,
            };
            let Some(&r) = from.iter().find(|r| taken >> **r & 1 == 0) else { return false };
            taken |= 1 << r;
            regs[k] = Some(r);
        }
        let mut text = String::new();
        for p in template {
            match p {
                InlineAsmTemplatePiece::String(s) => text.push_str(s),
                InlineAsmTemplatePiece::Placeholder { operand_idx, modifier, span } => match (&operands[*operand_idx], regs[*operand_idx]) {
                    (Op::Const { value: Scalar::Int(n), ty }, _) => text.push_str(&rustc_codegen_ssa::common::asm_const_to_str(self.tcx, *span, *n, self.layout_of(*ty))),
                    (_, Some(r)) if r >= 16 && matches!(modifier, None | Some('x')) => {
                        if att {
                            text.push('%');
                        }
                        text.push_str(&format!("xmm{}", r - 16));
                    }
                    (op, Some(r)) if r < 16 => {
                        if att {
                            text.push('%');
                        }
                        let byte = matches!(op, Op::In { reg, .. } | Op::Out { reg, .. } | Op::InOut { reg, .. } if reg.reg_class() == InlineAsmRegClass::X86(Class::reg_byte));
                        text.push_str(GENERAL[r as usize][match modifier {
                            None if byte => 0,
                            Some('l') => 0,
                            Some('x') => 1,
                            Some('e') => 2,
                            None | Some('r') => 3,
                            _ => return false,
                        }]);
                    }
                    _ => return false,
                },
            }
        }
        let code = if att { crate::assembler::assemble_att(&text) } else { assemble(&text) };
        if code.is_none() && !cfg!(feature = "native-only") {
            return false;
        }
        let empty = code.as_ref().is_some_and(Vec::is_empty);
        // Whole registers only: a value of up to 8 bytes, or of 16 in xmm.
        let fits = |repr: &BackendRepr, size: Size, r: R| matches!(repr, BackendRepr::Scalar(_) | BackendRepr::SimdVector { .. }) && size.bytes() <= if r < 16 { 8 } else { 16 };
        let (mut ins, mut outs) = (vec![], vec![]);
        for (k, op) in operands.iter().enumerate() {
            let at = 16 * k as u32;
            let mut input = |v: &OperandRef<'tcx, Val>| regs[k].filter(|&r| fits(&v.layout.backend_repr, v.layout.size, r)).map(|r| ins.push((r, at)));
            let mut output = |p: &PlaceRef<'tcx, Val>| regs[k].filter(|&r| fits(&p.layout.backend_repr, p.layout.size, r)).map(|r| outs.push((r, at)));
            let good = match op {
                Op::In { value, .. } => input(value).is_some(),
                Op::Out { place, .. } => place.as_ref().is_none_or(|p| output(p).is_some()),
                Op::InOut { in_value, out_place, .. } => input(in_value).is_some() && out_place.as_ref().is_none_or(|p| output(p).is_some()),
                Op::Const { value: Scalar::Int(_), .. } => true,
                _ => false,
            };
            if !good {
                return false;
            }
        }
        if empty && outs.is_empty() && self.plain() {
            // It only stands in the optimizer's way, and there is none.
            return true;
        }
        if !cfg!(feature = "native-only") && !self.plain() && !empty && !["syscall", "cpuid", "xgetbv", "lock ", "xchg qword ptr", "xchg dword ptr"].iter().any(|slow| text.contains(slow)) {
            return false;
        }
        let room = self.room(operands.len());
        for (k, op) in operands.iter().enumerate() {
            if let Op::In { value: v, .. } | Op::InOut { in_value: v, .. } = op {
                let at = self.step(room, 16 * k as i64);
                let x = self.from_immediate(v.immediate());
                self.store_with_flags(x, at, Align::from_bytes(16).unwrap(), MemFlags::VOLATILE);
            }
        }
        if empty {
            // The instructions may have changed the operands and all memory that others reach. Nothing may be known across this.
            self.fence(form::order::SEQ_CST | form::Atomic::WEAK);
            for (k, op) in operands.iter().enumerate() {
                if let Op::InOut { in_value, .. } = op {
                    let at = self.step(room, 16 * k as i64);
                    let n = self.const_usize(in_value.layout.size.bytes());
                    self.memcpy(at, Align::from_bytes(16).unwrap(), at, Align::from_bytes(16).unwrap(), n, MemFlags::VOLATILE, None);
                }
            }
        } else if let Some(code) = code {
            if !self.run(&code, &ins, &outs, taken, room) {
                return false;
            }
        } else {
            #[cfg(feature = "native-only")]
            {
                let Some((wrapper, at)) = wrap(&[], &ins, &outs, taken) else { return false };
                let name = self.cx.assembly.borrow_mut().inline(self.cx.unit.name().as_str(), &text, options, wrapper, at);
                self.runtime(&name, &[room], T::Void);
            }
            #[cfg(not(feature = "native-only"))]
            return false;
        }
        for (k, op) in operands.iter().enumerate() {
            if let Op::Out { place: Some(p), .. } | Op::InOut { out_place: Some(p), .. } = op {
                let at = self.step(room, 16 * k as i64);
                let n = self.const_usize(p.layout.size.bytes());
                self.memcpy(p.val.llval, p.val.align, at, Align::from_bytes(16).unwrap(), n, MemFlags::empty(), None);
            }
        }
        true
    }

    /// An instruction by its LLVM name, or nothing if it is not known here.
    pub fn instruction(&mut self, name: &str, args: &[Val], ret: T) -> Option<Val> {
        let name = name.strip_prefix("llvm.")?;
        match name {
            // Only a hint.
            _ if name.starts_with("prefetch.") => return Some(Val::undef(T::Void)),
            // Nothing here uses the upper halves of the registers.
            "x86.avx.vzeroupper" | "x86.avx.vzeroall" => return Some(Val::undef(T::Void)),
            "x86.sse3.ldu.dq" | "x86.avx.ldu.dq.256" => return Some(self.load(ret, args[0], Align::ONE)),
            "x86.xgetbv" => return Some(self.short("xgetbv\nshl rdx, 32\nor rax, rdx", &[(1, args[0])], 0, 1 | 1 << 1 | 1 << 2, ret)),
            "x86.rdtsc" => return Some(self.short("rdtsc\nshl rdx, 32\nor rax, rdx", &[], 0, 1 | 1 << 2, ret)),
            "x86.sse41.ptestz" | "x86.sse41.ptestc" | "x86.sse41.ptestnzc" => {
                let c = match name { "x86.sse41.ptestz" => "e", "x86.sse41.ptestc" => "b", _ => "a" };
                return Some(self.short(&format!("ptest xmm0, xmm1\nset{c} al\nmovzx eax, al"), &[(16, args[0]), (17, args[1])], 0, 1, ret));
            }
            "x86.sse42.crc32.32.8" => return Some(self.short("crc32 eax, cl", &[(0, args[0]), (1, args[1])], 0, 3, ret)),
            "x86.sse42.crc32.32.16" => return Some(self.short("crc32 eax, cx", &[(0, args[0]), (1, args[1])], 0, 3, ret)),
            "x86.sse42.crc32.32.32" => return Some(self.short("crc32 eax, ecx", &[(0, args[0]), (1, args[1])], 0, 3, ret)),
            "x86.sse42.crc32.64.64" => return Some(self.short("crc32 rax, rcx", &[(0, args[0]), (1, args[1])], 0, 3, ret)),
            "x86.addcarry.64" | "x86.addcarry.32" | "x86.subborrow.64" | "x86.subborrow.32" => {
                let (op, wide) = (if name.contains("add") { "adc" } else { "sbb" }, name.ends_with("64"));
                let (a, b) = if wide { ("rcx", "rdx") } else { ("ecx", "edx") };
                let text = format!("add al, -1\n{op} {a}, {b}\nsetb al");
                return Some(self.several(&text, &[(0, args[0]), (1, args[1]), (2, args[2])], &[(0, 0), (1, if wide { 8 } else { 4 })], 7, ret));
            }
            "x86.rdrand.16" | "x86.rdrand.32" | "x86.rdrand.64" | "x86.rdseed.16" | "x86.rdseed.32" | "x86.rdseed.64" => {
                let (r, at) = match &name[11..] { "16" => ("ax", 4), "32" => ("eax", 4), _ => ("rax", 8) };
                return Some(self.several(&format!("{} {r}\nsetb cl\nmovzx ecx, cl", &name[4..10]), &[], &[(0, 0), (1, at)], 3, ret));
            }
            "x86.rdtscp" => return Some(self.several("rdtscp\nshl rdx, 32\nor rax, rdx", &[], &[(0, 0), (1, 8)], 7, ret)),
            "x86.sse.ldmxcsr" | "x86.sse.stmxcsr" => {
                self.several(&format!("{} [rax]", &name[8..]), &[(0, args[0])], &[], 1, T::Void);
                return Some(Val::undef(T::Void));
            }
            "x86.sse2.mfence" | "x86.sse2.lfence" | "x86.sse.sfence" => {
                self.several(&name[name.len() - 6..], &[], &[], 0, T::Void);
                return Some(Val::undef(T::Void));
            }
            "x86.bmi.bextr.32" | "x86.bmi.bzhi.32" | "x86.bmi.pdep.32" | "x86.bmi.pext.32" => {
                return Some(self.short(&format!("{} eax, eax, ecx", &name[8..name.len() - 3]), &[(0, args[0]), (1, args[1])], 0, 3, ret));
            }
            "x86.bmi.bextr.64" | "x86.bmi.bzhi.64" | "x86.bmi.pdep.64" | "x86.bmi.pext.64" => {
                return Some(self.short(&format!("{} rax, rax, rcx", &name[8..name.len() - 3]), &[(0, args[0]), (1, args[1])], 0, 3, ret));
            }
            _ => {}
        }
        // Comparisons and conversions of the lowest lane.
        if let Some(rest) = name.strip_prefix("x86.sse.").or(name.strip_prefix("x86.sse2.")) {
            if let Some((how, lane)) = rest.split_once('.') && let Some(p) = how.find("comi") && p <= 1 && matches!(lane, "ss" | "sd") {
                // Not a number sets all of zero, carry and parity.
                let (order, set) = match &how[p + 4..] {
                    "eq" => ("xmm0, xmm1", "setnp cl\nsete al\nand al, cl"),
                    "neq" => ("xmm0, xmm1", "setp cl\nsetne al\nor al, cl"),
                    "gt" => ("xmm0, xmm1", "seta al"),
                    "ge" => ("xmm0, xmm1", "setae al"),
                    "lt" => ("xmm1, xmm0", "seta al"),
                    "le" => ("xmm1, xmm0", "setae al"),
                    _ => return None,
                };
                let text = format!("{}{lane} {order}\n{set}\nmovzx eax, al", &how[..p + 4]);
                return Some(self.short(&text, &[(16, args[0]), (17, args[1])], 0, 3, ret));
            }
            if matches!(rest, "cvtss2si" | "cvttss2si" | "cvtsd2si" | "cvttsd2si") {
                return Some(self.short(&format!("{rest} eax, xmm0"), &[(16, args[0])], 0, 1, ret));
            }
            if let "cvtss2si64" | "cvttss2si64" | "cvtsd2si64" | "cvttsd2si64" = rest {
                return Some(self.short(&format!("{} rax, xmm0", &rest[..rest.len() - 2]), &[(16, args[0])], 0, 1, ret));
            }
        }
        // Searches in strings: the lengths are in eax and edx, the answer in ecx, xmm0 or a flag.
        if let Some(rest) = name.strip_prefix("x86.sse42.pcmp") && let Some(what) = rest[5..].strip_suffix("128") {
            let explicit = rest.starts_with("estr");
            let n = args.last()?.constant()? & 0xff;
            let text = format!("pcmp{} xmm0, xmm1, {n}", &rest[..5]);
            let ins = if explicit { vec![(16, args[0]), (0, args[1]), (17, args[2]), (2, args[3])] } else { vec![(16, args[0]), (17, args[1])] };
            let (more, out) = match what {
                "" if &rest[4..5] == "m" => (String::new(), 16),
                "" => ("mov eax, ecx".to_string(), 0),
                "a" | "c" | "o" | "s" | "z" => (format!("set{what} al\nmovzx eax, al"), 0),
                _ => return None,
            };
            return Some(self.short(&format!("{text}\n{more}"), &ins, out, 7, ret));
        }
        self.vector_instruction(name, args, ret)
    }
    /// One operand or two and perhaps a number. Wider vectors do the same to each 16 bytes. The name is without `llvm.`.
    pub fn vector_instruction(&mut self, name: &str, args: &[Val], ret: T) -> Option<Val> {
        if (self.plain() || cfg!(feature = "native-only")) && name == "x86.sha256rnds2" {
            return Some(self.short("sha256rnds2 xmm1, xmm2", &[(17, args[0]), (18, args[1]), (16, args[2])], 17, 0, ret));
        }
        if let "x86.addcarry.64" | "x86.addcarry.32" | "x86.subborrow.64" | "x86.subborrow.32" = name {
            let carry = self.icmp(IntPredicate::IntNE, args[0], Val::bits(args[0].ty, 0));
            let op = if name.contains("add") { form::Op::AddC } else { form::Op::SubB };
            let (sum, carry) = self.double(op, 0, args[1], args[2], Some(carry), T::BOOL);
            let (room, carry) = (self.room(1), self.intcast(carry, T::Int(8), false));
            self.store(carry, room, Align::ONE);
            let at = self.step(room, sum.ty.bits() as i64 / 8);
            self.store(sum, at, Align::ONE);
            return Some(self.load(ret, room, Align::from_bytes(16).unwrap()));
        }
        let (text, inputs) = match name.strip_prefix("x86.")? {
            "avx2.permd" | "avx2.permps" => return self.permute32(args[0], args[1], ret),
            "avx2.psllv.d" | "avx2.psllv.d.256" => ("vpsllvd", 2),
            "avx2.psrlv.d" | "avx2.psrlv.d.256" => ("vpsrlvd", 2),
            "avx2.psrav.d" | "avx2.psrav.d.256" => ("vpsravd", 2),
            "avx2.psllv.q" | "avx2.psllv.q.256" => ("vpsllvq", 2),
            "avx2.psrlv.q" | "avx2.psrlv.q.256" => ("vpsrlvq", 2),
            "ssse3.pshuf.b.128" | "avx2.pshuf.b" | "avx512.pshuf.b.512" => ("pshufb", 2),
            "ssse3.pmadd.ub.sw.128" | "avx2.pmadd.ub.sw" | "avx512.pmaddubs.w.512" => ("pmaddubsw", 2),
            "sse2.pmadd.wd" | "avx2.pmadd.wd" | "avx512.pmaddw.d.512" => ("pmaddwd", 2),
            "sse2.psad.bw" | "avx2.psad.bw" | "avx512.psad.bw.512" => ("psadbw", 2),
            "sse2.packuswb.128" | "avx2.packuswb" | "avx512.packuswb.512" => ("packuswb", 2),
            "sse2.packsswb.128" | "avx2.packsswb" | "avx512.packsswb.512" => ("packsswb", 2),
            "sse2.packssdw.128" | "avx2.packssdw" | "avx512.packssdw.512" => ("packssdw", 2),
            "sse41.packusdw" | "avx2.packusdw" | "avx512.packusdw.512" => ("packusdw", 2),
            "ssse3.pmul.hr.sw.128" | "avx2.pmul.hr.sw" => ("pmulhrsw", 2),
            "sse2.pmulh.w" | "avx2.pmulh.w" => ("pmulhw", 2),
            "sse2.pmulhu.w" | "avx2.pmulhu.w" => ("pmulhuw", 2),
            "ssse3.phadd.w.128" | "avx2.phadd.w" => ("phaddw", 2),
            "ssse3.phadd.d.128" | "avx2.phadd.d" => ("phaddd", 2),
            "ssse3.phadd.sw.128" | "avx2.phadd.sw" => ("phaddsw", 2),
            "ssse3.phsub.w.128" | "avx2.phsub.w" => ("phsubw", 2),
            "ssse3.phsub.d.128" | "avx2.phsub.d" => ("phsubd", 2),
            "ssse3.phsub.sw.128" | "avx2.phsub.sw" => ("phsubsw", 2),
            "ssse3.psign.b.128" | "avx2.psign.b" => ("psignb", 2),
            "ssse3.psign.w.128" | "avx2.psign.w" => ("psignw", 2),
            "ssse3.psign.d.128" | "avx2.psign.d" => ("psignd", 2),
            "sse41.phminposuw" => ("phminposuw", 1),
            "pclmulqdq" | "pclmulqdq.256" | "pclmulqdq.512" => ("pclmulqdq", 2),
            "aesni.aesenc" | "aesni.aesenc.256" | "aesni.aesenc.512" => ("aesenc", 2),
            "aesni.aesenclast" | "aesni.aesenclast.256" | "aesni.aesenclast.512" => ("aesenclast", 2),
            "aesni.aesdec" | "aesni.aesdec.256" | "aesni.aesdec.512" => ("aesdec", 2),
            "aesni.aesdeclast" | "aesni.aesdeclast.256" | "aesni.aesdeclast.512" => ("aesdeclast", 2),
            "aesni.aesimc" => ("aesimc", 1),
            "aesni.aeskeygenassist" => ("aeskeygenassist", 1),
            "sha1rnds4" => ("sha1rnds4", 2),
            "sha1nexte" => ("sha1nexte", 2),
            "sha1msg1" => ("sha1msg1", 2),
            "sha1msg2" => ("sha1msg2", 2),
            "sha256msg1" => ("sha256msg1", 2),
            "sha256msg2" => ("sha256msg2", 2),
            "sse.min.ps" | "avx.min.ps.256" => ("minps", 2),
            "sse2.min.pd" | "avx.min.pd.256" => ("minpd", 2),
            "sse.max.ps" | "avx.max.ps.256" => ("maxps", 2),
            "sse2.max.pd" | "avx.max.pd.256" => ("maxpd", 2),
            "sse.min.ss" => ("minss", 2),
            "sse2.min.sd" => ("minsd", 2),
            "sse.max.ss" => ("maxss", 2),
            "sse2.max.sd" => ("maxsd", 2),
            // Those with more than 8 conditions are only in the newer encoding.
            "sse.cmp.ps" | "avx.cmp.ps.256" => (if args[2].constant()? < 8 { "cmpps" } else { "vcmpps" }, 2),
            "sse2.cmp.pd" | "avx.cmp.pd.256" => (if args[2].constant()? < 8 { "cmppd" } else { "vcmppd" }, 2),
            "sse.cmp.ss" => (if args[2].constant()? < 8 { "cmpss" } else { "vcmpss" }, 2),
            "sse2.cmp.sd" => (if args[2].constant()? < 8 { "cmpsd" } else { "vcmpsd" }, 2),
            "sse.rcp.ps" | "avx.rcp.ps.256" => ("rcpps", 1),
            "sse.rsqrt.ps" | "avx.rsqrt.ps.256" => ("rsqrtps", 1),
            "sse.rcp.ss" => ("rcpss", 1),
            "sse.rsqrt.ss" => ("rsqrtss", 1),
            "sse2.cvtps2dq" | "avx.cvt.ps2dq.256" => ("cvtps2dq", 1),
            "sse2.cvttps2dq" | "avx.cvtt.ps2dq.256" => ("cvttps2dq", 1),
            "sse2.cvtpd2dq" => ("cvtpd2dq", 1),
            "sse2.cvttpd2dq" => ("cvttpd2dq", 1),
            "sse2.cvtsd2ss" => ("cvtsd2ss", 2),
            "sse41.round.ps" | "avx.round.ps.256" => ("roundps", 1),
            "sse41.round.pd" | "avx.round.pd.256" => ("roundpd", 1),
            "sse41.round.ss" => ("roundss", 2),
            "sse41.round.sd" => ("roundsd", 2),
            "sse41.dpps" | "avx.dp.ps.256" => ("dpps", 2),
            "sse41.dppd" => ("dppd", 2),
            "sse41.insertps" => ("insertps", 2),
            "sse41.mpsadbw" => ("mpsadbw", 2),
            "sse2.psll.w" | "avx2.psll.w" => ("psllw", 2),
            "sse2.psll.d" | "avx2.psll.d" => ("pslld", 2),
            "sse2.psll.q" | "avx2.psll.q" => ("psllq", 2),
            "sse2.psrl.w" | "avx2.psrl.w" => ("psrlw", 2),
            "sse2.psrl.d" | "avx2.psrl.d" => ("psrld", 2),
            "sse2.psrl.q" | "avx2.psrl.q" => ("psrlq", 2),
            "sse2.psra.w" | "avx2.psra.w" => ("psraw", 2),
            "sse2.psra.d" | "avx2.psra.d" => ("psrad", 2),
            "avx.vpermilvar.ps" | "avx.vpermilvar.ps.256" => ("vpermilps", 2),
            "avx.vpermilvar.pd" | "avx.vpermilvar.pd.256" => ("vpermilpd", 2),
            _ => return None,
        };
        let number = match args[inputs..] {
            [] => String::new(),
            [n] => format!(", {}", n.constant()? & 0xff),
            _ => return None,
        };
        if !self.plain() && !(cfg!(feature = "native-only") && text.starts_with("sha")) {
            let c = args.get(inputs).map_or(Some(0), |n| n.constant())? as u32 & 0xff;
            let shift = name.contains(".psll.") || name.contains(".psrl.") || name.contains(".psra.");
            return self.by_name(&if shift { format!("{text}_v") } else { text.to_string() }, &args[..inputs], c, ret);
        }
        let line = match (inputs, text.starts_with('v')) {
            (1, _) => format!("{text} xmm0, xmm0{number}"),
            (_, false) => format!("{text} xmm0, xmm1{number}"),
            _ => format!("{text} xmm0, xmm0, xmm1{number}"),
        };
        let pieces = |b: &Self, v: Val| if v.ty.lane().is_some() { vec![v] } else { b.split(v) };
        let split: Vec<Vec<Val>> = args[..inputs].iter().map(|&a| pieces(self, a)).collect();
        let to: Vec<T> = self.fields(ret).map_or(vec![ret], |f| f.iter().map(|x| x.1).collect());
        // The distance of a shift is the same for all.
        let once = name.contains(".psll.") || name.contains(".psrl.") || name.contains(".psra.");
        if split.iter().enumerate().any(|(k, s)| s.len() != if once && k == 1 { 1 } else { to.len() } || s.iter().any(|v| !matches!(v.ty, T::Vector(_)))) || !matches!(to[0], T::Vector(_)) {
            return None;
        }
        let made: Vec<Val> = (0..to.len())
            .map(|k| {
                let ins: Vec<(R, Val)> = split.iter().enumerate().map(|(n, s)| (16 + n as u8, s[if s.len() == 1 { 0 } else { k }])).collect();
                self.short(&line, &ins, 16, 0, to[k])
            })
            .collect();
        Some(if let [one] = made[..] { one } else { self.join(ret, &made) })
    }
    /// Values into registers, the instructions, one result.
    fn short(&mut self, text: &str, ins: &[(R, Val)], out: R, used: u32, ret: T) -> Val {
        self.several(text, ins, &[(out, 0)], used, ret)
    }
    /// The same with a result of several registers, each with its place.
    fn several(&mut self, text: &str, ins: &[(R, Val)], outs: &[(R, u32)], used: u32, ret: T) -> Val {
        let code = assemble(text).expect("an instruction of this file");
        let room = self.room(ins.len());
        let mut places = vec![];
        for (k, &(r, v)) in ins.iter().enumerate() {
            let at = self.step(room, 16 * k as i64);
            self.store(v, at, Align::from_bytes(16).unwrap());
            places.push((r, 16 * k as u32));
        }
        self.run(&code, &places, outs, used, room);
        if ret == T::Void {
            return Val::undef(ret);
        }
        self.load(ret, room, Align::from_bytes(16).unwrap())
    }
}
