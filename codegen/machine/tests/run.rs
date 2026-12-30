//! Random bodies as real machine code against the interpreter: result, memory, every call from outside with its arguments, exceptions
//! and traps. After each call the registers that a callee may change hold rubbish. At each call the frame table has to lead to the
//! caller's frame and to its registers.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
use form::vector::Needs;
use form::{Arg, Body, Conv, How, Inst, Kind, Op, Ref, Sig, Sym, Ty, random::*, run::*, text::write, verify::verify_final};
use machine::{
    compile::{Compiler, Frame, LIB, Row, Unit},
    x64::Fix,
};
use std::arch::{global_asm, naked_asm};
use std::collections::BTreeMap;

unsafe extern "C" {
    fn mmap(a: *mut u8, n: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn memcpy(a: *mut u8, b: *const u8, n: usize) -> *mut u8;
    fn memmove(a: *mut u8, b: *const u8, n: usize) -> *mut u8;
    fn memset(a: *mut u8, b: i32, n: usize) -> *mut u8;
    fn sigaction(n: i32, new: *const [u64; 19], old: *mut u8) -> i32;
    fn enter(f: *const u8, regs: *const u64, stack: *const u64, words: usize, out: *mut [u64; 11]) -> u64;
    fn left();
    static mut SAVED: u64;
    static mut GIVEN: [u64; 22];
}
// `regs`: six whole numbers, then eight times two words for xmm0 to xmm7; `words` is even.
// `out`: how it ended (0 returned, 1 thrown, 2 trapped), then rbx, rbp, r12 to r15, the stack pointer's error, rdx, xmm0, xmm1.
global_asm!(
    ".globl enter", "enter:",
    "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15", "push r8",
    "mov [rip+SAVED], rsp",
    "mov rax, rdi", "mov r10, rsi", "lea r11, [rcx*8]", "sub rsp, r11", "mov rsi, rdx", "mov rdi, rsp", "rep movsq", "mov [rip+CALLED], rsp",
    "movups xmm0, [r10+48]", "movups xmm1, [r10+64]", "movups xmm2, [r10+80]", "movups xmm3, [r10+96]", "movups xmm4, [r10+112]", "movups xmm5, [r10+128]", "movups xmm6, [r10+144]", "movups xmm7, [r10+160]",
    "mov rdi, [r10]", "mov rsi, [r10+8]", "mov rdx, [r10+16]", "mov rcx, [r10+24]", "mov r8, [r10+32]", "mov r9, [r10+40]",
    "mov ebx, 0x1003", "mov ebp, 0x1005", "mov r12d, 0x100c", "mov r13d, 0x100d", "mov r14d, 0x100e", "mov r15d, 0x100f",
    "call rax",
    ".globl after_call", "after_call:",
    "mov r11, [rip+SAVED]", "mov r11, [r11]",
    "mov qword ptr [r11], 0", "mov [r11+8], rbx", "mov [r11+16], rbp", "mov [r11+24], r12", "mov [r11+32], r13", "mov [r11+40], r14", "mov [r11+48], r15",
    "mov r10, rsp", "sub r10, [rip+CALLED]", "mov [r11+56], r10", "mov [r11+64], rdx", "movq [r11+72], xmm0", "movq [r11+80], xmm1",
    ".globl left", "left:",
    "mov rsp, [rip+SAVED]", "pop rcx", "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx", "ret",
    ".globl thrown", "thrown:", "mov rsp, [rip+SAVED]", "mov r11, [rsp]", "mov qword ptr [r11], 1", "mov rax, rdi", "jmp left",
    ".globl trapped", "trapped:", "mov rsp, [rip+SAVED]", "mov r11, [rsp]", "mov qword ptr [r11], 2", "jmp left",
    ".bss", ".globl SAVED", "SAVED:", ".quad 0", "CALLED:", ".quad 0", ".globl GIVEN", "GIVEN:", ".zero 176", ".text",
);
unsafe extern "C" {
    fn after_call();
    fn thrown();
    fn trapped();
}

struct Now {
    calls: Vec<(u64, Vec<u64>)>,
    code: u64,
    len: u64,
    rows: Vec<Row>,
    frame: Vec<(u32, Frame)>,
    frame_pointer: bool,
    /// What each function outside takes.
    takes: Vec<Vec<What>>,
    wrong: Option<String>,
}
static mut NOW: *mut Now = std::ptr::null_mut();

/// Follows the frame table from a call to the function's caller. `at` points to the return address of the call.
fn check_frame(n: &Now, at: *const u64, regs: [u64; 6]) -> Result<(), String> {
    let pc = unsafe { *at } - n.code;
    if pc > n.len {
        return Err("called from elsewhere".into());
    }
    let (mut size, mut base, mut saved, mut kept) = (8, 7, BTreeMap::new(), None);
    for &(start, f) in &n.frame {
        if start as u64 > pc - 1 {
            break;
        }
        match f {
            Frame::Size(s) => size = s,
            Frame::Base(r, s) => (base, size) = (r, s),
            Frame::Saved(r, off) => drop(saved.insert(r, off)),
            Frame::Remember => kept = Some((size, saved.clone())),
            Frame::Restore => (size, saved) = kept.take().unwrap(),
        }
    }
    if base != 7 {
        return Err(format!("the frame table counts from register {base} at a call"));
    }
    let rsp = at as u64 + 8;
    let top = rsp + size as u64;
    let read = |a: u64| unsafe { *(a as *const u64) };
    if read(top - 8) != after_call as *const () as usize as u64 {
        return Err(format!("the frame table leads to no return address at {pc:#x}"));
    }
    if top % 16 != 0 || rsp % 16 != 0 {
        return Err("the stack is not aligned".into());
    }
    if n.frame_pointer && (regs[1] != top - 16 || saved.get(&6) != Some(&16)) {
        return Err(format!("broken frame chain at {pc:#x}"));
    }
    for (k, (r, want)) in [(3u8, 0x1003), (6, 0x1005), (12, 0x100c), (13, 0x100d), (14, 0x100e), (15, 0x100f)].into_iter().enumerate() {
        let is = saved.get(&r).map_or(regs[k], |&off| read(top - off as u64));
        if is != want {
            return Err(format!("register {r} of the caller is lost at {pc:#x}: {is:#x}"));
        }
    }
    Ok(())
}
#[repr(C)]
struct Answer(u64, u64);
/// Where the call goes on: 0 behind itself, else there.
extern "C" fn outside(f: u64, at: *const u64, regs: *const [u64; 6]) -> Answer {
    let n = unsafe { &mut *NOW };
    if let Err(e) = check_frame(n, at, unsafe { *regs }) {
        n.wrong.get_or_insert(e);
    }
    let a = unsafe { collect(&n.takes[f as usize], &*(&raw const GIVEN), at.add(1)) };
    n.calls.push((f, a.clone()));
    let h = a.iter().fold(f + n.calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
    if f != 3 || h % 3 != 0 {
        return Answer(h, 0);
    }
    let pc = (unsafe { *at } - n.code) as u32;
    let row = n.rows.iter().find(|r| r.start < pc && pc <= r.end);
    match row {
        None => n.wrong = Some("a call without a row".into()),
        Some(Row { pad: Some((to, _)), .. }) => return Answer(h | 1, n.code + *to as u64),
        _ => {}
    }
    unsafe { NOW.as_mut().unwrap() };
    Answer(h | 1, thrown as *const () as usize as u64)
}
#[unsafe(naked)]
extern "C" fn gate() {
    naked_asm!(
        // eax: number of the function. The way back is changed where the exception goes.
        "mov [rip+GIVEN], rdi", "mov [rip+GIVEN+8], rsi", "mov [rip+GIVEN+16], rdx", "mov [rip+GIVEN+24], rcx", "mov [rip+GIVEN+32], r8", "mov [rip+GIVEN+40], r9",
        "movups [rip+GIVEN+48], xmm0", "movups [rip+GIVEN+64], xmm1", "movups [rip+GIVEN+80], xmm2", "movups [rip+GIVEN+96], xmm3", "movups [rip+GIVEN+112], xmm4", "movups [rip+GIVEN+128], xmm5", "movups [rip+GIVEN+144], xmm6", "movups [rip+GIVEN+160], xmm7",
        "mov edi, eax", "mov rsi, rsp",
        "push r15", "push r14", "push r13", "push r12", "push rbp", "push rbx",
        "mov rdx, rsp", "sub rsp, 8", "call {f}", "add rsp, 56",
        "test rdx, rdx", "je 2f", "mov [rsp], rdx",
        "2:", "mov ecx, 0xdead01", "mov esi, 0xdead06", "mov r8d, 0xdead08", "mov r9d, 0xdead09", "mov r10d, 0xdead0a", "mov r11d, 0xdead0b",
        "mov rdi, rax", "movq xmm0, rcx",
        "movaps xmm1, xmm0", "movaps xmm2, xmm0", "movaps xmm3, xmm0", "movaps xmm4, xmm0", "movaps xmm5, xmm0", "movaps xmm6, xmm0", "movaps xmm7, xmm0",
        "movaps xmm8, xmm0", "movaps xmm9, xmm0", "movaps xmm10, xmm0", "movaps xmm11, xmm0", "movaps xmm12, xmm0", "movaps xmm13, xmm0", "movaps xmm14, xmm0", "movaps xmm15, xmm0",
        // An exception that leaves everything arrives with its value in rdi; for all others rdi is rubbish.
        "lea r11, [rip+thrown]", "cmp rdx, r11", "je 3f", "mov edi, 0xdead07", "3:", "mov edx, 0xdead02", "mov r11d, 0xdead0b", "ret",
        f = sym outside
    )
}
extern "C" fn on_signal(_: i32, _: *mut u8, context: *mut u64) {
    let pc = unsafe { &mut *context.add(5 + 16) };
    let n = unsafe { &mut *NOW };
    let inside = *pc >= n.code && *pc < n.code + n.len;
    if !inside || unsafe { *(*pc as *const u16) } != 0x0b0f {
        n.wrong = Some(format!("a signal at {:#x}", pc.wrapping_sub(n.code)));
    }
    *pc = trapped as *const () as usize as u64;
}
#[unsafe(naked)]
extern "C" fn restorer() {
    naked_asm!("mov eax, 15", "syscall")
}

struct Room {
    at: *mut u8,
    stubs: usize,
    /// The places that the code above shares with the tests exist once, so only one test runs at a time.
    _alone: std::sync::MutexGuard<'static, ()>,
}
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
const ROOM: usize = 1 << 20;
impl Room {
    fn new() -> Room {
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let at = unsafe { mmap(std::ptr::null_mut(), ROOM, 7, 0x22, -1, 0) };
        // SA_SIGINFO, SA_NODEFER, SA_RESTORER, SA_ONSTACK for the main thread's sake.
        for s in [4, 11, 8, 7] {
            let mut a = [0u64; 19];
            a[0] = on_signal as *const () as usize as u64;
            a[17] = 0x4000_0004;
            assert_eq!(unsafe { sigaction(s, &a, std::ptr::null_mut()) }, 0);
        }
        let _ = (restorer as *const () as usize, left as *const () as usize);
        Room { at, stubs: ROOM - 4096, _alone: alone }
    }
    /// Loads the last function of the compiler.
    fn load(&self, c: &Compiler, begin: u32) -> *const u8 {
        let code = &c.asm.code[begin as usize..];
        assert!(code.len() < self.stubs);
        let (base, mut stub, mut table) = (self.at as usize, self.at as usize + self.stubs, self.at as usize + ROOM - 8);
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), self.at, code.len()) };
        for r in c.asm.relocs.iter().filter(|r| r.at >= begin) {
            let target = match r.sym {
                s if s == LIB => memcpy as *const () as usize,
                s if s == LIB + 1 => memmove as *const () as usize,
                s if s == LIB + 2 => memset as *const () as usize,
                s if s == LIB + 3 => thrown as *const () as usize,
                _ => gate as *const () as usize,
            };
            // mov eax, number; jmp [rip+0]; address
            let s = stub;
            stub += 24;
            let mut x = vec![0xb8];
            x.extend((r.sym & 0xffff).to_le_bytes());
            x.extend([0xff, 0x25, 0, 0, 0, 0]);
            x.extend((target as u64).to_le_bytes());
            unsafe { std::ptr::copy_nonoverlapping(x.as_ptr(), s as *mut u8, x.len()) };
            let to = match r.fix {
                Fix::Got => {
                    unsafe { *(table as *mut u64) = s as u64 };
                    table -= 8;
                    table + 8
                }
                Fix::Rel | Fix::Call => s,
                f => panic!("{f:?}"),
            };
            assert!(stub < table);
            let at = base + (r.at - begin) as usize;
            let v = to as i64 + r.add as i64 - at as i64;
            unsafe { (at as *mut i32).write_unaligned(v as i32) };
        }
        self.at
    }
}

type Seen = (End, Vec<u8>, Vec<(u64, Vec<u64>)>);
/// Kinds of arguments, and where they go by the rules of the platform, written down a second time and apart from the compiler.
#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Int(Ty),
    F32,
    F64,
    Vector,
    /// Into the memory that the test shares with the body.
    Ptr,
    /// A whole number of 128 bits.
    Pair,
}
impl What {
    fn args(self) -> Vec<Arg> {
        let arg = |ty, align| Arg { ty, how: How::Plain, align, flags: 0, size: 0 };
        match self {
            What::Int(t) => vec![arg(t, 0)],
            What::F32 => vec![arg(Ty::F32, 0)],
            What::F64 => vec![arg(Ty::F64, 0)],
            What::Vector => vec![arg(Ty::V128, 0)],
            What::Ptr => vec![arg(Ty::Ptr, 0)],
            What::Pair => vec![arg(Ty::I64, 4), arg(Ty::I64, 0)],
        }
    }
    fn words(self) -> usize {
        1 + matches!(self, What::Vector | What::Pair) as usize
    }
    fn mask(self) -> u64 {
        match self {
            What::Int(t) => u64::MAX >> (64 - 8 * t.bytes()),
            What::F32 => 0xffff_ffff,
            _ => u64::MAX,
        }
    }
}
/// For every word: its number in the registers (six whole numbers, then two for each xmm), or on the stack.
fn spots(all: &[What]) -> Vec<Result<usize, usize>> {
    let (mut int, mut xmm, mut stack, mut out) = (0, 0, 0, vec![]);
    for w in all {
        let float = matches!(w, What::F32 | What::F64 | What::Vector);
        let n = w.words();
        if float && xmm < 8 {
            out.extend((0..n).map(|k| Ok(6 + 2 * xmm + k)));
            xmm += 1;
        } else if !float && int + n <= 6 {
            out.extend((0..n).map(|k| Ok(int + k)));
            int += n;
        } else {
            stack = usize::next_multiple_of(stack, n);
            out.extend((0..n).map(|k| Err(stack + k)));
            stack += n;
        }
    }
    out
}
fn masks(all: &[What]) -> impl Iterator<Item = u64> {
    all.iter().flat_map(|w| std::iter::repeat_n(w.mask(), w.words()))
}
unsafe fn collect(all: &[What], regs: &[u64; 22], stack: *const u64) -> Vec<u64> {
    spots(all).into_iter().zip(masks(all)).map(|(s, m)| m & match s { Ok(k) => regs[k], Err(k) => unsafe { *stack.add(k) } }).collect()
}

/// What a body takes besides the first two, what the functions outside take, and the types of its results.
#[derive(Clone, Debug)]
struct Shape {
    own: Vec<What>,
    takes: Vec<Vec<What>>,
    results: Vec<Ty>,
    /// The second parameter is where the caller wants a large result; its address has to come back in rax.
    large: bool,
}
const NARROW: [What; 2] = [What::Int(Ty::I64), What::Int(Ty::I32)];
impl Shape {
    fn narrow() -> Shape {
        Shape { own: vec![What::Int(Ty::I64), What::Ptr], takes: vec![NARROW.to_vec(); 4], results: vec![Ty::I64], large: false }
    }
}
fn kind(r: &mut Rng) -> What {
    [What::Int(Ty::I8), What::Int(Ty::I16), What::Int(Ty::I32), What::Int(Ty::I64), What::Int(Ty::I64), What::F32, What::F64, What::Vector, What::Ptr, What::Pair][r.next(10)]
}
/// Gives a random body more parameters, more arguments in its calls, and one or two results. The new values take the place of
/// constants, second operands and addresses all over the body, and most of them go into the result as well.
fn widen(r: &mut Rng, b: &mut Body) -> Shape {
    let mut s = Shape::narrow();
    let few = r.next(3) == 0;
    for _ in 0..r.next(if few { 6 } else { 39 }) {
        s.own.push(kind(r));
    }
    let new: Vec<Arg> = s.own[2..].iter().flat_map(|w| w.args()).collect();
    let n = new.len() as u32;
    let moved = |x: Ref| match x.kind() {
        Kind::Value(v) if v >= 2 => Ref::value(v + n),
        _ => x,
    };
    for k in 0..b.insts.len() {
        let i = b.insts[k];
        let [x, y, z] = i.op.operands();
        let mut words = vec![];
        if i.op.has_list() {
            b.list_operands(&i, |k| words.push(k));
        }
        for w in words {
            let at = i.c as usize + 1 + w;
            b.lists[at] = moved(Ref(b.lists[at])).0;
        }
        let i = &mut b.insts[k];
        if x {
            i.a = moved(i.a);
        }
        if y {
            i.b = moved(i.b);
        }
        if z {
            i.c = moved(Ref(i.c)).0;
        }
    }
    let params = new.iter().enumerate().map(|(k, a)| Inst { op: Op::Param, ty: a.ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 2 + k as u32 });
    b.insts.splice(2..2, params);
    b.place.splice(2..2, std::iter::repeat_n(1, n as usize));
    for (k, q) in b.blocks.iter_mut().enumerate() {
        q.end += n;
        if k == 0 { q.params += n as u16 } else { q.start += n }
    }
    let some = |r: &mut Rng, t: Ty| {
        let all: Vec<u32> = (0..n).filter(|&k| new[k as usize].ty == t).collect();
        (!all.is_empty()).then(|| Ref::value(2 + all[r.next(all.len())]))
    };
    // Wider calls.
    let out = b.sigs[1];
    let result = b.sig_results(&out).to_vec();
    let mut sigs = vec![];
    for f in 0..4 {
        for _ in 0..r.next(if few { 3 } else { 20 }) {
            let w = kind(r);
            if w != What::Ptr && w.args().iter().all(|a| matches!(w, What::Int(_)) || some(r, a.ty).is_some()) {
                s.takes[f].push(w);
            }
        }
        let args: Vec<Arg> = s.takes[f].iter().flat_map(|w| w.args()).collect();
        sigs.push(b.add_sig(Conv::Rust, 0, &args, &result));
    }
    for k in 2 + n as usize..b.insts.len() {
        let i = b.insts[k];
        if matches!(i.op, Op::Call | Op::Invoke) {
            let Kind::Sym(f) = i.a.kind() else { panic!() };
            let Sym::Global(f) = b.syms[f as usize] else { panic!() };
            let mut more = vec![];
            for a in s.takes[f as usize][2..].iter().flat_map(|w| w.args()) {
                let v = if r.next(5) == 0 && !matches!(a.ty, Ty::F32 | Ty::F64 | Ty::V128) { None } else { some(r, a.ty) };
                more.push(v.unwrap_or_else(|| Ref::int(r.next(200) as i64 - 100).unwrap()).0);
            }
            let mut l = b.list(i.c).to_vec();
            let at = if i.op == Op::Invoke { 1 + l[0] as usize } else { l.len() };
            if i.op == Op::Invoke {
                l[0] += more.len() as u32;
            }
            l.splice(at..at, more);
            (b.insts[k].b, b.insts[k].c) = (sigs[f as usize], b.add_list(&l));
            continue;
        }
        if r.next(3) == 0 {
            continue;
        }
        let constant = matches!(i.b.kind(), Kind::Int(_) | Kind::Const(_));
        let i = &mut b.insts[k];
        match i.op {
            Op::Mul | Op::Or | Op::Xor if constant => i.b = some(r, i.ty).unwrap_or(i.b),
            Op::And | Op::Or | Op::Xor | Op::LaneCmp if i.ty == Ty::V128 => i.b = some(r, i.ty).unwrap_or(i.b),
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => i.b = some(r, i.ty).unwrap_or(i.b),
            Op::FExt => i.a = some(r, Ty::F32).unwrap_or(i.a),
            Op::Load | Op::Store | Op::Copy | Op::Set if i.a == Ref::value(1) && (i.c <= 232 || matches!(i.op, Op::Copy | Op::Set)) => i.a = some(r, Ty::Ptr).unwrap_or(i.a),
            _ => {}
        }
    }
    // The end.
    let last = b.insts.pop().unwrap();
    b.place.pop();
    let mut put = |op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
    let mut sum = Ref(0);
    let mut first = true;
    let mut floats = vec![];
    for (k, a) in new.iter().enumerate() {
        if r.next(3) == 0 {
            continue;
        }
        let v = Ref::value(2 + k as u32);
        let parts = match a.ty {
            Ty::I64 => vec![v],
            Ty::F64 => {
                floats.push(v);
                vec![put(Op::Bits, Ty::I64, 0, v, Ref::NONE, Ty::F64 as u32)]
            }
            Ty::F32 => {
                let v = put(Op::Bits, Ty::I32, 0, v, Ref::NONE, Ty::F32 as u32);
                vec![put(Op::ZExt, Ty::I64, 0, v, Ref::NONE, Ty::I32 as u32)]
            }
            Ty::V128 => (0..2).map(|h| put(Op::Half, Ty::I64, h, v, Ref::NONE, 0)).collect(),
            Ty::Ptr => vec![put(Op::Load, Ty::I64, 0, v, Ref::NONE, 16)],
            t => vec![put(Op::ZExt, Ty::I64, 0, v, Ref::NONE, t as u32)],
        };
        for v in parts {
            sum = if first { v } else {
                let m = put(Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                put(Op::Xor, Ty::I64, 0, m, v, 0)
            };
            first = false;
        }
    }
    let old = Ref(b.list(last.c)[0]);
    let mut results = vec![old.0];
    if !first {
        match (r.next(4), floats.last()) {
            (0, Some(f)) => {
                s.results = vec![Ty::F64, Ty::I64];
                let v = b.push(Inst { op: Op::Xor, ty: Ty::I64, aux: 0, a: sum, b: old, c: 0 }, 1);
                results = vec![f.0, v.0];
            }
            (1, Some(f)) => {
                s.results = vec![Ty::F64, Ty::F64];
                let v = b.push(Inst { op: Op::Xor, ty: Ty::I64, aux: 0, a: sum, b: old, c: 0 }, 1);
                let v = b.push(Inst { op: Op::And, ty: Ty::I64, aux: 0, a: v, b: Ref::int(0xf_ffff).unwrap(), c: 0 }, 1);
                let v = b.push(Inst { op: Op::IToF, ty: Ty::F64, aux: 1, a: v, b: Ref::NONE, c: Ty::I64 as u32 }, 1);
                results = vec![v.0, f.0];
            }
            (2, _) => {
                s.results = vec![Ty::I64, Ty::I64];
                results.push(sum.0);
            }
            _ => results = vec![b.push(Inst { op: Op::Xor, ty: Ty::I64, aux: 0, a: sum, b: old, c: 0 }, 1).0],
        }
    }
    let c = b.add_list(&results);
    b.push(Inst { c, ..last }, 1);
    b.blocks.last_mut().unwrap().end = b.insts.len() as u32;
    let at = b.args.len() as u32;
    b.args.extend(s.own.iter().flat_map(|w| w.args()));
    b.args.extend(s.results.iter().map(|&ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 }));
    b.sigs[0] = Sig { args: 2 + n as u16, results: s.results.len() as u16, first: at, ..b.sigs[0] };
    s
}
/// The words of the arguments, as the interpreter wants them. Pointers count from `memory`.
fn given(own: &[What], seed: u64, x: u64, memory: u64) -> Vec<u64> {
    let mut r = Rng(seed * 1231 + 77);
    let mut out = vec![x, memory];
    for w in &own[2..] {
        match w {
            What::Ptr => out.push(memory + 8 * r.next(2) as u64),
            What::F64 => out.push((r.next(1 << 20) as f64 / 16.0 - 3000.0).to_bits()),
            What::F32 => out.push((r.next(1 << 16) as f32 / 8.0 - 3000.0).to_bits() as u64),
            w => (0..w.words()).for_each(|_| out.push(r.next(usize::MAX) as u64 & w.mask())),
        }
    }
    out
}
fn input(seed: u64) -> (u64, Vec<u8>) {
    let mut r = Rng(seed * 77 + 5);
    let memory: Vec<u8> = (0..256).map(|_| r.next(256) as u8).collect();
    let x = match seed % 4 {
        0 => seed,
        1 => (seed as i64).wrapping_neg() as u64,
        _ => r.next(usize::MAX) as u64,
    };
    (x, memory)
}
fn interpreted(b: &Body, shape: &Shape, seed: u64) -> Seen {
    let (x, mut memory) = input(seed);
    let mut calls = Vec::new();
    let mut outside = |f: u64, a: &[u64]| {
        let a: Vec<u64> = a.iter().zip(masks(&shape.takes[f as usize])).map(|(a, m)| a & m).collect();
        calls.push((f, a.clone()));
        let h = a.iter().fold(f + calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
        if f == 3 && h % 3 == 0 { Err(h | 1) } else { Ok([h, 0]) }
    };
    let end = run(b, &given(&shape.own, seed, x, ARGUMENT), &mut memory, &mut outside, 1 << 22).unwrap();
    (end, memory, calls)
}
fn executed(room: &Room, c: &Compiler, begin: u32, shape: &Shape, seed: u64, frame_pointer: bool) -> Result<Seen, String> {
    let f = room.load(c, begin);
    let (x, mut memory) = input(seed);
    let len = (c.asm.code.len() - begin as usize) as u64;
    let mut now = Now { calls: vec![], code: f as u64, len, rows: c.rows.clone(), frame: c.frame.clone(), frame_pointer, takes: shape.takes.clone(), wrong: None };
    unsafe { NOW = &mut now };
    let mut out = [9u64; 11];
    // Bits above a value's width are rubbish, and so is every place that belongs to nobody.
    let (mut regs, mut stack) = ([0xbad0_bad1_bad2_bad3u64; 22], vec![0xbad4_bad5_bad6_bad7u64; 128]);
    let words = given(&shape.own, seed, x, memory.as_mut_ptr() as u64);
    let mut used = 0;
    for ((w, s), m) in words.into_iter().zip(spots(&shape.own)).zip(masks(&shape.own)) {
        let to = match s {
            Ok(k) => &mut regs[k],
            Err(k) => {
                used = used.max(k + 1);
                &mut stack[k]
            }
        };
        *to = *to & !m | w;
    }
    let v = unsafe { enter(f, regs.as_ptr(), stack.as_ptr(), usize::next_multiple_of(used, 2), &mut out) };
    if let Some(w) = now.wrong {
        return Err(w);
    }
    let end = match out[0] {
        0 => {
            if out[1..8] != [0x1003, 0x1005, 0x100c, 0x100d, 0x100e, 0x100f, 0] {
                return Err(format!("the caller's registers changed: {out:x?}"));
            }
            if shape.large && v != memory.as_ptr() as u64 {
                return Err("rax is not the address of the result".into());
            }
            let (mut int, mut float) = ([v, out[8]].into_iter(), [out[9], out[10]].into_iter());
            End::Returns(shape.results.iter().map(|&t| if t == Ty::F64 { float.next() } else { int.next() }.unwrap()).collect())
        }
        1 => End::Throws(v),
        _ => End::Traps,
    };
    Ok((end, memory, now.calls))
}

fn try_one(room: &Room, c: &mut Compiler, b: &Body, shape: &Shape, s: u64) -> Result<[u32; 3], String> {
    c.asm = Default::default();
    c.tight = s / 2 % 2 == 0;
    let local = s % 2 == 0;
    let begin = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.compile(b, &Unit { is_local: &|_| local }))) {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => return Err(format!("refused: {e}")),
        Err(p) => return Err(format!("panic: {}", p.downcast_ref::<String>().cloned().or(p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())),
    };
    let mut ends = [0; 3];
    #[cfg(feature = "check")]
    if std::env::var_os("FOLLOW_ONLY").is_some() {
        return c.check_both(b, &Unit { is_local: &|_| local }, begin, 0).map(|_| ends).map_err(|e| format!("follow: {e}"));
    }
    for k in 0..4 {
        let want = interpreted(b, shape, s * 4 + k);
        let fp = b.sigs[0].flags & (form::FRAME_POINTER | form::NON_LEAF_FRAME_POINTER) != 0;
        let is = executed(room, c, begin, shape, s * 4 + k, fp)?;
        if is.0 != want.0 {
            return Err(format!("input {k}: ends with {:x?} instead of {:x?}", is.0, want.0));
        }
        if is.2 != want.2 {
            return Err(format!("input {k}: other calls"));
        }
        if is.1 != want.1 {
            return Err(format!("input {k}: other memory"));
        }
        ends[match want.0 { End::Returns(_) => 0, End::Throws(_) => 1, End::Traps => 2 }] += 1;
    }
    #[cfg(feature = "check")]
    c.check_both(b, &Unit { is_local: &|_| local }, begin, 0).map_err(|e| format!("follow: {e}"))?;
    Ok(ends)
}

/// Some branches forward get a constant as their condition, so that blocks stay behind that nothing reaches.
fn settle(r: &mut Rng, b: &mut Body) {
    for k in 0..b.blocks.len() {
        let n = b.blocks[k].end as usize - 1;
        let i = b.insts[n];
        let mut forward = i.op == Op::Branch;
        b.edges(&i, |to, _, _, _| forward &= to as usize > k);
        if forward && r.next(3) == 0 {
            b.insts[n].a = Ref::int(r.next(2) as i64).unwrap();
        }
    }
}

/// The results go to memory instead, as those of a C function that returns a large struct.
fn enlarge(b: &mut Body, s: &mut Shape) {
    let last = b.insts.pop().unwrap();
    let place = b.place.pop().unwrap();
    let results = b.list(last.c).to_vec();
    for (k, (&v, &ty)) in results.iter().zip(&s.results).enumerate() {
        b.push(Inst { op: Op::Store, ty, aux: 0, a: Ref::value(1), b: Ref(v), c: 224 + 8 * k as u32 }, place);
    }
    let c = b.add_list(&[]);
    b.push(Inst { c, ..last }, place);
    b.blocks.last_mut().unwrap().end = b.insts.len() as u32;
    let own = b.sigs[0];
    let mut args = b.sig_args(&own).to_vec();
    args[1].how = How::Result;
    let first = b.args.len() as u32;
    b.args.extend(args);
    b.sigs[0] = Sig { conv: Conv::C, results: 0, first, ..own };
    (s.results, s.large) = (vec![], true);
}

#[test]
fn random_bodies_do_what_the_interpreter_does() {
    let number = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (first, count) = (number("FIRST", 1), number("COUNT", 3000));
    std::panic::set_hook(Box::new(|p| if std::env::var("SHOW").is_ok() { eprintln!("{p}") }));
    let room = Room::new();
    let mut c = Compiler::default();
    let (mut ends, mut bad) = ([0u32; 3], BTreeMap::<String, (u32, usize, u64)>::new());
    for s in first..first + count {
        let mut b = Body::default();
        let (mut r, size) = (Rng(s * 0x9e37_79b9 + 3), 20 + (s as usize * 7) % 300);
        let sse = [Needs::Ssse3, Needs::Sse41, Needs::Aes, Needs::Clmul].iter().fold(0, |a, n| a | n.bit());
        let avx = sse | Needs::Avx.bit() | Needs::Avx2.bit();
        match s % 7 {
            0 | 1 => runnable_with(&mut r, size, &mut b, sse),
            2..5 => runnable_with(&mut r, size, &mut b, avx),
            _ => runnable(&mut r, size, &mut b),
        }
        if s % 3 == 0 {
            settle(&mut Rng(s * 0x77_1111 + 3), &mut b);
        }
        let mut shape = if s % 4 == 0 { Shape::narrow() } else { widen(&mut Rng(s * 0x51_7cc1 + 9), &mut b) };
        if s % 5 == 0 {
            enlarge(&mut b, &mut shape);
        }
        verify_final(&b).unwrap_or_else(|e| panic!("FIRST={s}: {e:?}"));
        match try_one(&room, &mut c, &b, &shape, s) {
            Ok(e) => (0..3).for_each(|k| ends[k] += e[k]),
            Err(e) => {
                let code = std::mem::take(&mut c.asm.code);
                c = Compiler::default();
                let kind: String = e.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).take(60).collect();
                let x = bad.entry(kind).or_insert((0, usize::MAX, 0));
                x.0 += 1;
                if b.insts.len() < x.1 {
                    (x.1, x.2) = (b.insts.len(), s);
                }
                if count == 1 {
                    println!("{e}\n{shape:?}\n{}", write(&b));
                    std::fs::write("/tmp/f.bin", &code).unwrap();
                }
            }
        }
    }
    println!("returned {}, thrown {}, trapped {}", ends[0], ends[1], ends[2]);
    for (k, (n, len, seed)) in &bad {
        println!("{n:6} {k}   smallest: {len} instructions, FIRST={seed}");
    }
    assert!(bad.is_empty());
}

#[test]
fn forced_frame_chain_survives_register_pressure() {
    let room = Room::new();
    let mut c = Compiler::default();
    for seed in 1..=384 {
        let mut b = Body::default();
        let mut rng = Rng(seed * 0x9e37_79b9 + 3);
        runnable(&mut rng, 160 + seed as usize % 200, &mut b);
        let shape = widen(&mut rng, &mut b);
        let flags = b.sigs[0].flags;
        for mode in [form::FRAME_POINTER, form::NON_LEAF_FRAME_POINTER, 0] {
            b.sigs[0].flags = flags | mode;
            try_one(&room, &mut c, &b, &shape, seed).unwrap_or_else(|e| panic!("{seed} {mode}: {e}"));
        }
    }
}

/// Every size, after a call that leaves rubbish in all registers a callee may change.
#[test]
fn fills_and_copies_of_every_size() {
    let room = Room::new();
    let mut c = Compiler::default();
    for size in 0..=130i32 {
        for byte in [Some(0), Some(0xff), Some(0x5a), None] {
            let mut b = Body::default();
            let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
            b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
            let out = b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::I32)], &[arg(Ty::I64)]);
            b.begin(false, false);
            let mut put = |b: &mut Body, op, ty, x, y, c| b.push(Inst { op, ty, aux: 0, a: x, b: y, c }, 1);
            let x = put(&mut b, Op::Param, Ty::I64, Ref::NONE, Ref::NONE, 0);
            let p = put(&mut b, Op::Param, Ty::Ptr, Ref::NONE, Ref::NONE, 1);
            let (f, l) = (b.sym(Sym::Global(1)), b.add_list(&[x.0, Ref::int(7).unwrap().0]));
            let v = put(&mut b, Op::Call, Ty::I64, f, out, l);
            let n = Ref::int(size as i64).unwrap().0;
            match byte {
                Some(k) => put(&mut b, Op::Set, Ty::None, p, Ref::int(k).unwrap(), n),
                None if size > 128 => continue,
                None => {
                    let q = put(&mut b, Op::Offset, Ty::Ptr, p, Ref::int(0).unwrap(), 128);
                    put(&mut b, Op::Copy, Ty::None, q, p, n)
                }
            };
            let l = b.add_list(&[v.0]);
            put(&mut b, Op::Return, Ty::None, Ref::NONE, Ref::NONE, l);
            b.end();
            verify_final(&b).unwrap();
            try_one(&room, &mut c, &b, &Shape::narrow(), 1).unwrap_or_else(|e| panic!("{size} bytes, {byte:?}: {e}"));
        }
    }
}

/// Division, rest, multiplication and addition with constants against Rust's own, for every width: small divisors, powers of two and of ten and their
/// neighbours, and random ones; at borders, around multiples, and with the divided value needed later or not.
#[test]
fn division_and_others_by_constants() {
    let room = Room::new();
    let mut c = Compiler::default();
    let mut r = Rng(99);
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
    let mut done = 0;
    for t in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
        let bits = t.bytes() as u32 * 8;
        let mask = u64::MAX >> (64 - bits);
        let mut by: Vec<u64> = (1..100).collect();
        (0..bits).for_each(|k| by.extend([1u64 << k, (1 << k) + 1, (1u64 << k).wrapping_sub(1), (3 << k) + 1]));
        (0..20).for_each(|k| by.push(10u64.pow(k)));
        (0..150).for_each(|_| by.push(r.next(usize::MAX) as u64 >> r.next(bits as usize)));
        by.extend(by.clone().iter().map(|v| v.wrapping_neg()));
        by.iter_mut().for_each(|v| *v &= mask);
        by.sort();
        by.dedup();
        by.push(0);
        for d in by {
            let signed = |v: u64| ((v << (64 - bits)) as i64) >> (64 - bits);
            for (op, later) in [Op::UDiv, Op::URem, Op::SDiv, Op::SRem, Op::Mul, Op::Add, Op::Sub, Op::Or, Op::Xor, Op::And].into_iter().filter(|o| d != 0 || !matches!(o, Op::UDiv | Op::URem | Op::SDiv | Op::SRem)).flat_map(|o| [(o, false), (o, true)]) {
                let mut b = Body::default();
                b.add_sig(Conv::Rust, 0, &[arg(t), arg(Ty::Ptr)], &[arg(Ty::I64), arg(Ty::I64)]);
                b.begin(false, false);
                let mut put = |b: &mut Body, op, ty, x, y, c| b.push(Inst { op, ty, aux: 0, a: x, b: y, c }, 1);
                let x = put(&mut b, Op::Param, t, Ref::NONE, Ref::NONE, 0);
                put(&mut b, Op::Param, Ty::Ptr, Ref::NONE, Ref::NONE, 1);
                let y = b.int(signed(d));
                let q = put(&mut b, op, t, x, y, 0);
                let q = if t == Ty::I64 { q } else { put(&mut b, Op::ZExt, Ty::I64, q, Ref::NONE, t as u32) };
                let x = if !later { Ref::int(5).unwrap() } else if t == Ty::I64 { x } else { put(&mut b, Op::ZExt, Ty::I64, x, Ref::NONE, t as u32) };
                let l = b.add_list(&[q.0, x.0]);
                put(&mut b, Op::Return, Ty::None, Ref::NONE, Ref::NONE, l);
                b.end();
                verify_final(&b).unwrap();
                c.asm = Default::default();
                let begin = c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
                let f = room.load(&c, begin);
                let half = 1u64 << (bits - 1);
                let (e, mut xs) = (d.max(1), vec![0, 1, 2, half - 1, half, half + 1, mask, mask - 1, d, d.wrapping_sub(1), d.wrapping_add(1)]);
                xs.extend([mask / e * e, (mask / e * e).wrapping_sub(1), (half / e).wrapping_mul(e), (half / e).wrapping_mul(e).wrapping_sub(1), (half / e).wrapping_mul(e).wrapping_neg()]);
                (0..12).for_each(|_| xs.push((r.next(usize::MAX) as u64 >> r.next(bits as usize)).wrapping_mul(if r.next(2) == 0 { 1 } else { d })));
                for x in xs.into_iter().map(|x| x & mask) {
                    let (i, j) = (signed(x), signed(d));
                    if j == -1 && x == half && matches!(op, Op::SDiv | Op::SRem) {
                        continue;
                    }
                    let want = mask & match op {
                        Op::UDiv => x / d,
                        Op::URem => x % d,
                        Op::SDiv => (i / j) as u64,
                        Op::SRem => (i % j) as u64,
                        Op::Mul => x.wrapping_mul(d),
                        Op::Add => x.wrapping_add(d),
                        Op::Sub => x.wrapping_sub(d),
                        Op::Or => x | d,
                        Op::Xor => x ^ d,
                        _ => x & d,
                    };
                    let mut regs = [0xbad0_bad1_bad2_bad3u64; 22];
                    regs[0] = regs[0] & !mask | x;
                    let mut out = [9u64; 11];
                    let v = unsafe { enter(f, regs.as_ptr(), regs.as_ptr(), 0, &mut out) };
                    assert_eq!((v, out[8], out[7]), (want, if later { x } else { 5 }, 0), "{t:?} {op:?} {x:#x} by {d:#x}, later {later}");
                    done += 1;
                }
            }
        }
    }
    println!("{done} divisions");
}

/// Loops with the test at the top: 1 to 18 values go around and change places, and 0 to 4 instructions stand before the test.
#[test]
fn loops_with_the_test_at_the_top() {
    let room = Room::new();
    let mut c = Compiler::default();
    for s in 1..=20_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 5);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let none = Ref::NONE;
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let some = |b: &mut Body, r: &mut Rng, all: &mut Vec<Ref>, n: usize| {
            for _ in 0..n {
                let op = [Op::Add, Op::Sub, Op::Xor, Op::Mul, Op::And, Op::Or][r.next(6)];
                let (x, y) = (all[r.next(all.len())], if r.next(4) == 0 { Ref::int(r.next(5) as i64).unwrap() } else { all[r.next(all.len())] });
                all.push(put(b, op, Ty::I64, 0, x, y, 0));
            }
        };
        let (m, rounds) = (1 + r.next(18), r.next(6) as i64);
        b.begin(false, false);
        let mut all = vec![put(&mut b, Op::Param, Ty::I64, 0, none, none, 0)];
        put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        some(&mut b, r, &mut all, m);
        let mut l = vec![1, m as u32 + 1, Ref::int(rounds).unwrap().0];
        l.extend(all[1..=m].iter().map(|v| v.0));
        let l = b.add_list(&l);
        put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
        b.end();
        b.begin(false, false);
        let count = put(&mut b, Op::Param, Ty::I32, 0, none, none, 0);
        let mut all: Vec<Ref> = (0..m).map(|k| put(&mut b, Op::Param, Ty::I64, 0, none, none, k as u32 + 1)).collect();
        let before = r.next(5);
        some(&mut b, r, &mut all, before);
        let head = all.clone();
        let turned = r.next(2) == 0;
        let more = put(&mut b, Op::Cmp, Ty::I32, if turned { form::Cond::Eq } else { form::Cond::Ne } as u16, count, Ref::int(0).unwrap(), 0);
        let l = b.add_list(&if turned { [3, 0, 2, 0] } else { [2, 0, 3, 0] });
        put(&mut b, Op::Branch, Ty::None, 0, more, none, l);
        b.end();
        b.begin(false, false);
        let inside = r.next(8);
        some(&mut b, r, &mut all, inside);
        let less = put(&mut b, Op::Sub, Ty::I32, 0, count, Ref::int(1).unwrap(), 0);
        let mut l = vec![1, m as u32 + 1, less.0];
        l.extend((0..m).map(|_| all[r.next(all.len())].0));
        let l = b.add_list(&l);
        put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
        b.end();
        b.begin(false, false);
        let mut sum = Ref::int(1).unwrap();
        for v in head.into_iter().filter(|_| r.next(4) > 0) {
            sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
            sum = put(&mut b, Op::Add, Ty::I64, 0, sum, v, 0);
        }
        let l = b.add_list(&[sum.0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        try_one(&room, &mut c, &b, &Shape::narrow(), s).unwrap_or_else(|e| panic!("loop {s}: {e}\n{}", write(&b)));
    }
}

#[cfg(feature = "check")]
#[test]
fn zero_extension_after_a_32_bit_write() {
    use machine::follow::Mark;
    let (room, mut compiler, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    for op in [Op::Tops, Op::Clz, Op::Ctz, Op::Trunc] {
        let mut b = Body::default();
        let arg = |ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let mut put = |op, ty, a, c| b.push(Inst { op, ty, aux: 0, a, b: Ref::NONE, c }, 1);
        let x = put(Op::Param, Ty::I64, Ref::NONE, 0);
        let p = put(Op::Param, Ty::Ptr, Ref::NONE, 1);
        let value = if op == Op::Tops {
            let vector = put(Op::Load, Ty::V128, p, 0);
            put(op, Ty::I32, vector, 0)
        } else {
            let word = put(Op::Trunc, Ty::I32, x, Ty::I64 as u32);
            if op == Op::Trunc { word } else { put(op, Ty::I32, word, 0) }
        };
        let z = put(Op::ZExt, Ty::I64, value, Ty::I32 as u32);
        let Kind::Value(n) = z.kind() else { unreachable!() };
        let c = b.add_list(&[z.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, 1);
        b.end();
        verify_final(&b).unwrap();
        for seed in 0..4 {
            try_one(&room, &mut compiler, &b, &shape, seed).unwrap();
            let start = compiler.marks.iter().find(|m| m.1 == Mark::Inst(n)).unwrap().0;
            let end = compiler.marks.iter().find(|m| matches!(m.1, Mark::Def(v, _) if v == n)).unwrap().0;
            assert_eq!(start == end, op != Op::Trunc, "{op:?} seed {seed}");
        }
    }
}

#[cfg(feature = "check")]
#[test]
fn full_width_immediate_is_not_a_branch_offset() {
    let mut b = Body::default();
    b.add_sig(Conv::Rust, 0, &[], &[Arg { ty: Ty::I64, how: How::Plain, align: 0, flags: 0, size: 0 }]);
    b.begin(false, false);
    let result = b.int(i64::MAX);
    let c = b.add_list(&[result.0]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, 1);
    b.end();
    verify_final(&b).unwrap();
    let mut compiler = Compiler::default();
    compiler.tight = true;
    let unit = Unit { is_local: &|_| true };
    let begin = compiler.compile(&b, &unit).unwrap();
    let end = compiler.code_end;
    compiler.check_both(&b, &unit, begin, 0).unwrap();
    assert_eq!(compiler.code_end, end);
}

/// Steps from an address and back whose sums pass the limits of 32 bits, folded or not: what is read there, and how far it is.
#[test]
fn addresses_near_the_limits() {
    let room = Room::new();
    let mut c = Compiler::default();
    let mut bad = BTreeMap::<String, (u32, u64, String)>::new();
    for s in 1..=20_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 11);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let none = Ref::NONE;
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let mut places = vec![put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1)];
        for k in 0..r.next(4) as u32 {
            b.slots.push(form::Slot { size: form::Const::Bits(32), align: form::Const::Bits(8) });
            let q = put(&mut b, Op::SlotAddr, Ty::Ptr, 0, none, none, k);
            for at in 0..4 {
                put(&mut b, Op::Store, Ty::I64, 0, q, Ref::int(1000 * k as i64 + at + 7).unwrap(), 8 * at as u32);
            }
            places.push(q);
        }
        let small = put(&mut b, Op::And, Ty::I64, 0, x, Ref::int(1).unwrap(), 0);
        let mut sum = small;
        let far = |r: &mut Rng| -> i32 {
            match r.next(7) {
                0 => i32::MAX,
                1 => i32::MIN,
                2 => i32::MAX - 8 * r.next(6) as i32,
                3 => i32::MIN + 8 * r.next(6) as i32,
                4 => r.next(1 << 32) as i32,
                5 => 0,
                _ => 8 * r.next(9) as i32 - 32,
            }
        };
        for _ in 0..1 + r.next(4) {
            let base = places[r.next(places.len())];
            // At the end the address is base + 8 * small + 8 * k.
            let (mut q, mut at, mut turned) = (base, 0i64, 0);
            for _ in 0..1 + r.next(3) {
                let c = far(r);
                let (by, scale) = match r.next(3) {
                    0 if turned == 0 => {
                        turned = 1;
                        (small, 3)
                    }
                    1 => {
                        let v = far(r) as i64;
                        at += v << 2;
                        (b.int(v), 2)
                    }
                    _ => (Ref::int(0).unwrap(), 0),
                };
                at += c as i64;
                q = put(&mut b, Op::Offset, Ty::Ptr, scale, q, by, c as u32);
                if r.next(2) == 0 {
                    let [to, start] = [q, base].map(|v| put(&mut b, Op::Bits, Ty::I64, 0, v, none, Ty::Ptr as u32));
                    let d = put(&mut b, Op::Sub, Ty::I64, 0, to, start, 0);
                    sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                    sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, d, 0);
                }
            }
            for _ in 0..1 + r.next(3) {
                let c = far(r);
                let back = 8 * r.next(3) as i64 - at - c as i64;
                let (mut from, mut own) = (q, c);
                match i32::try_from(back) {
                    // Without a step of its own where the distance fits the access.
                    Ok(n) if r.next(2) == 0 => from = put(&mut b, Op::Offset, Ty::Ptr, 0, q, Ref::int(0).unwrap(), n as u32),
                    _ => match i32::try_from(back + c as i64) {
                        Ok(n) => own = n,
                        _ => {
                            let way = b.int(back);
                            from = put(&mut b, Op::Offset, Ty::Ptr, 0, q, way, 0);
                        }
                    },
                }
                if r.next(3) == 0 {
                    put(&mut b, Op::Store, Ty::I64, 0, from, sum, own as u32);
                }
                let v = put(&mut b, Op::Load, Ty::I64, 0, from, none, own as u32);
                sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, v, 0);
            }
        }
        let l = b.add_list(&[sum.0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        if let Err(e) = try_one(&room, &mut c, &b, &Shape::narrow(), s) {
            let kind = e.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).take(30).collect();
            let text = write(&b);
            let x = bad.entry(kind).or_insert((0, s, text.clone()));
            x.0 += 1;
            if text.len() < x.2.len() {
                (x.1, x.2) = (s, text);
            }
            c = Compiler::default();
        }
    }
    for (k, (n, s, text)) in &bad {
        println!("{n} of 20000: {k}, smallest {s}\n{text}");
    }
    assert!(bad.is_empty());
}

/// Slots without a size, or with a small one, in functions that call nothing: every address has the alignment that was asked for.
#[test]
fn slots_are_aligned() {
    let room = Room::new();
    let mut c = Compiler::default();
    for s in 1..=4_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 17);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let none = Ref::NONE;
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        // Enough values at once to need registers that must be saved.
        let held: Vec<_> = (0..[0, 3, 11, 12, 13, 14, 20][r.next(7)]).map(|k| put(&mut b, Op::Load, Ty::I64, 0, p, none, 8 * (k % 4))).collect();
        let mut sum = x;
        for k in 0..1 + r.next(3) as u32 {
            let align = 1u64 << r.next(17);
            let size = if r.next(3) == 0 { r.next(40) as u64 } else { 0 };
            b.slots.push(form::Slot { size: form::Const::Bits(size as _), align: form::Const::Bits(align as _) });
            let q = put(&mut b, Op::SlotAddr, Ty::Ptr, 0, none, none, k);
            let q = put(&mut b, Op::Bits, Ty::I64, 0, q, none, Ty::Ptr as u32);
            let q = put(&mut b, Op::And, Ty::I64, 0, q, Ref::int(align as i64 - 1).unwrap(), 0);
            sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(1000).unwrap(), 0);
            sum = put(&mut b, Op::Add, Ty::I64, 0, sum, q, 0);
        }
        for v in held {
            sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
            sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, v, 0);
        }
        let l = b.add_list(&[sum.0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        try_one(&room, &mut c, &b, &Shape::narrow(), s).unwrap_or_else(|e| panic!("{s}: {e}\n{}", write(&b)));
    }
}

/// Cases of every width, close together or far apart, with holes, around zero and at the ends; several lead to the same block with
/// other arguments.
#[test]
fn switches() {
    let room = Room::new();
    let mut c = Compiler::default();
    let mut tables = 0;
    for s in 1..=40_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 13);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let none = Ref::NONE;
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
        let mask = u64::MAX >> (64 - 8 * ty.bytes());
        let width = 1usize << (1 + r.next(7));
        let start = match r.next(5) {
            0 => 0,
            1 => 0u64.wrapping_sub(r.next(width) as u64),
            2 => (mask / 2 + 1).wrapping_sub(r.next(width) as u64),
            3 => r.next(200) as u64,
            _ => r.next(usize::MAX) as u64,
        };
        let holes = r.next(5);
        let mut values: Vec<u64> = (0..width as u64).filter(|_| holes == 0 || r.next(holes + 1) > 0 || r.next(9) == 0).map(|v| start.wrapping_add(v) & mask).collect();
        if r.next(3) == 0 {
            (0..r.next(8)).for_each(|_| values.push(r.next(usize::MAX) as u64 & mask));
        }
        values.sort_unstable();
        values.dedup();
        for k in (1..values.len()).rev() {
            values.swap(k, r.next(k + 1));
        }
        // Mostly in the row or right beside it.
        let from = b.int(start.wrapping_sub(2) as i64);
        let near = put(&mut b, Op::And, Ty::I64, 0, x, Ref::int(2 * width as i64 - 1).unwrap(), 0);
        let v = put(&mut b, Op::Add, Ty::I64, 0, near, from, 0);
        let v = if ty == Ty::I64 { v } else { put(&mut b, Op::Trunc, ty, 0, v, none, Ty::I64 as u32) };
        let mut live = vec![x];
        for _ in 0..r.next(20) {
            let y = live[r.next(live.len())];
            live.push(put(&mut b, Op::Mul, Ty::I64, 0, y, Ref::int(2 * r.next(50) as i64 + 3).unwrap(), 0));
        }
        let blocks = 1 + r.next(12) as u32;
        let mut l = vec![];
        for k in 0..=values.len() {
            if k > 0 {
                let v = values[k - 1];
                l.push(b.int((v << (64 - 8 * ty.bytes())) as i64 >> (64 - 8 * ty.bytes())).0);
            }
            l.extend([1 + r.next(blocks as usize) as u32, 2]);
            for _ in 0..2 {
                l.push(if r.next(2) == 0 { live[r.next(live.len())] } else { Ref::int(r.next(1000) as i64).unwrap() }.0);
            }
        }
        let l = b.add_list(&l);
        put(&mut b, Op::Switch, ty, 0, v, none, l);
        b.end();
        for k in 0..blocks {
            b.begin(false, false);
            let p = [0, 1].map(|k| put(&mut b, Op::Param, Ty::I64, 0, none, none, k));
            let mut sum = put(&mut b, Op::Mul, Ty::I64, 0, p[0], Ref::int(31 + k as i64).unwrap(), 0);
            for v in [p[1], live[r.next(live.len())]] {
                sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, v, 0);
            }
            let l = b.add_list(&[sum.0]);
            put(&mut b, Op::Return, Ty::None, 0, none, none, l);
            b.end();
        }
        // Blocks that no case leads to are not allowed to be missing, only to be useless.
        verify_final(&b).unwrap_or_else(|e| panic!("{s}: {e:?}"));
        try_one(&room, &mut c, &b, &Shape::narrow(), s).unwrap_or_else(|e| panic!("switch {s}: {e}\n{}", write(&b)));
        tables += c.asm.code.windows(3).any(|w| w == [0x41, 0xff, 0xe3]) as u32;
    }
    println!("{tables} of 40000 with a table");
    assert!(tables > 10_000);
}

/// Arms of a table that do nothing, or end in the same stores as others: what leads to the jump behind a tail that is gone must not run
/// the one that stays.
#[test]
fn tables_and_equal_tails() {
    let room = Room::new();
    let mut c = Compiler::default();
    let (mut tables, mut merged) = (0, 0);
    for s in 1..=40_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 77);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let none = Ref::NONE;
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        let cases = 4 + r.next(12);
        let near = put(&mut b, Op::And, Ty::I64, 0, x, Ref::int(15).unwrap(), 0);
        let (arms, joins) = (2 + r.next(7) as u32, 1 + r.next(3) as u32);
        let mut l = vec![1 + r.next(arms as usize) as u32, 0];
        for k in 0..cases {
            l.extend([Ref::int(k as i64).unwrap().0, 1 + r.next(arms as usize) as u32, 0]);
        }
        let l = b.add_list(&l);
        put(&mut b, Op::Switch, Ty::I64, 0, near, none, l);
        b.end();
        for k in 1..=arms {
            b.begin(r.next(6) == 0, false);
            if r.next(3) > 0 {
                let own = b.int(1000 + k as i64);
                if r.next(2) == 0 {
                    put(&mut b, Op::Store, Ty::I64, 0, p, own, 32);
                }
                let tail = r.next(2) as i64;
                for at in r.next(2)..3 {
                    put(&mut b, Op::Store, Ty::I64, 0, p, Ref::int(5 + tail + at as i64).unwrap(), 8 * at as u32);
                }
            }
            // On to another arm that comes later, or out.
            let to = if k < arms && r.next(2) == 0 { k + 1 + r.next((arms - k) as usize) as u32 } else { 1 + arms + r.next(joins as usize) as u32 };
            let l = b.add_list(&[to, 0]);
            put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
            b.end();
        }
        for k in 0..joins {
            b.begin(false, false);
            let v = put(&mut b, Op::Load, Ty::I64, 0, p, none, 0);
            let v = put(&mut b, Op::Add, Ty::I64, 0, v, Ref::int(100 * k as i64).unwrap(), 0);
            let l = b.add_list(&[v.0]);
            put(&mut b, Op::Return, Ty::None, 0, none, none, l);
            b.end();
        }
        if verify_final(&b).is_err() {
            continue;
        }
        try_one(&room, &mut c, &b, &Shape::narrow(), s).unwrap_or_else(|e| panic!("tails {s}: {e}\n{}", write(&b)));
        let table = c.asm.code.windows(3).any(|w| w == [0x41, 0xff, 0xe3]);
        tables += table as u32;
        if table && c.tight {
            let size = c.asm.code.len();
            c.loose_tails = true;
            c.asm = Default::default();
            c.compile(&b, &Unit { is_local: &|_| s % 2 == 0 }).unwrap();
            c.loose_tails = false;
            merged += (c.asm.code.len() > size) as u32;
        }
    }
    println!("{tables} with a table, {merged} with merged tails too");
    assert!(tables > 10_000 && merged > 2_000);
}

/// Jump tables whose arms end in the same stores and go to the same few places, some through blocks that only jump on: whoever
/// lands on a jump must get to where it leads, also when the stores in front of it went to another copy.
#[test]
fn switches_with_equal_ends() {
    let (room, mut c, mut bad, mut tables) = (Room::new(), Compiler::default(), vec![], 0);
    for s in 1..=40_000u64 {
        let r = &mut Rng(s * 0x9e37_79b9 + 31);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let (none, int) = (Ref::NONE, |v: usize| Ref::int(v as i64).unwrap());
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let (arms, joins) = (4 + r.next(9), 1 + r.next(3));
        let last = 1 + arms + joins;
        // What the arms share: a few rows of stores, of which each arm takes an end.
        let row = |r: &mut Rng| (0..2 + r.next(4)).map(|_| (8 * r.next(16) as u32, int(r.next(1000)))).collect::<Vec<_>>();
        let ends = [row(r), row(r)];
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        let width = 8usize << r.next(2);
        let v = put(&mut b, Op::And, Ty::I64, 0, x, int(width - 1), 0);
        let mut l = vec![1 + r.next(arms) as u32, 0];
        for k in 0..width - r.next(3) {
            // Sometimes straight to the first join.
            let targets = arms + (r.next(3) == 0) as usize;
            l.extend([int(k).0, 1 + r.next(targets) as u32, 0]);
        }
        let l = b.add_list(&l);
        put(&mut b, Op::Switch, Ty::I64, 0, v, none, l);
        b.end();
        for k in 1..last {
            b.begin(false, false);
            let is_join = k > arms;
            if r.next(4) > 0 || is_join {
                for _ in 0..r.next(3) {
                    let (at, v) = (8 * r.next(16) as u32, if r.next(2) == 0 { x } else { int(r.next(1000)) });
                    put(&mut b, Op::Store, Ty::I64, 0, p, v, at);
                }
                let end = &ends[(r.next(4) == 0) as usize];
                let from = if is_join { end.len() } else { r.next(end.len()) };
                for &(at, v) in &end[from..] {
                    put(&mut b, Op::Store, Ty::I64, 0, p, v, at);
                }
            }
            // Mostly on to one of the joins, else through the next arm, which may do nothing.
            let to = if is_join { last } else if r.next(3) == 0 { k + 1 } else { 1 + arms + r.next(joins) };
            let l = b.add_list(&[to as u32, 0]);
            put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
            b.end();
        }
        b.begin(false, false);
        let l = b.add_list(&[x.0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{s}: {e:?}\n{}", write(&b)));
        // Several inputs, since each takes one arm.
        if let Err(e) = (0..4).try_for_each(|n| try_one(&room, &mut c, &b, &Shape::narrow(), 4 * (s + 1_000_003 * n)).map(|_| ())) {
            bad.push(format!("{s}: {e}\n{}", write(&b)));
            c = Compiler::default();
        }
        tables += c.asm.code.windows(3).any(|w| w == [0x41, 0xff, 0xe3]) as u32;
    }
    println!("{tables} of 40000 with a table, {} wrong", bad.len());
    assert!(bad.is_empty() && tables > 10_000, "{}", bad[..bad.len().min(2)].join("\n"));
}

/// Every instruction of the form's list with its numbers, without AVX, with it, and with 32 bytes: both operands new, either one still
/// needed, and twice the same.
#[test]
fn listed_vector_instructions_do_what_the_form_says() {
    use form::vector::{LIST, Shape as Form, number};
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let (mut count, mut bad) = (0, vec![]);
    let sse = [Needs::Ssse3, Needs::Sse41, Needs::Aes, Needs::Clmul, Needs::Sha].iter().fold(0, |a, n| a | n.bit());
    for (k, v, wide, avx) in LIST.iter().enumerate().flat_map(|(k, v)| [(k, v, false, false), (k, v, false, true), (k, v, true, true)]) {
        let all = if avx { sse | Needs::Avx.bit() | Needs::Avx2.bit() } else { sse };
        let only = match v.shape { Form::Take | Form::Shrink => Some(false), Form::Put | Form::Cross => Some(true), _ if v.needs == Needs::Aes || v.needs == Needs::Clmul => Some(false), _ => None };
        if v.map == 0 || v.needs >= Needs::Avx && !avx || only.is_some_and(|o| o != wide) {
            continue;
        }
        let long = if wide { Ty::V256 } else { Ty::V128 };
        let numbers: Vec<u32> = match v.shape {
            Form::Test(_) => vec![long as u32],
            _ if !v.number => vec![0],
            _ if v.name.starts_with("cmpp") => (0..8).collect(),
            _ if v.name.starts_with("round") => (0..4).collect(),
            _ if v.name == "shufpd" && wide => vec![0, 5, 10, 15],
            _ => vec![0, 1, 2, 3, 4, 5, 7, 8, 9, 14, 15, 16, 17, 27, 31, 32, 33, 63, 64, 78, 127, 128, 177, 216, 238, 255],
        };
        let result = if let Form::Test(_) = v.shape { Ty::I32 } else { long };
        for number_byte in numbers {
            let (first, second) = v.operands(result, number_byte);
            let (two, second) = (second != Ty::None, if second == Ty::None { first } else { second });
            for way in 0..if two { 5 } else { 2 } {
                let mut b = Body::default();
                b.needs = all;
                let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
                b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
                b.begin(false, false);
                let mut put = |op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
                let x = put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
                let p = put(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
                let mut one = put(Op::Load, first, 0, p, Ref::NONE, 16);
                let mut other = put(Op::Load, second, 0, p, Ref::NONE, 40);
                let mut vec = |name: &str, ty: Ty, x: Ref, y: Ref, c: u32| put(Op::Vec, ty, number(name), x, y, c);
                if v.is_float() && !v.name.starts_with("cvtdq") {
                    let double = v.name.ends_with("pd") && !v.name.starts_with("cvtps") || v.name.contains("tpd2") || v.name.contains("cvtpd");
                    let (cvt, div) = if double { ("cvtdq2pd", "divpd") } else { ("cvtdq2ps", "divps") };
                    if first == Ty::V256 && double {
                        (one, other) = (vec("vextracti128", Ty::V128, one, one, 1), vec("vextracti128", Ty::V128, other, other, 0));
                    }
                    let (f, g) = (vec(cvt, first, one, one, 0), vec(cvt, first, other, other, 0));
                    (one, other) = (vec(div, first, f, g, 0), g);
                }
                if v.shape == Form::Shift && way < 4 {
                    other = vec("psrlq", Ty::V128, other, other, 58);
                }
                let y = if !two || way == 3 && first == second { one } else { other };
                let made = put(Op::Vec, result, k as u16, one, y, number_byte);
                put(Op::Store, result, 0, p, made, 96);
                if way == 1 {
                    put(Op::Store, first, 0, p, one, 128);
                } else if way == 2 {
                    put(Op::Store, second, 0, p, other, 128);
                }
                let l = b.add_list(&[x.0]);
                b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
                b.end();
                verify_final(&b).unwrap_or_else(|e| panic!("{} {number_byte}: {e:?}", v.name));
                for s in 0..8 {
                    count += 1;
                    if let Err(e) = try_one(&room, &mut c, &b, &shape, 4 * k as u64 + s) {
                        bad.push(format!("{} {result:?} {avx} {number_byte} way {way}: {e}", v.name));
                        c = Compiler::default();
                        break;
                    }
                }
            }
        }
    }
    println!("{count} bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// One value in every lane, from a register and as a constant, and comparisons of lanes: every width, with 16 bytes and with 32.
#[test]
fn lanes_of_every_width() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    let (one, two) = (Needs::Avx.bit(), Needs::Avx.bit() | Needs::Avx2.bit());
    let kinds = [(Ty::V128, 0), (Ty::V128, one), (Ty::V128, two), (Ty::V256, one), (Ty::V256, two)];
    let mut count = 0;
    for ((ty, needs), lane) in kinds.into_iter().flat_map(|w| [Ty::I8, Ty::I16, Ty::I32, Ty::I64].map(|l| (w, l))) {
        for what in 0..17 {
            if (10..14).contains(&what) && (lane == Ty::I64 && ty == Ty::V128 || needs == one && ty == Ty::V256) {
                continue;
            }
            let mut b = Body::default();
            b.needs = needs;
            count += 1;
            let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
            b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
            b.begin(false, false);
            let known = [0, -1, 1, 0x80, 0x7fff, i64::MIN, 0x0123_4567_89ab_cdef, 1 << 31, 0xffff_ffff][what.min(8)];
            let known = b.int(match lane { Ty::I8 => known as i8 as i64, Ty::I16 => known as i16 as i64, Ty::I32 => known as i32 as i64, _ => known });
            let mut put = |op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
            let x = put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
            let p = put(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
            let l = put(Op::Load, lane, 0, p, Ref::NONE, 16);
            let made = match what {
                0..9 => put(Op::Splat, ty, 0, known, Ref::NONE, lane as u32),
                9 => put(Op::Splat, ty, 0, l, Ref::NONE, lane as u32),
                14.. => {
                    let (one, two) = (put(Op::Load, ty, 0, p, Ref::NONE, 16), put(Op::Load, ty, 0, p, Ref::NONE, 40));
                    put([Op::And, Op::Or, Op::Xor][what - 14], ty, 0, one, two, 0)
                }
                _ => {
                    let (one, two) = (put(Op::Load, ty, 0, p, Ref::NONE, 16), put(Op::Splat, ty, 0, l, Ref::NONE, lane as u32));
                    let cond = if what % 2 == 0 { form::Cond::Eq } else { form::Cond::SGt };
                    let (one, two) = if what < 12 { (one, two) } else { (two, one) };
                    put(Op::LaneCmp, ty, cond as u16, one, two, lane as u32)
                }
            };
            put(Op::Store, ty, 0, p, made, 96);
            let l = b.add_list(&[x.0]);
            b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
            b.end();
            verify_final(&b).unwrap_or_else(|e| panic!("{lane:?} {what}: {e:?}"));
            for s in 0..8 {
                if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                    bad.push(format!("{ty:?} of {lane:?}, needs {needs:x}, {what}: {e}"));
                    c = Compiler::default();
                    break;
                }
            }
        }
    }
    println!("{count} bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// More vectors at once than there are registers, across calls and in circles around a loop, so that they go to the frame and come back.
#[test]
fn many_vectors_live() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let two = Needs::Avx.bit() | Needs::Avx2.bit();
    let (mut count, mut bad) = (0, vec![]);
    for (ty, needs) in [(Ty::V128, 0), (Ty::V128, two), (Ty::V256, two)] {
        for (n, turn, calls, rounds) in [2, 7, 13, 14, 15, 16, 17, 20, 30].into_iter().flat_map(|n| (0..4).flat_map(move |t| (0..3).flat_map(move |c| [1, 2, 5].map(|r| (n, t, c, r))))) {
            let mut b = Body::default();
            b.needs = needs;
            let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
            b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
            let out = b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::I32)], &[arg(Ty::I64)]);
            let i = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
            let (none, add) = (Ref::NONE, form::vector::number("paddb"));
            b.begin(false, false);
            let x = b.push(i(Op::Param, Ty::I64, 0, none, none, 0), 1);
            let p = b.push(i(Op::Param, Ty::Ptr, 0, none, none, 1), 1);
            let mut l = vec![1, n as u32 + 1];
            for k in 0..n {
                l.push(b.push(i(Op::Load, ty, 0, p, none, (k * 8 % 224) as u32), 1).0);
            }
            l.push(Ref::int(rounds).unwrap().0);
            let l = b.add_list(&l);
            b.push(i(Op::Jump, Ty::None, 0, none, none, l), 1);
            b.end();
            b.begin(false, false);
            let v: Vec<Ref> = (0..n).map(|k| b.push(i(Op::Param, ty, 0, none, none, k as u32), 1)).collect();
            let left = b.push(i(Op::Param, Ty::I32, 0, none, none, n as u32), 1);
            let first = b.push(i(Op::Vec, ty, add, v[0], v[n - 1], 0), 1);
            for k in 0..calls {
                let (f, l) = (b.sym(Sym::Global(k)), b.add_list(&[x.0, left.0]));
                b.push(i(Op::Call, Ty::I64, 0, f, out, l), 1);
            }
            let less = b.push(i(Op::Sub, Ty::I32, 0, left, Ref::int(1).unwrap(), 0), 1);
            let more = b.push(i(Op::Cmp, Ty::I32, form::Cond::Ne as u16, less, Ref::int(0).unwrap(), 0), 1);
            let mut next: Vec<u32> = v.iter().map(|v| v.0).collect();
            match turn {
                0 => next.rotate_left(1),
                1 => next.chunks_mut(2).for_each(|c| c.reverse()),
                2 => next.reverse(),
                _ => next.rotate_right(n / 2),
            }
            next[n / 2] = first.0;
            let mut l = vec![1, n as u32 + 1];
            l.extend(&next);
            l.extend([less.0, 2, n as u32]);
            l.extend(next.iter().rev());
            let l = b.add_list(&l);
            b.push(i(Op::Branch, Ty::None, 0, more, none, l), 1);
            b.end();
            b.begin(false, false);
            let v: Vec<Ref> = (0..n).map(|k| b.push(i(Op::Param, ty, 0, none, none, k as u32), 1)).collect();
            let mut sum = v[0];
            for &v in &v[1..] {
                let twice = b.push(i(Op::Vec, ty, add, sum, sum, 0), 1);
                sum = b.push(i(Op::Xor, ty, 0, twice, v, 0), 1);
            }
            b.push(i(Op::Store, ty, 0, p, sum, 96), 1);
            b.push(i(Op::Store, ty, 0, p, v[n / 2], 160), 1);
            let l = b.add_list(&[x.0]);
            b.push(i(Op::Return, Ty::None, 0, none, none, l), 1);
            b.end();
            verify_final(&b).unwrap_or_else(|e| panic!("{ty:?} {n} {turn}: {e:?}"));
            for s in 0..4 {
                count += 1;
                if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                    bad.push(format!("{ty:?}, {needs:x}: {n} live, turn {turn}, {calls} calls, {rounds} rounds: {e}"));
                    c = Compiler::default();
                    break;
                }
            }
        }
    }
    println!("{count} bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// Numbers of several words: each addition takes the carry of the one before, straight from the flags where that is allowed.
#[test]
fn carries_in_a_row() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..12_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        c.tight = seed % 4 != 0;
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let t = [Ty::I64, Ty::I64, Ty::I64, Ty::I32, Ty::I16, Ty::I8][r.next(6) as usize];
        let known = [0, -1, 1, 0x7f, 0x1234_5678_9abc_def0].map(|v: i64| {
            b.int(match t { Ty::I8 => v as i8 as i64, Ty::I16 => v as i16 as i64, Ty::I32 => v as i32 as i64, _ => v })
        });
        let mut put = |op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let x = put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let mut have: Vec<Ref> = (0..[2, 6, 17][r.next(3) as usize]).map(|k| put(Op::Load, t, 0, p, Ref::NONE, 8 + 8 * (k % 11))).collect();
        let mut carry = Ref::NONE;
        let mut out = vec![];
        for step in 0..2 + r.next(6) {
            let mut pick = |r: &mut Rng| if r.next(3) == 0 { known[r.next(5) as usize] } else { have[r.next(have.len() as _) as usize] };
            let (one, two) = (pick(&mut r), pick(&mut r));
            let first = step == 0 || r.next(8) == 0;
            let v = if first {
                put([Op::AddO, Op::SubO, Op::AddO, Op::MulO][r.next(4) as usize], t, (r.next(5) == 0) as u16, one, two, 0)
            } else {
                put(if r.next(2) == 0 { Op::AddC } else { Op::SubB }, t, 0, one, two, carry.0)
            };
            carry = put(Op::Second, Ty::I8, 0, v, Ref::NONE, 0);
            have.push(v);
            out.push((v, t));
            if r.next(5) == 0 {
                // A second reader of the carry.
                out.push((carry, Ty::I8));
            }
            if r.next(5) == 0 {
                // Something else that leaves the flags changed.
                have.push(put(Op::Xor, t, 0, v, one, 0));
            }
        }
        out.push((carry, Ty::I8));
        for (k, (v, t)) in out.into_iter().enumerate() {
            put(Op::Store, t, 0, p, v, 8 * k as u32);
        }
        let l = b.add_list(&[x.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}"));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("12000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// Comparisons that are read as numbers and as conditions, with all kinds of instructions between that keep or lose the flags.
#[test]
fn flags_that_stay() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..20_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        c.tight = seed % 8 != 0;
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let known = [0, 1, -1, 0x55].map(|v: i64| b.int(v));
        macro_rules! put {
            ($op:expr, $ty:expr, $aux:expr, $a:expr, $b:expr, $c:expr) => {{
                let i = Inst { op: $op, ty: $ty, aux: $aux, a: $a, b: $b, c: $c };
                b.push(i, 1)
            }};
        }
        let x = put!(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put!(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let mut have: Vec<Ref> = (0..[2, 5, 16][r.next(3)]).map(|k| put!(Op::Load, Ty::I64, 0, p, Ref::NONE, 8 + 8 * (k % 11))).collect();
        let mut conds: Vec<Ref> = vec![];
        for _ in 0..4 + r.next(14) {
            let mut pick = |r: &mut Rng| if r.next(5) == 0 { known[r.next(4)] } else { have[have.len() - 1 - r.next(have.len().min(6))] };
            let (one, two) = (pick(&mut r), pick(&mut r));
            let v = match r.next(18) {
                13 if !conds.is_empty() => {
                    let c = conds[conds.len() - 1 - r.next(conds.len().min(3))];
                    let d = conds[r.next(conds.len())];
                    let (x, y) = if r.next(2) == 0 { (c, d) } else { (d, c) };
                    let v = put!(Op::Select, Ty::I8, 0, c, x, y.0);
                    put!(Op::ZExt, Ty::I64, 0, v, Ref::NONE, Ty::I8 as u32)
                }
                13..18 if !conds.is_empty() && r.next(5) < 3 => {
                    let c = conds[conds.len() - 1 - r.next(conds.len().min(3))];
                    let ty = [Ty::I64, Ty::I64, Ty::I32][r.next(3)];
                    let (one, two) = if ty == Ty::I64 { (one, two) } else { (put!(Op::Trunc, ty, 0, one, Ref::NONE, Ty::I64 as u32), two) };
                    let z = put!(Op::ZExt, ty, 0, c, Ref::NONE, Ty::I8 as u32);
                    let (op, x, y) = [(Op::Add, one, z), (Op::Add, z, one), (Op::Sub, one, z), (Op::Sub, z, one)][r.next(4)];
                    if r.next(6) == 0 {
                        have.push(put!(Op::Add, Ty::I64, 0, two, two, 0));
                    }
                    let v = put!(op, ty, 0, x, y, 0);
                    if ty == Ty::I64 { v } else { put!(Op::ZExt, Ty::I64, 0, v, Ref::NONE, Ty::I32 as u32) }
                }
                13..18 => {
                    let y = if r.next(2) == 0 { put!(Op::Shl, Ty::I64, 0, one, Ref::int(r.next(5) as i64).unwrap(), 0) } else { put!(Op::Mul, Ty::I64, 0, one, Ref::int([2, 3, 6, 10, 12, 14, 18, 20, 36, 40, 72, 80, -10][r.next(13)]).unwrap(), 0) };
                    if r.next(3) == 0 {
                        have.push(put!(Op::Add, Ty::I64, 0, two, one, 0));
                    }
                    if r.next(2) == 0 { put!(Op::Add, Ty::I64, 0, two, y, 0) } else { put!(Op::Add, Ty::I64, 0, y, two, 0) }
                }
                0..3 => {
                    let one = have[r.next(have.len())];
                    let c = put!(Op::Cmp, Ty::I64, r.next(10) as u16, one, two, 0);
                    conds.push(c);
                    // Stored at once, the answer is needed in any case.
                    if r.next(3) == 0 {
                        put!(Op::Store, Ty::I8, 0, p, c, 90 + conds.len() as u32 % 6);
                    }
                    continue;
                }
                3 => put!(Op::Offset, Ty::Ptr, 3, p, Ref::int(1).unwrap(), 8),
                4 => put!(Op::Shl, Ty::I64, 0, one, Ref::int(3).unwrap(), 0),
                5 => put!(Op::Add, Ty::I64, 0, one, two, 0),
                6 => {
                    let v = put!(Op::AddO, Ty::I64, r.next(2) as u16, one, two, 0);
                    conds.push(put!(Op::Second, Ty::I8, 0, v, Ref::NONE, 0));
                    v
                }
                7 => put!(Op::Mul, Ty::I64, 0, one, two, 0),
                8 => put!(Op::Load, Ty::I64, 0, p, Ref::NONE, 8 * r.next(12) as u32),
                9 => {
                    put!(Op::Store, Ty::I64, 0, p, one, 8 * r.next(11) as u32);
                    continue;
                }
                _ if conds.is_empty() => continue,
                _ => put!(Op::Select, Ty::I64, 0, conds[conds.len() - 1 - r.next(conds.len().min(3))], one, two.0),
            };
            if b.insts[b.insts.len() - 1].ty != Ty::Ptr {
                have.push(v);
            }
        }
        let k = have.len();
        for (n, &v) in have[k - k.min(6)..].iter().enumerate() {
            put!(Op::Store, Ty::I64, 0, p, v, 100 + 8 * n as u32);
        }
        let l = b.add_list(&[x.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}"));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("20000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// Pairs of 16 bytes that `late` makes into 32, before and after it.
#[test]
fn halves_and_whole() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let (mut bad, mut joins) = (vec![], 0);
    let (mut spare, mut late) = (Body::default(), form::late::Late::new(true));
    let number = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (first, count) = (number("FIRST", 0), number("COUNT", 12_000));
    for seed in first..first + count {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        halves(&mut r, 8 + seed as usize % 120, &mut b);
        let shifts = b.insts.iter().any(|i| i.op == Op::Vec && form::vector::LIST[i.aux as usize].map == 0);
        for after in [false, true] {
            if after {
                late.run(&mut b, &mut spare);
                let put = form::vector::number("vinserti128");
                for k in 0..b.insts.len() {
                    let (i, Kind::Value(low)) = (b.insts[k], b.insts[k].a.kind()) else { continue };
                    let low = b.insts[low as usize];
                    if [i, low].map(|i| (i.op, i.ty, i.aux, i.c)) == [1, 0].map(|c| (Op::Vec, Ty::V256, put, c)) {
                        b.insts[k] = Inst { op: Op::Join, aux: 0, a: low.b, c: 0, ..i };
                    }
                }
                verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}"));
                joins += b.insts.iter().filter(|i| i.op == Op::Join && i.ty == Ty::V256).count();
            }
            for s in 0..4 {
                match try_one(&room, &mut c, &b, &shape, s + 4 * (seed % 2)) {
                    Err(e) if !after && shifts && e.contains("no processor") => {}
                    Ok(_) => continue,
                    Err(e) => bad.push(format!("{seed} after {after}: {e}")),
                }
                c = Compiler::default();
                break;
            }
        }
    }
    println!("{count} bodies, {joins} joins, {} wrong", bad.len());
    assert!(joins as u64 > count / 10 && bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// Copies and fills whose addresses are steps from others, with an index or without, read once or twice, overlapping or not.
#[test]
fn copies_at_offsets() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..12_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let int = |v: usize| Ref::int(v as i64).unwrap();
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let x = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let small = put(&mut b, Op::And, Ty::I64, 0, x, int(7), 0);
        let mut steps = [vec![], vec![]];
        for _ in 0..1 + r.next(6) {
            let mut step = |r: &mut Rng, b: &mut Body, side: usize| {
                if !steps[side].is_empty() && r.next(3) == 0 {
                    return steps[side][r.next(steps[side].len())];
                }
                let by = if r.next(2) == 0 { small } else { int(r.next(8)) };
                let q = put(b, Op::Offset, Ty::Ptr, r.next(4) as u16, p, by, (128 * side + r.next(9)) as u32);
                steps[side].push(q);
                q
            };
            let size = [1, 2, 3, 4, 7, 8, 8, 8, 12, 16, 16, 17, 24, 32, 48, 63, 64, 0][r.next(18)];
            if r.next(4) == 0 {
                let q = step(&mut r, &mut b, 1);
                put(&mut b, Op::Set, Ty::None, 0, q, int(r.next(256)), int(size).0);
                continue;
            }
            let over = r.next(3) == 0;
            let from = step(&mut r, &mut b, 0);
            let to = step(&mut r, &mut b, !over as usize);
            put(&mut b, Op::Copy, Ty::None, if over { form::Mem::OVERLAP } else { 0 }, to, from, int(size).0);
            if r.next(4) == 0 {
                let v = put(&mut b, Op::Load, Ty::I64, 0, to, Ref::NONE, 0);
                put(&mut b, Op::Store, Ty::I64, 0, p, v, 248);
            }
        }
        let l = b.add_list(&[x.0]);
        put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}"));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("12000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// A branch on what directly stands before it: the carry of an addition or subtraction with carry, or whether an exchange took place.
#[test]
fn branches_on_second_results() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let (mut bad, mut kinds) = (vec![], [0; 4]);
    for seed in 0..12_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let t = [Ty::I64, Ty::I32, Ty::I16, Ty::I8][r.next(4)];
        let known = [0, 1, -1].map(|v: i64| b.int(v));
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let x = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let v: Vec<Ref> = (0..[4, 4, 16][r.next(3)]).map(|k| put(&mut b, Op::Load, t, 0, p, Ref::NONE, 8 * k)).collect();
        let mut pick = |r: &mut Rng| if r.next(4) == 0 { known[r.next(3)] } else { v[r.next(v.len())] };
        let kind = r.next(4);
        kinds[kind] += 1;
        let made = if kind < 2 {
            let (one, two) = ([Op::AddO, Op::SubO][kind], [Op::AddC, Op::SubB][kind]);
            let (a, y) = (v[r.next(v.len())], pick(&mut r));
            let m = put(&mut b, one, t, 0, a, y, 0);
            let carry = put(&mut b, Op::Second, Ty::I8, 0, m, Ref::NONE, 0);
            put(&mut b, Op::Store, t, 0, p, m, 200);
            let (a, y) = (v[r.next(v.len())], pick(&mut r));
            put(&mut b, two, t, 0, a, y, carry.0)
        } else {
            // What it expects is there half of the time.
            let k = r.next(v.len());
            let want = if r.next(2) == 0 { v[k] } else { pick(&mut r) };
            let new = v[r.next(v.len())];
            let aux = form::order::SEQ_CST | form::order::SEQ_CST << form::Atomic::FAILURE;
            put(&mut b, Op::CmpXchg, t, aux, p, want, new.0)
        };
        if kind >= 2 {
            let at = b.insts.len() - 1;
            let k = r.next(4) as i64;
            let q = Inst { op: Op::Offset, ty: Ty::Ptr, aux: 0, a: p, b: Ref::int(0).unwrap(), c: 8 * k as u32 };
            let exchange = b.insts[at];
            b.insts[at] = q;
            b.push(Inst { a: Ref::value(at as u32), ..exchange }, 1);
        }
        let made = if kind >= 2 { Ref::value(b.insts.len() as u32 - 1) } else { made };
        let second = put(&mut b, Op::Second, Ty::I8, 0, made, Ref::NONE, 0);
        let again = r.next(4) == 0;
        let given = if again { second } else { known[r.next(2)] };
        let l = b.add_list(&[1, 2, made.0, given.0, 2, 2, v[0].0, given.0]);
        put(&mut b, Op::Branch, Ty::None, 0, second, Ref::NONE, l);
        b.end();
        for k in 0..2u32 {
            b.begin(false, false);
            let m = put(&mut b, Op::Param, t, 0, Ref::NONE, Ref::NONE, 0);
            let g = put(&mut b, Op::Param, Ty::I8, 0, Ref::NONE, Ref::NONE, 1);
            put(&mut b, Op::Store, t, 0, p, m, 208 + 8 * k);
            put(&mut b, Op::Store, Ty::I8, 0, p, g, 224);
            put(&mut b, Op::Store, Ty::I8, 0, p, Ref::int(3 + k as i64).unwrap(), 225);
            let l = b.add_list(&[x.0]);
            put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
            b.end();
        }
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("12000 bodies {kinds:?}, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// `x | y << k`: an addition only where the two have no bit in common.
#[test]
fn separate_bits() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..12_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let (t, bits) = [(Ty::I64, 64), (Ty::I32, 32)][r.next(2)];
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let x = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        for at in 0..4u32 {
            let k = 1 + r.next(3);
            let low = [0x5555_5555_5555_5555u64, 0x3333_3333_3333_3333, 0x0f0f_0f0f_0f0f_0f0f, (1 << r.next(20)) - 1, r.0][r.next(5)];
            let mut part = |b: &mut Body, r: &mut Rng, wanted: u64| {
                let from = 8 * r.next(6) as u32;
                match r.next(6) {
                    0 => {
                        let small = [Ty::I8, Ty::I16][r.next(2)];
                        let v = put(b, Op::Load, small, 0, p, Ref::NONE, from);
                        put(b, Op::ZExt, t, 0, v, Ref::NONE, small as u32)
                    }
                    1 => {
                        let v = put(b, Op::Load, t, 0, p, Ref::NONE, from);
                        let by = b.int(bits - 1 - r.next(8) as i64);
                        put(b, Op::LShr, t, 0, v, by, 0)
                    }
                    2 => put(b, Op::Load, t, 0, p, Ref::NONE, from),
                    n => {
                        let v = put(b, Op::Load, t, 0, p, Ref::NONE, from);
                        let cut = wanted & (u64::MAX >> (64 - bits));
                        let m = b.int(if bits == 32 { cut as u32 as i32 as i64 } else { cut as i64 });
                        let v = put(b, Op::And, t, 0, v, m, 0);
                        let one = b.int(1);
                        if n < 5 { v } else { put(b, [Op::Or, Op::Xor][r.next(2)], t, 0, v, one, 0) }
                    }
                }
            };
            let y = part(&mut b, &mut r, low);
            let other = if r.next(4) == 0 { low } else { !(low << k) };
            let z = part(&mut b, &mut r, other);
            let by = b.int(k as i64);
            let y = put(&mut b, Op::Shl, t, 0, y, by, 0);
            let (one, two) = if r.next(2) == 0 { (y, z) } else { (z, y) };
            let v = put(&mut b, Op::Or, t, 0, one, two, 0);
            put(&mut b, Op::Store, t, 0, p, v, 200 + 8 * at);
            if r.next(4) == 0 {
                put(&mut b, Op::Store, t, 0, p, y, 232);
            }
        }
        let l = b.add_list(&[x.0]);
        put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("12000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// A sum compared with one of its parts, products of two words, and what lives across them in a loop of one block.
#[test]
fn sums_and_products() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..12_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let known = [0i64, 1, -1, 128, -128, 1 << 31].map(|v| b.int(v));
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let l = b.add_list(&[1, 3, known[0].0, x.0, known[1].0]);
        put(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let mut v: Vec<Ref> = (0..3).map(|k| put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, k)).collect();
        let turn = v[0];
        v.extend((0..1 + r.next(4)).map(|k| put(&mut b, Op::Load, Ty::I64, 0, p, Ref::NONE, 8 * k as u32)));
        for at in 0..2 + r.next(8) as u32 {
            let near = |r: &mut Rng, v: &[Ref]| if r.next(6) == 0 { known[r.next(6)] } else { v[v.len() - 1 - r.next(v.len().min(6))] };
            let one = v[v.len() - 1 - r.next(v.len().min(6))];
            let two = near(&mut r, &v);
            if r.next(2) == 0 {
                let m = put(&mut b, Op::MulWide, Ty::I64, r.next(2) as u16, one, two, 0);
                let high = put(&mut b, Op::Second, Ty::I64, 0, m, Ref::NONE, 0);
                v.extend([m, high]);
                continue;
            }
            let t = [Ty::I64, Ty::I32][r.next(2)];
            let (mut one, mut two) = (one, two);
            if t == Ty::I32 {
                one = put(&mut b, Op::Trunc, t, 0, one, Ref::NONE, Ty::I64 as u32);
                two = put(&mut b, Op::Load, t, 0, p, Ref::NONE, 8 * r.next(6) as u32);
            }
            let sum = put(&mut b, Op::Add, t, 0, one, two, 0);
            if r.next(3) == 0 {
                put(&mut b, Op::Store, t, 0, p, sum, 160 + 8 * at);
            }
            if r.next(3) == 0 {
                let m = put(&mut b, [Op::Xor, Op::Sub][r.next(2)], Ty::I64, 0, turn, x, 0);
                put(&mut b, Op::Store, Ty::I64, 0, p, m, 240);
            }
            let part = [one, two, one, v[0]][r.next(if t == Ty::I64 { 4 } else { 3 })];
            let (cond, a, z) = [(form::Cond::ULt, sum, part), (form::Cond::UGe, sum, part), (form::Cond::UGt, part, sum), (form::Cond::ULe, part, sum), (form::Cond::ULt, part, sum), (form::Cond::SLt, sum, part)][r.next(6)];
            let less = put(&mut b, Op::Cmp, t, cond as u16, a, z, 0);
            if r.next(3) == 0 {
                let y = v[v.len() - 1];
                let s = put(&mut b, Op::Select, Ty::I64, 0, less, y, v[r.next(v.len())].0);
                v.push(s);
                continue;
            }
            let less = put(&mut b, Op::ZExt, Ty::I64, 0, less, Ref::NONE, Ty::I8 as u32);
            if r.next(2) == 0 {
                put(&mut b, Op::Store, t, 0, p, sum, 72 + 8 * at);
            }
            let y = v[v.len() - 1];
            let w = put(&mut b, [Op::Add, Op::Add, Op::Sub][r.next(3)], Ty::I64, 0, y, less, 0);
            v.push(w);
        }
        let next = put(&mut b, Op::Add, Ty::I64, 0, turn, known[1], 0);
        let end = b.int(2 + r.next(3) as i64);
        let more = put(&mut b, Op::Cmp, Ty::I64, form::Cond::ULt as u16, next, end, 0);
        let (y, z) = (v[v.len() - 1], v[v.len() - 1 - r.next(3)]);
        let l = b.add_list(&[1, 3, next.0, y.0, z.0, 2, 2, y.0, z.0]);
        put(&mut b, Op::Branch, Ty::None, 0, more, Ref::NONE, l);
        b.end();
        b.begin(false, false);
        let y = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let z = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 1);
        put(&mut b, Op::Store, Ty::I64, 0, p, z, 240);
        let l = b.add_list(&[y.0]);
        put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("12000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// What may come between a carry and its reader: spills, reloads, addresses, products, other comparisons, edges between blocks.
#[test]
fn between_carries() {
    let set = |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().unwrap());
    let (first, count) = (set("FIRST", 0), set("COUNT", 12_000));
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let (mut bad, mut read) = (vec![], [0u32; 5]);
    for seed in first..first + count {
        let mut r = Rng(seed.wrapping_mul(0xd134_2543_de82_ef95) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let known = [0i64, 1, -1, 127, -128, 0x7fff_ffff, 1 << 31, i64::MIN].map(|v| b.int(v));
        let none = Ref::NONE;
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        let many = [2, 6, 13, 24][r.next(4)];
        let mut v: Vec<Ref> = (0..many).map(|k| put(&mut b, Op::Load, Ty::I64, 0, p, none, 8 * (k % 20))).collect();
        v.push(x);
        // The last carry, and a sum with a part of it.
        let (mut carry, mut sum) = (none, None);
        let blocks = 1 + r.next(4) as u32;
        for k in 0..blocks {
            if let Some((w, part)) = sum.take() {
                let z = put(&mut b, Op::Cmp, Ty::I64, form::Cond::ULt as u16, w, part, 0);
                put(&mut b, Op::Store, Ty::I8, 0, p, z, 241);
                carry = z;
            }
            for _ in 0..2 + r.next(7) {
                let pick = |r: &mut Rng, v: &[Ref]| if r.next(5) == 0 { known[r.next(8)] } else if r.next(2) == 0 { v[v.len() - 1 - r.next(v.len().min(3))] } else { v[r.next(v.len())] };
                for _ in 0..r.next(4) {
                    let (one, two) = (v[r.next(v.len())], pick(&mut r, &v));
                    match r.next(9) {
                        0 | 1 => { put(&mut b, Op::Store, Ty::I64, 0, p, two, 160 + 8 * r.next(8) as u32); }
                        2 => { let w = put(&mut b, Op::Load, Ty::I64, 0, p, none, 8 * r.next(28) as u32); v.push(w); }
                        3 => {
                            let at = put(&mut b, Op::And, Ty::I64, 0, one, Ref::int(15).unwrap(), 0);
                            let q = put(&mut b, Op::Offset, Ty::Ptr, 0, p, at, 8);
                            let w = put(&mut b, Op::Load, Ty::I64, 0, q, none, 0);
                            v.push(w);
                        }
                        4 => { let w = put(&mut b, Op::Shl, Ty::I64, 0, one, Ref::int(1 + r.next(4) as i64).unwrap(), 0); v.push(w); }
                        5 => { let w = put(&mut b, Op::Add, Ty::I64, 0, one, two, 0); v.push(w); }
                        6 => {
                            let w = put(&mut b, Op::MulWide, Ty::I64, 0, one, two, 0);
                            let h = put(&mut b, Op::Second, Ty::I64, 0, w, none, 0);
                            v.extend([w, h]);
                        }
                        7 => {
                            let less = put(&mut b, Op::Cmp, Ty::I64, form::Cond::SLt as u16, one, two, 0);
                            let w = put(&mut b, Op::Select, Ty::I64, 0, less, one, two.0);
                            v.push(w);
                        }
                        _ => { let w = put(&mut b, [Op::Xor, Op::Or, Op::And][r.next(3)], Ty::I64, 0, one, two, 0); v.push(w); }
                    }
                }
                let (one, two) = (v[r.next(v.len())], pick(&mut r, &v));
                let kind = if carry == none { r.next(2) } else { r.next(5) };
                read[kind] += 1;
                match kind {
                    0 => {
                        let w = put(&mut b, [Op::AddO, Op::SubO][r.next(2)], Ty::I64, 0, one, two, 0);
                        carry = put(&mut b, Op::Second, Ty::I8, 0, w, none, 0);
                        v.push(w);
                    }
                    1 => {
                        let w = put(&mut b, Op::Add, Ty::I64, 0, one, two, 0);
                        let part = [one, two][r.next(2)];
                        match r.next(6) {
                            0 => { put(&mut b, Op::Store, Ty::I64, 0, p, w, 224); }
                            1 => {
                                let m = put(&mut b, [Op::Xor, Op::Sub, Op::Add][r.next(3)], Ty::I64, 0, two, one, 0);
                                put(&mut b, Op::Store, Ty::I64, 0, p, m, 224);
                            }
                            // Compared at the end of the block's work or at the start of the next one.
                            2 | 3 => sum = Some((w, part)),
                            _ => {}
                        }
                        let cond = [form::Cond::ULt, form::Cond::UGe][r.next(2)] as u16;
                        carry = put(&mut b, Op::Cmp, Ty::I64, cond, w, part, 0);
                        v.push(w);
                    }
                    2 | 3 => {
                        let w = put(&mut b, [Op::AddC, Op::SubB][r.next(2)], Ty::I64, 0, one, two, carry.0);
                        carry = put(&mut b, Op::Second, Ty::I8, 0, w, none, 0);
                        v.push(w);
                    }
                    _ => {
                        let z = put(&mut b, Op::ZExt, Ty::I64, 0, carry, none, Ty::I8 as u32);
                        if r.next(2) == 0 { put(&mut b, Op::Store, Ty::I64, 0, p, one, 232); }
                        let w = put(&mut b, [Op::Add, Op::Sub][r.next(2)], Ty::I64, 0, one, z, 0);
                        v.push(w);
                    }
                }
            }
            if k + 1 == blocks {
                break;
            }
            if let (Some((w, part)), 0) = (sum, r.next(2)) {
                let z = put(&mut b, Op::Cmp, Ty::I64, form::Cond::UGe as u16, w, part, 0);
                put(&mut b, Op::Store, Ty::I8, 0, p, z, 242);
                sum = None;
            }
            if r.next(4) == 0 {
                // Two ways into the next block; only one of them comes from the addition right before it.
                let (one, two) = (v[r.next(v.len())], v[r.next(v.len())]);
                let which = put(&mut b, Op::Cmp, Ty::I64, form::Cond::SLt as u16, one, two, 0);
                let w = put(&mut b, Op::Add, Ty::I64, 0, one, two, 0);
                sum = Some((w, one));
                let l = b.add_list(&[2 * k + 1, 0, 2 * k + 2, 0]);
                put(&mut b, Op::Branch, Ty::None, 0, which, none, l);
                b.end();
                b.begin(false, false);
                if r.next(2) == 0 { put(&mut b, Op::Store, Ty::I64, 0, p, two, 224); }
                let m = put(&mut b, Op::Add, Ty::I64, 0, two, w, 0);
                if r.next(2) == 0 { put(&mut b, Op::Store, Ty::I64, 0, p, m, 232); }
                let l = b.add_list(&[2 * k + 2, 0]);
                put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
                b.end();
                b.begin(false, false);
                v.push(w);
                continue;
            }
            // A block of its own that nothing but this one reaches, so that all numbers of blocks are known here.
            let l = b.add_list(&[2 * k + 1, 0]);
            put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
            b.end();
            b.begin(false, false);
            // Both ways lead on, with other values for the parameters.
            let (one, two, other) = (v[r.next(v.len())], v[v.len() - 1], v[r.next(v.len())]);
            let given = if carry != none { carry } else { known[1] };
            let which = if carry != none && r.next(2) == 0 { carry } else { put(&mut b, Op::Cmp, Ty::I64, form::Cond::ULt as u16, one, other, 0) };
            if r.next(3) == 0 {
                let l = b.add_list(&[2 * k + 2, 3, one.0, two.0, given.0]);
                put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
            } else {
                let l = b.add_list(&[2 * k + 2, 3, one.0, two.0, given.0, 2 * k + 2, 3, two.0, other.0, known[r.next(2)].0]);
                put(&mut b, Op::Branch, Ty::None, 0, which, none, l);
            }
            b.end();
            b.begin(false, false);
            let q: Vec<Ref> = (0..3).map(|n| put(&mut b, Op::Param, if n == 2 { Ty::I8 } else { Ty::I64 }, 0, none, none, n)).collect();
            v.extend(&q[..2]);
            // Sometimes the carry of the block before is read here itself.
            if carry == none || r.next(2) == 0 {
                carry = q[2];
            }
        }
        let n = v.len();
        for (k, &w) in v[n - n.min(12)..].iter().enumerate() {
            put(&mut b, Op::Store, Ty::I64, 0, p, w, 8 * k as u32);
        }
        for (k, &w) in v[..n.min(8)].iter().enumerate() {
            put(&mut b, Op::Store, Ty::I64, 0, p, w, 96 + 8 * k as u32);
        }
        if carry != none {
            put(&mut b, Op::Store, Ty::I8, 0, p, carry, 240);
        }
        let l = b.add_list(&[v[n - 1].0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("{count} bodies from {first} {read:?}, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// A sum right before a loop that begins by comparing it: the way back into the loop comes with other flags.
#[test]
fn between_carries_of_a_loop() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape::narrow());
    let mut bad = vec![];
    for seed in 0..4_000u64 {
        let mut r = Rng(seed.wrapping_mul(0xd134_2543_de82_ef95) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        let none = Ref::NONE;
        let one = b.int(1);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, none, none, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, none, none, 1);
        let v: Vec<Ref> = (0..2 + r.next(4)).map(|k| put(&mut b, Op::Load, Ty::I64, 0, p, none, 8 * k as u32)).collect();
        let (y, z) = (v[0], v[1]);
        // The turns are counted in memory or in a parameter.
        let counted = r.next(2) as u32;
        put(&mut b, Op::Store, Ty::I64, 0, p, Ref::int(0).unwrap(), 200);
        let sum = put(&mut b, Op::Add, Ty::I64, 0, y, z, 0);
        let mut l = vec![1, counted];
        l.extend((0..counted).map(|_| x.0));
        let l = b.add_list(&l);
        put(&mut b, Op::Jump, Ty::None, 0, none, none, l);
        b.end();
        b.begin(false, false);
        let turn = if counted == 1 { put(&mut b, Op::Param, Ty::I64, 0, none, none, 0) } else { x };
        let less = put(&mut b, Op::Cmp, Ty::I64, [form::Cond::ULt, form::Cond::UGe][r.next(2)] as u16, sum, [y, z][r.next(2)], 0);
        let less = put(&mut b, Op::ZExt, Ty::I64, 0, less, none, Ty::I8 as u32);
        let old = put(&mut b, Op::Load, Ty::I64, 0, p, none, 208);
        let now = put(&mut b, Op::Add, Ty::I64, 0, old, less, 0);
        put(&mut b, Op::Store, Ty::I64, 0, p, now, 208);
        let next = put(&mut b, Op::Add, Ty::I64, 0, turn, v[r.next(v.len())], 0);
        let n = put(&mut b, Op::Load, Ty::I64, 0, p, none, 200);
        let n = put(&mut b, Op::Add, Ty::I64, 0, n, one, 0);
        put(&mut b, Op::Store, Ty::I64, 0, p, n, 200);
        let more = put(&mut b, Op::Cmp, Ty::I64, [form::Cond::ULt, form::Cond::Ne][r.next(2)] as u16, n, Ref::int(5).unwrap(), 0);
        let mut l = vec![1, counted];
        l.extend((0..counted).map(|_| next.0));
        l.extend([2, 0]);
        let l = b.add_list(&l);
        put(&mut b, Op::Branch, Ty::None, 0, more, none, l);
        b.end();
        b.begin(false, false);
        let l = b.add_list(&[now.0]);
        put(&mut b, Op::Return, Ty::None, 0, none, none, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        for s in 0..4 {
            if let Err(e) = try_one(&room, &mut c, &b, &shape, s) {
                bad.push(format!("{seed}: {e}"));
                c = Compiler::default();
                break;
            }
        }
    }
    println!("4000 bodies, {} wrong", bad.len());
    assert!(bad.is_empty(), "{}", bad[..bad.len().min(12)].join("\n"));
}

/// A branch whose two ways begin at the same byte, with the same or other values for each: right code passes the check, and code
/// with one wrong register in a move, if it then does something else, does not.
#[cfg(feature = "check")]
#[test]
fn both_ways_at_one_byte() {
    let (room, mut c, shape) = (Room::new(), Compiler::default(), Shape { results: vec![Ty::I64; 2], ..Shape::narrow() });
    let (mut bad, mut found, mut same, mut without) = (vec![], 0, 0, 0);
    for seed in 0..6_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut b = Body::default();
        let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64); 2]);
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        b.begin(false, false);
        put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
        let v: Vec<Ref> = (0..4).map(|k| put(&mut b, Op::Load, Ty::I64, 0, p, Ref::NONE, 8 * k)).collect();
        let (kind, x, y) = (r.next(6) as _, v[r.next(4)], v[r.next(4)]);
        // Often the same comparison stands before it, so that the branch needs none of its own.
        let mut v = v;
        if r.next(3) > 0 {
            let c = put(&mut b, Op::Cmp, Ty::I64, kind, x, y, 0);
            let k = r.next(4);
            let l = [v[k], v[(k + 1 + r.next(3)) % 4]];
            v[r.next(4)] = put(&mut b, Op::Select, Ty::I64, 0, c, l[0], l[1].0);
        }
        // Or it asks for the carry of a sum, which stands there already.
        let cond = if r.next(3) == 0 {
            let sum = put(&mut b, Op::Add, Ty::I64, 0, x, y, 0);
            v[r.next(4)] = sum;
            put(&mut b, Op::Cmp, Ty::I64, 2, sum, x, 0)
        } else {
            put(&mut b, Op::Cmp, Ty::I64, kind, x, y, 0)
        };
        let first = [v[r.next(4)], v[r.next(4)]];
        let other = if r.next(3) > 0 { first } else { [v[r.next(4)], first[1]] };
        let straight = r.next(2) == 0;
        let l = if straight { b.add_list(&[1, 0, 2, 2, other[0].0, other[1].0]) } else { b.add_list(&[1, 0, 2, 0]) };
        put(&mut b, Op::Branch, Ty::None, 0, cond, Ref::NONE, l);
        b.end();
        let last = if straight { 2 } else { 3 };
        for a in if straight { vec![first] } else { vec![first, other] } {
            b.begin(false, false);
            let l = b.add_list(&[last, 2, a[0].0, a[1].0]);
            put(&mut b, Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l);
            b.end();
        }
        b.begin(false, false);
        let q = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let w = put(&mut b, Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        // The two themselves, or what they make.
        let q = if r.next(3) == 0 { put(&mut b, [Op::Sub, Op::Add, Op::Xor, Op::Mul][r.next(4)], Ty::I64, 0, q, w, 0) } else { q };
        let l = b.add_list(&[q.0, w.0]);
        put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
        b.end();
        verify_final(&b).unwrap_or_else(|e| panic!("{seed}: {e:?}\n{}", write(&b)));
        if let Err(e) = try_one(&room, &mut c, &b, &shape, 0) {
            bad.push(format!("{seed}: {e}\n{}", write(&b)));
            c = Compiler::default();
            continue;
        }
        c.asm = Default::default();
        c.tight = true;
        let begin = c.compile(&b, &Unit { is_local: &|_| true }).unwrap();
        let code = c.asm.code.clone();
        without += !code.windows(2).any(|w| (0x70..0x80).contains(&w[0]) || w[0] == 0x0f && (0x40..0x50).contains(&w[1])) as u32;
        // Behind the last load a wrong register reaches no memory.
        let after = (0..code.len() - 2).filter(|&k| code[k] & 0xf0 == 0x40 && code[k + 1] == 0x8b && code[k + 2] >> 6 < 3).max().map_or(0, |k| k + 4);
        let mut plant = |c: &mut Compiler, k: usize, new: &[u8], what: &str| {
            c.asm.code[k..k + new.len()].copy_from_slice(new);
            let differs = (0..12).any(|s| !matches!(executed(&room, c, begin, &shape, s, false), Ok(is) if is == interpreted(&b, &shape, s)));
            match (differs, c.check(&b, begin, 0).is_err()) {
                (true, true) => found += 1,
                (true, false) => bad.push(format!("{seed}: {what} at {k} is not found: {:02x?}\n{}", &code[begin as usize..], write(&b))),
                _ => same += 1,
            }
            c.asm.code[k..k + new.len()].copy_from_slice(&code[k..k + new.len()]);
        };
        for k in after..code.len().saturating_sub(2) {
            if k + 1 < code.len() && (0x70..0x80).contains(&code[k]) && code[k - 3] & 0xf8 == 0x48 && matches!(code[k - 2], 0x39 | 0x3b | 0x89 | 0x8b) {
                plant(&mut c, k, &[0x66, 0x90], "a jump that is gone");
            }
            if code[k] & 0xf8 == 0x48 && matches!(code[k + 1], 0x89 | 0x8b) && code[k + 2] >= 0xc0 {
                plant(&mut c, k, &[0x0f, 0x1f, 0x00], "a move that is gone");
            }
            if code[k] & 0xf8 != 0x48 || !matches!(code[k + 1], 0x89 | 0x8b | 0x29 | 0x2b | 0x01 | 0x03 | 0x31 | 0x33) || code[k + 2] < 0xc0 {
                continue;
            }
            for bit in 0..6 {
                let m = code[k + 2] ^ 1 << bit;
                if m & 7 == 4 && code[k] & 1 == 0 || m >> 3 & 7 == 4 && code[k] & 4 == 0 {
                    continue;
                }
                plant(&mut c, k + 2, &[m], "a wrong register");
            }
        }
    }
    println!("{found} wrong registers found, {same} changed nothing or were found, {without} functions without a jump, {} bad", bad.len());
    assert!(bad.is_empty() && found > 1000 && without > 100, "{}", bad[..bad.len().min(3)].join("\n"));
}
