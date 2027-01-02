#![cfg(all(target_arch = "aarch64", target_os = "macos"))]
use form::{Arg, Body, Cond, Conv, How, Inst, Op, Ref, Sym, Ty};
use machine::arm64::{Fix as AFix, Reloc as AReloc};
use machine::arm64_compile::{Compiler, Row};
use machine::compile::Unit;
use object::macho::{Fix, FunctionDebug, MachO, Reloc, SymKind};
use object::{Call as OCall, Global, Line, Name, Pad, Place, Reach, Routine, Type, TypeKind, Variable, Within};
use object_writer::read::{Object, ObjectSection, ObjectSymbol, macho::MachOFile64};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

fn arg(ty: Ty) -> Arg {
    Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 }
}

fn add_func(b: &mut Body, args: &[Ty], results: &[Ty]) -> Ref {
    b.add_sig(Conv::C, 0, &args.iter().map(|&t| arg(t)).collect::<Vec<_>>(), &results.iter().map(|&t| arg(t)).collect::<Vec<_>>())
}

fn param(b: &mut Body, ty: Ty, k: u32) -> Ref {
    b.push(Inst { op: Op::Param, ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: k }, 0)
}

fn inst(b: &mut Body, op: Op, ty: Ty, aux: u16, a: Ref, bb: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a, b: bb, c }, 0)
}

fn finish(b: &mut Body) {
    b.end();
}

fn arg_h(ty: Ty, how: How) -> Arg {
    Arg { ty, how, align: 0, flags: 0, size: 0 }
}

fn start(args: &[Arg], results: &[Arg]) -> (Body, Vec<Ref>) {
    let mut b = Body::default();
    b.add_sig(Conv::C, 0, args, results);
    b.begin(false, false);
    let ps = args.iter().enumerate().map(|(k, a)| param(&mut b, a.ty, k as u32)).collect();
    (b, ps)
}

fn ret_one(b: &mut Body, r: Ref) {
    let list = b.add_list(&[r.0]);
    inst(b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, list);
    b.end();
}

fn unary_body(ty: Ty, op: Op, aux: u16) -> Body {
    let (mut b, ps) = start(&[arg(ty)], &[arg(ty)]);
    let r = inst(&mut b, op, ty, aux, ps[0], Ref::NONE, 0);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    b
}

fn binary_body(ty: Ty, op: Op, aux: u16) -> Body {
    let (mut b, ps) = start(&[arg(ty), arg(ty)], &[arg(ty)]);
    let r = inst(&mut b, op, ty, aux, ps[0], ps[1], 0);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    b
}

fn second_body(ty: Ty, op: Op, aux: u16, second_ty: Ty, signed: bool, carry: Option<i32>) -> Body {
    let (mut b, ps) = start(&[arg(ty), arg(ty)], &[arg_h(second_ty, if signed { How::SExt } else { How::ZExt })]);
    let c = carry.map(|v| Ref::int(v as i64).unwrap().0).unwrap_or(0);
    let main = inst(&mut b, op, ty, aux, ps[0], ps[1], c);
    let sec = inst(&mut b, Op::Second, second_ty, 0, main, Ref::NONE, 0);
    ret_one(&mut b, sec);
    form::verify::verify_final(&b).unwrap();
    b
}

fn export(m: &mut MachO, key: u32, name: &str, b: &Body) {
    compile_object(b, &|_| true, key, name, m).unwrap();
}

fn add_fn(m: &mut MachO, key: &mut u32, name: &str, b: &Body) {
    let k = *key;
    *key += 1;
    export(m, k, name, b);
}

fn rows_to_calls(rows: &[Row]) -> Vec<OCall> {
    rows.iter().map(|r| OCall {
        start: r.start,
        end: r.end,
        pad: match r.pad {
            None => Pad::None,
            Some((p, false)) => Pad::Cleanup(p),
            Some((p, true)) => Pad::Handler(p),
        },
    }).collect()
}

fn compile_object(b: &Body, local: &dyn Fn(u64) -> bool, key: u32, name: &str, m: &mut MachO) -> Result<(), String> {
    let u = Unit { is_local: local };
    let mut c = Compiler::default();
    c.compile(b, &u).map_err(|e| e.to_string())?;
    let rels: Vec<Reloc> = c.asm.relocs.iter().map(|r: &AReloc| Reloc {
        at: r.at,
        sym: r.sym,
        add: r.add as i64,
        fix: match r.fix {
            AFix::Branch26 => Fix::Branch26,
            AFix::Page21 => Fix::Page21,
            AFix::PageOff12 => Fix::PageOff12,
            AFix::GotPage21 => Fix::GotPage21,
            AFix::GotPageOff12 => Fix::GotPageOff12,
            AFix::TlvPage21 => Fix::TlvPage21,
            AFix::TlvPageOff12 => Fix::TlvPageOff12,
            AFix::Abs64 => Fix::Abs64,
        },
    }).collect();
    m.function(key, name, Reach::Global, 16, &c.asm.code, &rels, &rows_to_calls(&c.rows))?;
    if c.frameless {
        m.frameless(key, c.frame_size)
    } else {
        m.saved_integers(key, c.frame.len())
    }
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("scint-arm64-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn link_run(tag: &str, obj: &[u8], driver: &str, cpp: bool) -> String {
    let d = tmpdir(tag);
    let objp = d.join("test.o");
    let srcp = d.join(if cpp { "driver.cpp" } else { "driver.c" });
    let exe = d.join("prog");
    std::fs::write(&objp, obj).unwrap();
    std::fs::write(&srcp, driver).unwrap();
    let sdk = Command::new("xcrun").args(["--show-sdk-path"]).output().expect("xcrun");
    let sdk = String::from_utf8(sdk.stdout).unwrap().trim().to_string();
    let compiler = if cpp { "clang++" } else { "clang" };
    let out = Command::new(compiler)
        .args(["-arch", "arm64", "-isysroot", &sdk, "-O0", objp.to_str().unwrap(), srcp.to_str().unwrap(), "-o", exe.to_str().unwrap()])
        .output().expect("clang");
    if !out.status.success() {
        panic!("link failed:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    let run = Command::new(&exe).output().expect("run");
    let text = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "program failed {}\n{text}", run.status);
    let _ = std::fs::remove_dir_all(&d);
    text
}

#[test]
fn ints_core() {
    let mut m = MachO::new();
    let mut key = 0u32;
    let mut drv = String::from("#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n");
    let decl = |drv: &mut String, ret: &str, name: &str, args: &str| {
        drv.push_str(&format!("extern {ret} {name}({args});\n"));
    };
    let mut next = |m: &mut MachO, name: &str, b: &Body| {
        let k = key;
        key += 1;
        export(m, k, name, b);
    };

    // binary int ops
    let bins: &[(Op, &str)] = &[
        (Op::Add, "add"), (Op::Sub, "sub"), (Op::Mul, "mul"), (Op::And, "and"), (Op::Or, "or"), (Op::Xor, "xor"),
        (Op::UDiv, "udiv"), (Op::URem, "urem"), (Op::SDiv, "sdiv"), (Op::SRem, "srem"),
    ];
    let cases32: &[(i32, i32)] = &[
        (7, 3), (-100, 7), (i32::MIN + 1, -1), (0x1234_5678, 0x0f0f_0f0f), (i32::MAX, 1), (-1, -1),
    ];
    let cases64: &[(i64, i64)] = &[
        (7, 3), (-100, 7), (i64::MIN + 1, -1), (0x1234_5678_9abc_def0, 0x0f0f_0f0f_0f0f_0f0f), (i64::MAX, 1), (-1, -1),
    ];
    for &(op, label) in bins {
        let signed_div = matches!(op, Op::SDiv | Op::SRem);
        let n32 = format!("t_{label}_32");
        decl(&mut drv, "int32_t", &n32, "int32_t, int32_t");
        next(&mut m, &n32, &binary_body(Ty::I32, op, 0));
        let n64 = format!("t_{label}_64");
        decl(&mut drv, "int64_t", &n64, "int64_t, int64_t");
        next(&mut m, &n64, &binary_body(Ty::I64, op, 0));
        for &(a, b) in cases32 {
            if signed_div && ((b == 0) || (a == i32::MIN && b == -1)) { continue; }
            if !signed_div && (b == 0 || (a < 0) != (b < 0) || false) { continue; }
            let want: i32 = match op {
                Op::Add => a.wrapping_add(b), Op::Sub => a.wrapping_sub(b), Op::Mul => a.wrapping_mul(b),
                Op::And => a & b, Op::Or => a | b, Op::Xor => a ^ b,
                Op::UDiv => ((a as u32) / (b as u32)) as i32,
                Op::URem => ((a as u32) % (b as u32)) as i32,
                Op::SDiv => a / b, Op::SRem => a % b, _ => unreachable!(),
            };
            drv.push_str(&format!("if ((uint32_t){n32}((int32_t){}u, (int32_t){}u) != {}u) {{ printf(\"FAIL {n32} {a} {b}\\n\"); return 1; }}\n", a as u32, b as u32, want as u32));
        }
        for &(a, b) in cases64 {
            if signed_div && ((b == 0) || (a == i64::MIN && b == -1)) { continue; }
            if !signed_div && b == 0 { continue; }
            let want: i64 = match op {
                Op::Add => a.wrapping_add(b), Op::Sub => a.wrapping_sub(b), Op::Mul => a.wrapping_mul(b),
                Op::And => a & b, Op::Or => a | b, Op::Xor => a ^ b,
                Op::UDiv => ((a as u64) / (b as u64)) as i64,
                Op::URem => ((a as u64) % (b as u64)) as i64,
                Op::SDiv => a / b, Op::SRem => a % b, _ => unreachable!(),
            };
            drv.push_str(&format!("if ((uint64_t){n64}((int64_t){}ull, (int64_t){}ull) != {}ull) {{ printf(\"FAIL {n64} {a} {b}\\n\"); return 1; }}\n", a as u64, b as u64, want as u64));
        }
    }

    // shifts and rotates
    let shifts: &[(Op, &str)] = &[(Op::Shl, "shl"), (Op::LShr, "lshr"), (Op::AShr, "ashr"), (Op::RotL, "rotl"), (Op::RotR, "rotr")];
    for &(op, label) in shifts {
        for (ty, suffix) in [(Ty::I32, "32"), (Ty::I64, "64")] {
            let name = format!("t_{label}_{suffix}");
            let b = binary_body(ty, op, 0);
            next(&mut m, &name, &b);
            if ty == Ty::I32 {
                decl(&mut drv, "int32_t", &name, "int32_t, int32_t");
                for &(a, s) in &[(0x1234_5678i32, 0u32), (0x8000_0000u32 as i32, 1), (0x8000_0000u32 as i32, 31), (-1, 5), (0x7fff_ffff, 30)] {
                    let a64 = a as u32 as u64;
                    let want = match op {
                        Op::Shl => (a64 << s) & 0xffff_ffff,
                        Op::LShr => ((a64 & 0xffff_ffff) >> s) & 0xffff_ffff,
                        Op::AShr => (((a as i64) >> s) as u32) as u64,
                        Op::RotL => (a as u32).rotate_left(s) as u64,
                        Op::RotR => (a as u32).rotate_right(s) as u64,
                        _ => unreachable!(),
                    };
                    drv.push_str(&format!("if ((uint32_t){name}((int32_t){}u, {s}) != {}u) {{ printf(\"FAIL {name} {a} {s}\\n\"); return 1; }}\n", a as u32, want as u32));
                }
            } else {
                decl(&mut drv, "int64_t", &name, "int64_t, int64_t");
                for &(a, s) in &[(0x1234_5678_9abc_def0i64, 0u32), (i64::MIN, 1), (i64::MIN, 63), (-1, 5), (i64::MAX, 60)] {
                    let a64 = a as u64;
                    let want = match op {
                        Op::Shl => a64 << s,
                        Op::LShr => a64 >> s,
                        Op::AShr => (a >> s) as u64,
                        Op::RotL => a64.rotate_left(s),
                        Op::RotR => a64.rotate_right(s),
                        _ => unreachable!(),
                    };
                    drv.push_str(&format!("if ((uint64_t){name}((int64_t){}ull, {s}) != {}ull) {{ printf(\"FAIL {name} {a} {s}\\n\"); return 1; }}\n", a as u64, want));
                }
            }
        }
    }

    // unary bit ops
    let unaries: &[(Op, &str)] = &[(Op::Clz, "clz"), (Op::Ctz, "ctz"), (Op::Pop, "pop"), (Op::Swap, "swap")];
    for &(op, label) in unaries {
        // unary_body takes one arg; adapt via tiny closure
        let make = |ty: Ty| {
            let (mut b, ps) = start(&[arg(ty)], &[arg(ty)]);
            let r = inst(&mut b, op, ty, 0, ps[0], Ref::NONE, 0);
            ret_one(&mut b, r);
            form::verify::verify_final(&b).unwrap();
            b
        };
        for (ty, suffix) in [(Ty::I8, "8"), (Ty::I16, "16"), (Ty::I32, "32"), (Ty::I64, "64")] {
            let name = format!("t_{label}_{suffix}");
            let b = make(ty);
            next(&mut m, &name, &b);
            let (cty, uty, rty) = match ty {
                Ty::I8 => ("int8_t", "uint8_t", "uint8_t"),
                Ty::I16 => ("int16_t", "uint16_t", "uint16_t"),
                Ty::I32 => ("int32_t", "uint32_t", "uint32_t"),
                _ => ("int64_t", "uint64_t", "uint64_t"),
            };
            decl(&mut drv, rty, &name, cty);
            let width = ty.bytes() * 8;
            let vals: &[u64] = &[0, 1, 0x80, 0xff, 0x1234, 0x8000, 0xffff_ffff, 0x8000_0000_0000_0000, 0x1234_5678_9abc_def0];
            for &v in vals {
                let x = v & (u64::MAX >> (64 - width));
                let want: u64 = match op {
                    Op::Clz => (x.leading_zeros() - (64 - width)) as u64,
                    Op::Ctz => { if x == 0 { width as u64 } else { x.trailing_zeros() as u64 } }
                    Op::Pop => x.count_ones() as u64,
                    Op::Swap => { let mut s = x.swap_bytes(); s >>= 64 - width; s }
                    _ => unreachable!(),
                };
                drv.push_str(&format!("if ({name}(({cty}){}ull) != {}ull) {{ printf(\"FAIL {name} {v:#x}\\n\"); return 1; }}\n", v, want));
            }
            let _ = uty;
        }
    }

    // comparison conditions
    let conds = [
        ("eq", form::Cond::Eq), ("ne", form::Cond::Ne),
        ("ult", form::Cond::ULt), ("ule", form::Cond::ULe), ("ugt", form::Cond::UGt), ("uge", form::Cond::UGe),
        ("slt", form::Cond::SLt), ("sle", form::Cond::SLe), ("sgt", form::Cond::SGt), ("sge", form::Cond::SGe),
    ];
    for (label, cond) in conds {
        for (ty, suffix) in [(Ty::I8, "8"), (Ty::I16, "16"), (Ty::I32, "32"), (Ty::I64, "64")] {
            let name = format!("t_cmp_{label}_{suffix}");
            let (mut b, ps) = start(&[arg(ty), arg(ty)], &[arg_h(Ty::I8, How::ZExt)]);
            let c = inst(&mut b, Op::Cmp, ty, cond as u16, ps[0], ps[1], 0);
            ret_one(&mut b, c);
            form::verify::verify_final(&b).unwrap();
            next(&mut m, &name, &b);
            let cty = match ty { Ty::I8 => "int8_t", Ty::I16 => "int16_t", Ty::I32 => "int32_t", _ => "int64_t" };
            decl(&mut drv, "uint8_t", &name, &format!("{cty}, {cty}"));
            let width = ty.bytes() * 8;
            let mask = u64::MAX >> (64 - width);
            let vals: &[u64] = &[0, 1, mask >> 1, (mask >> 1) + 1, mask];
            for &x in vals {
                for &y in vals {
                    let xm = x & mask;
                    let ym = y & mask;
                    let s = |v: u64| -> i64 { let sh = 64 - width; ((v << sh) as i64) >> sh };
                    let want = match cond {
                        form::Cond::Eq => xm == ym,
                        form::Cond::Ne => xm != ym,
                        form::Cond::ULt => xm < ym,
                        form::Cond::ULe => xm <= ym,
                        form::Cond::UGt => xm > ym,
                        form::Cond::UGe => xm >= ym,
                        form::Cond::SLt => s(xm) < s(ym),
                        form::Cond::SLe => s(xm) <= s(ym),
                        form::Cond::SGt => s(xm) > s(ym),
                        form::Cond::SGe => s(xm) >= s(ym),
                        _ => unreachable!(),
                    };
                    drv.push_str(&format!("if ({name}(({cty}){}ull, ({cty}){}ull) != {}) {{ printf(\"FAIL {name} {xm:#x} {ym:#x}\\n\"); return 1; }}\n", xm, ym, want as u8));
                }
            }
        }
    }

    // second results: overflow / carry / wide / remainder
    let second_cases: &[(Ty, Op, u16, Ty, &str)] = &[
        (Ty::I32, Op::AddO, 0, Ty::I8, "addo_u32"), (Ty::I32, Op::AddO, 1, Ty::I8, "addo_s32"),
        (Ty::I64, Op::AddO, 0, Ty::I8, "addo_u64"), (Ty::I64, Op::AddO, 1, Ty::I8, "addo_s64"),
        (Ty::I32, Op::SubO, 0, Ty::I8, "subo_u32"), (Ty::I32, Op::SubO, 1, Ty::I8, "subo_s32"),
        (Ty::I64, Op::SubO, 0, Ty::I8, "subo_u64"), (Ty::I64, Op::SubO, 1, Ty::I8, "subo_s64"),
        (Ty::I32, Op::MulO, 0, Ty::I8, "mulo_u32"), (Ty::I32, Op::MulO, 1, Ty::I8, "mulo_s32"),
        (Ty::I64, Op::MulO, 0, Ty::I8, "mulo_u64"), (Ty::I64, Op::MulO, 1, Ty::I8, "mulo_s64"),
        (Ty::I32, Op::AddC, 0, Ty::I8, "addc_u32"),
        (Ty::I64, Op::AddC, 0, Ty::I8, "addc_u64"),
        (Ty::I32, Op::SubB, 0, Ty::I8, "subb_u32"),
        (Ty::I64, Op::SubB, 0, Ty::I8, "subb_u64"),
        (Ty::I32, Op::MulWide, 0, Ty::I32, "mulwide_u32"), (Ty::I32, Op::MulWide, 1, Ty::I32, "mulwide_s32"),
        (Ty::I64, Op::MulWide, 0, Ty::I64, "mulwide_u64"), (Ty::I64, Op::MulWide, 1, Ty::I64, "mulwide_s64"),
        (Ty::I32, Op::DivRem, 0, Ty::I32, "divrem_u32"), (Ty::I32, Op::DivRem, 1, Ty::I32, "divrem_s32"),
        (Ty::I64, Op::DivRem, 0, Ty::I64, "divrem_u64"), (Ty::I64, Op::DivRem, 1, Ty::I64, "divrem_s64"),
    ];
    for &(ty, op, aux, second_ty, label) in second_cases {
        let name = format!("t_{label}");
        let b = second_body(ty, op, aux, second_ty, false, Some(0));
        // AddC/SubB with carry 1 as well
        next(&mut m, &name, &b);
        let b2 = second_body(ty, op, aux, second_ty, false, Some(1));
        let name1 = format!("t_{label}_c1");
        next(&mut m, &name1, &b2);
        let is64 = ty == Ty::I64;
        let cty = if is64 { "int64_t" } else { "int32_t" };
        let rty = if second_ty == Ty::I8 { "uint8_t" } else if is64 { "int64_t" } else { "int32_t" };
        for nm in [&name, &name1] {
            decl(&mut drv, rty, nm, &format!("{cty}, {cty}"));
        }
        if is64 {
            for &(a, b) in cases64 {
                let (w0, w1): (u64, u64) = match op {
                    Op::AddO => {
                        let u = (a as u64).wrapping_add(b as u64);
                        let ov = if aux == 1 { a.checked_add(b).is_none() } else { (a as u64).checked_add(b as u64).is_none() };
                        (u, ov as u64)
                    }
                    Op::SubO => {
                        let u = (a as u64).wrapping_sub(b as u64);
                        let ov = if aux == 1 { a.checked_sub(b).is_none() } else { (a as u64).checked_sub(b as u64).is_none() };
                        (u, ov as u64)
                    }
                    Op::MulO => {
                        let u = (a as u64).wrapping_mul(b as u64);
                        let ov = if aux == 1 { a.checked_mul(b).is_none() } else { (a as u64).checked_mul(b as u64).is_none() };
                        (u, ov as u64)
                    }
                    Op::AddC => {
                        let (au, bu) = (a as u64 as u128, b as u64 as u128);
                        (au.wrapping_add(bu) as u64, (au + bu > u64::MAX as u128) as u64)
                    }
                    Op::SubB => {
                        let (au, bu) = (a as u64 as u128, b as u64 as u128);
                        (au.wrapping_sub(bu) as u64, (au < bu) as u64)
                    }
                    Op::MulWide => {
                        let p: i128 = if aux == 1 { (a as i128) * (b as i128) } else { (a as u64 as u128 * b as u64 as u128) as i128 };
                        (((p as u64) & u64::MAX), ((p >> 64) as u64))
                    }
                    Op::DivRem => {
                        if b == 0 || (aux == 1 && a == i64::MIN && b == -1) { continue; }
                        (((if aux == 1 { a / b } else { ((a as u64) / (b as u64)) as i64 }) as u64), ((if aux == 1 { a % b } else { ((a as u64) % (b as u64)) as i64 }) as u64))
                    }
                    _ => unreachable!(),
                };
                let w1_for_c0 = w1;
                let w0_for_c1 = match op {
                    Op::AddC => (a as u64).wrapping_add(b as u64).wrapping_add(1),
                    Op::SubB => (a as u64).wrapping_sub(b as u64).wrapping_sub(1),
                    _ => w0,
                };
                let _ = w0_for_c1;
                let w1_for_c1 = match op {
                    Op::AddC => {
                        let (au, bu) = (a as u64 as u128, b as u64 as u128);
                        (au + bu + 1 > u64::MAX as u128) as u64
                    }
                    Op::SubB => {
                        let (au, bu) = (a as u64 as u128, b as u64 as u128);
                        (au < bu + 1) as u64
                    }
                    _ => w1,
                };
                let _ = w1_for_c0;
                let result1 = if second_ty == Ty::I8 { w1_for_c1 } else { w1_for_c1 & u64::MAX };
                let want_c1_str = if second_ty == Ty::I8 { format!("{}u", result1 & 0xff) } else { format!("(int64_t){}ull", result1 as i64 as u64) };
                let _ = w1_for_c1;
                // signed/unsigned validity for AddC/SubB are simply modulo checks on the chosen cases.
                drv.push_str(&format!("if ({name1}((int64_t){}ull, (int64_t){}ull) != {}) {{ printf(\"FAIL {name1} {a} {b}\\n\"); return 1; }}\n", a as u64, b as u64, want_c1_str));
                let result0 = if second_ty == Ty::I8 { w1 } else { w1 };
                let want_c0_str = if second_ty == Ty::I8 { format!("{}u", result0 & 0xff) } else { format!("(int64_t){}ull", result0 as i64 as u64) };
                let _ = w0;
                let _ = w0_for_c1;
                drv.push_str(&format!("if ({name}((int64_t){}ull, (int64_t){}ull) != {}) {{ printf(\"FAIL {name} {a} {b}\\n\"); return 1; }}\n", a as u64, b as u64, want_c0_str));
            }
        } else {
            for &(a, b) in cases32 {
                let _ = (a, b);
                // build explicit expected per op/aux with smaller selected values
                let vals = [7i32, -100, 0x7fff_fffe, -2];
                for &aa in &vals {
                    for &bb in &vals {
                        if matches!(op, Op::DivRem) && (bb == 0 || (aux == 1 && aa == i32::MIN && bb == -1)) { continue; }
                        if matches!(op, Op::UDiv | Op::URem) && bb == 0 { continue; }
                        let (r0, r1, r0c1, r1c1): (u32, u32, u32, u32) = match op {
                            Op::AddO => {
                                let u = (aa as u32).wrapping_add(bb as u32);
                                let s = aa.checked_add(bb).is_none();
                                let us = u.checked_add(0); let _ = us;
                                let unb = (aa as u32).checked_add(bb as u32).is_none();
                                let o = if aux == 1 { s as u32 } else { unb as u32 };
                                (u, o, u, o)
                            }
                            Op::SubO => {
                                let u = (aa as u32).wrapping_sub(bb as u32);
                                let s = aa.checked_sub(bb).is_none();
                                let unb = (aa as u32).checked_sub(bb as u32).is_none();
                                let o = if aux == 1 { s as u32 } else { unb as u32 };
                                (u, o, u, o)
                            }
                            Op::MulO => {
                                let u = aa.wrapping_mul(bb);
                                let s = aa.checked_mul(bb).is_none();
                                let unb = (aa as u32).checked_mul(bb as u32).is_none();
                                let o = if aux == 1 { s as u32 } else { unb as u32 };
                                (u as u32, o, u as u32, o)
                            }
                            Op::AddC => {
                                let r = aa as u32 as u64 + bb as u32 as u64;
                                let rc = r + 1;
                                (r as u32, (r >> 32) as u32, rc as u32, (rc >> 32) as u32)
                            }
                            Op::SubB => {
                                let r = aa as u32 as i64 - bb as u32 as i64;
                                let rc = r - 1;
                                (r as u32, (r < 0) as u32, rc as u32, (rc < 0) as u32)
                            }
                            Op::MulWide => {
                                let (p, hi): (u64, u64) = if aux == 1 {
                                    let p = (aa as i64) * (bb as i64);
                                    (p as u64, ((p >> 32) as u32) as u64)
                                } else {
                                    let p = (aa as u32 as u64) * (bb as u32 as u64);
                                    (p, p >> 32)
                                };
                                (p as u32, hi as u32, p as u32, hi as u32)
                            }
                            Op::DivRem => {
                                let q = if aux == 1 { aa / bb } else { ((aa as u32) / (bb as u32)) as i32 };
                                let r = if aux == 1 { aa % bb } else { ((aa as u32) % (bb as u32)) as i32 };
                                (q as u32, r as u32, q as u32, r as u32)
                            }
                            _ => unreachable!(),
                        };
                        let _ = r0;
                        let _ = r0c1;
                        let cmp0 = if second_ty == Ty::I8 { format!("{}u", r1 & 0xff) } else { format!("(int32_t){}u", r1) };
                        let cmp1 = if second_ty == Ty::I8 { format!("{}u", r1c1 & 0xff) } else { format!("(int32_t){}u", r1c1) };
                        if op != Op::AddC && op != Op::SubB {
                            drv.push_str(&format!("if ({name}((int32_t){}u, (int32_t){}u) != {cmp0}) {{ printf(\"FAIL {name} {aa} {bb}\\n\"); return 1; }}\n", aa as u32, bb as u32));
                        }
                        if op == Op::AddC || op == Op::SubB {
                            drv.push_str(&format!("if ({name}((int32_t){}u, (int32_t){}u) != {cmp0}) {{ printf(\"FAIL {name} {aa} {bb}\\n\"); return 1; }}\n", aa as u32, bb as u32));
                        }
                        drv.push_str(&format!("if ({name1}((int32_t){}u, (int32_t){}u) != {cmp1}) {{ printf(\"FAIL {name1} {aa} {bb}\\n\"); return 1; }}\n", aa as u32, bb as u32));
                    }
                }
            }
            let _ = cases32;
        }
    }

    let mut parts = drv.splitn(2, "extern ");
    let head = parts.next().unwrap().to_string();
    let rest = parts.next().unwrap();
    let mut decls = String::new();
    let mut body = String::new();
    for line in rest.lines() {
        if line.starts_with("extern ") { decls.push_str(line); decls.push('\n'); } else { body.push_str(line); body.push('\n'); }
    }
    let full = format!("{head}{decls}\nint main(void) {{\n{body}printf(\"ints ok\\n\"); return 0;\n}}\n");
    let _ = decl;
    let _ = next;
    let obj = m.finish().unwrap();

    let out = link_run("ints", &obj, &full, false);
    assert!(out.contains("ints ok"), "{out}");
}

fn clit(v: f64, single: bool) -> String {
    let s = if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") };
    if single { format!("{s}f") } else { s }
}

fn cond_float(c: form::Cond, x: f64, y: f64) -> bool {
    use form::Cond::*;
    let nan = x.is_nan() || y.is_nan();
    match c {
        OEq => x == y,
        ONe => !nan && x != y,
        OLt => x < y,
        OLe => x <= y,
        OGt => x > y,
        OGe => x >= y,
        Ord => !nan,
        UEq => nan || x == y,
        UNe => nan || x != y,
        FULt => nan || x < y,
        FULe => nan || x <= y,
        FUGt => nan || x > y,
        FUGe => nan || x >= y,
        Uno => nan,
        _ => unreachable!(),
    }
}

#[test]
fn float_ops_and_cmp() {
    let mut m = MachO::new();
    let mut key = 0u32;
    let drv = String::from("#include <stdint.h>\n#include <stdio.h>\n#include <string.h>\n");
    let mut decls = String::new();
    let mut checks = String::new();
    let mut add = |m: &mut MachO, name: &str, b: &Body, ret: &str, args: &str| {
        let k = key;
        key += 1;
        export(m, k, name, b);
        decls.push_str(&format!("extern {ret} {name}({args});\n"));
    };

    // arithmetic
    for (ty, ct, suffix) in [(Ty::F32, "float", "f32"), (Ty::F64, "double", "f64")] {
        for (op, label) in [(Op::FAdd, "fadd"), (Op::FSub, "fsub"), (Op::FMul, "fmul"), (Op::FDiv, "fdiv")] {
            let name = format!("t_{label}_{suffix}");
            add(&mut m, &name, &binary_body(ty, op, 0), ct, &format!("{ct}, {ct}"));
            let cexpr = match op {
                Op::FAdd => "+", Op::FSub => "-", Op::FMul => "*", _ => "/",
            };
            for &(a, b) in &[(1.5, 2.25), (-3.0, 0.5), (10.0, 4.0), (0.0, -2.0)] {
                let lit = |v: f64| clit(v, ty == Ty::F32);
                let (la, lb) = (lit(a), lit(b));
                checks.push_str(&format!("if ({name}({la}, {lb}) != ({la} {cexpr} {lb})) {{ printf(\"FAIL {name} %g %g\\n\", (double){la}, (double){lb}); return 1; }}\n"));
            }
        }
        let name = format!("t_fneg_{suffix}");
        add(&mut m, &name, &unary_body(ty, Op::FNeg, 0), ct, ct);
        let lit = |v: f64| clit(v, ty == Ty::F32);
        checks.push_str(&format!("if ({name}(-2.5) != 2.5) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
        let name = format!("t_fsqrt_{suffix}");
        add(&mut m, &name, &unary_body(ty, Op::Sqrt, 0), ct, ct);
        for &v in &[0.0, 1.0, 2.25, 9.0, 100.0] {
            let lv = lit(v);
            checks.push_str(&format!("if ({name}({lv}) != __builtin_sqrt{}({lv})) {{ printf(\"FAIL {name} {v}\\n\"); return 1; }}\n", if ty == Ty::F32 { "f" } else { "" }));
        }
    }

    // comparisons
    let conds = [
        ("oeq", form::Cond::OEq), ("one", form::Cond::ONe), ("olt", form::Cond::OLt), ("ole", form::Cond::OLe),
        ("ogt", form::Cond::OGt), ("oge", form::Cond::OGe), ("ord", form::Cond::Ord),
        ("ueq", form::Cond::UEq), ("une", form::Cond::UNe), ("fult", form::Cond::FULt), ("fule", form::Cond::FULe),
        ("fugt", form::Cond::FUGt), ("fuge", form::Cond::FUGe), ("uno", form::Cond::Uno),
    ];
    let vals32: Vec<(&str, f64)> = vec![
        ("0.0f", 0.0), ("-0.0f", -0.0), ("1.0f", 1.0), ("-1.5f", -1.5),
        ("__builtin_inff()", f32::INFINITY as f64), ("-__builtin_inff()", f32::NEG_INFINITY as f64), ("__builtin_nanf(\"\")", f32::NAN as f64),
    ];
    let vals64: Vec<(&str, f64)> = vec![
        ("0.0", 0.0), ("-0.0", -0.0), ("1.0", 1.0), ("-1.5", -1.5),
        ("__builtin_inf()", f64::INFINITY), ("-__builtin_inf()", f64::NEG_INFINITY), ("__builtin_nan(\"\")", f64::NAN),
    ];
    for (ty, ct, suffix, vals) in [(Ty::F32, "float", "f32", &vals32), (Ty::F64, "double", "f64", &vals64)] {
        for (label, cond) in conds {
            let name = format!("t_fcmp_{label}_{suffix}");
            let (mut b, ps) = start(&[arg(ty), arg(ty)], &[arg_h(Ty::I8, How::ZExt)]);
            let c = inst(&mut b, Op::Cmp, ty, cond as u16, ps[0], ps[1], 0);
            ret_one(&mut b, c);
            form::verify::verify_final(&b).unwrap();
            add(&mut m, &name, &b, "uint8_t", &format!("{ct}, {ct}"));
            for (cx, rx) in vals {
                for (cy, ry) in vals {
                    let want = cond_float(cond, *rx, *ry) as u8;
                    checks.push_str(&format!("if ({name}({cx}, {cy}) != {want}) {{ printf(\"FAIL {name} {cx} {cy}\\n\"); return 1; }}\n"));
                }
            }
        }
    }

    let full = format!("{drv}{decls}\nint main(void) {{\n{checks}printf(\"float ok\\n\"); return 0;\n}}\n");
    let obj = m.finish().unwrap();

    let out = link_run("float", &obj, &full, false);
    assert!(out.contains("float ok"), "{out}");
}

fn ty_index(t: Ty) -> u32 {
    Ty::ALL.iter().position(|&x| x == t).unwrap() as u32
}

fn conv_body(from: Ty, to: Ty, op: Op, aux: u16, arg_how: How, res_how: How) -> Body {
    let (mut b, ps) = start(&[arg_h(from, arg_how)], &[arg_h(to, res_how)]);
    let r = inst(&mut b, op, to, aux, ps[0], Ref::NONE, ty_index(from));
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    b
}

#[test]
fn conversions() {
    let mut m = MachO::new();
    let mut key = 0u32;
    let mut decls = String::new();
    let mut checks = String::new();
    let mut add = |m: &mut MachO, name: &str, b: &Body, ret: &str, args: &str| {
        let k = key;
        key += 1;
        export(m, k, name, b);
        decls.push_str(&format!("extern {ret} {name}({args});\n"));
    };
    let cty = |t: Ty, signed: bool| -> &'static str {
        match (t, signed) {
            (Ty::I8, true) => "int8_t", (Ty::I8, false) => "uint8_t",
            (Ty::I16, true) => "int16_t", (Ty::I16, false) => "uint16_t",
            (Ty::I32, true) => "int32_t", (Ty::I32, false) => "uint32_t",
            (Ty::I64, true) => "int64_t", (Ty::I64, false) => "uint64_t",
            (Ty::F32, _) => "float", (Ty::F64, _) => "double",
            _ => unreachable!(),
        }
    };
    let bit_lit = |v: u64, t: Ty, signed: bool| -> String {
        let ct = cty(t, signed);
        if signed {
            format!("(({ct}){})", v as i64)
        } else {
            format!("(({ct}){}ull)", v)
        }
    };
    // FExt / FTrunc
    {
        let name = "t_fext";
        let b = conv_body(Ty::F32, Ty::F64, Op::FExt, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "double", "float");
        for v in [0.0f32, 1.0, -2.5, 0.1, 1e30, f32::INFINITY, -0.0] {
            let bits = v.to_bits();
            checks.push_str(&format!("if (t_fext(bits_f(0x{bits:08x}u)) != (double)bits_f(0x{bits:08x}u)) {{ printf(\"FAIL fext\\n\"); return 1; }}\n"));
        }
        let name = "t_ftrunc";
        let b = conv_body(Ty::F64, Ty::F32, Op::FTrunc, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "float", "double");
        for v in [0.0f64, 1.0, -2.5, 0.1, 1e300, -1e300, f64::INFINITY, -0.0] {
            let bits = v.to_bits();
            checks.push_str(&format!("if (t_ftrunc(bits_d(0x{bits:016x}ull)) != (float)bits_d(0x{bits:016x}ull)) {{ printf(\"FAIL ftrunc\\n\"); return 1; }}\n"));
        }
    }
    // ZExt / SExt / Trunc
    for (from, to, op, signed) in [
        (Ty::I8, Ty::I16, Op::ZExt, false), (Ty::I8, Ty::I32, Op::ZExt, false), (Ty::I8, Ty::I64, Op::ZExt, false),
        (Ty::I16, Ty::I32, Op::ZExt, false), (Ty::I16, Ty::I64, Op::ZExt, false), (Ty::I32, Ty::I64, Op::ZExt, false),
        (Ty::I8, Ty::I16, Op::SExt, true), (Ty::I8, Ty::I32, Op::SExt, true), (Ty::I8, Ty::I64, Op::SExt, true),
        (Ty::I16, Ty::I32, Op::SExt, true), (Ty::I16, Ty::I64, Op::SExt, true), (Ty::I32, Ty::I64, Op::SExt, true),
    ] {
        let how = if signed { How::SExt } else { How::ZExt };
        let name = format!("t_{}_{}_{}", if signed { "sext" } else { "zext" }, from.name(), to.name());
        let b = conv_body(from, to, op, 0, how, How::Plain);
        add(&mut m, &name, &b, cty(to, signed), cty(from, signed));
        let fw = from.bytes() * 8;
        let mask = if fw == 64 { u64::MAX } else { (1 << fw) - 1 };
        let vals: &[u64] = &[0, 1, mask >> 1, (mask >> 1) + 1, mask];
        for &v in vals {
            let x = v & mask;
            let want: i128 = if signed { let sh = 64 - fw; (((x << sh) as i64) >> sh) as i128 } else { x as i128 };
            let arg = bit_lit(x, from, signed);
            checks.push_str(&format!("if ((__int128){name}({arg}) != (__int128){want}) {{ printf(\"FAIL {name} {v:#x}\\n\"); return 1; }}\n"));
        }
    }
    for (from, to) in [(Ty::I32, Ty::I8), (Ty::I32, Ty::I16), (Ty::I64, Ty::I8), (Ty::I64, Ty::I16), (Ty::I64, Ty::I32)] {
        let name = format!("t_trunc_{}_{}", from.name(), to.name());
        let b = conv_body(from, to, Op::Trunc, 0, How::Plain, How::ZExt);
        add(&mut m, &name, &b, cty(to, false), cty(from, true));
        let fw = from.bytes() * 8;
        let tw = to.bytes() * 8;
        let tmask = if tw == 64 { u64::MAX } else { (1 << tw) - 1 };
        for &v in &[0u64, 1, 0x7f, 0x80, 0xff, 0x1234_5678_9abc_def0, u64::MAX] {
            let x = v & if fw == 64 { u64::MAX } else { (1 << fw) - 1 };
            let want = x & tmask;
            let arg = bit_lit(x, from, true);
            checks.push_str(&format!("if ({name}({arg}) != ({} )0x{want:x}ull) {{ printf(\"FAIL {name} {v:#x}\\n\"); return 1; }}\n", cty(to, false)));
        }
    }
    // Bits
    {
        let name = "t_bits_f32_i32";
        let b = conv_body(Ty::F32, Ty::I32, Op::Bits, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "uint32_t", "float");
        for &bits in &[0u32, 1, 0x8000_0000, 0x3fc0_0000, 0xffff_ffff, 0x7fc0_0000] {
            checks.push_str(&format!("if (t_bits_f32_i32(bits_f(0x{bits:08x}u)) != 0x{bits:08x}u) {{ printf(\"FAIL bits f32 i32\\n\"); return 1; }}\n"));
        }
        let name = "t_bits_i32_f32";
        let b = conv_body(Ty::I32, Ty::F32, Op::Bits, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "float", "uint32_t");
        for &bits in &[0u32, 1, 0x8000_0000, 0x3fc0_0000, 0xffff_ffff, 0x7fc0_0000] {
            checks.push_str(&format!("if (bits_of_f(t_bits_i32_f32(0x{bits:08x}u)) != 0x{bits:08x}u) {{ printf(\"FAIL bits i32 f32\\n\"); return 1; }}\n"));
        }
        let name = "t_bits_f64_i64";
        let b = conv_body(Ty::F64, Ty::I64, Op::Bits, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "uint64_t", "double");
        for &bits in &[0u64, 1, 0x8000_0000_0000_0000, 0x3ff8_0000_0000_0000, 0xffff_ffff_ffff_ffff, 0x7ff8_0000_0000_0000] {
            checks.push_str(&format!("if (t_bits_f64_i64(bits_d(0x{bits:016x}ull)) != 0x{bits:016x}ull) {{ printf(\"FAIL bits f64 i64\\n\"); return 1; }}\n"));
        }
        let name = "t_bits_i64_f64";
        let b = conv_body(Ty::I64, Ty::F64, Op::Bits, 0, How::Plain, How::Plain);
        add(&mut m, name, &b, "double", "uint64_t");
        for &bits in &[0u64, 1, 0x8000_0000_0000_0000, 0x3ff8_0000_0000_0000, 0xffff_ffff_ffff_ffff, 0x7ff8_0000_0000_0000] {
            checks.push_str(&format!("if (bits_of_d(t_bits_i64_f64(0x{bits:016x}ull)) != 0x{bits:016x}ull) {{ printf(\"FAIL bits i64 f64\\n\"); return 1; }}\n"));
        }
    }
    // IToF
    for from in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
        for to in [Ty::F32, Ty::F64] {
            for signed in [true, false] {
                let how = if signed { How::SExt } else { How::ZExt };
                let name = format!("t_itof_{}_{}_{}", if signed { "s" } else { "u" }, from.name(), to.name());
                let b = conv_body(from, to, Op::IToF, signed as u16, how, How::Plain);
                add(&mut m, &name, &b, cty(to, true), cty(from, signed));
                let width = from.bytes() * 8;
                let mut vals: Vec<u64> = vec![0, 1];
                if width > 1 {
                    vals.extend([(1u64 << (width - 1)) - 1, 1u64 << (width - 1)]);
                }
                let max = if width == 64 { u64::MAX } else { (1u64 << width) - 1 };
                vals.push(max);
                for &v in &vals {
                    let x = v & max;
                    let arg = bit_lit(x, from, signed);
                    let target = if to == Ty::F32 { "float" } else { "double" };
                    checks.push_str(&format!("if ({name}({arg}) != ({target}){arg}) {{ printf(\"FAIL {name} {v:#x}\\n\"); return 1; }}\n"));
                }
            }
        }
    }
    // FToI
    let mut f64_samples: Vec<u64> = vec![0, 0x8000_0000_0000_0000, 0x3ff8_0000_0000_0000, 0xbff8_0000_0000_0000, 0x406f_e000_0000_0000, 0xc060_1000_0000_0000];
    for v in [1.0f64, -1.0, 127.9, 128.0, -128.9, 255.9, 256.0, 32767.5, 65536.0, 2147483647.0, 2147483648.0, -2147483649.0, 4294967296.0, 9223372036854774784.0, -9223372036854775808.0, 18446744073709551616.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        f64_samples.push(v.to_bits());
    }
    let mut f32_samples: Vec<u32> = vec![0, 0x8000_0000, 0x3fc0_0000, 0xbfc0_0000, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000];
    for v in [1.0f32, -1.0, 127.9, 128.0, -128.9, 255.9, 256.0, 32767.5, 65536.0, 2147483648.0, -2147483649.0, 4294967296.0, 1e30, -1e30] {
        f32_samples.push(v.to_bits());
    }
    for from in [Ty::F32, Ty::F64] {
        for to in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
            for signed in [true, false] {
                let how_res = if signed { How::SExt } else { How::ZExt };
                let name = format!("t_ftoi_{}_{}_{}", if signed { "s" } else { "u" }, from.name(), to.name());
                let b = conv_body(from, to, Op::FToI, signed as u16, How::Plain, how_res);
                add(&mut m, &name, &b, cty(to, signed), cty(from, true));
                let tw = to.bytes() * 8;
                let mask: u128 = if tw == 64 { u64::MAX as u128 } else { (1u128 << tw) - 1 };
                let samples: Vec<(String, f64)> = if from == Ty::F32 {
                    f32_samples.iter().map(|&b| {
                        let v = f32::from_bits(b) as f64;
                        (format!("bits_f(0x{b:08x}u)"), v)
                    }).collect()
                } else {
                    f64_samples.iter().map(|&b| {
                        let v = f64::from_bits(b);
                        (format!("bits_d(0x{b:016x}ull)"), v)
                    }).collect()
                };
                for (args, v) in samples {
                    // Rust saturating casts, matching `as`.
                    let bits: u128 = match (to, signed) {
                        (Ty::I8, true) => (v as i8 as u8) as u128,
                        (Ty::I8, false) => (v as u8) as u128,
                        (Ty::I16, true) => (v as i16 as u16) as u128,
                        (Ty::I16, false) => (v as u16) as u128,
                        (Ty::I32, true) => (v as i32 as u32) as u128,
                        (Ty::I32, false) => (v as u32) as u128,
                        (Ty::I64, true) => (v as i64 as u64) as u128,
                        (Ty::I64, false) => (v as u64) as u128,
                        _ => unreachable!(),
                    };
                    let ut = cty(to, false);
                    checks.push_str(&format!("if (({ut}){name}({args}) != ({ut})(0x{:x}ull & 0x{:x}ull)) {{ printf(\"FAIL {name} {args}\\n\"); return 1; }}\n", bits as u64, mask as u64));
                }
            }
        }
    }
    let helpers = r#"
#include <string.h>
static float bits_f(uint32_t b) { float f; memcpy(&f, &b, 4); return f; }
static double bits_d(uint64_t b) { double d; memcpy(&d, &b, 8); return d; }
static uint32_t bits_of_f(float f) { uint32_t b; memcpy(&b, &f, 4); return b; }
static uint64_t bits_of_d(double d) { uint64_t b; memcpy(&b, &d, 8); return b; }
"#;
    let full = format!("#include <stdint.h>\n#include <stdio.h>\n{helpers}\n{decls}\nint main(void) {{\n{checks}printf(\"conv ok\\n\"); return 0;\n}}\n");
    let obj = m.finish().unwrap();

    let out = link_run("conv", &obj, &full, false);
    assert!(out.contains("conv ok"), "{out}");
}

#[test]
fn abi_calls() {
    let mut m = MachO::new();
    let mut key = 0u32;
    let mut decls = String::new();
    let mut checks = String::new();
    let mut define = |m: &mut MachO, name: &str, b: &Body| {
        let k = key;
        key += 1;
        export(m, k, name, b);
        k
    };

    // Narrow integer arguments and returns (Darwin extends them to 32 bits).
    for (ty, signed, cty) in [(Ty::I8, true, "int8_t"), (Ty::I8, false, "uint8_t"), (Ty::I16, true, "int16_t"), (Ty::I16, false, "uint16_t")] {
        let how = if signed { How::SExt } else { How::ZExt };
        let name = format!("t_narrow_{}_{}", ty.name(), if signed { "s" } else { "u" });
        let (mut b, ps) = start(&[arg_h(ty, how), arg_h(ty, how)], &[arg_h(ty, how)]);
        let r = inst(&mut b, Op::Add, ty, 0, ps[0], ps[1], 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern {cty} {name}({cty}, {cty});\n"));
        if ty == Ty::I8 && signed {
            checks.push_str(&format!("if ({name}(-100, 30) != -70 || {name}(127, 1) != -128 || {name}(-128, -128) != 0) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
        } else if ty == Ty::I8 {
            checks.push_str(&format!("if ({name}(250, 10) != 4 || {name}(255, 255) != 254 || {name}(128, 127) != 255) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
        } else if signed {
            checks.push_str(&format!("if ({name}(-30000, 5000) != -25000 || {name}(32767, 1) != -32768 || {name}(-32768, -32768) != 0) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
        } else {
            checks.push_str(&format!("if ({name}(65000, 1000) != 464 || {name}(65535, 65535) != 65534 || {name}(32768, 32767) != 65535) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
        }
    }

    // Ten integer arguments: x0..x7 and two on the stack.
    {
        let name = "t_sum10i";
        let args: Vec<Arg> = (0..10).map(|_| arg(Ty::I64)).collect();
        let (mut b, ps) = start(&args, &[arg(Ty::I64)]);
        let mut acc = ps[0];
        for &p in &ps[1..] {
            acc = inst(&mut b, Op::Add, Ty::I64, 0, acc, p, 0);
        }
        ret_one(&mut b, acc);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t);\n"));
        checks.push_str(&format!("if ({name}(1,2,3,4,5,6,7,8,9,10) != 55) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Small scalar stack arguments are packed at natural size and alignment.
    {
        let mixed = [
            Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::I8, Ty::I16, Ty::I32, Ty::I64,
            Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::I8, Ty::I16, Ty::I32, Ty::I64,
        ];
        let args: Vec<Arg> = mixed.iter().map(|&ty| arg_h(ty, How::ZExt)).collect();
        let name = "t_small_stack16";
        let (mut b, ps) = start(&args, &[arg(Ty::I64)]);
        let mut acc = Ref::int(0).unwrap();
        for (k, &p) in ps.iter().enumerate() {
            let v = if mixed[k] == Ty::I64 {
                p
            } else {
                inst(&mut b, Op::ZExt, Ty::I64, 0, p, Ref::NONE, ty_index(mixed[k]))
            };
            acc = inst(&mut b, Op::Add, Ty::I64, 0, acc, v, 0);
        }
        ret_one(&mut b, acc);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        let types = "uint8_t,uint16_t,uint32_t,uint64_t,uint8_t,uint16_t,uint32_t,uint64_t,uint8_t,uint16_t,uint32_t,uint64_t,uint8_t,uint16_t,uint32_t,uint64_t";
        let vals = "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16";
        decls.push_str(&format!("extern int64_t {name}({types});\n"));
        checks.push_str(&format!("if ({name}({vals}) != 136) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));

        let ext = 7300u32;
        m.extern_symbol(ext, "c_small_stack16", SymKind::Function);
        let name = "t_call_c_small_stack16";
        let (mut b, ps) = start(&args, &[arg(Ty::I64)]);
        let sig = b.add_sig(Conv::C, 0, &args, &[arg(Ty::I64)]);
        let sym = b.sym(Sym::Global(ext as u64));
        let list = b.add_list(&ps.iter().map(|p| p.0).collect::<Vec<_>>());
        let r = inst(&mut b, Op::Call, Ty::I64, 0, sym, sig, list);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern int64_t {name}({types});\n"));
        checks.push_str(&format!("if ({name}({vals}) != 136) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Eleven float arguments: s0..s7 and three packed on the stack.
    {
        let name = "t_sum11f32";
        let args: Vec<Arg> = (0..11).map(|_| arg(Ty::F32)).collect();
        let (mut b, ps) = start(&args, &[arg(Ty::F32)]);
        let mut acc = ps[0];
        for &p in &ps[1..] {
            acc = inst(&mut b, Op::FAdd, Ty::F32, 0, acc, p, 0);
        }
        ret_one(&mut b, acc);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        let types = "float,float,float,float,float,float,float,float,float,float,float";
        let vals = "1,2,3,4,5,6,7,8,9,10,11";
        decls.push_str(&format!("extern float {name}({types});\n"));
        checks.push_str(&format!("if ({name}({vals}) != 66.0f) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));

        let ext = 7301u32;
        m.extern_symbol(ext, "c_sum11f32", SymKind::Function);
        let name = "t_call_c_sum11f32";
        let (mut b, ps) = start(&args, &[arg(Ty::F32)]);
        let sig = b.add_sig(Conv::C, 0, &args, &[arg(Ty::F32)]);
        let sym = b.sym(Sym::Global(ext as u64));
        let list = b.add_list(&ps.iter().map(|p| p.0).collect::<Vec<_>>());
        let r = inst(&mut b, Op::Call, Ty::F32, 0, sym, sig, list);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern float {name}({types});\n"));
        checks.push_str(&format!("if ({name}({vals}) != 66.0f) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Ten double arguments: d0..d7 and two on the stack.
    {
        let name = "t_sum10d";
        let args: Vec<Arg> = (0..10).map(|_| arg(Ty::F64)).collect();
        let (mut b, ps) = start(&args, &[arg(Ty::F64)]);
        let mut acc = ps[0];
        for &p in &ps[1..] {
            acc = inst(&mut b, Op::FAdd, Ty::F64, 0, acc, p, 0);
        }
        ret_one(&mut b, acc);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern double {name}(double,double,double,double,double,double,double,double,double,double);\n"));
        checks.push_str(&format!("if ({name}(1,2,3,4,5,6,7,8,9,10) != 55.0) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Ten integers then ten doubles: checks both register banks and stack order.
    {
        let name = "t_sum_mix";
        let mut args: Vec<Arg> = (0..10).map(|_| arg(Ty::I64)).collect();
        args.extend((0..10).map(|_| arg(Ty::F64)));
        let (mut b, ps) = start(&args, &[arg(Ty::I64)]);
        let mut acc = ps[0];
        for &p in &ps[1..10] {
            acc = inst(&mut b, Op::Add, Ty::I64, 0, acc, p, 0);
        }
        let mut dacc = ps[10];
        for &p in &ps[11..] {
            dacc = inst(&mut b, Op::FAdd, Ty::F64, 0, dacc, p, 0);
        }
        let dint = inst(&mut b, Op::FToI, Ty::I64, 1, dacc, Ref::NONE, ty_index(Ty::F64));
        let sum = inst(&mut b, Op::Add, Ty::I64, 0, acc, dint, 0);
        ret_one(&mut b, sum);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,int64_t,double,double,double,double,double,double,double,double,double,double);\n"));
        checks.push_str(&format!("if ({name}(1,2,3,4,5,6,7,8,9,10, 11,12,13,14,15,16,17,18,19,20) != 210) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Separate scalar arguments in both banks.
    {
        let name = "t_scalar_mix";
        let (mut b, ps) = start(&[arg(Ty::I64), arg(Ty::F64), arg(Ty::F32), arg(Ty::I32)], &[arg(Ty::F64)]);
        let d = inst(&mut b, Op::FExt, Ty::F64, 0, ps[2], Ref::NONE, ty_index(Ty::F32));
        let s = inst(&mut b, Op::FAdd, Ty::F64, 0, ps[1], d, 0);
        let i = inst(&mut b, Op::IToF, Ty::F64, 1, ps[0], Ref::NONE, ty_index(Ty::I64));
        let j = inst(&mut b, Op::IToF, Ty::F64, 1, ps[3], Ref::NONE, ty_index(Ty::I32));
        let a = inst(&mut b, Op::FAdd, Ty::F64, 0, i, j, 0);
        let r = inst(&mut b, Op::FAdd, Ty::F64, 0, s, a, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern double {name}(int64_t, double, float, int32_t);\n"));
        checks.push_str(&format!("if ({name}(10, 1.5, 2.5f, 4) != 18.0) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // HFA returns in d0/s0 and mixed scalar-pair returns in x0/x1.
    let hfa_cases: [(&str, Ty, Ty, &str); 5] = [
        ("t_paird", Ty::F64, Ty::F64, "PairD"),
        ("t_pairf", Ty::F32, Ty::F32, "PairF"),
        ("t_mixedf64", Ty::I64, Ty::F64, "Mixed"),
        ("t_mf", Ty::F32, Ty::F64, "MF"),
        ("t_fi", Ty::F64, Ty::I64, "FI"),
    ];
    for (name, a, c, st) in hfa_cases {
        let (mut b, ps) = start(&[arg(a), arg(c)], &[arg(a), arg(c)]);
        let l = b.add_list(&[ps[0].0, ps[1].0]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        match st {
            "PairD" => {
                decls.push_str(&format!("extern PairD {name}(double, double);\n"));
                checks.push_str(&format!("{{ PairD r={name}(1.5,2.25); if (r.a!=1.5 || r.b!=2.25) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
            }
            "PairF" => {
                decls.push_str(&format!("extern PairF {name}(float, float);\n"));
                checks.push_str(&format!("{{ PairF r={name}(1.5f,2.25f); if (r.a!=1.5f || r.b!=2.25f) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
            }
            "Mixed" => {
                decls.push_str(&format!("extern Mixed {name}(int64_t, double);\n"));
                checks.push_str(&format!("{{ Mixed r={name}(-123456789,2.25); if (r.i!=-123456789 || r.d!=2.25) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
            }
            "MF" => {
                decls.push_str(&format!("extern MF {name}(float, double);\n"));
                checks.push_str(&format!("{{ MF r={name}(1.5f,2.25); if (r.f!=1.5f || r.d!=2.25) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
            }
            "FI" => {
                decls.push_str(&format!("extern FI {name}(double, int64_t);\n"));
                checks.push_str(&format!("{{ FI r={name}(2.25,-123456789); if (r.d!=2.25 || r.i!=-123456789) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
            }
            _ => unreachable!(),
        }
    }

    // Indirect result through x8: write fields directly.
    {
        let name = "t_big_direct";
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &[arg_h(Ty::Ptr, How::Result), arg(Ty::I64), arg(Ty::I64)], &[]);
        b.begin(false, false);
        let p = param(&mut b, Ty::Ptr, 0);
        let x = param(&mut b, Ty::I64, 1);
        let y = param(&mut b, Ty::I64, 2);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, p, x, 0);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, p, y, 8);
        let sum = inst(&mut b, Op::Add, Ty::I64, 0, x, y, 0);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, p, sum, 16);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern Big {name}(int64_t, int64_t);\n"));
        checks.push_str(&format!("{{ Big r={name}(10,32); if (r.a!=10 || r.b!=32 || r.c!=42) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Calling a C function that returns a large struct through our hidden x8 pointer.
    {
        let callee_key = 5000u32;
        m.extern_symbol(callee_key, "c_make_big", SymKind::Function);
        let name = "t_big_call";
        let sig_args = [arg_h(Ty::Ptr, How::Result), arg(Ty::I64), arg(Ty::I64)];
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &sig_args, &[]);
        b.begin(false, false);
        let p = param(&mut b, Ty::Ptr, 0);
        let x = param(&mut b, Ty::I64, 1);
        let y = param(&mut b, Ty::I64, 2);
        let sref = b.add_sig(Conv::C, 0, &sig_args, &[]);
        let fsym = b.sym(Sym::Global(callee_key as u64));
        let l = b.add_list(&[p.0, x.0, y.0]);
        inst(&mut b, Op::Call, Ty::None, 0, fsym, sref, l);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern Big {name}(int64_t, int64_t);\n"));
        checks.push_str(&format!("{{ Big r={name}(7,9); if (r.a!=7 || r.b!=9 || r.c!=7*9) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Direct call to another compiled function with multiple results.
    {
        let callee_key = 6000u32;
        let (mut cb, ps) = start(&[arg(Ty::I64), arg(Ty::F64)], &[arg(Ty::I64), arg(Ty::F64)]);
        let l = cb.add_list(&[ps[0].0, ps[1].0]);
        inst(&mut cb, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        cb.end();
        form::verify::verify_final(&cb).unwrap();
        export(&mut m, callee_key, "t_callee_pair", &cb);
        let name = "t_call_pair";
        let sig_args = [arg(Ty::I64), arg(Ty::F64)];
        let sig_res = [arg(Ty::I64), arg(Ty::F64)];
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &sig_args, &sig_res);
        b.begin(false, false);
        let x = param(&mut b, Ty::I64, 0);
        let d = param(&mut b, Ty::F64, 1);
        let sref = b.add_sig(Conv::C, 0, &sig_args, &sig_res);
        let fsym = b.sym(Sym::Global(callee_key as u64));
        let l = b.add_list(&[x.0, d.0]);
        let first = inst(&mut b, Op::Call, Ty::I64, 0, fsym, sref, l);
        let second = inst(&mut b, Op::Second, Ty::F64, 0, first, Ref::NONE, 0);
        let l = b.add_list(&[first.0, second.0]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let k = key; key += 1;
        compile_object(&b, &|g| g == callee_key as u64, k, name, &mut m).unwrap();
        decls.push_str(&format!("extern Mixed {name}(int64_t, double);\n"));
        checks.push_str(&format!("{{ Mixed r={name}(5,2.5); if (r.i!=5 || r.d!=2.5) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Calling a compiled function that takes an argument copied onto the stack (How::Stack).
    {
        // Callee receives a pointer to the copy in the stack area and loads an i64 from it.
        let callee_key = 6100u32;
        let mut cb = Body::default();
        let mut a = arg_h(Ty::Ptr, How::Stack); a.align = 3; a.size = 8;
        cb.add_sig(Conv::C, 0, &[a], &[arg(Ty::I64)]);
        cb.begin(false, false);
        let cp = param(&mut cb, Ty::Ptr, 0);
        let v = inst(&mut cb, Op::Load, Ty::I64, 3 << 8, cp, Ref::NONE, 0);
        ret_one(&mut cb, v);
        form::verify::verify_final(&cb).unwrap();
        export(&mut m, callee_key, "t_stack_callee", &cb);
        // Caller takes pointer to i64, passes it as How::Stack to callee.
        let name = "t_stack_caller";
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &[arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let p = param(&mut b, Ty::Ptr, 0);
        let sref = b.add_sig(Conv::C, 0, &[a], &[arg(Ty::I64)]);
        let fsym = b.sym(Sym::Global(callee_key as u64));
        let l = b.add_list(&[p.0]);
        let r = inst(&mut b, Op::Call, Ty::I64, 0, fsym, sref, l);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        let k = key;
        compile_object(&b, &|g| g == callee_key as u64, k, name, &mut m).unwrap();
        decls.push_str(&format!("extern int64_t {name}(int64_t *);\n"));
        checks.push_str(&format!("{{ int64_t x=424242; if ({name}(&x) != 424242) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    let driver = format!(r#"#include <stdint.h>
#include <stdio.h>
typedef struct {{ double a, b; }} PairD;
typedef struct {{ float a, b; }} PairF;
typedef struct {{ int64_t i; double d; }} Mixed;
typedef struct {{ float f; double d; }} MF;
typedef struct {{ double d; int64_t i; }} FI;
typedef struct {{ int64_t a, b, c; }} Big;
Big c_make_big(int64_t a, int64_t b) {{ Big r = {{a, b, a * b}}; return r; }}
int64_t c_small_stack16(uint8_t a0,uint16_t a1,uint32_t a2,uint64_t a3,uint8_t a4,uint16_t a5,uint32_t a6,uint64_t a7,uint8_t a8,uint16_t a9,uint32_t a10,uint64_t a11,uint8_t a12,uint16_t a13,uint32_t a14,uint64_t a15) {{
    return (int64_t)a0+a1+a2+a3+a4+a5+a6+a7+a8+a9+a10+a11+a12+a13+a14+a15;
}}
float c_sum11f32(float a0,float a1,float a2,float a3,float a4,float a5,float a6,float a7,float a8,float a9,float a10) {{
    return a0+a1+a2+a3+a4+a5+a6+a7+a8+a9+a10;
}}
{decls}
int main(void) {{
{checks}
printf("abi ok\n");
return 0;
}}
"#);
    let obj = m.finish().unwrap();

    let out = link_run("abi", &obj, &driver, false);
    assert!(out.contains("abi ok"), "{out}");
}

fn load_store_body(ty: Ty, aux: u16, off: i32) -> Body {
    let how = if ty.bytes() < 4 { How::ZExt } else { How::Plain };
    let (mut b, ps) = start(&[arg(Ty::Ptr), arg_h(ty, how)], &[arg_h(ty, how)]);
    inst(&mut b, Op::Store, ty, aux, ps[0], ps[1], off as u32);
    let r = inst(&mut b, Op::Load, ty, aux, ps[0], Ref::NONE, off as u32);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    b
}

#[test]
fn adjacent_memory() {
    let mut m = MachO::new();
    let mut key = 0;
    for (ty, step, suffix) in [(Ty::I32, 4i32, "w"), (Ty::I64, 8, "x")] {
        for (tag, index, extra, paired) in [
            ("low", -64, 0, true), ("high", 63, 0, true),
            ("below", -65, 0, false), ("above", 64, 0, false),
            ("volatile", 0, form::Mem::VOLATILE, false),
            ("atomic", 0, form::order::RELAXED, false),
        ] {
            let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::Ptr)], &[arg(ty)]);
            let offset = step * index;
            let flags = (step.trailing_zeros() as u16) << form::Mem::ALIGN | extra;
            let hi = inst(&mut b, Op::Load, ty, flags, ps[0], Ref::NONE, (offset + step) as u32);
            let lo = inst(&mut b, Op::Load, ty, flags, ps[0], Ref::NONE, offset as u32);
            inst(&mut b, Op::Store, ty, flags, ps[1], hi, offset as u32);
            inst(&mut b, Op::Store, ty, flags, ps[1], lo, (offset + step) as u32);
            let sum = inst(&mut b, Op::Add, ty, 0, lo, hi, 0);
            ret_one(&mut b, sum);
            form::verify::verify_final(&b).unwrap();
            let mut c = Compiler::default();
            c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
            let count = c.asm.code.chunks_exact(4).filter(|ins| {
                let op = u32::from_le_bytes((*ins).try_into().unwrap());
                op & 0x7f80_0000 == 0x2900_0000
            }).count();
            assert_eq!(count, if paired { 2 } else { 0 }, "{tag}_{suffix}");
            export(&mut m, key, &format!("{tag}_{suffix}"), &b);
            key += 1;
        }
    }
    link_run("adjacent_memory", &m.finish().unwrap(), r#"
#include <stdint.h>
#define CHECK(name, type, off) do { \
    extern type name(type *, type *); \
    type a[134] = {0}, b[134] = {0}; \
    a[66 + off] = (type)0x134fac001278e55ULL; \
    a[67 + off] = (type)0x7c901abcdULL; \
    type r = name(a + 66, b + 66); \
    if (r != (type)(a[66 + off] + a[67 + off]) || b[66 + off] != a[67 + off] || \
        b[67 + off] != a[66 + off] || b[65 + off] || b[68 + off]) return 1; \
} while (0)
int main(void) {
    CHECK(low_w, uint32_t, -64);
    CHECK(high_w, uint32_t, 63);
    CHECK(low_x, uint64_t, -64);
    CHECK(high_x, uint64_t, 63);
    CHECK(above_x, uint64_t, 64);
    CHECK(below_w, uint32_t, -65);
    return 0;
}
"#, false);
}

#[test]
fn memory_atomics() {
    check_memory_atomics(0);
    check_memory_atomics(form::AARCH64_LSE);
}

fn check_memory_atomics(flags: u8) {
    use form::Change;
    let mut m = MachO::new();
    let mut key = 0u32;
    let mut decls = String::new();
    let mut checks = String::new();
    let mut define = |m: &mut MachO, name: &str, b: &Body| {
        let k = key;
        key += 1;
        export(m, k, name, b);
    };

    // Loads and stores of every width, aligned/unscaled and far offsets, volatile and atomic.
    let ls: [(Ty, u16, i32, &str, &str, &str); 6] = [
        (Ty::I8, 0, -16, "uint8_t", "0x7b", "uint8_t"),
        (Ty::I16, 1 << 8, 33102, "uint16_t", "0xbeef", "uint16_t"),
        (Ty::I32, 2 << 8, -12, "uint32_t", "0x89abcdefu", "uint32_t"),
        (Ty::I64, 3 << 8, 33104, "uint64_t", "0x0123456789abcdefull", "uint64_t"),
        (Ty::F32, 2 << 8, 33100, "float", "1.25f", "float"),
        (Ty::F64, 3 << 8, -24, "double", "-2.5", "double"),
    ];
    for (ty, aux, off, cty, lit, _) in ls {
        let name = format!("t_ls_{}", ty.name());
        let b = load_store_body(ty, aux, off);
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern {cty} {name}({cty} *, {cty});\n"));
        let expr = format!("{name}(({cty}*)mid, {lit}) == {lit} && memcmp(mid + {off}, &v, sizeof(v)) == 0");
        checks.push_str(&format!("{{ {cty} v = {lit}; if (!({expr})) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Volatile and acquire/release load/store.
    for (tag, laux, saux) in [("relaxed", 0u16, 0u16), ("volatile", 8, 8 | (3 << 8)), ("acqrel", 3 << 8 | 3, 3 << 8 | 2), ("seqcst", 3 << 8 | 5, 3 << 8 | 5)] {
        let name = format!("t_atomic_{tag}");
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let p = param(&mut b, Ty::Ptr, 0);
        let v = param(&mut b, Ty::I64, 1);
        inst(&mut b, Op::Store, Ty::I64, saux | (3 << 8), p, v, 0);
        let r = inst(&mut b, Op::Load, Ty::I64, laux | (3 << 8), p, Ref::NONE, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t *, int64_t);\n"));
        checks.push_str(&format!("{{ int64_t x=0; if ({name}(&x, 0x123456789abcdefLL) != 0x123456789abcdefLL || x != 0x123456789abcdefLL) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }
    for ty in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
        let name = format!("t_atomic_ls_{}", ty.name());
        let how = if ty.bytes() < 4 { How::ZExt } else { How::Plain };
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg_h(ty, how)], &[arg_h(ty, how)]);
        inst(&mut b, Op::Store, ty, 3 << 8 | 2, ps[0], ps[1], 0);
        let r = inst(&mut b, Op::Load, ty, 3 << 8 | 3, ps[0], Ref::NONE, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        let (cty, val) = match ty {
            Ty::I8 => ("uint8_t", "0xa5u"), Ty::I16 => ("uint16_t", "0xbeefu"),
            Ty::I32 => ("uint32_t", "0x89abcdefu"), _ => ("uint64_t", "0x0123456789abcdefull"),
        };
        decls.push_str(&format!("extern {cty} {name}({cty} *, {cty});\n"));
        checks.push_str(&format!("{{ {cty} x=0; if ({name}(&x, {val}) != {val} || x != {val}) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Vector load and store.
    {
        let name = "t_ls_v128";
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &[arg(Ty::Ptr), arg(Ty::Ptr)], &[]);
        b.begin(false, false);
        let d = param(&mut b, Ty::Ptr, 0);
        let s = param(&mut b, Ty::Ptr, 1);
        let v = inst(&mut b, Op::Load, Ty::V128, 4 << 8, s, Ref::NONE, 16);
        inst(&mut b, Op::Store, Ty::V128, 4 << 8, d, v, 32);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern void {name}(void *, const void *);\n"));
        checks.push_str(&format!("{{ uint8_t src[64], dst[64]; for (int i=0;i<64;i++) {{ src[i]=(uint8_t)(i*7+3); dst[i]=0; }} {name}(dst, src); for (int i=0;i<16;i++) if (dst[32+i]!=src[16+i]) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // The largest eight-register copy includes a partial last pair at 120 bytes.
    for k in [0usize, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 72, 80, 88, 96, 104, 112, 120, 128] {
        let name = format!("t_copy_{k}");
        let mut b = Body::default();
        b.add_sig(Conv::C, 0, &[arg(Ty::Ptr), arg(Ty::Ptr)], &[]);
        b.begin(false, false);
        let d = param(&mut b, Ty::Ptr, 0);
        let s = param(&mut b, Ty::Ptr, 1);
        let n = Ref::int(k as i64).unwrap().0;
        inst(&mut b, Op::Copy, Ty::None, 0, d, s, n);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let mut compiler = Compiler::default();
        compiler.compile(&b, &Unit { is_local: &|_| false }).unwrap();
        let has_call = compiler.asm.code.chunks_exact(4).any(|w| u32::from_le_bytes(w.try_into().unwrap()) >> 26 == 0b100101);
        assert!(!has_call, "{k}-byte copy unexpectedly called the library");
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern void {name}(void *, const void *);\n"));
        checks.push_str(&format!("{{ uint8_t src[128], dst[128]; for (int i=0;i<128;i++) {{ src[i]=(uint8_t)(i*3+1); dst[i]=0xee; }} {name}(dst, src); for (int i=0;i<128;i++) if (dst[i] != (i < {k} ? src[i] : 0xee)) {{ printf(\"FAIL {name} at %d\\n\", i); return 1; }} }}\n"));
    }
    // Dynamic copy and overlapping memmove.
    {
        let name = "t_copy_dyn";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::Ptr), arg(Ty::I64)], &[]);
        inst(&mut b, Op::Copy, Ty::None, 0, ps[0], ps[1], ps[2].0);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let mut compiler = Compiler::default();
        compiler.compile(&b, &Unit { is_local: &|_| false }).unwrap();
        // The parameters are already in the three memcpy argument registers.
        for w in compiler.asm.code.chunks_exact(4) {
            let word = u32::from_le_bytes(w.try_into().unwrap());
            assert!(!matches!(word, 0x91000120 | 0x91000141 | 0x91000162), "redundant memory argument shuffle");
        }
        define(&mut m, name, &b);
        decls.push_str(&format!("extern void {name}(void *, const void *, int64_t);\n"));
        checks.push_str(&format!("{{ uint8_t src[256], dst[256]; for (int i=0;i<256;i++) {{ src[i]=(uint8_t)(i*5+2); dst[i]=0; }} {name}(dst, src, 130); for (int i=0;i<256;i++) if (dst[i] != (i < 130 ? src[i] : 0)) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
        let name = "t_move_dyn";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::Ptr), arg(Ty::I64)], &[]);
        inst(&mut b, Op::Copy, Ty::None, 32, ps[0], ps[1], ps[2].0);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern void {name}(void *, const void *, int64_t);\n"));
        checks.push_str(&format!("{{ uint8_t buf[64]; for (int i=0;i<64;i++) buf[i]=(uint8_t)i; {name}(buf + 5, buf, 40); for (int i=0;i<64;i++) {{ uint8_t want = (i>=5 && i<45) ? (uint8_t)(i-5) : (uint8_t)i; if (buf[i]!=want) {{ printf(\"FAIL {name} at %d\\n\", i); return 1; }} }} }}\n"));
    }
    // Set / memset.
    {
        let name = "t_set";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I8), arg(Ty::I64)], &[]);
        inst(&mut b, Op::Set, Ty::None, 0, ps[0], ps[1], ps[2].0);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern void {name}(void *, uint8_t, int64_t);\n"));
        checks.push_str(&format!("{{ uint8_t buf[160]; for (int i=0;i<160;i++) buf[i]=0; {name}(buf + 3, 0x5a, 100); for (int i=0;i<160;i++) {{ uint8_t want = (i>=3 && i<103) ? 0x5a : 0; if (buf[i]!=want) {{ printf(\"FAIL {name} at %d\\n\", i); return 1; }} }} {name}(buf, 0xff, 0); if (buf[0]!=0) {{ printf(\"FAIL {name} zero\\n\"); return 1; }} }}\n"));
    }

    for (op, name, ty) in [(Op::Copy, "t_copy_cycle", Ty::Ptr), (Op::Set, "t_set_cycle", Ty::I8)] {
        let (mut b, ps) = start(&[arg(ty), arg(Ty::I64), arg(Ty::Ptr)], &[]);
        inst(&mut b, op, Ty::None, 0, ps[2], ps[0], ps[1].0);
        let l = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
    }
    decls.push_str("extern void t_copy_cycle(const void *, int64_t, void *);\nextern void t_set_cycle(uint8_t, int64_t, void *);\n");
    checks.push_str(r#"
        {
            uint8_t a[97] = {0}, b[97] = {0};
            t_set_cycle(0xd5, 95, a + 1);
            t_copy_cycle(a, 96, b);
            for (int i = 0; i < 97; i++) {
                uint8_t expected = (i > 0 && i < 96) ? 0xd5 : 0;
                if (a[i] != expected || b[i] != expected) return 1;
            }
        }
    "#);

    // Atomic read-modify-write for every Change, on every integer width.
    for ty in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
        let width = ty.bytes() * 8;
        let mask: u64 = if width == 64 { u64::MAX } else { (1u64 << width) - 1 };
        for (ci, ch) in Change::ALL.iter().enumerate() {
            let signed = matches!(ch, Change::Max | Change::Min);
            let how = if signed { How::SExt } else { How::ZExt };
            let name = format!("t_rmw_{}_{}", ty.name(), ch.name());
            let (mut b, ps) = start(&[arg(Ty::Ptr), arg_h(ty, how)], &[arg_h(ty, how)]);
            b.sigs[0].flags |= flags;
            let r = inst(&mut b, Op::Rmw, ty, ((ci as u16) << 8) | 5, ps[0], ps[1], 0);
            ret_one(&mut b, r);
            let mut compiler = Compiler::default();
            compiler.compile(&b, &Unit { is_local: &|_| false }).unwrap();
            let uses_lse = compiler.asm.code.chunks_exact(4).any(|w| u32::from_le_bytes(w.try_into().unwrap()) & 0x3fe0_0c00 == 0x38e0_0000);
            assert_eq!(uses_lse, flags != 0 && *ch != Change::Nand, "{name}");
            form::verify::verify_final(&b).unwrap();
            define(&mut m, &name, &b);
            let cty = match (ty, signed) {
                (Ty::I8, true) => "int8_t", (Ty::I8, false) => "uint8_t",
                (Ty::I16, true) => "int16_t", (Ty::I16, false) => "uint16_t",
                (Ty::I32, true) => "int32_t", (Ty::I32, false) => "uint32_t",
                (Ty::I64, true) => "int64_t", _ => "uint64_t",
            };
            decls.push_str(&format!("extern {cty} {name}({cty} *, {cty});\n"));
            let vals: &[(i64, i64)] = if signed {
                if width == 8 { &[(-5, 3), (5, -3), (-128, -1)] } else { &[(-500, 200), (500, -200), (-100000, -7)] }
            } else if width == 8 { &[(200, 40), (5, 250)] } else { &[(50000, 1234), (7, 100000)] };
            for &(a, v) in vals {
                let old = (a as u64) & mask;
                let op = (v as u64) & mask;
                let new = match ch {
                    Change::Xchg => op,
                    Change::Add => old.wrapping_add(op) & mask,
                    Change::Sub => old.wrapping_sub(op) & mask,
                    Change::And => old & op,
                    Change::Nand => (!(old & op)) & mask,
                    Change::Or => old | op,
                    Change::Xor => old ^ op,
                    Change::Max => {
                        let (oa, va) = (sext(old, width), sext(op, width));
                        (if oa > va { old } else { op }) & mask
                    }
                    Change::Min => {
                        let (oa, va) = (sext(old, width), sext(op, width));
                        (if oa < va { old } else { op }) & mask
                    }
                    Change::UMax => if old > op { old } else { op },
                    Change::UMin => if old < op { old } else { op },
                };
                let cv = |x: u64| -> i64 {
                    if signed { sext(x, width) as i64 } else { x as i64 }
                };
                checks.push_str(&format!("{{ {cty} x = ({cty})({}ull); {cty} o = {name}(&x, ({cty})({}ull)); if (o != ({cty})({}ll) || x != ({cty})({}ull)) {{ printf(\"FAIL {name} a={a} v={v}: o=%lld x=%lld\\n\", (long long)o, (long long)x); return 1; }} }}\n", old, op, cv(old), new));
            }
        }
    }

    // Compare-and-exchange: returns old value and success flag.
    for (tag, ty) in [("i32", Ty::I32), ("i64", Ty::I64)] {
        let name = format!("t_cas_{tag}");
        let mut b = Body::default();
        b.add_sig(Conv::C, flags, &[arg(Ty::Ptr), arg(ty), arg(ty)], &[arg(Ty::I64), arg(Ty::I64)]);
        b.begin(false, false);
        let p = param(&mut b, Ty::Ptr, 0);
        let e = param(&mut b, ty, 1);
        let d = param(&mut b, ty, 2);
        let old = inst(&mut b, Op::CmpXchg, ty, 5 | (5 << 3), p, e, d.0);
        let ok = inst(&mut b, Op::Second, Ty::I8, 0, old, Ref::NONE, 0);
        let old64 = if ty == Ty::I64 { old } else { inst(&mut b, Op::ZExt, Ty::I64, 0, old, Ref::NONE, ty_index(ty)) };
        let ok64 = inst(&mut b, Op::ZExt, Ty::I64, 0, ok, Ref::NONE, ty_index(Ty::I8));
        let l = b.add_list(&[old64.0, ok64.0]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        let mut compiler = Compiler::default();
        compiler.compile(&b, &Unit { is_local: &|_| false }).unwrap();
        let casal = compiler.asm.code.chunks_exact(4).any(|w| u32::from_le_bytes(w.try_into().unwrap()) & 0x3fe0_fc00 == 0x08e0_fc00);
        assert_eq!(casal, flags != 0, "{name}");
        let cty = if ty == Ty::I32 { "int32_t" } else { "int64_t" };
        decls.push_str(&format!("typedef struct {{ int64_t old; int64_t ok; }} CasRes_{tag};\nextern CasRes_{tag} {name}({cty} *, {cty}, {cty});\n"));
        checks.push_str(&format!("{{ {cty} x = 100; CasRes_{tag} r = {name}(&x, 100, 250); if (r.old != 100 || r.ok != 1 || x != 250) {{ printf(\"FAIL {name} hit\\n\"); return 1; }} r = {name}(&x, 100, 300); if (r.old != 250 || r.ok != 0 || x != 250) {{ printf(\"FAIL {name} miss\\n\"); return 1; }} }}\n"));
    }

    // Fence and Pause compile and behave as no-ops on values.
    {
        let name = "t_fence_pause";
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        inst(&mut b, Op::Fence, Ty::None, 5, Ref::NONE, Ref::NONE, 0);
        inst(&mut b, Op::Fence, Ty::None, 1, Ref::NONE, Ref::NONE, 0);
        inst(&mut b, Op::Pause, Ty::None, 0, Ref::NONE, Ref::NONE, 0);
        let r = inst(&mut b, Op::Add, Ty::I64, 0, ps[0], Ref::int(1).unwrap(), 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t);\n"));
        checks.push_str(&format!("if ({name}(41) != 42) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    let driver = format!(r#"#include <stdint.h>
#include <stdio.h>
#include <string.h>
{decls}
static uint8_t storage[40000] __attribute__((aligned(16)));
int main(void) {{
uint8_t *mid = storage + 1024;
{checks}
printf("mem ok\n");
return 0;
}}
"#);
    let obj = m.finish().unwrap();

    let out = link_run("mem", &obj, &driver, false);
    assert!(out.contains("mem ok"), "{out}");
}

fn sext(x: u64, width: u32) -> i64 {
    let sh = 64 - width;
    ((x << sh) as i64) >> sh
}

#[test]
fn generated_functions_match_the_interpreter() {
    use form::random::{Rng, runnable};
    use form::run::{ARGUMENT, End, run};
    use std::fmt::Write;

    let mut obj = MachO::new();
    let mut driver = String::from(r#"
#include <stdio.h>
#include <stdint.h>
#include <unwind.h>

// All generated callbacks return normally. An unwind is a test failure.
_Unwind_Reason_Code rust_eh_personality(int v, _Unwind_Action a, uint64_t c,
        struct _Unwind_Exception *e, struct _Unwind_Context *ctx) {
    __builtin_trap();
}

static void check(uint64_t (*f)(uint64_t, uint8_t *), uint64_t x) {
    _Alignas(16) uint8_t mem[256];
    for (int j = 0; j < 256; ++j) mem[j] = (uint8_t)(j + x);
    uint64_t res = f(x, mem);
    printf(" %llu ", (unsigned long long)res);
    for (int j = 0; j < 256; ++j) printf("%02x", (unsigned)mem[j]);
    putchar('\n');
}
"#);
    for (i, name) in machine::arm64_compile::LIBS.iter().enumerate() {
        obj.extern_symbol(machine::compile::LIB + i as u32, name, SymKind::Function);
    }
    for k in 0..4 {
        obj.extern_symbol(k, &format!("out{k}"), SymKind::Function);
        writeln!(driver, r#"uint64_t out{k}(uint64_t x, uint32_t y) {{
            printf(" {k} %llu %u", (unsigned long long)x, y);
            return x * 37 + y + {k};
        }}"#).unwrap();
    }
    let mut main = String::from("int main(void) {\n");
    let mut expected = vec![];
    for seed in 1..=256u64 {
        let mut b = Body::default();
        runnable(&mut Rng(seed * 0x9e37_79b9 + 3), 20 + seed as usize * 7 % 300, &mut b);
        form::verify::verify_final(&b).unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
        compile_object(&b, &|_| false, seed as u32 + 10, &format!("f{seed}"), &mut obj)
            .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        writeln!(driver, "extern uint64_t f{seed}(uint64_t, uint8_t *);").unwrap();
        for x in [0, u64::MAX, seed.wrapping_mul(0xd6e8_feb8_6659_fd93)] {
            let mut mem: [u8; 256] = std::array::from_fn(|j| (x as u8).wrapping_add(j as u8));
            let mut line = String::new();
            let end = run(&b, &[x, ARGUMENT], &mut mem, &mut |k, args| {
                write!(line, " {k} {} {}", args[0], args[1]).unwrap();
                Ok([args[0].wrapping_mul(37).wrapping_add(args[1]).wrapping_add(k), 0])
            }, 1 << 22).unwrap_or_else(|e| panic!("seed {seed} x {x}: {e}"));
            let End::Returns(out) = end else { panic!("seed {seed}: {end:?}") };
            write!(line, " {} ", out[0]).unwrap();
            for byte in mem {
                write!(line, "{byte:02x}").unwrap();
            }
            expected.push((seed, x, line));
            writeln!(main, "check(f{seed}, {x}ull);").unwrap();
        }
    }
    driver.push_str(&main);
    driver.push_str("return 0; }\n");
    let raw = link_run("generated", &obj.finish().unwrap(), &driver, false);
    assert_eq!(raw.lines().count(), expected.len());
    for ((seed, x, want), got) in expected.into_iter().zip(raw.lines()) {
        assert_eq!(want, got, "seed {seed}, input {x}");
    }
}

#[test]
fn control_flow_and_symbols() {
    let mut m = MachO::new();
    let mut key = 10u32;
    let mut decls = String::new();
    let mut checks = String::new();

    for (name, cond, zero) in [
        ("t_signed_min", form::Cond::SLt, false),
        ("t_nonzero", form::Cond::Ne, true),
    ] {
        let (mut b, ps) = start(&[arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
        let rhs = if zero { Ref::int(0).unwrap() } else { ps[1] };
        let test = inst(&mut b, Op::Cmp, Ty::I64, cond as u16, ps[0], rhs, 0);
        let r = inst(&mut b, Op::Select, Ty::I64, 0, test, ps[0], ps[1].0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        let materialized = c.asm.code.chunks_exact(4).any(|ins| {
            u32::from_le_bytes(ins.try_into().unwrap()) & 0x7fff_0fe0 == 0x1a9f_07e0
        });
        assert!(!materialized, "redundant CSET in {name}");
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t, int64_t);\n"));
    }
    checks.push_str("if (t_signed_min(-9,3) != -9 || t_signed_min(7,-4) != -4 || t_nonzero(0,9) != 9 || t_nonzero(-6,4) != -6) return 1;\n");

    for (tag, cond, less, inclusive) in [
        ("lt", form::Cond::ULt, true, false), ("ge", form::Cond::UGe, false, false),
        ("le", form::Cond::ULe, true, true), ("gt", form::Cond::UGt, false, true),
    ] {
        for (width, ty, k) in [(32, Ty::I32, 27), (64, Ty::I64, 63)] {
            let name = format!("t_bound_{tag}{width}");
            let (mut b, ps) = start(&[arg(ty)], &[arg(Ty::I64)]);
            let bound = b.int(((1u64 << k) - u64::from(inclusive)) as i64);
            let pred = inst(&mut b, Op::Cmp, ty, cond as u16, ps[0], bound, 0);
            let r = inst(&mut b, Op::Select, Ty::I64, 0, pred, Ref::int(17).unwrap(), Ref::int(23).unwrap().0);
            ret_one(&mut b, r);
            form::verify::verify_final(&b).unwrap();
            let mut c = Compiler::default();
            c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
            assert!(c.asm.code.chunks_exact(4).any(|ins| {
                u32::from_le_bytes(ins.try_into().unwrap()) & 0x7f80_001f == 0x7200_001f
            }), "missing TST in {name}");
            add_fn(&mut m, &mut key, &name, &b);
            decls.push_str(&format!("extern int64_t {name}(uint{width}_t);\n"));
            let (lo, hi) = if less { (17, 23) } else { (23, 17) };
            checks.push_str(&format!("if ({name}((1ull << {k}) - 1) != {lo} || {name}(1ull << {k}) != {hi}) return 1;\n"));
        }
    }

    for (bit, equal, far) in [(0, false, false), (31, true, false), (63, false, false), (3, false, true)] {
        let name = format!("t_bit_{bit}");
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        let mask = b.int(1i64 << bit);
        let zero = Ref::int(0).unwrap();
        let masked = inst(&mut b, Op::And, Ty::I64, 0, ps[0], mask, 0);
        let cond = if equal { form::Cond::Eq } else { form::Cond::Ne };
        let test = inst(&mut b, Op::Cmp, Ty::I64, cond as u16, masked, zero, 0);
        let l = b.add_list(&[1, 0, 2, 0]);
        inst(&mut b, Op::Branch, Ty::None, 0, test, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let one = Ref::int(1).unwrap();
        let mut answer = one;
        let count = if far { 8192 } else { 0 };
        for _ in 0..count {
            answer = inst(&mut b, Op::Add, Ty::I64, 0, answer, one, 0);
        }
        ret_one(&mut b, answer);
        b.begin(false, false);
        ret_one(&mut b, zero);
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        let fused = c.asm.code.chunks_exact(4).any(|ins| {
            u32::from_le_bytes(ins.try_into().unwrap()) & 0x7e00_0000 == 0x3600_0000
        });
        assert_eq!(fused, !far, "test-bit branch in {name}");
        add_fn(&mut m, &mut key, &name, &b);
        decls.push_str(&format!("extern uint64_t {name}(uint64_t);\n"));
        let yes = i32::from(!equal) + count;
        let no = u8::from(equal);
        checks.push_str(&format!("if ({name}(1ull << {bit}) != {yes} || {name}(~(1ull << {bit})) != {no}) return 1;\n"));
    }

    // Simple Branch with arguments swapped through two parameterized blocks.
    {
        let name = "t_branch";
        let (mut b, ps) = start(&[arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
        let c = inst(&mut b, Op::Cmp, Ty::I64, form::Cond::SLt as u16, ps[0], ps[1], 0);
        let l = b.add_list(&[1, 2, ps[1].0, ps[0].0, 2, 2, ps[0].0, ps[1].0]);
        inst(&mut b, Op::Branch, Ty::None, 0, c, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let x = param(&mut b, Ty::I64, 0);
        let y = param(&mut b, Ty::I64, 1);
        let r = inst(&mut b, Op::Sub, Ty::I64, 0, x, y, 0);
        ret_one(&mut b, r);
        b.begin(false, false);
        let x = param(&mut b, Ty::I64, 0);
        let y = param(&mut b, Ty::I64, 1);
        let r = inst(&mut b, Op::Add, Ty::I64, 0, x, y, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t, int64_t);\n"));
        checks.push_str(&format!("if ({name}(2,5) != 3 || {name}(5,2) != 7 || {name}(3,3) != 6) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Loop with a backward edge that passes the header's own parameter (clash moves).
    {
        let name = "t_loop";
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        let n = ps[0];
        let zero = Ref::int(0).unwrap();
        let one = Ref::int(1).unwrap();
        let head = b.blocks.len() as u32;
        let l = b.add_list(&[head, 3, n.0, zero.0, one.0]);
        inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let n2 = param(&mut b, Ty::I64, 0);
        let acc = param(&mut b, Ty::I64, 1);
        let i = param(&mut b, Ty::I64, 2);
        let less = inst(&mut b, Op::Cmp, Ty::I64, form::Cond::SLe as u16, i, n2, 0);
        let body = b.blocks.len() as u32;
        let exit = body + 1;
        let l = b.add_list(&[body, 0, exit, 0]);
        inst(&mut b, Op::Branch, Ty::None, 0, less, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let acc2 = inst(&mut b, Op::Add, Ty::I64, 0, acc, i, 0);
        let i2 = inst(&mut b, Op::Add, Ty::I64, 0, i, one, 0);
        let l = b.add_list(&[head, 3, n2.0, acc2.0, i2.0]);
        inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let l = b.add_list(&[acc.0]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t);\n"));
        checks.push_str(&format!("if ({name}(10) != 55 || {name}(0) != 0 || {name}(-5) != 0 || {name}(1) != 1) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Switch with two cases and a default.
    {
        let name = "t_switch";
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        let one = Ref::int(1).unwrap();
        let two = Ref::int(2).unwrap();
        let l = b.add_list(&[3, 0, one.0, 1, 0, two.0, 2, 0]);
        inst(&mut b, Op::Switch, Ty::I64, 0, ps[0], Ref::NONE, l);
        b.end();
        for val in [10i64, 20, -1] {
            b.begin(false, false);
            let l = b.add_list(&[Ref::int(val).unwrap().0]);
            inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
            b.end();
        }
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t);\n"));
        checks.push_str(&format!("if ({name}(1) != 10 || {name}(2) != 20 || {name}(3) != -1 || {name}(0) != -1) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Signed cases straddle zero, arrive out of order and pass different
    // values to the same target. Gaps and both limits use the default.
    for (t, bits) in [(Ty::I8, 8), (Ty::I16, 16), (Ty::I32, 32), (Ty::I64, 64)] {
        let name = format!("t_jump{bits}");
        let (mut b, ps) = start(&[arg(t)], &[arg(Ty::I64)]);
        let mut list = vec![1, 1, Ref::int(23).unwrap().0];
        for x in [1, -6, 6, 2, -5, 3, -3, 4, 0, -2, 5, -1] {
            list.extend([Ref::int(x).unwrap().0, 1, 1, Ref::int(7 * x).unwrap().0]);
        }
        let l = b.add_list(&list);
        inst(&mut b, Op::Switch, t, 0, ps[0], Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let answer = param(&mut b, Ty::I64, 0);
        ret_one(&mut b, answer);
        form::verify::verify_final(&b).unwrap();
        for tables in [true, false] {
            if !tables {
                b.sigs[0].flags |= form::NO_JUMP_TABLES;
            }
            let mut c = Compiler::default();
            c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
            let jumps = c.asm.code.chunks_exact(4).filter(|ins| {
                u32::from_le_bytes((*ins).try_into().unwrap()) & 0xffff_fc1f == 0xd61f_0000
            }).count();
            assert_eq!(jumps, usize::from(tables), "jump table for {name}");
            let symbol = format!("{name}_{}", u8::from(tables));
            add_fn(&mut m, &mut key, &symbol, &b);
            decls.push_str(&format!("extern int64_t {symbol}(int{bits}_t);\n"));
            checks.push_str(&format!(r#"
                for (int v = -128; v < 128; ++v) {{
                    int expected = v >= -6 && v <= 6 && v != -4 ? 7 * v : 23;
                    if ({symbol}(v) != expected) {{ printf("FAIL {symbol} at %d\n", v); return 1; }}
                }}
                if ({symbol}(INT{bits}_MIN) != 23 || {symbol}(INT{bits}_MAX) != 23) return 2;
            "#));
        }
    }

    // Empty edges, nonzero bias, and bits above the low 32 of the scrutinee.
    {
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        let mut list = vec![1, 0];
        for k in 0..16 {
            list.extend([b.int(0x1_0000_0000 + k).0, 2 + k as u32 % 3, 0]);
        }
        let l = b.add_list(&list);
        inst(&mut b, Op::Switch, Ty::I64, 0, ps[0], Ref::NONE, l);
        b.end();
        for k in [-1, 0, 1, 2] {
            b.begin(false, false);
            ret_one(&mut b, Ref::int(k).unwrap());
        }
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, "t_large_bias", &b);
        decls.push_str("extern int64_t t_large_bias(int64_t);\n");
        checks.push_str(r#"
            for (int i = 0; i < 16; ++i) {
                if (t_large_bias(i) != -1 || t_large_bias(0x100000000LL + i) != i % 3) return 3;
            }
        "#);
    }

    // Indirect call through a function pointer parameter.
    {
        let name = "t_indirect";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
        let sref = b.add_sig(Conv::C, 0, &[arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
        let l = b.add_list(&[ps[1].0, ps[2].0]);
        let r = inst(&mut b, Op::Call, Ty::I64, 0, ps[0], sref, l);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t (*)(int64_t, int64_t), int64_t, int64_t);\n"));
        checks.push_str(&format!("if ({name}(c_mul, 6, 7) != 42) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Address of an external function through the GOT.
    {
        let ext = 7000u32;
        m.extern_symbol(ext, "c_add2", SymKind::Function);
        let name = "t_got_fn";
        let (mut b, _ps) = start(&[], &[arg(Ty::Ptr)]);
        let sym = b.sym(Sym::Global(ext as u64));
        ret_one(&mut b, sym);
        form::verify::verify_final(&b).unwrap();
        let k = key; key += 1;
        compile_object(&b, &|_| false, k, name, &mut m).unwrap();
        decls.push_str(&format!("extern void *{name}(void);\n"));
        checks.push_str(&format!("{{ int64_t (*fp)(int64_t, int64_t) = (int64_t (*)(int64_t, int64_t)){name}(); if (fp(3, 4) != 7) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    // Local writable, zero and read-only data addressed directly.
    {
        let data_key = 7100u32;
        let zero_key = 7101u32;
        let ro_key = 7102u32;
        let init = 0x1122334455667788i64;
        m.data(data_key, "g_data", Reach::Global, Place::Writable, 8, &init.to_le_bytes(), 8, &[]).unwrap();
        m.data(zero_key, "g_zero", Reach::Global, Place::Zero, 16, &[], 16, &[]).unwrap();
        m.data(ro_key, "g_ro", Reach::Global, Place::ReadOnly, 8, &[1, 2, 3, 4, 5, 6, 7, 8], 8, &[]).unwrap();
        let name = "t_data";
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        let gd = b.sym(Sym::Global(data_key as u64));
        let gz = b.sym(Sym::Global(zero_key as u64));
        let gr = b.sym(Sym::Global(ro_key as u64));
        let old = inst(&mut b, Op::Load, Ty::I64, 3 << 8, gd, Ref::NONE, 0);
        let one = Ref::int(1).unwrap();
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, gd, ps[0], 0);
        let x1 = inst(&mut b, Op::Add, Ty::I64, 0, ps[0], one, 0);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, gz, x1, 8);
        let loaded = inst(&mut b, Op::Load, Ty::I64, 3 << 8, gz, Ref::NONE, 8);
        let ro = inst(&mut b, Op::Load, Ty::I8, 0, gr, Ref::NONE, 3);
        let ro64 = inst(&mut b, Op::ZExt, Ty::I64, 0, ro, Ref::NONE, ty_index(Ty::I8));
        let sum = inst(&mut b, Op::Add, Ty::I64, 0, loaded, ro64, 0);
        let _ = old;
        ret_one(&mut b, sum);
        form::verify::verify_final(&b).unwrap();
        let k = key; key += 1;
        compile_object(&b, &|g| [data_key as u64, zero_key as u64, ro_key as u64].contains(&g), k, name, &mut m).unwrap();
        decls.push_str(&format!("extern int64_t g_data;\nextern uint64_t g_zero[2];\nextern const uint8_t g_ro[8];\nextern int64_t {name}(int64_t);\n"));
        checks.push_str(&format!("if (g_data != (int64_t)0x1122334455667788ll || g_ro[3] != 4) {{ printf(\"FAIL data init\\n\"); return 1; }} if ({name}(100) != 105 || g_data != 100 || g_zero[1] != 101) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));
    }

    // Stack slots, including 32-byte alignment, and scaled Offset addressing.
    {
        let name = "t_slot";
        let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
        b.slots.push(form::Slot { size: form::Const::Bits(24), align: form::Const::Bits(32) });
        let p = inst(&mut b, Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, p, ps[0], 8);
        let v = inst(&mut b, Op::Load, Ty::I64, 3 << 8, p, Ref::NONE, 8);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t);\n"));
        checks.push_str(&format!("if ({name}(0x123456789ll) != 0x123456789ll) {{ printf(\"FAIL {name}\\n\"); return 1; }}\n"));

        let name = "t_slot_align";
        let (mut b, _ps) = start(&[], &[arg(Ty::Ptr)]);
        b.slots.push(form::Slot { size: form::Const::Bits(24), align: form::Const::Bits(32) });
        let p = inst(&mut b, Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0);
        ret_one(&mut b, p);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern void *{name}(void);\n"));
        checks.push_str(&format!("if (((uintptr_t){name}()) % 32 != 0) {{ printf(\"FAIL {name} %p\\n\", {name}()); return 1; }}\n"));

        let name = "t_offset";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
        let addr = inst(&mut b, Op::Offset, Ty::Ptr, 3, ps[0], ps[1], 0);
        let v = inst(&mut b, Op::Load, Ty::I64, 3 << 8, addr, Ref::NONE, 0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern int64_t {name}(int64_t *, int64_t);\n"));
        checks.push_str(&format!("{{ int64_t a[8] = {{0,1,4,9,16,25,36,49}}; if ({name}(a + 2, 3) != 25 || {name}(a + 2, -2) != 0) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    {
        let byte = arg_h(Ty::I8, How::ZExt);
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I64), byte], &[byte]);
        let dst = inst(&mut b, Op::Offset, Ty::Ptr, 1, ps[0], ps[1], 400);
        inst(&mut b, Op::Store, Ty::I8, 0, dst, ps[2], 1);
        let src = inst(&mut b, Op::Offset, Ty::Ptr, 1, ps[0], ps[1], 403);
        let value = inst(&mut b, Op::Load, Ty::I8, 0, src, Ref::NONE, (-2i32) as u32);
        ret_one(&mut b, value);
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        let biased = c.asm.code.chunks_exact(4).filter(|ins| {
            u32::from_le_bytes((*ins).try_into().unwrap()) & 0xffbf_fc00 == 0x3900_0000 | (401 << 10)
        }).count();
        assert_eq!(biased, 2, "expected both displacements in the memory instructions");
        add_fn(&mut m, &mut key, "t_biased", &b);
        decls.push_str("extern uint8_t t_biased(uint8_t *, int64_t, uint8_t);\n");
        checks.push_str("{ uint8_t a[512] = {0}; if (t_biased(a, -7, 251) != 251 || a[387] != 251) return 1; }\n");
    }
    for (ty, shift, bias, c_ty) in [
        (Ty::I8, 0, -1i32, "uint8_t"),
        (Ty::I16, 1, 0, "uint16_t"),
        (Ty::I32, 2, -4, "uint32_t"),
        (Ty::I64, 3, 8, "uint64_t"),
    ] {
        let name = format!("index_{shift}");
        let how = if shift < 2 { How::ZExt } else { How::Plain };
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I64), arg_h(ty, how)], &[arg_h(ty, how)]);
        let p = inst(&mut b, Op::Offset, Ty::Ptr, shift, ps[0], ps[1], bias as u32);
        inst(&mut b, Op::Store, ty, shift << 8, p, ps[2], (-bias) as u32);
        let addr = inst(&mut b, Op::Offset, Ty::Ptr, shift, ps[0], Ref::int(-2).unwrap(), bias as u32);
        let v = inst(&mut b, Op::Load, ty, shift << 8, addr, Ref::NONE, (-bias) as u32);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, &name, &b);
        decls.push_str(&format!("extern {c_ty} {name}({c_ty} *, int64_t, {c_ty});\n"));
        checks.push_str(&format!("{{ {c_ty} a[8] = {{0}}; if ({name}(a+4, -2, 123) != 123 || a[2] != 123 || a[3] != 0 || {name}(a+4, 1, 99) != 123 || a[5] != 99) return 1; }}\n"));
    }

    // Thread-local data: initial bytes, zero-initialized, and ThreadAddr via _tlv_bootstrap.
    {
        let tls_key = 7200u32;
        let tls_zero_key = 7201u32;
        let init = 0x123456789abcdefi64;
        m.data(tls_key, "tls_var", Reach::Global, Place::ThreadLocal, 8, &init.to_le_bytes(), 8, &[]).unwrap();
        m.data(tls_zero_key, "tls_zero", Reach::Global, Place::ThreadLocalZero, 8, &[], 8, &[]).unwrap();
        let name = "t_tls_get";
        let (mut b, _ps) = start(&[], &[arg(Ty::Ptr)]);
        let s = b.sym(Sym::Global(tls_key as u64));
        let a = inst(&mut b, Op::ThreadAddr, Ty::Ptr, 0, s, Ref::NONE, 0);
        ret_one(&mut b, a);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern void *{name}(void);\n"));

        let name = "t_tls_zero_get";
        let (mut b, _ps) = start(&[], &[arg(Ty::Ptr)]);
        let s = b.sym(Sym::Global(tls_zero_key as u64));
        let a = inst(&mut b, Op::ThreadAddr, Ty::Ptr, 0, s, Ref::NONE, 0);
        ret_one(&mut b, a);
        form::verify::verify_final(&b).unwrap();
        add_fn(&mut m, &mut key, name, &b);
        decls.push_str(&format!("extern void *{name}(void);\n"));
        decls.push_str("extern _Thread_local int64_t tls_var;\nextern _Thread_local int64_t tls_zero;\n");
        checks.push_str(&format!("{{ void *p = t_tls_get(); if (p != (void*)&tls_var || tls_var != (int64_t)0x123456789abcdefll) {{ printf(\"FAIL tls init %p %p %lld\\n\", p, (void*)&tls_var, (long long)tls_var); return 1; }} *(int64_t*)p = 77; if (tls_var != 77) {{ printf(\"FAIL tls write\\n\"); return 1; }} void *q = t_tls_zero_get(); if (q != (void*)&tls_zero || tls_zero != 0) {{ printf(\"FAIL tls zero\\n\"); return 1; }} }}\n"));
    }

    let driver = format!(r#"#include <stdint.h>
#include <stdio.h>
{decls}
static int64_t c_mul(int64_t a, int64_t b) {{ return a * b; }}
int64_t c_add2(int64_t a, int64_t b) {{ return a + b; }}
int main(void) {{
{checks}
printf("cf ok\n");
return 0;
}}
"#);
    let obj = m.finish().unwrap();

    let out = link_run("cf", &obj, &driver, false);
    assert!(out.contains("cf ok"), "{out}");
}

#[test]
fn v128_ops() {
    let mut m = MachO::new();
    let mut key = 8000u32;
    let mut decls = String::new();
    let mut checks = String::new();
    let mut define = |m: &mut MachO, name: &str, b: &Body| {
        let k = key;
        key += 1;
        export(m, k, name, b);
    };

    // Join two i64 halves and take them back.
    {
        let name = "t_v_join";
        let (mut b, ps) = start(&[arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::V128)]);
        let v = inst(&mut b, Op::Join, Ty::V128, 0, ps[0], ps[1], 0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern v2i64 {name}(int64_t, int64_t);\n"));
        checks.push_str(&format!("{{ v2i64 r = {name}(0x1122334455667788ll, 0x99aabbccddeeff00ll); int64_t e[2]; memcpy(e, &r, 16); if (e[0] != 0x1122334455667788ll || e[1] != (int64_t)0x99aabbccddeeff00ull) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }
    for (tag, aux) in [("lo", 0u16), ("hi", 1u16)] {
        let name = format!("t_v_{tag}");
        let (mut b, ps) = start(&[arg(Ty::V128)], &[arg(Ty::I64)]);
        let r = inst(&mut b, Op::Half, Ty::I64, aux, ps[0], Ref::NONE, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern int64_t {name}(v2i64);\n"));
        let want = if aux == 0 { "0x1122334455667788ll" } else { "(int64_t)0x99aabbccddeeff00ull" };
        checks.push_str(&format!("{{ v2i64 a = t_v_join(0x1122334455667788ll, (int64_t)0x99aabbccddeeff00ull); if ({name}(a) != (int64_t){want}) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }
    // Splat for each lane width.
    let splats: [(&str, Ty, &str, &str); 4] = [
        ("t_v_splat_i8", Ty::I8, "v16i8", "-5"),
        ("t_v_splat_i16", Ty::I16, "v8i16", "-1234"),
        ("t_v_splat_i32", Ty::I32, "v4i32", "-12345678"),
        ("t_v_splat_i64", Ty::I64, "v2i64", "0x1122334455667788ll"),
    ];
    for (name, lane, vty, val) in splats {
        let (mut b, ps) = start(&[arg(lane)], &[arg(Ty::V128)]);
        let v = inst(&mut b, Op::Splat, Ty::V128, 0, ps[0], Ref::NONE, ty_index(lane));
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern {vty} {name}({});\n", if lane == Ty::I64 { "int64_t" } else { match lane { Ty::I8 => "int8_t", Ty::I16 => "int16_t", _ => "int32_t" } }));
        let ety = match lane { Ty::I8 => "int8_t", Ty::I16 => "int16_t", Ty::I32 => "int32_t", _ => "int64_t" };
        let n = 16 / lane.bytes();
        checks.push_str(&format!("{{ {vty} r = {name}(({ety}){val}); {ety} e[{n}]; memcpy(e, &r, 16); for (int i=0;i<{n};i++) if (e[i] != ({ety}){val}) {{ printf(\"FAIL {name} at %i\\n\", i); return 1; }} }}\n"));
    }
    // Lane comparisons.
    for lane in [Ty::I8, Ty::I16, Ty::I32] {
        for (tag, cond, _c) in [("eq", Cond::Eq, "eq"), ("gt", Cond::SGt, "gt")] {
            let name = format!("t_v_cmp_{tag}_{}", lane.name());
            let (mut b, ps) = start(&[arg(Ty::V128), arg(Ty::V128)], &[arg(Ty::V128)]);
            let v = inst(&mut b, Op::LaneCmp, Ty::V128, cond as u16, ps[0], ps[1], ty_index(lane));
            ret_one(&mut b, v);
            form::verify::verify_final(&b).unwrap();
            define(&mut m, &name, &b);
            let (cty, vty) = match lane { Ty::I8 => ("int8_t", "v16i8"), Ty::I16 => ("int16_t", "v8i16"), _ => ("int32_t", "v4i32") };
            decls.push_str(&format!("extern {vty} {name}({vty}, {vty});\n"));
            let n = 16 / lane.bytes();
            let cmp = if tag == "eq" { "==" } else { ">" };
            let av = match lane { Ty::I8 => "-7,-1,0,3,127,-128,5,5,9,-9,2,8,-3,100,-100,42", Ty::I16 => "-7,-1,0,3,32767,-32768", _ => "-7,-1,0,3" };
            let bv = match lane { Ty::I8 => "-7,0,0,-3,127,127,4,6,-9,9,8,2,3,100,-1,42", Ty::I16 => "-7,-2,0,4,32767,-32768", _ => "-7,-2,0,4" };
            checks.push_str(&format!("{{ {cty} a[{n}] = {{{av}}}, b[{n}] = {{{bv}}}, o[{n}]; {vty} va, vb, vr; memcpy(&va,a,16); memcpy(&vb,b,16); vr = {name}(va, vb); memcpy(o,&vr,16); for (int i=0;i<{n};i++) if (o[i] != (a[i] {cmp} b[i] ? -1 : 0)) {{ printf(\"FAIL {name} at %i: %d %d -> %d\\n\", i, (int)a[i], (int)b[i], (int)o[i]); return 1; }} }}\n"));
        }
    }
    // Bitwise vector operations and Tops.
    for (tag, sym, op) in [("and", "&", Op::And), ("or", "|", Op::Or), ("xor", "^", Op::Xor)] {
        let name = format!("t_v_{tag}");
        let (mut b, ps) = start(&[arg(Ty::V128), arg(Ty::V128)], &[arg(Ty::V128)]);
        let v = inst(&mut b, op, Ty::V128, 0, ps[0], ps[1], 0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern v16i8 {name}(v16i8, v16i8);\n"));
        checks.push_str(&format!("{{ uint8_t a[16], b[16], o[16]; for (int i=0;i<16;i++) {{ a[i]=(uint8_t)(i*17+3); b[i]=(uint8_t)(i*29+7); }} v16i8 va, vb, vr; memcpy(&va,a,16); memcpy(&vb,b,16); vr={name}(va,vb); memcpy(o,&vr,16); for (int i=0;i<16;i++) if (o[i] != (uint8_t)(a[i] {sym} b[i])) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }
    {
        let name = "t_v_tops";
        let (mut b, ps) = start(&[arg(Ty::V128)], &[arg(Ty::I32)]);
        let v = inst(&mut b, Op::Tops, Ty::I32, 0, ps[0], Ref::NONE, 0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern uint32_t {name}(v16i8);\n"));
        checks.push_str(&format!("{{ uint8_t a[16]; uint32_t want=0; for (int i=0;i<16;i++) {{ a[i]=(uint8_t)((i*7+1)<<7 | (i*13)); want |= (uint32_t)((a[i]>>7)&1)<<i; }} v16i8 va; memcpy(&va,a,16); if ({name}(va) != want) {{ printf(\"FAIL {name} got %u want %u\\n\", {name}(va), want); return 1; }} }}\n"));
    }
    for (op, source, dest, min, max) in [
        ("packssdw", "int32_t", "int16_t", -32768, 32767),
        ("packsswb", "int16_t", "int8_t", -128, 127),
        ("packuswb", "int16_t", "uint8_t", 0, 255),
    ] {
        let name = format!("t_v_{op}");
        let (mut b, ps) = start(&[arg(Ty::V128), arg(Ty::V128)], &[arg(Ty::V128)]);
        let v = inst(&mut b, Op::Vec, Ty::V128, form::vector::number(op), ps[0], ps[1], 0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, &name, &b);
        decls.push_str(&format!("extern v16i8 {name}(v16i8, v16i8);\n"));
        checks.push_str(&format!(r#"{{
            {source} src[32/sizeof({source})];
            {dest} got[16/sizeof({dest})];
            for (int i=0; i<sizeof(src)/sizeof(*src); ++i)
                src[i] = (i-4)*({max}+1)/2 + (i&1);
            v16i8 a,b;
            memcpy(&a,src,16);
            memcpy(&b,(char*)src+16,16);
            v16i8 r = {name}(a,b);
            memcpy(got,&r,16);
            for (int i=0; i<sizeof(got)/sizeof(*got); ++i) {{
                int v = src[i];
                int want = v < {min} ? {min} : v > {max} ? {max} : v;
                if (got[i] != want) {{ printf("FAIL {name} lane %d\n", i); return 1; }}
            }}
        }}
"#));
    }

    // Vector Select, identity argument/return, and call to a C vector function.
    {
        let name = "t_v_select";
        let (mut b, ps) = start(&[arg(Ty::I8), arg(Ty::V128), arg(Ty::V128)], &[arg(Ty::V128)]);
        let v = inst(&mut b, Op::Select, Ty::V128, 0, ps[0], ps[1], ps[2].0);
        ret_one(&mut b, v);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern v16i8 {name}(uint8_t, v16i8, v16i8);\n"));
        checks.push_str(&format!("{{ int8_t a[16], b[16], o[16]; for (int i=0;i<16;i++) {{ a[i]=(int8_t)(i+1); b[i]=(int8_t)(-i-1); }} v16i8 va, vb, vr; memcpy(&va,a,16); memcpy(&vb,b,16); vr={name}(0,va,vb); memcpy(o,&vr,16); for (int i=0;i<16;i++) if (o[i]!=b[i]) {{ printf(\"FAIL {name} false\\n\"); return 1; }} vr={name}(7,va,vb); memcpy(o,&vr,16); for (int i=0;i<16;i++) if (o[i]!=a[i]) {{ printf(\"FAIL {name} true\\n\"); return 1; }} }}\n"));

        let name = "t_v_identity";
        let (mut b, ps) = start(&[arg(Ty::V128)], &[arg(Ty::V128)]);
        ret_one(&mut b, ps[0]);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern v16i8 {name}(v16i8);\n"));
        checks.push_str(&format!("{{ int8_t a[16], o[16]; for (int i=0;i<16;i++) a[i]=(int8_t)(i*11-30); v16i8 va, vr; memcpy(&va,a,16); vr={name}(va); memcpy(o,&vr,16); for (int i=0;i<16;i++) if (o[i]!=a[i]) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));

        let ext = 8100u32;
        m.extern_symbol(ext, "c_vswap", SymKind::Function);
        let name = "t_v_call_c";
        let mut b = Body::default();
        let a1 = [arg(Ty::V128)];
        let c1 = [arg(Ty::V128)];
        b.add_sig(Conv::C, 0, &a1, &c1);
        b.begin(false, false);
        let p = param(&mut b, Ty::V128, 0);
        let sref = b.add_sig(Conv::C, 0, &a1, &c1);
        let fsym = b.sym(Sym::Global(ext as u64));
        let l = b.add_list(&[p.0]);
        let r = inst(&mut b, Op::Call, Ty::V128, 0, fsym, sref, l);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        define(&mut m, name, &b);
        decls.push_str(&format!("extern v16i8 c_vswap(v16i8);\nextern v16i8 {name}(v16i8);\n"));
        checks.push_str(&format!("{{ int8_t a[16], o[16]; for (int i=0;i<16;i++) a[i]=(int8_t)(i+1); v16i8 va, vr; memcpy(&va,a,16); vr={name}(va); memcpy(o,&vr,16); for (int i=0;i<16;i++) if (o[i]!=a[15-i]) {{ printf(\"FAIL {name}\\n\"); return 1; }} }}\n"));
    }

    let driver = format!(r#"#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef int8_t v16i8 __attribute__((vector_size(16)));
typedef int16_t v8i16 __attribute__((vector_size(16)));
typedef int32_t v4i32 __attribute__((vector_size(16)));
typedef int64_t v2i64 __attribute__((vector_size(16)));
{decls}
v16i8 c_vswap(v16i8 a) {{
    int8_t x[16], y[16];
    memcpy(x, &a, 16);
    for (int i = 0; i < 16; i++) y[i] = x[15 - i];
    v16i8 r;
    memcpy(&r, y, 16);
    return r;
}}
int main(void) {{
{checks}
printf("v128 ok\n");
return 0;
}}
"#);
    let obj = m.finish().unwrap();

    let out = link_run("v128", &obj, &driver, false);
    assert!(out.contains("v128 ok"), "{out}");
}

#[test]
fn unwind_and_exceptions() {
    let mut m = MachO::new();
    let mut key = 9000u32;
    let mut decls = String::new();

    // Invoke with a cleanup landing pad that records and resumes.
    {
        let name = "t_cleanup";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let sref = b.add_sig(Conv::C, 0, &[], &[arg(Ty::I64)]);
        let l = b.add_list(&[0, 1, 0, 2, 1, ps[0].0]);
        inst(&mut b, Op::Invoke, Ty::None, 1, ps[1], sref, l);
        b.end();
        // normal target: receives the call result as its first parameter
        b.begin(false, false);
        let res = param(&mut b, Ty::I64, 0);
        let r = inst(&mut b, Op::Add, Ty::I64, 0, res, Ref::int(1).unwrap(), 0);
        ret_one(&mut b, r);
        // cleanup landing pad: (exception, flag pointer)
        b.begin(false, false);
        b.blocks.last_mut().unwrap().landing = form::CLEANUP;
        let exc = param(&mut b, Ty::Ptr, 0);
        let flag = param(&mut b, Ty::Ptr, 1);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, flag, Ref::int(1).unwrap(), 0);
        inst(&mut b, Op::Resume, Ty::None, 0, exc, Ref::NONE, 0);
        b.end();
        form::verify::verify_final(&b).unwrap();
        export(&mut m, key, name, &b);
        key += 1;
        decls.push_str(&format!("extern \"C\" int64_t {name}(int64_t *, int64_t (*)(void));\n"));
    }

    // Invoke with a catch-all handler landing pad that records and returns a sentinel.
    {
        let name = "t_catch";
        let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let sref = b.add_sig(Conv::C, 0, &[], &[arg(Ty::I64)]);
        let l = b.add_list(&[0, 1, 0, 2, 1, ps[0].0]);
        inst(&mut b, Op::Invoke, Ty::None, 1, ps[1], sref, l);
        b.end();
        b.begin(false, false);
        let res = param(&mut b, Ty::I64, 0);
        let r = inst(&mut b, Op::Add, Ty::I64, 0, res, Ref::int(2).unwrap(), 0);
        ret_one(&mut b, r);
        b.begin(false, false);
        b.blocks.last_mut().unwrap().landing = form::HANDLER;
        let _exc = param(&mut b, Ty::Ptr, 0);
        let flag = param(&mut b, Ty::Ptr, 1);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, flag, Ref::int(2).unwrap(), 0);
        ret_one(&mut b, Ref::int(77).unwrap());
        form::verify::verify_final(&b).unwrap();
        export(&mut m, key, name, &b);
        key += 1;
        decls.push_str(&format!("extern \"C\" int64_t {name}(int64_t *, int64_t (*)(void));\n"));
    }

    // Two identical exceptional edges followed by a different argument to
    // the same landing pad. Only the first two may share a shuffle.
    {
        let (mut b, ps) = start(&[arg(Ty::Ptr); 3], &[arg(Ty::I64)]);
        let sig = b.add_sig(Conv::C, 0, &[], &[arg(Ty::I64)]);
        for k in 0..3 {
            let flag = if k == 2 { ps[1] } else { ps[0] };
            let l = b.add_list(&[0, k + 1, 0, 4, 1, flag.0]);
            inst(&mut b, Op::Invoke, Ty::None, 1, ps[2], sig, l);
            b.end();
            b.begin(false, false);
            let r = param(&mut b, Ty::I64, 0);
            if k == 2 {
                ret_one(&mut b, r);
            }
        }
        b.begin(false, false);
        b.blocks.last_mut().unwrap().landing = form::CLEANUP;
        let exc = param(&mut b, Ty::Ptr, 0);
        let flag = param(&mut b, Ty::Ptr, 1);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, flag, Ref::int(91).unwrap(), 0);
        inst(&mut b, Op::Resume, Ty::None, 0, exc, Ref::NONE, 0);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        assert!(c.rows[0].pad.is_some());
        assert_eq!(c.rows[0].pad, c.rows[1].pad);
        assert_ne!(c.rows[1].pad, c.rows[2].pad);
        export(&mut m, key, "t_three", &b);
        key += 1;
        decls.push_str("int64_t t_three(int64_t *, int64_t *, int64_t (*)(void));\n");
    }

    // Keep the first argument for the normal edge and the flag for
    // unwinding. The three other arguments die at the call.
    {
        let word = arg(Ty::I64);
        let ptr = arg(Ty::Ptr);
        let (mut b, ps) = start(&[word, word, word, word, ptr, ptr], &[word]);
        let sig = b.add_sig(Conv::C, 0, &[word; 4], &[word]);
        let l = b.add_list(&[4, ps[0].0, ps[1].0, ps[2].0, ps[3].0, 1, 1, ps[0].0, 2, 1, ps[4].0]);
        inst(&mut b, Op::Invoke, Ty::None, 1, ps[5], sig, l);
        b.end();
        b.begin(false, false);
        let res = param(&mut b, Ty::I64, 0);
        let saved = param(&mut b, Ty::I64, 1);
        let sum = inst(&mut b, Op::Add, Ty::I64, 0, res, saved, 0);
        ret_one(&mut b, sum);
        b.begin(false, false);
        b.blocks.last_mut().unwrap().landing = form::CLEANUP;
        let exc = param(&mut b, Ty::Ptr, 0);
        let flag = param(&mut b, Ty::Ptr, 1);
        inst(&mut b, Op::Store, Ty::I64, 3 << 8, flag, Ref::int(37).unwrap(), 0);
        inst(&mut b, Op::Resume, Ty::None, 0, exc, Ref::NONE, 0);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        assert!(c.frame_size <= 32, "unnecessary saves in a {}-byte frame", c.frame_size);
        export(&mut m, key, "t_forward", &b);
        key += 1;
        decls.push_str("int64_t t_forward(int64_t, int64_t, int64_t, int64_t, int64_t *, int64_t (*)(int64_t, int64_t, int64_t, int64_t));\n");
    }

    // Plain Call: an exception thrown below unwinds through this frame to our caller.
    {
        let name = "t_passthrough";
        let (mut b, ps) = start(&[arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let sref = b.add_sig(Conv::C, 0, &[], &[arg(Ty::I64)]);
        let l = b.add_list(&[]);
        let r = inst(&mut b, Op::Call, Ty::I64, 0, ps[0], sref, l);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        export(&mut m, key, name, &b);
        decls.push_str(&format!("extern \"C\" int64_t {name}(int64_t (*)(void));\n"));
    }

    let driver = format!(r#"#include <stdint.h>
#include <stdio.h>
#include <unwind.h>
extern "C" {{
_Unwind_Reason_Code __gxx_personality_v0(int, _Unwind_Action, uint64_t, struct _Unwind_Exception *, struct _Unwind_Context *);
{decls}
}}
extern "C" _Unwind_Reason_Code rust_eh_personality(int version, _Unwind_Action actions, uint64_t cls, struct _Unwind_Exception *exc, struct _Unwind_Context *ctx) {{
    return __gxx_personality_v0(version, actions, cls, exc, ctx);
}}
static int64_t normal() {{ return 123; }}
static int64_t thrower() {{ throw 42; }}
static int64_t combine(int64_t a, int64_t b, int64_t c, int64_t d) {{
    if (a < 0) throw d;
    return a + b*10 + c*100 + d*1000;
}}
static int left;
static int64_t countdown() {{ if (--left == 0) throw 23; return 19; }}
int main() {{
    for (int i = 1; i <= 4; ++i) {{
        int64_t a = 0, b = 0;
        left = i;
        try {{
            if (t_three(&a, &b, countdown) != 19 || i != 4 || a || b) return 8;
        }} catch (int e) {{
            if (e != 23 || a != (i < 3 ? 91 : 0) || b != (i == 3 ? 91 : 0)) return 9;
        }}
    }}
    int64_t flag = 0;
    if (t_forward(1, 2, 3, 4, &flag, combine) != 4322 || flag) return 10;
    try {{ t_forward(-1, 2, 3, 4, &flag, combine); return 11; }}
    catch (int64_t d) {{ if (d != 4 || flag != 37) return 12; }}
    flag = 0;
    if (t_cleanup(&flag, normal) != 124 || flag != 0) {{ printf("FAIL cleanup normal\n"); return 1; }}
    int caught = 0;
    try {{ t_cleanup(&flag, thrower); }} catch (int e) {{ caught = e; }}
    if (caught != 42 || flag != 1) {{ printf("FAIL cleanup throw caught=%d flag=%lld\n", caught, (long long)flag); return 1; }}
    flag = 0;
    int64_t r = t_catch(&flag, normal);
    if (r != 125 || flag != 0) {{ printf("FAIL catch normal\n"); return 1; }}
    flag = 0;
    r = t_catch(&flag, thrower);
    if (r != 77 || flag != 2) {{ printf("FAIL catch throw r=%lld flag=%lld\n", (long long)r, (long long)flag); return 1; }}
    // Subsequent exceptions still work after the catch-all landing pad.
    caught = 0;
    try {{ thrower(); }} catch (int e) {{ caught = e; }}
    if (caught != 42) {{ printf("FAIL after catch\n"); return 1; }}
    caught = 0;
    try {{ t_passthrough(thrower); }} catch (int e) {{ caught = e; }}
    if (caught != 42) {{ printf("FAIL passthrough\n"); return 1; }}
    printf("unwind ok\n");
    return 0;
}}
"#);
    let obj = m.finish().unwrap();

    let out = link_run("unwind", &obj, &driver, true);
    assert!(out.contains("unwind ok"), "{out}");
}

#[test]
fn debug_info_and_lines() {
    let tag = "debug";
    let d = tmpdir(tag);
    let mut m = MachO::new();
    m.set_debug(4, "scint-arm64", "main.rs", d.to_str().unwrap()).unwrap();
    let dbg_file = m.file("dbg.rs");
    assert_eq!(dbg_file, 1);
    let routine = m.routine(&Arc::new(Routine {
        name: object::keep("dbg_add"),
        short: Name::from("dbg_add"),
        file: "dbg.rs".into(),
        line: 20,
        within: Within::Unit,
        result: Some(0),
        params: vec![(Name::from("x"), 0), (Name::from("y"), 0)],
        main: false,
        external: true,
    }));
    let (mut b, ps) = start(&[arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
    let sum = inst(&mut b, Op::Add, Ty::I64, 0, ps[0], ps[1], 0);
    ret_one(&mut b, sum);
    form::verify::verify_final(&b).unwrap();
    export(&mut m, 1, "dbg_add", &b);
    let c = {
        let u = Unit { is_local: &|_| true };
        let mut c = Compiler::default();
        c.compile(&b, &u).unwrap();
        c
    };
    assert!(c.asm.code.len() > 8);
    let places = vec![0x91u8, 0x70]; // DW_OP_fbreg -16
    m.set_function_debug(1, FunctionDebug {
        routine: Some(routine),
        lines: vec![
            Line { at: 0, file: dbg_file, line: 20, column: 0 },
            Line { at: c.prologue.max(8), file: dbg_file, line: 21, column: 4 },
        ],
        blocks: vec![],
        variables: vec![Variable {
            name: Name::from("x"),
            ty: 0,
            argument: true,
            file: dbg_file,
            line: 20,
            place: (0, places.len() as u32),
            range: None,
            block: u32::MAX,
        }],
        pieces: vec![],
        places,
    }).unwrap();
    m.data(2, "g_dbg", Reach::Global, Place::Writable, 8, &7u64.to_le_bytes(), 8, &[]).unwrap();
    m.global(Global {
        name: "g_dbg",
        short: Name::from("g_dbg"),
        file: "dbg.rs".into(),
        line: 3,
        within: Within::Unit,
        ty: 0,
        thread: false,
        external: true,
    }, 2).unwrap();

    let types = vec![(0u32, Arc::new(Type {
        name: Name::from("long"),
        within: Within::Unit,
        kind: TypeKind::Base { encoding: 5, size: 8 },
    }))];
    let obj = m.finish_with(&types, &[]).unwrap();
    let file = MachOFile64::<object_writer::LittleEndian>::parse(obj.as_slice()).unwrap();
    let symbol = file.symbol_by_name("_g_dbg").unwrap();
    let info = file.section_by_name("__debug_info").unwrap();
    let target = object_writer::RelocationTarget::Section(symbol.section_index().unwrap());
    let (at, _) = info.relocations().find(|(_, r)| r.target() == target).unwrap();
    let bytes = &info.data().unwrap()[at as usize..][..8];
    assert_eq!(u64::from_le_bytes(bytes.try_into().unwrap()), symbol.address(), "global DWARF address");
    let objp = d.join("dbg.o");
    std::fs::write(&objp, &obj).unwrap();


    let dump = Command::new("xcrun")
        .args(["llvm-dwarfdump", "--debug-info", "--debug-line", objp.to_str().unwrap()])
        .output().expect("llvm-dwarfdump");
    assert!(dump.status.success(), "dwarfdump failed: {}", String::from_utf8_lossy(&dump.stderr));
    let text = String::from_utf8_lossy(&dump.stdout);
    let errs = String::from_utf8_lossy(&dump.stderr);
    assert!(errs.trim().is_empty(), "dwarfdump warnings:\n{errs}\n{text}");
    for needle in ["DW_TAG_compile_unit", "DW_TAG_subprogram", "dbg_add", "DW_TAG_formal_parameter", "g_dbg", "DW_AT_stmt_list", "dbg.rs"] {
        assert!(text.contains(needle), "missing {needle} in dwarfdump:\n{text}");
    }
    assert!(text.contains("Line info") || text.contains("debug_line"), "missing line table:\n{text}");

    let out = link_run("debug", &obj, r#"
#include <stdint.h>
#include <stdio.h>
extern int64_t dbg_add(int64_t, int64_t);
int main(void) { int64_t r = dbg_add(40, 2); printf("dbg=%lld\n", (long long)r); return r == 42 ? 0 : 1; }
"#, false);
    assert!(out.contains("dbg=42"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn debug_info_v5() {
    let d = tmpdir("debug5");
    let mut m = MachO::new();
    m.set_debug(5, "scint-arm64", "main.rs", d.to_str().unwrap()).unwrap();
    let dbg_file = m.file("v5.rs");
    let routine = m.routine(&Arc::new(Routine {
        name: object::keep("v5_inc"),
        short: Name::from("v5_inc"),
        file: "v5.rs".into(),
        line: 31,
        within: Within::Unit,
        result: Some(0),
        params: vec![(Name::from("v"), 0)],
        main: false,
        external: true,
    }));
    let (mut b, ps) = start(&[arg(Ty::I32)], &[arg(Ty::I32)]);
    let inc = inst(&mut b, Op::Add, Ty::I32, 0, ps[0], Ref::int(1).unwrap(), 0);
    ret_one(&mut b, inc);
    export(&mut m, 1, "v5_inc", &b);
    let places = vec![0x91u8, 0x70];
    m.set_function_debug(1, FunctionDebug {
        routine: Some(routine),
        lines: vec![Line { at: 0, file: dbg_file, line: 31, column: 0 }],
        blocks: vec![],
        variables: vec![Variable {
            name: Name::from("v"),
            ty: 0,
            argument: true,
            file: dbg_file,
            line: 31,
            place: (0, places.len() as u32),
            range: None,
            block: u32::MAX,
        }],
        pieces: vec![],
        places,
    }).unwrap();
    let types = vec![(0u32, Arc::new(Type {
        name: Name::from("int"),
        within: Within::Unit,
        kind: TypeKind::Base { encoding: 5, size: 4 },
    }))];
    let obj = m.finish_with(&types, &[]).unwrap();
    let objp = d.join("v5.o");
    std::fs::write(&objp, &obj).unwrap();
    let dump = Command::new("xcrun")
        .args(["llvm-dwarfdump", "--debug-info", "--debug-line", "--debug-rnglists", objp.to_str().unwrap()])
        .output().expect("llvm-dwarfdump");
    assert!(dump.status.success(), "dwarfdump failed: {}", String::from_utf8_lossy(&dump.stderr));
    let text = String::from_utf8_lossy(&dump.stdout);
    let errs = String::from_utf8_lossy(&dump.stderr);
    assert!(errs.trim().is_empty(), "dwarfdump warnings:\n{errs}\n{text}");
    assert!(text.contains("version = 0x0005"), "not v5:\n{text}");
    for needle in ["v5_inc", "DW_AT_location", "DW_OP_fbreg -16", "v5.rs"] {
        assert!(text.contains(needle), "missing {needle} in dwarfdump:\n{text}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn large_frame_and_call() {
    let mut m = MachO::new();
    const EXT: u32 = 99;
    m.extern_symbol(EXT, "c_echo", SymKind::Function);
    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    b.slots.push(form::Slot { size: form::Const::Bits(65536), align: form::Const::Bits(16) });
    let slot = inst(&mut b, Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0);
    inst(&mut b, Op::Store, Ty::I64, 3 << 8, slot, ps[0], 65528);
    let v = Ref::int(600).unwrap();
    let sref = b.add_sig(Conv::C, 0, &[arg(Ty::I64)], &[arg(Ty::I64)]);
    let fsym = b.sym(Sym::Global(EXT as u64));
    let l = b.add_list(&[v.0]);
    let r = inst(&mut b, Op::Call, Ty::I64, 0, fsym, sref, l);
    let original = inst(&mut b, Op::Load, Ty::I64, 3 << 8, slot, Ref::NONE, 65528);
    let r = inst(&mut b, Op::Add, Ty::I64, 0, original, r, 0);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    let u = Unit { is_local: &|_| true };
    let mut c = Compiler::default();
    c.compile(&b, &u).unwrap();
    assert!(c.frame_size > 4095, "frame_size={}", c.frame_size);
    export(&mut m, 1, "t_echo_big", &b);
    let obj = m.finish().unwrap();
    let out = link_run("bigframe", &obj, r#"
#include <stdint.h>
#include <stdio.h>
extern int64_t t_echo_big(int64_t);
int64_t c_echo(int64_t x) { return x + 5; }
int main(void) { int64_t r = t_echo_big(37); printf("big=%lld\n", (long long)r); return r == 642 ? 0 : 1; }
"#, false);
    assert!(out.contains("big=642"), "{out}");
}

#[test]
fn indirect_address_arg() {
    let mut m = MachO::new();
    let mut a = arg_h(Ty::Ptr, How::Address);
    a.align = 3;
    a.size = 16;
    let (mut b, ps) = start(&[a, arg(Ty::I64)], &[arg(Ty::I64)]);
    let v = inst(&mut b, Op::Load, Ty::I64, 3 << 8, ps[0], Ref::NONE, 0);
    let r = inst(&mut b, Op::Add, Ty::I64, 0, v, ps[1], 0);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    export(&mut m, 1, "t_addr_arg", &b);
    let obj = m.finish().unwrap();
    let out = link_run("addrarg", &obj, r#"
#include <stdint.h>
#include <stdio.h>
typedef struct { int64_t a, b; } S;
extern int64_t t_addr_arg(S *, int64_t);
int main(void) { S s = {40, 99}; int64_t r = t_addr_arg(&s, 2); printf("addr=%lld\n", (long long)r); return r == 42 ? 0 : 1; }
"#, false);
    assert!(out.contains("addr=42"), "{out}");
}

#[test]
fn add_i32_and_ret() {
    let mut b = Body::default();
    let _ = add_func(&mut b, &[Ty::I32, Ty::I32], &[Ty::I32]);
    b.begin(false, false);
    let p0 = param(&mut b, Ty::I32, 0);
    let p1 = param(&mut b, Ty::I32, 1);
    let s = inst(&mut b, Op::Add, Ty::I32, 0, p0, p1, 0);
    let list = b.add_list(&[s.0]);
    inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, list);
    finish(&mut b);
    let mut m = MachO::new();
    compile_object(&b, &|_| true, 0, "test_add", &mut m).unwrap();
    let obj = m.finish().unwrap();

    let out = link_run("add", &obj, r#"
#include <stdio.h>
extern int test_add(int, int);
int main(void) { int r = test_add(20, 22); printf("res=%d\n", r); return r == 42 ? 0 : 1; }
"#, false);
    assert!(out.contains("res=42"), "{out}");
}

#[test]
fn only_leaf_functions_without_stack_arguments_can_omit_the_frame_pointer() {
    let u = Unit { is_local: &|_| false };
    let mut c = Compiler::default();
    let mut b = binary_body(Ty::I64, Op::Add, 0);
    b.sigs[0].flags = form::FRAME_POINTER;
    c.compile(&b, &u).unwrap();
    let framed = c.asm.code.len();
    b.sigs[0].flags = form::NON_LEAF_FRAME_POINTER;
    c.compile(&b, &u).unwrap();
    assert!(c.frameless);
    assert_eq!(c.prologue, 0);
    assert_eq!(c.asm.code.len() + 12, framed);
    // x0 and x1 die at the add, so its result can go straight to x0.
    assert_eq!(c.asm.code.len(), 8);
    let (mut b, args) = start(&[arg(Ty::I64); 9], &[arg(Ty::I64)]);
    b.sigs[0].flags = form::NON_LEAF_FRAME_POINTER;
    ret_one(&mut b, args[8]);
    c.compile(&b, &u).unwrap();
    assert!(!c.frameless);
    assert!(c.prologue >= 8);
}

#[test]
fn compact_unwind_without_exception_table() {
    let b = binary_body(Ty::I32, Op::Add, 0);
    let mut m = MachO::new();
    export(&mut m, 1, "t_compact_only", &b);
    let mut leaf = b;
    leaf.sigs[0].flags |= form::NON_LEAF_FRAME_POINTER;
    export(&mut m, 2, "t_frameless", &leaf);
    m.set_form(&[1; 513]);
    let obj = m.finish().unwrap();
    let file = MachOFile64::<object_writer::LittleEndian>::parse(obj.as_slice()).unwrap();
    let rows = file.section_by_name("__compact_unwind").unwrap().data().unwrap();
    assert_eq!(rows.len(), 64);
    for (row, name) in rows.chunks_exact(32).zip(["_t_compact_only", "_t_frameless"]) {
        let address = file.symbol_by_name(name).unwrap().address();
        assert_eq!(u64::from_le_bytes(row[..8].try_into().unwrap()), address, "unwind address for {name}");
    }
    assert!(matches!(object::macho::link_input(&obj), Some(object::macho::LinkInput::Form(data)) if data == [1; 513]));
    let d = tmpdir("compact_only");
    let p = d.join("c.o");
    std::fs::write(&p, &obj).unwrap();
    let out = Command::new("xcrun")
        .args(["llvm-objdump", "--macho", "--unwind-info", p.to_str().unwrap()])
        .output()
        .expect("llvm-objdump");
    assert!(out.status.success(), "llvm-objdump failed: {}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("__compact_unwind") && text.contains("0x04000000") && text.contains("0x02000000"),
        "object without exception table has no compact unwind row:\n{text}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sparse_macho_keys_cover_functions_data_and_externals() {
    let mut object = MachO::new();
    let key = object::macho::LIB - 1;
    object.extern_symbol(key - 2, "external", SymKind::Data);
    object.function(key, "f", Reach::Global, 4, &[0xc0, 0x03, 0x5f, 0xd6], &[], &[]).unwrap();
    object.set_function_debug(key, FunctionDebug::default()).unwrap();
    let rels = [key, key - 2].map(|sym| Reloc { at: if sym == key { 0 } else { 8 }, sym, add: 0, fix: Fix::Abs64 });
    object.data(key - 1, "d", Reach::Global, Place::Writable, 8, &[0; 16], 16, &rels).unwrap();
    assert!(object.set_function_debug(key - 1, FunctionDebug::default()).is_err());
    assert!(object.function(key, "dup", Reach::Global, 4, &[], &[], &[]).is_err());
    assert!(object.function(key - 2, "dup", Reach::Global, 4, &[], &[], &[]).is_err());
    object.finish_with(&[], &[]).unwrap();
}

#[test]
fn scalar_lifetimes() {
    let mut m = MachO::new();
    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    let mut value = ps[0];
    for k in 1..=512 {
        value = inst(&mut b, Op::Add, Ty::I64, 0, value, Ref::int(k).unwrap(), 0);
    }
    ret_one(&mut b, value);
    form::verify::verify_final(&b).unwrap();
    let mut c = Compiler::default();
    c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
    assert!(c.frame_size <= 16, "a chain of additions needs at most its argument on the stack");
    assert!(c.asm.code.len() < 4 * 540, "each addition fits in one instruction");
    export(&mut m, 0, "chain", &b);

    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    let mut live = vec![];
    for k in 1..=11 {
        live.push(inst(&mut b, Op::Add, Ty::I64, 0, ps[0], Ref::int(k).unwrap(), 0));
    }
    let ext = 42;
    m.extern_symbol(ext, "clobber", SymKind::Function);
    let callee = b.sym(Sym::Global(ext as u64));
    let sig = add_func(&mut b, &[Ty::I64; 9], &[Ty::I64]);
    let list = b.add_list(&live[..9].iter().rev().map(|v| v.0).collect::<Vec<_>>());
    let mut value = inst(&mut b, Op::Call, Ty::I64, 0, callee, sig, list);
    for v in live {
        value = inst(&mut b, Op::Add, Ty::I64, 0, value, v, 0);
    }
    ret_one(&mut b, value);
    form::verify::verify_final(&b).unwrap();
    compile_object(&b, &|_| false, 1, "around_call", &mut m).unwrap();
    link_run("lifetimes", &m.finish().unwrap(), r#"
#include <stdint.h>
extern uint64_t chain(uint64_t), around_call(uint64_t);
uint64_t clobber(uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e,
                 uint64_t f, uint64_t g, uint64_t h, uint64_t i) {
    uint64_t r = a+2*b+3*c+4*d+5*e+6*f+7*g+8*h+9*i;
    __asm__ volatile("mov x2,#0\n mov x3,#0\n mov x4,#0\n mov x5,#0\n mov x6,#0\n mov x7,#0\n mov x8,#0"
                     ::: "x2","x3","x4","x5","x6","x7","x8");
    return r;
}
int main(void) {
    for (int i = -256; i < 256; ++i) {
        uint64_t x = (uint64_t)i;
        if (chain(x) != x + 512 * 513 / 2) return 1;
        if (around_call(x) != 56*x + 165 + 66) return 2;
    }
    return 0;
}
"#, false);
}

#[test]
fn immediate_width_and_stack_offsets() {
    let mut m = MachO::new();
    let mut driver = String::from("#include <stdint.h>\nint main(void) {\n");
    let chunks = [0u16, 1, 0xffff, 0x8001];
    for k in 0..256 {
        let mut value = 0u64;
        for i in 0..4 {
            value |= (chunks[(k >> (2 * i)) & 3] as u64) << (16 * i);
        }
        let (mut b, _) = start(&[], &[arg(Ty::I64)]);
        let c = b.int(value as i64);
        ret_one(&mut b, c);
        export(&mut m, k as u32, &format!("mask{k}"), &b);
        driver.push_str(&format!("extern uint64_t mask{k}(void); if (mask{k}() != 0x{value:x}ULL) return 1;\n"));
    }
    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    b.slots.push(form::Slot { size: form::Const::Bits(24), align: form::Const::Bits(8) });
    let p = inst(&mut b, Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0);
    inst(&mut b, Op::Store, Ty::I64, 3 << 8, p, ps[0], 16);
    let v = inst(&mut b, Op::Load, Ty::I64, 3 << 8, p, Ref::NONE, 16);
    let v = inst(&mut b, Op::AShr, Ty::I64, 0, v, Ref::int(7).unwrap(), 0);
    ret_one(&mut b, v);
    form::verify::verify_final(&b).unwrap();
    export(&mut m, 256, "stack_shift", &b);
    driver.push_str("extern int64_t stack_shift(int64_t); return stack_shift(-1234567) != -9646; }");
    link_run("imm_width", &m.finish().unwrap(), &driver, false);
}

#[test]
fn carried_values_and_parallel_moves() {
    let mut m = MachO::new();
    let (mut b, ps) = start(&[arg(Ty::I64); 4], &[arg(Ty::I64)]);
    let l = b.add_list(&[1, 3, ps[0].0, ps[1].0, ps[2].0]);
    inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
    b.end();

    b.begin(false, false);
    let x = param(&mut b, Ty::I64, 0);
    let y = param(&mut b, Ty::I64, 1);
    let left = param(&mut b, Ty::I64, 2);
    let one = Ref::int(1).unwrap();
    let rest = inst(&mut b, Op::Sub, Ty::I64, 0, left, one, 0);
    let more = inst(&mut b, Op::Cmp, Ty::I64, Cond::UGt as u16, left, one, 0);
    let l = b.add_list(&[1, 3, y.0, x.0, rest.0, 2, 0]);
    inst(&mut b, Op::Branch, Ty::None, 0, more, Ref::NONE, l);
    b.end();

    b.begin(false, false);
    let v = inst(&mut b, Op::Mul, Ty::I64, 0, x, ps[3], 0);
    let r = inst(&mut b, Op::Add, Ty::I64, 0, v, y, 0);
    ret_one(&mut b, r);
    form::verify::verify_final(&b).unwrap();
    export(&mut m, 0, "swap_loop", &b);
    let obj = m.finish().unwrap();
    link_run("carry", &obj, r#"
#include <stdint.h>
extern uint64_t swap_loop(uint64_t, uint64_t, uint64_t, uint64_t);
int main(void) {
    for (int i = 1; i < 200; ++i)
        if (swap_loop(7, 4, i, 100) != (i % 2 ? 704 : 407)) return 1;
    return 0;
}
"#, false);
}

#[test]
fn mach_o_dead_strip_keeps_roots() {
    let mut m = MachO::new();
    for (key, name) in ["used_add", "unused_add"].into_iter().enumerate() {
        export(&mut m, key as u32, name, &binary_body(Ty::I32, Op::Add, 0));
    }
    m.data(2, "kept", Reach::Global, Place::Writable, 1, &[42], 1, &[]).unwrap();
    m.keep(2).unwrap();
    m.data(3, "gone", Reach::Global, Place::Writable, 1, &[83], 1, &[]).unwrap();
    let d = tmpdir("dead_strip");
    std::fs::write(d.join("add.o"), m.finish().unwrap()).unwrap();
    std::fs::write(d.join("main.c"), "int used_add(int,int); int main(void){return used_add(2,3)!=5;}").unwrap();
    let link = Command::new("xcrun").current_dir(&d)
        .args(["clang", "main.c", "add.o", "-Wl,-dead_strip", "-o", "app"])
        .output().unwrap();
    assert!(link.status.success(), "{}", String::from_utf8_lossy(&link.stderr));
    assert!(Command::new(d.join("app")).status().unwrap().success());
    let out = Command::new("nm").arg(d.join("app")).output().unwrap();
    assert!(out.status.success());
    let symbols = String::from_utf8(out.stdout).unwrap();
    for (name, expected) in [("_used_add", true), ("_unused_add", false), ("_kept", true), ("_gone", false)] {
        assert_eq!(symbols.split_whitespace().any(|s| s == name), expected, "{name}\n{symbols}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn conditional_branch_span_and_rotate() {
    let mut m = MachO::new();
    for (k, count) in [1, 1 << 18].into_iter().enumerate() {
        let (mut b, ps) = start(&[arg(Ty::I64); 2], &[arg(Ty::I64)]);
        let zero = Ref::int(0).unwrap();
        let test = inst(&mut b, Op::Cmp, Ty::I64, Cond::Ne as u16, ps[0], zero, 0);
        let l = b.add_list(&[1, 0, 2, 0]);
        inst(&mut b, Op::Branch, Ty::None, 0, test, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let mut x = ps[1];
        for _ in 0..count {
            x = inst(&mut b, Op::Add, Ty::I64, 0, x, Ref::int(1).unwrap(), 0);
        }
        ret_one(&mut b, x);
        b.begin(false, false);
        let x = inst(&mut b, Op::RotL, Ty::I64, 0, ps[1], Ref::int(69).unwrap(), 0);
        ret_one(&mut b, x);
        form::verify::verify_final(&b).unwrap();
        export(&mut m, k as u32, if k == 0 { "near_edge" } else { "far_edge" }, &b);
    }
    link_run("branch_span", &m.finish().unwrap(), r#"
#include <stdint.h>
extern uint64_t near_edge(uint64_t, uint64_t), far_edge(uint64_t, uint64_t);
int main(void) {
    uint64_t x = 0x9000000000000003ULL;
    if (near_edge(0, x) != 0x72 || far_edge(0, x) != 0x72) return 1;
    if (near_edge(1ULL << 32, x) != x + 1 || far_edge(1ULL << 32, x) != x + (1 << 18)) return 2;
    return 0;
}
"#, false);
}

#[test]
fn all_logical_immediates() {
    use machine::arm64::Asm;
    for wide in [false, true] {
        let size = if wide { 64 } else { 32 };
        for width in [2, 4, 8, 16, 32, 64] {
            if width > size { break; }
            for count in 1..width {
                let mut bits = 0;
                for at in (0..size).step_by(width as usize) {
                    bits |= ((1u64 << count) - 1) << at;
                }
                for rotation in 0..width {
                    let imms = (if width == 64 { 0 } else { 64 - 2 * width }) + count - 1;
                    let fields = ((width == 64) as u32) << 22 | rotation << 16 | imms << 10;
                    assert_eq!(Asm::bitmask(bits, wide), Some(fields));
                    bits = if wide { bits.rotate_right(1) } else { (bits as u32).rotate_right(1) as u64 };
                }
            }
        }
        for bits in [0, u64::MAX, 0x1234_5678, 0x3f00_0011, 0xaaaa_5555_aaaa_5555] {
            assert_eq!(Asm::bitmask(bits, wide), None);
        }
    }
}

#[test]
fn local_vector_pressure() {
    let mut m = MachO::new();
    for (key, name) in ["local_twenty", "copy_twenty"].into_iter().enumerate() {
        let (mut b, ps) = start(&[arg(Ty::Ptr); 2], &[]);
        let mut live = Vec::new();
        for k in 0..20 {
            live.push(inst(&mut b, Op::Load, Ty::V128, 0, ps[0], Ref::NONE, 16 * k));
        }
        if key == 1 {
            inst(&mut b, Op::Copy, Ty::None, 0, ps[1], ps[0], Ref::int(63).unwrap().0);
        }
        for (k, v) in live.into_iter().enumerate() {
            inst(&mut b, Op::Store, Ty::V128, 0, ps[1], v, 64 + 16 * k as u32);
        }
        let list = b.add_list(&[]);
        inst(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, list);
        b.end();
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        if key == 0 {
            assert_eq!(c.frame_size, 0, "twenty local vectors should fit without spills");
        }
        export(&mut m, key as u32, name, &b);
    }
    link_run("local_vectors", &m.finish().unwrap(), r#"
#include <string.h>
extern void local_twenty(const void *, void *), copy_twenty(const void *, void *);
int main(void) {
    unsigned char src[320], dst[384] = {0};
    for (int i = 0; i < 320; ++i) src[i] = (i * 17 + i / 16) & 255;
    local_twenty(src, dst);
    if (memcmp(src, dst + 64, 320)) return 1;
    memset(dst, 0, sizeof(dst));
    copy_twenty(src, dst);
    return memcmp(src, dst, 63) || dst[63] || memcmp(src, dst + 64, 320);
}
"#, false);
}

#[test]
fn local_cast_and_dead_edge() {
    let (mut b, ps) = start(&[arg(Ty::Ptr), arg(Ty::I32)], &[arg(Ty::I64)]);
    let loaded = inst(&mut b, Op::Load, Ty::I32, 0, ps[0], Ref::NONE, 0);
    let list = b.add_list(&[1, 1, Ref::int(7).unwrap().0]);
    inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, list);
    b.end();
    b.begin(false, false);
    param(&mut b, Ty::I64, 0);
    let wide = inst(&mut b, Op::ZExt, Ty::I64, 0, loaded, Ref::NONE, Ty::I32 as u32);
    let arg = inst(&mut b, Op::ZExt, Ty::I64, 0, ps[1], Ref::NONE, Ty::I32 as u32);
    let sum = inst(&mut b, Op::Add, Ty::I64, 0, wide, arg, 0);
    let again = inst(&mut b, Op::ZExt, Ty::I64, 0, loaded, Ref::NONE, Ty::I32 as u32);
    let result = inst(&mut b, Op::Add, Ty::I64, 0, sum, again, 0);
    ret_one(&mut b, result);
    form::verify::verify_final(&b).unwrap();
    let mut c = Compiler::default();
    c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
    assert_eq!(c.frame_size, 16, "only the two saved registers need space");
    let mut m = MachO::new();
    export(&mut m, 0, "widen", &b);
    link_run("local_cast", &m.finish().unwrap(), r#"
#include <stdint.h>
extern uint64_t widen(const uint32_t *, uint32_t);
int main(void) {
    uint32_t x = 0xfedcba98u;
    return widen(&x, 0x87654321u) != 2ull * x + 0x87654321u;
}
"#, false);
}

#[test]
fn vector_halves_with_and_without_spills() {
    let mut m = MachO::new();
    let cases = [("small", 2), ("spilled", 21), ("across", 15), ("around", 2), ("overflow", 21)];
    m.extern_symbol(42, "erase", SymKind::Function);
    for (k, (name, count)) in cases.into_iter().enumerate() {
        let (mut b, ps) = start(&[arg(Ty::I64); 2], &[arg(Ty::I64)]);
        if k >= 2 {
            let list = b.add_list(&[1, 0]);
            inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, list);
            b.end();
            b.begin(false, false);
        }
        let mut values = Vec::new();
        for lane in 0..count {
            let add = Ref::int(lane).unwrap();
            let low = inst(&mut b, Op::Add, Ty::I64, 0, ps[0], add, 0);
            let high = inst(&mut b, Op::Sub, Ty::I64, 0, ps[1], add, 0);
            values.push(inst(&mut b, Op::Join, Ty::V128, 0, low, high, 0));
        }
        if k >= 2 {
            let list = b.add_list(&[2, 0]);
            inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, list);
            b.end();
            b.begin(false, false);
        }
        if name == "around" {
            let callee = b.sym(Sym::Global(42));
            let sig = add_func(&mut b, &[], &[]);
            let list = b.add_list(&[]);
            inst(&mut b, Op::Call, Ty::None, 0, callee, sig, list);
        }
        let mut x = values.pop().unwrap();
        for y in values {
            x = inst(&mut b, Op::Xor, Ty::V128, 0, x, y, 0);
        }
        let low = inst(&mut b, Op::Half, Ty::I64, 0, x, Ref::NONE, 0);
        let high = inst(&mut b, Op::Half, Ty::I64, 1, x, Ref::NONE, 0);
        let diff = inst(&mut b, Op::Sub, Ty::I64, 0, low, high, 0);
        ret_one(&mut b, diff);
        form::verify::verify_final(&b).unwrap();
        if name == "across" {
            let mut c = Compiler::default();
            c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
            assert!(c.frame_size < 15 * 16, "all 15 vectors fit in caller-saved registers");
        }
        export(&mut m, k as u32, name, &b);
    }
    link_run("vector_pressure", &m.finish().unwrap(), r#"
#include <stdint.h>
extern uint64_t small(uint64_t, uint64_t), spilled(uint64_t, uint64_t);
extern uint64_t across(uint64_t, uint64_t), around(uint64_t, uint64_t), overflow(uint64_t, uint64_t);
void erase(void) {
    __asm__ volatile("movi v16.16b, #0\n movi v17.16b, #1" ::: "v16", "v17");
}
int main(void) {
    for (uint64_t n = 0; n < 1024; ++n) {
        uint64_t a = n * 0x3141592653589793ULL, b = n * 0x243f6a8885a308d3ULL;
        uint64_t lo = 0, hi = 0;
        for (int k = 0; k < 21; ++k) {
            lo ^= a + k;
            hi ^= b - k;
            if (k == 1 && (small(a,b) != lo-hi || around(a,b) != lo-hi)) return 1;
            if (k == 14 && across(a,b) != lo-hi) return 3;
        }
        if (spilled(a,b) != lo-hi || overflow(a,b) != lo-hi) return 2;
    }
    return 0;
}
"#, false);
}

#[test]
fn rotate_and_fan_out_across_registers_and_spills() {
    let mut m = MachO::new();
    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    let word = |v| Ref::int(v).unwrap();
    let mut first = vec![1, 90, ps[0].0];
    first.extend((1..=70).map(|i| word(i).0));
    for x in (71..=107).step_by(2) {
        first.push(inst(&mut b, Op::Join, Ty::V128, 0, word(x), word(x + 1), 0).0);
    }
    let l = b.add_list(&first);
    inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
    b.end();
    b.begin(false, false);
    let count = param(&mut b, Ty::I64, 0);
    let values: Vec<_> = (1..=70).map(|k| param(&mut b, Ty::I64, k)).collect();
    let vectors: Vec<_> = (71..=89).map(|k| param(&mut b, Ty::V128, k)).collect();
    let rest = inst(&mut b, Op::Sub, Ty::I64, 0, count, word(1), 0);
    let more = inst(&mut b, Op::Cmp, Ty::I64, Cond::UGt as u16, count, word(1), 0);
    let mut cycle = vec![1, 90, rest.0];
    cycle.extend((0..64).map(|k| values[(k + 2) % 64].0));
    for i in [65, 64, 65, 66, 68, 3] {
        cycle.push(if i == 68 { word(0).0 } else { values[i].0 });
    }
    cycle.push(vectors.last().unwrap().0);
    cycle.extend(vectors[..vectors.len() - 1].iter().map(|v| v.0));
    cycle.extend([2, 0]);
    let l = b.add_list(&cycle);
    inst(&mut b, Op::Branch, Ty::None, 0, more, Ref::NONE, l);
    b.end();
    b.begin(false, false);
    let mut all = values;
    for v in vectors {
        for half in 0..2 {
            all.push(inst(&mut b, Op::Half, Ty::I64, half, v, Ref::NONE, 0));
        }
    }
    let mut hash = word(0);
    for v in all {
        let product = inst(&mut b, Op::Mul, Ty::I64, 0, hash, word(37), 0);
        hash = inst(&mut b, Op::Add, Ty::I64, 0, product, v, 0);
    }
    ret_one(&mut b, hash);
    form::verify::verify_final(&b).unwrap();
    export(&mut m, 0, "rotate_words", &b);
    link_run("shuffle", &m.finish().unwrap(), r#"
#include <stdint.h>
#include <string.h>
extern uint64_t rotate_words(uint64_t);
int main(void) {
    uint64_t a[108], b[108];
    for (int i = 0; i < 108; ++i) a[i] = i + 1;
    for (int n = 1; n <= 100; ++n) {
        uint64_t hash = 0;
        for (int i = 0; i < 108; ++i) hash = hash * 37 + a[i];
        if (rotate_words(n) != hash) return 1;
        for (int i = 0; i < 64; ++i) b[i] = a[(i + 2) % 64];
        int from[] = {65, 64, 65, 66, 68, 3};
        for (int i = 0; i < 6; ++i) b[64 + i] = from[i] == 68 ? 0 : a[from[i]];
        for (int i = 0; i < 38; ++i) b[70 + i] = a[70 + (i + 36) % 38];
        memcpy(a, b, sizeof a);
    }
}
"#, false);
}

#[test]
fn add_and_sub_extend_the_operand_in_place() {
    let mut m = MachO::new();
    let mut declarations = String::new();
    let mut checks = String::new();
    let mut key = 0;
    for narrow in [Ty::I8, Ty::I16, Ty::I32] {
        for signed in [false, true] {
            for (op, reverse) in [(Op::Add, false), (Op::Add, true), (Op::Sub, false), (Op::Sub, true)] {
                let (mut b, ps) = start(&[arg(Ty::I64); 2], &[arg(Ty::I64)]);
                let lo = inst(&mut b, Op::Trunc, narrow, 0, ps[1], Ref::NONE, ty_index(Ty::I64));
                let ext = if signed { Op::SExt } else { Op::ZExt };
                let wide = inst(&mut b, ext, Ty::I64, 0, lo, Ref::NONE, ty_index(narrow));
                let (x, y) = if reverse { (wide, ps[0]) } else { (ps[0], wide) };
                let sum_index = b.insts.len();
                let sum = inst(&mut b, op, Ty::I64, 0, x, y, 0);
                ret_one(&mut b, sum);
                form::verify::verify_final(&b).unwrap();
                let mut c = Compiler::default();
                c.compile(&b, &Unit { is_local: &|_| false }).unwrap();
                let fused = c.asm.code.chunks_exact(4).any(|w| {
                    u32::from_le_bytes(w.try_into().unwrap()) & 0xbfe0_0000 == 0x8b20_0000
                });
                assert_eq!(fused, op == Op::Add || !reverse, "expected extended arithmetic");
                let name = format!("fold_ext_{key}");
                add_fn(&mut m, &mut key, &name, &b);
                b.place[sum_index] = 42;
                c.compile(&b, &Unit { is_local: &|_| false }).unwrap();
                assert!(c.lines.iter().any(|&(_, p)| p == 42), "lost the arithmetic source line");
                declarations += &format!("extern uint64_t {name}(uint64_t,uint64_t);\n");
                let cast = format!("{}int{}_t", if signed { "" } else { "u" }, narrow.bytes() * 8);
                let value = format!("(uint64_t)({cast})y");
                let (a, b) = if reverse { (value.as_str(), "x") } else { ("x", value.as_str()) };
                let sign = if op == Op::Sub { "-" } else { "+" };
                checks += &format!("if ({name}(x,y) != {a} {sign} {b}) return {key};\n");
            }
        }
    }
    link_run("extend", &m.finish().unwrap(), &format!(r#"
#include <stdint.h>
{declarations}
int main(void) {{
    uint64_t x = UINT64_MAX - 8;
    for (int i=0; i<65; ++i) {{
        uint64_t y = i == 64 ? 0 : UINT64_MAX << i;
        {checks}
    }}
    return 0;
}}"#), false);
}

#[test]
fn use_the_incremented_array_index() {
    let mut m = MachO::new();
    let mut key = 0;
    let mut decl = String::new();
    let mut checks = String::new();
    for (bias, increment) in [(1i32,1),(-2,-2),(1,2),(0,2)] {
        let name = format!("step_{key}");
        let (mut b, args) = start(&[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
        let j = inst(&mut b, Op::Add, Ty::I64, 0, args[1], Ref::int(increment).unwrap(), 0);
        let addr = inst(&mut b, Op::Offset, Ty::Ptr, 3, args[0], args[1], (8*bias+8) as u32);
        let val = inst(&mut b, Op::Load, Ty::I64, 3<<8, addr, Ref::NONE, (-8i32) as u32);
        let r = inst(&mut b, Op::Add, Ty::I64, 0, val, j, 0);
        ret_one(&mut b, r);
        form::verify::verify_final(&b).unwrap();
        let mut c = Compiler::default();
        c.compile(&b, &Unit { is_local: &|_| false }).unwrap();
        let indexed = c.asm.code.chunks_exact(4).any(|w| u32::from_le_bytes(w.try_into().unwrap()) & 0xffe0_fc00 == 0xf860_7800);
        assert_eq!(indexed, i64::from(bias) == increment || bias == 0, "bias {bias} increment {increment}");
        add_fn(&mut m, &mut key, &name, &b);
        decl.push_str(&format!("extern long {name}(const long *, long);\n"));
        checks.push_str(&format!("if ({name}(a, i) != a[i+({bias})] + i + ({increment})) return {key};\n"));
    }
    link_run("indices", &m.finish().unwrap(), &format!(r#"
{decl}
int main(void) {{
    const long a[]={{11,33,55,77,99,121,143,165,187,209,231,253}};
    for(long i=2;i<10;++i){{{checks}}}
    return 0;
}}
"#), false);
}

#[test]
fn share_pointer_bits_and_stored_index() {
    let (mut b, args) = start(&[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    let jump = b.add_list(&[1, 0]);
    inst(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, jump);
    b.end();
    b.begin(false, false);
    let bits = inst(&mut b, Op::Bits, Ty::I64, 0, args[0], Ref::NONE, ty_index(Ty::Ptr));
    let next = inst(&mut b, Op::Add, Ty::I64, 0, args[1], Ref::int(1).unwrap(), 0);
    let at = inst(&mut b, Op::Offset, Ty::Ptr, 3, args[0], args[1], 8);
    inst(&mut b, Op::Store, Ty::I64, 3 << 8, at, next, 0);
    let first = inst(&mut b, Op::Load, Ty::I64, 3 << 8, args[0], Ref::NONE, 0);
    let value = inst(&mut b, Op::Add, Ty::I64, 0, bits, first, 0);
    ret_one(&mut b, value);
    form::verify::verify_final(&b).unwrap();
    let mut m = MachO::new();
    export(&mut m, 0, "advance", &b);
    link_run("store_index", &m.finish().unwrap(), r#"
#include <stdint.h>
extern uintptr_t advance(long *, long);
int main(void) {
    for (long n = -1; n < 10; ++n) {
        long a[12];
        for (long j = 0; j < 12; ++j) a[j] = j + 32;
        if (advance(a, n) != (uintptr_t)a + (n == -1 ? 0 : 32)) return 1;
        for (long j = 0; j < 12; ++j)
            if (a[j] != (j == n + 1 ? j : j + 32)) return 2;
    }
}
"#, false);
}

#[test]
fn disconnected_use_cannot_clobber_an_indirect_call() {
    let mut m = MachO::new();
    for (k, name) in ["passed", "kept"].into_iter().enumerate() {
        let (mut b, ps) = start(&[arg(Ty::Ptr); 2], &[arg(Ty::I64)]);
        let loaded = inst(&mut b, Op::Load, Ty::I32, 0, ps[0], Ref::NONE, 0);
        let wide = |b: &mut Body| inst(b, Op::ZExt, Ty::I64, 0, loaded, Ref::NONE, Ty::I32 as u32);
        let input = if k == 0 { wide(&mut b) } else { Ref::int(0).unwrap() };
        let sig = add_func(&mut b, &[Ty::I64], &[Ty::I64]);
        let args = b.add_list(&[input.0]);
        let result = inst(&mut b, Op::Call, Ty::I64, 0, ps[1], sig, args);
        let answer = if k == 0 { result } else { wide(&mut b) };
        ret_one(&mut b, answer);
        b.begin(false, false);
        let unused = wide(&mut b);
        ret_one(&mut b, unused);
        form::verify::verify_final(&b).unwrap();
        compile_object(&b, &|_| false, k as u32, name, &mut m).unwrap();
    }
    link_run("disconnected", &m.finish().unwrap(), r#"
#include <stdint.h>
#include <stdio.h>
typedef uint64_t (*fn)(uint64_t);
extern uint64_t passed(const uint32_t *, fn), kept(const uint32_t *, fn);
static uint64_t clobber(uint64_t x) {
    __asm__ volatile("mov x15,#42" ::: "x15");
    return x;
}
int main(void) {
    uint32_t x = 0xfedcba98u;
    uint64_t a = passed(&x, clobber), b = kept(&x, clobber);
    printf("passed=%llx kept=%llx expected=%x\n", a, b, x);
    return (a != x) + 2 * (b != x);
}
"#, false);
}

#[test]
fn arm_immediate_comparisons() {
    use Cond::*;
    let mut m = MachO::new();
    let mut key = 0;
    let mut decls = String::new();
    let mut checks = String::new();
    let mut c = Compiler::default();
    let local = Unit { is_local: &|_| true };
    let has = |c: &Compiler, mask, value| c.asm.code.chunks_exact(4)
        .any(|w| u32::from_le_bytes(w.try_into().unwrap()) & mask == value);
    for (ty, bits, imm) in [
        (Ty::I8, 8, -64), (Ty::I16, 16, -4095), (Ty::I32, 32, -1),
        (Ty::I32, 32, 4096), (Ty::I64, 64, -4096), (Ty::I64, 64, 4095 << 12),
        (Ty::I64, 64, -4097), (Ty::I32, 32, i32::MIN as i64),
    ] {
        for (cond, op) in [
            (Eq, "=="), (Ne, "!="), (ULt, "<"), (ULe, "<="), (UGt, ">"), (UGe, ">="),
            (SLt, "<"), (SLe, "<="), (SGt, ">"), (SGe, ">="),
        ] {
            let name = format!("compare_{key}");
            let (mut b, ps) = start(&[arg(ty)], &[arg(Ty::I64)]);
            let rhs = b.int(imm);
            let pred = inst(&mut b, Op::Cmp, ty, cond as u16, ps[0], rhs, 0);
            let ans = inst(&mut b, Op::Select, Ty::I64, 0, pred, Ref::int(1).unwrap(), Ref::int(0).unwrap().0);
            ret_one(&mut b, ans);
            form::verify::verify_final(&b).unwrap();
            c.compile(&b, &local).unwrap();
            let signed = matches!(cond, SLt | SLe | SGt | SGe);
            if (-4096..0).contains(&imm) && (bits >= 32 || signed) {
                assert!(has(&c, 0x7f80_001f, 0x3100_001f), "missing CMN for {ty:?} {cond:?} {imm}");
            } else if imm >= 4096 {
                assert!(has(&c, 0x7fc0_001f, 0x7140_001f), "missing shifted CMP for {imm}");
            }
            add_fn(&mut m, &mut key, &name, &b);
            let prefix = if signed { "" } else { "u" };
            let cast = format!("({prefix}int{bits}_t)");
            decls.push_str(&format!("extern int64_t {name}(uint64_t);\n"));
            checks.push_str(&format!("if ({name}(x) != ({cast}x {op} {cast}({imm}LL))) return {key};\n"));
        }
    }

    let (mut b, ps) = start(&[arg(Ty::I64)], &[arg(Ty::I64)]);
    let cases = b.add_list(&[3, 0, Ref::int(0).unwrap().0, 1, 0, Ref::int(-1).unwrap().0, 2, 0]);
    inst(&mut b, Op::Switch, Ty::I64, 0, ps[0], Ref::NONE, cases);
    b.end();
    for v in [7, 8, 9] {
        b.begin(false, false);
        ret_one(&mut b, Ref::int(v).unwrap());
    }
    form::verify::verify_final(&b).unwrap();
    c.compile(&b, &local).unwrap();
    assert!(has(&c, 0x7e00_0000, 0x3400_0000), "missing CBZ");
    assert!(has(&c, 0x7f80_001f, 0x3100_001f), "missing CMN");
    export(&mut m, key, "sparse", &b);
    link_run("arm_immediates", &m.finish().unwrap(), &format!(r#"
#include <stdint.h>
{decls}
extern int64_t sparse(uint64_t);
int main(void) {{
    uint64_t inputs[] = {{0, 1, 4095, 4096, 4097, 4095 << 12, -4095, -4096, -4097, -4098, -1,
        INT32_MAX, INT32_MIN, UINT32_MAX, INT64_MAX, INT64_MIN, UINT64_MAX}};
    for (unsigned i = 0; i < 256 + sizeof(inputs)/sizeof(*inputs); ++i) {{
        uint64_t x = i < 256 ? 0x55ffff00 | i : inputs[i - 256];
        if (sparse(x) != (x == 0 ? 7 : x == UINT64_MAX ? 8 : 9)) return 100;
        {checks}
    }}
    return 0;
}}
"#), false);
}
