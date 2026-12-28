//! Every form the encoder can write, read back by a disassembler that does not know it, and written again by an assembler
//! to see that nothing shorter exists. Needs clang and an llvm-objdump (macOS: /usr/bin/objdump); OBJDUMP and CLANG name others.
use machine::x64::*;
use std::fmt::Write as _;
use std::process::Command;

const SIZES: [Size; 4] = [Size::B, Size::W, Size::D, Size::Q];
const WIDE: [Size; 3] = [Size::W, Size::D, Size::Q];
const BIG: [Size; 2] = [Size::D, Size::Q];

fn reg(s: Size, r: Reg) -> String {
    const LOW: [&str; 8] = ["ax", "cx", "dx", "bx", "sp", "bp", "si", "di"];
    let n = r.0 as usize;
    if n >= 8 {
        return format!("r{n}{}", ["b", "w", "d", ""][s as usize]);
    }
    match s {
        Size::B if n < 4 => format!("{}l", &LOW[n][..1]),
        Size::B => format!("{}l", LOW[n]),
        Size::W => LOW[n].into(),
        Size::D => format!("e{}", LOW[n]),
        Size::Q => format!("r{}", LOW[n]),
    }
}
fn xmm(x: Xmm) -> String {
    format!("xmm{}", x.0)
}
fn width(bytes: u32) -> &'static str {
    match bytes {
        1 => "byte",
        2 => "word",
        4 => "dword",
        8 => "qword",
        _ => "xmmword",
    }
}
fn bytes(s: Size) -> u32 {
    1 << s as u32
}
fn bare(b: Option<Reg>, i: Option<(Reg, u8)>, d: i32) -> String {
    let mut t = String::from("[");
    if let Some(b) = b {
        t += &reg(Size::Q, b);
    }
    if let Some((i, scale)) = i {
        if b.is_some() {
            t += " + ";
        }
        if scale > 0 {
            write!(t, "{}*", 1 << scale).unwrap();
        }
        t += &reg(Size::Q, i);
    }
    if d != 0 || b.is_none() {
        write!(t, " {} {}", if d < 0 { '-' } else { '+' }, d.unsigned_abs()).unwrap();
    }
    t + "]"
}

struct Place {
    mem: Mem,
    text: String,
}
const FAR: [i32; 8] = [0, 1, -1, 127, -128, 128, -129, i32::MAX];
fn all_regs() -> impl Iterator<Item = Reg> {
    (0..16).map(Reg)
}
/// Every base with every index, scale and kind of distance.
fn all_places() -> Vec<Place> {
    let mut l = Vec::new();
    for d in FAR {
        for b in all_regs() {
            l.push(Place { mem: Mem::at(b, d), text: bare(Some(b), None, d) });
            for i in all_regs().filter(|i| i.0 != 4) {
                for s in 0..4 {
                    l.push(Place { mem: Mem::indexed(b, i, s, d), text: bare(Some(b), Some((i, s)), d) });
                }
            }
        }
        for i in all_regs().filter(|i| i.0 != 4) {
            for s in 0..4 {
                l.push(Place { mem: Mem::scaled(i, s, d), text: bare(None, Some((i, s)), d) });
            }
        }
    }
    l
}
/// Each base, each index and each distance at least once.
fn some_places() -> Vec<Place> {
    let mut l = Vec::new();
    for b in all_regs() {
        for d in [0, 8, 1 << 20] {
            l.push(Place { mem: Mem::at(b, d), text: bare(Some(b), None, d) });
        }
        if b.0 != 4 {
            let (c, s) = (Reg(15 - b.0), b.0 & 3);
            l.push(Place { mem: Mem::indexed(c, b, s, -4), text: bare(Some(c), Some((b, s)), -4) });
            l.push(Place { mem: Mem::scaled(b, s, 64), text: bare(None, Some((b, s)), 64) });
        }
    }
    l.push(Place { mem: Mem::thread(-24), text: "fs:[-24]".into() });
    l.push(Place { mem: Mem::sym(7, Fix::Rel, 0), text: "[rip]".into() });
    l
}

#[derive(Default)]
struct Cases {
    asm: Asm,
    ends: Vec<u32>,
    texts: Vec<String>,
}
impl Cases {
    fn add(&mut self, text: String, f: impl FnOnce(&mut Asm)) {
        f(&mut self.asm);
        self.ends.push(self.asm.len());
        self.texts.push(text);
    }
}

/// The same spelling for what means the same: decimal numbers, one space, no `ptr`.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let text = text.split(" #").next().unwrap().split(" <").next().unwrap().trim().replace("ptr ", "").replace("\t", " ").replace("+ -", "- ");
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        let before = out.chars().last();
        if c.is_ascii_digit() && !before.is_some_and(|b| b.is_alphanumeric()) {
            let n = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
            let (word, after) = rest.split_at(n);
            let v = match word.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).unwrap(),
                None => word.parse::<u64>().unwrap(),
            };
            write!(out, "{v}").unwrap();
            rest = after;
        } else {
            if c != ' ' {
                out.push(c)
            } else if !out.ends_with(' ') {
                out.push(' ')
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out.replace(" + 0]", "]").replace("rip + 0", "rip").replace(" ", "").replace("+", " +").replace("1*", "").replace("[+", "[").replace("[ +", "[")
}

fn tool(var: &str, or: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| or.into())
}

/// (offset, text) of each instruction.
fn disassemble(name: &str, code: &[u8]) -> Vec<(u32, String)> {
    let dir = std::env::temp_dir().join(format!("machine-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = String::from(".text\nstart:\n");
    for l in code.chunks(32) {
        let l = l.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(",");
        writeln!(s, ".byte {l}").unwrap();
    }
    std::fs::write(dir.join("a.s"), s).unwrap();
    let run = |c: &mut Command| {
        let o = c.current_dir(&dir).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    };
    run(Command::new(tool("CLANG", "clang")).args(["--target=x86_64-unknown-linux-gnu", "-c", "a.s", "-o", "a.o"]));
    let out = run(Command::new(tool("OBJDUMP", "objdump")).args(["-d", "--no-show-raw-insn", "--x86-asm-syntax=intel", "a.o"]));
    std::fs::remove_dir_all(&dir).unwrap();
    let out = String::from_utf8(out).unwrap();
    let line = |l: &str| Some((u32::from_str_radix(l.split_once(':')?.0.trim(), 16).ok()?, l.split_once(':')?.1.trim().to_owned()));
    out.lines().filter_map(line).collect()
}

/// Lengths of the instructions that an assembler makes of the texts.
fn assemble(name: &str, texts: &[String]) -> Vec<u32> {
    let dir = std::env::temp_dir().join(format!("machine-{}-{name}-as", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The lengths come back as data.
    let mut s = String::from(".intel_syntax noprefix\n.text\n");
    for (n, t) in texts.iter().enumerate() {
        writeln!(s, ".Lb{n}: {t}").unwrap();
    }
    writeln!(s, ".Lb{}:\n.data", texts.len()).unwrap();
    for n in 0..texts.len() {
        writeln!(s, ".byte .Lb{} - .Lb{n}", n + 1).unwrap();
    }
    std::fs::write(dir.join("b.s"), s).unwrap();
    let o = Command::new(tool("CLANG", "clang")).current_dir(&dir).args(["--target=x86_64-unknown-linux-gnu", "-c", "b.s", "-o", "b.o"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr).chars().take(3000).collect::<String>());
    let o = std::fs::read(dir.join("b.o")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    section(&o, ".data").iter().map(|&b| b as u32).collect()
}
/// A section of a 64-bit ELF file.
fn section<'a>(f: &'a [u8], name: &str) -> &'a [u8] {
    let u = |at: usize, n: usize| f[at..at + n].iter().rev().fold(0usize, |v, b| v << 8 | *b as usize);
    let (table, names) = (u(0x28, 8), u(0x3e, 2));
    let head = |n: usize| table + n * 64;
    let strings = u(head(names) + 24, 8);
    for n in 0..u(0x3c, 2) {
        let at = strings + u(head(n), 4);
        if f[at..].starts_with(name.as_bytes()) && f[at + name.len()] == 0 {
            return &f[u(head(n) + 24, 8)..][..u(head(n) + 32, 8)];
        }
    }
    panic!("no section {name}")
}

/// Bits of a whole-number operation, from its prefixes.
fn width_of(code: &[u8]) -> u32 {
    let n = code.iter().take_while(|b| [0xf0, 0x64, 0x66, 0xf2, 0xf3].contains(*b)).count();
    if code.get(n).is_some_and(|b| b & 0xf8 == 0x48) {
        64
    } else if code[..n].contains(&0x66) {
        16
    } else {
        32
    }
}
/// The disassembler prints some constants with a sign and some without, and leaves out the 1 of a shift by one.
fn alike(want: &str, got: &str, bits: u32) -> bool {
    let cut = |t: &str| t.rsplit_once(',').and_then(|(a, b)| Some((a.to_owned(), b.parse::<i128>().ok()?)));
    match (cut(want), cut(got)) {
        _ if want == got => true,
        (Some((a, x)), Some((b, y))) => a == b && (x - y) % (1 << bits) == 0,
        (Some((a, 1)), None) => a == got && ["rol", "ror", "shl", "shr", "sar"].iter().any(|n| a.starts_with(n)),
        _ => false,
    }
}

fn check(name: &str, c: Cases) {
    let found = disassemble(name, &c.asm.code);
    let mut bad = Vec::new();
    let mut at = 0;
    let mut k = 0;
    for (end, text) in c.ends.iter().zip(&c.texts) {
        // `lock` and `rep` may stand on a line of their own.
        let mut got = String::new();
        while k < found.len() && found[k].0 < *end {
            got += " ";
            got += &found[k].1;
            k += 1;
        }
        let exact = found.get(k).map_or(c.asm.len(), |f| f.0) == *end;
        if !exact || !alike(&plain(text), &plain(got.trim()), width_of(&c.asm.code[at as usize..*end as usize])) {
            bad.push(format!("{:02x?}: wanted {} got {}{}", &c.asm.code[at as usize..*end as usize], plain(text), plain(got.trim()), if exact { "" } else { " (length)" }));
        }
        at = *end;
    }
    assert!(bad.is_empty(), "{} of {} wrong, first:\n{}", bad.len(), c.texts.len(), bad[..bad.len().min(25)].join("\n"));
    let lengths = assemble(name, &c.texts);
    let mut at = 0;
    let mut long = Vec::new();
    for ((end, text), n) in c.ends.iter().zip(&c.texts).zip(&lengths) {
        if end - at > *n {
            long.push(format!("{:02x?}: {} needs {n}", &c.asm.code[at as usize..*end as usize], text));
        }
        at = *end;
    }
    assert!(long.is_empty(), "{} of {} longer than needed, first:\n{}", long.len(), c.texts.len(), long[..long.len().min(25)].join("\n"));
    println!("{name}: {} instructions, {} bytes", c.texts.len(), c.asm.len());
}

fn imms(s: Size) -> Vec<i32> {
    match s {
        Size::B => vec![0, 1, 127, -128, -1],
        Size::W => vec![0, 1, 127, -128, 128, -129, 32767, -32768],
        _ => vec![0, 1, 127, -128, 128, -129, i32::MAX, i32::MIN],
    }
}
/// As the disassembler prints it: with its sign, at the size of the operation.
fn imm(s: Size, v: i32) -> String {
    match s {
        Size::B => (v as i8).to_string(),
        Size::W => (v as i16).to_string(),
        _ => v.to_string(),
    }
}
fn ptr(s: Size, p: &Place) -> String {
    format!("{} ptr {}", width(bytes(s)), p.text)
}

#[test]
fn addresses() {
    let mut c = Cases::default();
    for (n, p) in all_places().iter().enumerate() {
        let r = Reg(n as u8 & 15);
        c.add(format!("mov {}, {}", reg(Size::Q, r), ptr(Size::Q, p)), |a| a.load(Size::Q, r, p.mem));
        c.add(format!("lea {}, {}", reg(Size::D, r), p.text), |a| a.lea(Size::D, r, p.mem));
        // A constant behind the address.
        c.add(format!("mov {}, 7", ptr(Size::D, p)), |a| a.store_i(Size::D, p.mem, 7));
    }
    check("addresses", c);
}

#[test]
fn alu_registers() {
    let mut c = Cases::default();
    for &(op, name) in Alu::ALL {
        for s in SIZES {
            for a in all_regs() {
                for b in all_regs() {
                    c.add(format!("{name} {}, {}", reg(s, a), reg(s, b)), |x| x.alu_rr(op, s, a, b));
                }
                for v in imms(s) {
                    c.add(format!("{name} {}, {}", reg(s, a), imm(s, v)), |x| x.alu_ri(op, s, a, v));
                }
            }
        }
    }
    check("alu_registers", c);
}

#[test]
fn alu_memory() {
    let mut c = Cases::default();
    let places = some_places();
    for &(op, name) in Alu::ALL {
        for s in SIZES {
            for (n, p) in places.iter().enumerate() {
                let r = Reg((n * 7 + s as usize) as u8 & 15);
                c.add(format!("{name} {}, {}", reg(s, r), ptr(s, p)), |x| x.alu_rm(op, s, r, p.mem));
                c.add(format!("{name} {}, {}", ptr(s, p), reg(s, r)), |x| x.alu_mr(op, s, p.mem, r));
                let v = imms(s)[n % imms(s).len()];
                c.add(format!("{name} {}, {}", ptr(s, p), imm(s, v)), |x| x.alu_mi(op, s, p.mem, v));
                if op != Alu::Cmp {
                    c.add(format!("lock {name} {}, {}", ptr(s, p), reg(s, r)), |x| x.lock_alu_mr(op, s, p.mem, r));
                    c.add(format!("lock {name} {}, {}", ptr(s, p), imm(s, v)), |x| x.lock_alu_mi(op, s, p.mem, v));
                }
            }
        }
    }
    check("alu_memory", c);
}

#[test]
fn other_whole_numbers() {
    let mut c = Cases::default();
    let places = some_places();
    for s in SIZES {
        for a in all_regs() {
            for b in all_regs() {
                c.add(format!("test {}, {}", reg(s, a), reg(s, b)), |x| x.test_rr(s, a, b));
                c.add(format!("mov {}, {}", reg(s, a), reg(s, b)), |x| x.mov_rr(s, a, b));
            }
            for v in imms(s) {
                c.add(format!("test {}, {}", reg(s, a), imm(s, v)), |x| x.test_ri(s, a, v));
            }
            for &(op, name) in Unary::ALL {
                c.add(format!("{name} {}", reg(s, a)), |x| x.unary_r(op, s, a));
            }
            for &(op, name) in Shift::ALL {
                for by in [1, 2, 7, 31, 63] {
                    c.add(format!("{name} {}, {by}", reg(s, a)), |x| x.shift_ri(op, s, a, by));
                }
                c.add(format!("{name} {}, cl", reg(s, a)), |x| x.shift_rcl(op, s, a));
            }
        }
        for (n, p) in places.iter().enumerate() {
            let r = Reg((n * 5 + s as usize) as u8 & 15);
            let v = imms(s)[n % imms(s).len()];
            c.add(format!("test {}, {}", ptr(s, p), reg(s, r)), |x| x.test_mr(s, p.mem, r));
            c.add(format!("test {}, {}", ptr(s, p), imm(s, v)), |x| x.test_mi(s, p.mem, v));
            c.add(format!("mov {}, {}", reg(s, r), ptr(s, p)), |x| x.load(s, r, p.mem));
            c.add(format!("mov {}, {}", ptr(s, p), reg(s, r)), |x| x.store(s, p.mem, r));
            c.add(format!("mov {}, {}", ptr(s, p), imm(s, v)), |x| x.store_i(s, p.mem, v));
            for &(op, name) in Unary::ALL {
                c.add(format!("{name} {}", ptr(s, p)), |x| x.unary_m(op, s, p.mem));
            }
            for &(op, name) in Shift::ALL {
                let by = [1, 3, 31][n % 3];
                c.add(format!("{name} {}, {by}", ptr(s, p)), |x| x.shift_mi(op, s, p.mem, by));
                c.add(format!("{name} {}, cl", ptr(s, p)), |x| x.shift_mcl(op, s, p.mem));
            }
            for &(op, name) in Swap::ALL {
                c.add(format!("{name} {}, {}", ptr(s, p), reg(s, r)), |x| x.swap(op, s, p.mem, r));
            }
        }
    }
    for p in &places {
        c.add(format!("lock cmpxchg16b xmmword ptr {}", p.text), |x| x.cmpxchg16b(p.mem));
    }
    check("other_whole_numbers", c);
}

#[test]
fn wide_whole_numbers() {
    let mut c = Cases::default();
    let places = some_places();
    for s in WIDE {
        for a in all_regs() {
            for b in all_regs() {
                for &(op, name) in Get::ALL {
                    c.add(format!("{name} {}, {}", reg(s, a), reg(s, b)), |x| x.get_rr(op, s, a, b));
                }
                for v in imms(s) {
                    c.add(format!("imul {}, {}, {}", reg(s, a), reg(s, b), imm(s, v)), |x| x.imul_rri(s, a, b, v));
                }
                for left in [true, false] {
                    let name = if left { "shld" } else { "shrd" };
                    c.add(format!("{name} {}, {}, 5", reg(s, a), reg(s, b)), |x| x.shift2_ri(left, s, a, b, 5));
                    c.add(format!("{name} {}, {}, cl", reg(s, a), reg(s, b)), |x| x.shift2_rcl(left, s, a, b));
                }
                for &(op, name) in Bit::ALL {
                    c.add(format!("{name} {}, {}", reg(s, a), reg(s, b)), |x| x.bit_rr(op, s, a, b));
                }
                for q in Cond::ALL {
                    c.add(format!("cmov{} {}, {}", cond(q), reg(s, a), reg(s, b)), |x| x.cmov_rr(q, s, a, b));
                }
            }
            for &(op, name) in Bit::ALL {
                for bit in [0, 15, 63] {
                    c.add(format!("{name} {}, {bit}", reg(s, a)), |x| x.bit_ri(op, s, a, bit));
                }
            }
        }
        for (n, p) in places.iter().enumerate() {
            let r = Reg((n * 3 + s as usize) as u8 & 15);
            let v = imms(s)[n % imms(s).len()];
            for &(op, name) in Get::ALL {
                c.add(format!("{name} {}, {}", reg(s, r), ptr(s, p)), |x| x.get_rm(op, s, r, p.mem));
            }
            c.add(format!("imul {}, {}, {}", reg(s, r), ptr(s, p), imm(s, v)), |x| x.imul_rmi(s, r, p.mem, v));
            for q in Cond::ALL {
                c.add(format!("cmov{} {}, {}", cond(q), reg(s, r), ptr(s, p)), |x| x.cmov_rm(q, s, r, p.mem));
            }
        }
    }
    for s in BIG {
        for a in all_regs() {
            c.add(format!("bswap {}", reg(s, a)), |x| x.bswap(s, a));
        }
        for p in &places {
            c.add(format!("lea {}, {}", reg(s, Reg(9)), p.text), |x| x.lea(s, Reg(9), p.mem));
        }
    }
    check("wide_whole_numbers", c);
}

fn cond(c: Cond) -> &'static str {
    ["o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g"][c as usize]
}

#[test]
fn moves() {
    let mut c = Cases::default();
    let places = some_places();
    for a in all_regs() {
        for v in [0, 1, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff] {
            c.add(format!("mov {}, {v}", reg(Size::D, a)), |x| x.mov_ri(a, v));
        }
        for v in [-1i64, i32::MIN as i64] {
            c.add(format!("mov {}, {v}", reg(Size::Q, a)), |x| x.mov_ri(a, v as u64));
        }
        for v in [1u64 << 32, i64::MAX as u64, 0x8000_0000_0000_0000, 0xffff_ffff_7fff_ffff] {
            c.add(format!("movabs {}, {v}", reg(Size::Q, a)), |x| x.mov_ri(a, v));
        }
        c.add(format!("xor {0}, {0}", reg(Size::D, a)), |x| x.zero(a));
        c.add(format!("push {}", reg(Size::Q, a)), |x| x.push(a));
        c.add(format!("pop {}", reg(Size::Q, a)), |x| x.pop(a));
        c.add(format!("call {}", reg(Size::Q, a)), |x| x.call_r(a));
        c.add(format!("jmp {}", reg(Size::Q, a)), |x| x.jmp_r(a));
        for q in Cond::ALL {
            c.add(format!("set{} {}", cond(q), reg(Size::B, a)), |x| x.set(q, a));
        }
    }
    let kinds = [
        (None, Size::B, "movzx"),
        (None, Size::W, "movzx"),
        (None, Size::D, "mov"),
        (Some(Size::D), Size::B, "movsx"),
        (Some(Size::Q), Size::B, "movsx"),
        (Some(Size::D), Size::W, "movsx"),
        (Some(Size::Q), Size::W, "movsx"),
        (Some(Size::Q), Size::D, "movsxd"),
    ];
    for (signed, s, name) in kinds {
        let to = signed.unwrap_or(Size::D);
        for a in all_regs() {
            for b in all_regs() {
                c.add(format!("{name} {}, {}", reg(to, a), reg(s, b)), |x| x.extend_rr(signed, s, a, b));
            }
        }
        for (n, p) in places.iter().enumerate() {
            let r = Reg(n as u8 & 15);
            c.add(format!("{name} {}, {}", reg(to, r), ptr(s, p)), |x| x.extend_rm(signed, s, r, p.mem));
        }
    }
    for p in &places {
        c.add(format!("call {}", ptr(Size::Q, p)), |x| x.call_m(p.mem));
        c.add(format!("jmp {}", ptr(Size::Q, p)), |x| x.jmp_m(p.mem));
    }
    for &(op, name) in Plain::ALL {
        let text = match name {
            "rep movsb" => "rep movsb byte ptr es:[rdi], byte ptr [rsi]",
            "rep movsq" => "rep movsq qword ptr es:[rdi], qword ptr [rsi]",
            "rep stosb" => "rep stosb byte ptr es:[rdi], al",
            "rep stosq" => "rep stosq qword ptr es:[rdi], rax",
            n => n,
        };
        c.add(text.into(), |x| x.plain(op));
    }
    check("moves", c);
}

#[test]
fn vectors() {
    let mut c = Cases::default();
    let places = some_places();
    let all = || (0..16).map(Xmm);
    for &(op, name) in Vec2::ALL {
        for a in all() {
            for b in all() {
                c.add(format!("{name} {}, {}", xmm(a), xmm(b)), |x| x.vec_rr(op, a, b));
            }
        }
        for (n, p) in places.iter().enumerate() {
            let r = Xmm((n * 11) as u8 & 15);
            c.add(format!("{name} {}, {} ptr {}", xmm(r), width(op.reads()), p.text), |x| x.vec_rm(op, r, p.mem));
        }
    }
    for &(op, name) in Vec3::ALL {
        for a in all() {
            for b in all() {
                c.add(format!("{name} {}, {}, 228", xmm(a), xmm(b)), |x| x.vec_rri(op, a, b, 228));
            }
        }
        for (n, p) in places.iter().enumerate() {
            let r = Xmm(n as u8 & 15);
            c.add(format!("{name} {}, xmmword ptr {}, 1", xmm(r), p.text), |x| x.vec_rmi(op, r, p.mem, 1));
        }
    }
    for (p, lane) in ["ps", "pd", "ss", "sd"].iter().enumerate() {
        for (how, name) in ["eq", "lt", "le", "unord", "neq", "nlt", "nle", "ord"].iter().enumerate() {
            for a in all() {
                for b in all() {
                    c.add(format!("cmp{name}{lane} {}, {}", xmm(a), xmm(b)), |x| x.vec_cmp(p as u8, how as u8, a, b));
                }
            }
        }
    }
    for &(op, name) in VecShift::ALL {
        for a in all() {
            c.add(format!("{name} {}, 5", xmm(a)), |x| x.vec_shift(op, a, 5));
        }
    }
    for (n, p) in places.iter().enumerate() {
        let r = Xmm((n * 3) as u8 & 15);
        for &(op, name) in VecLoad::ALL {
            c.add(format!("{name} {}, {} ptr {}", xmm(r), width(op.reads()), p.text), |x| x.vec_load(op, r, p.mem));
        }
        for &(op, name) in VecStore::ALL {
            c.add(format!("{name} {} ptr {}, {}", width(op.writes()), p.text, xmm(r)), |x| x.vec_store(op, p.mem, r));
        }
    }
    check("vectors", c);
}

#[test]
fn between_kinds() {
    let mut c = Cases::default();
    let places = some_places();
    for s in BIG {
        for x in (0..16).map(Xmm) {
            for r in all_regs() {
                for &(op, name) in FromInt::ALL {
                    let name = if op == FromInt::MovD { if s == Size::D { "movd" } else { "movq" } } else { name };
                    c.add(format!("{name} {}, {}", xmm(x), reg(s, r)), |a| a.from_int(op, s, x, r));
                }
                for &(op, name) in ToInt::ALL {
                    c.add(format!("{name} {}, {}", reg(s, r), xmm(x)), |a| a.to_int(op, s, r, x));
                }
                c.add(format!("{} {}, {}", if s == Size::D { "movd" } else { "movq" }, reg(s, r), xmm(x)), |a| a.bits(s, r, x));
                for &(op, name) in Mask::ALL {
                    c.add(format!("{name} {}, {}", reg(Size::D, r), xmm(x)), |a| a.mask(op, r, x));
                }
            }
        }
        for (n, p) in places.iter().enumerate() {
            let (x, r) = (Xmm(n as u8 & 15), Reg((n * 3) as u8 & 15));
            for &(op, name) in FromInt::ALL.iter().filter(|o| o.0 != FromInt::MovD) {
                c.add(format!("{name} {}, {}", xmm(x), ptr(s, p)), |a| a.from_int_m(op, s, x, p.mem));
            }
            for &(op, name) in ToInt::ALL {
                let from = if op == ToInt::CvttSs2Si { "dword" } else { "qword" };
                c.add(format!("{name} {}, {from} ptr {}", reg(s, r), p.text), |a| a.to_int_m(op, s, r, p.mem));
            }
        }
    }
    check("between_kinds", c);
}

/// Relocated fields start exactly where the constant zero stands, and count from the end of the instruction.
#[test]
fn relocations() {
    let mut a = Asm::default();
    let mut ends = Vec::new();
    let m = Mem::sym(3, Fix::Got, 0);
    a.load(Size::Q, Reg(12), m);
    ends.push(a.len());
    a.store_i(Size::Q, m, -1);
    ends.push(a.len());
    a.store_i(Size::B, m, -1);
    ends.push(a.len());
    a.imul_rmi(Size::D, Reg(3), m, 1000);
    ends.push(a.len());
    a.vec_rmi(Vec3::PShufD, Xmm(9), m, 255);
    ends.push(a.len());
    a.call_sym(3);
    ends.push(a.len());
    a.jmp_sym(3);
    ends.push(a.len());
    assert_eq!(a.relocs.len(), ends.len());
    for (r, end) in a.relocs.iter().zip(ends) {
        // If the symbol stood right behind the instruction, the field had to be 0: end + add - at = 0.
        assert_eq!(end as i32 + r.add - r.at as i32, 0, "{r:?}");
        assert_eq!(a.code[r.at as usize..][..4], [0; 4]);
        assert_eq!(r.sym, 3);
    }
}

/// Random functions with jumps, checked by where the disassembler says each jump goes.
#[test]
fn jumps() {
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut random = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut a = Asm::default();
    // Jumps and calls as (old place, expected target), then translated by `moved`.
    let mut all: Vec<(u32, u32)> = Vec::new();
    let mut rooms = 0;
    let (mut short, mut long, mut missed, mut left_out, mut calls) = (0, 0, 0, Vec::new(), Vec::new());
    for round in 0..400 {
        let (from, first) = (a.len(), a.relocs.len());
        a.forget_labels();
        let blocks = 1 + random(40) as usize;
        let labels = (0..blocks).map(|_| a.label()).collect::<Vec<_>>();
        let mut jumps = Vec::new();
        let mut marks = Vec::new();
        let mut ends = Vec::new();
        for &l in &labels {
            a.place(l);
            for _ in 0..random(if round % 3 == 0 { 30 } else { 6 }) {
                match random(9) {
                    0 => {
                        a.call_sym(5);
                        marks.push(a.len());
                    }
                    1 => a.mov_ri(Reg(8), u64::MAX / 3),
                    _ => a.alu_rr(Alu::Add, Size::Q, RAX, RCX),
                }
            }
            let to = labels[random(blocks as u64) as usize];
            jumps.push(to);
            let before = a.len();
            if random(2) == 0 { a.jmp(to) } else { a.jcc(Cond::ALL[random(16) as usize], to) }
            ends.push((a.len(), a.len() - before));
            if random(6) == 0 {
                let at = a.len() as usize;
                a.room(18);
                a.code[at..].fill(0x90);
                rooms += 1;
            }
        }
        a.cut_rooms(1 + random(18) as u32);
        let mut moves = vec![(from, 0)];
        a.finish(from, first, |at, by| moves.push((at, by)));
        for m in &marks {
            let k = moves.partition_point(|x| x.0 <= *m) - 1;
            calls.push(m - moves[k].1);
        }
        for (to, (end, long)) in jumps.into_iter().zip(ends) {
            // A jump whose whole length was saved is not there; then its target has to be the next instruction.
            let k = moves.partition_point(|x| x.0 <= end) - 1;
            if k > 0 && moves[k].0 == end && moves[k].1 - moves[k - 1].1 == long {
                left_out.push((end - moves[k].1, a.at(to)));
            } else {
                all.push((round, a.at(to)));
            }
        }
    }
    let end = a.len();
    let found = disassemble("jumps", &a.code);
    assert_eq!(found.iter().map(|f| f.0).collect::<std::collections::BTreeSet<_>>().len(), found.len());
    // Where one ends up from here when jumps without a condition are followed; a round of nothing but jumps has no such place.
    let text_at = found.iter().map(|f| (f.0, f.1.as_str())).collect::<std::collections::HashMap<_, _>>();
    let target = |text: &str| u32::from_str_radix(text.split_whitespace().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let follow = |mut at: u32| {
        for _ in 0..2000 {
            match text_at.get(&at) {
                Some(t) if t.starts_with("jmp") => at = target(t),
                _ => return at,
            }
        }
        u32::MAX
    };
    for &(next, to) in &left_out {
        assert_eq!(follow(next), follow(to), "a jump that is needed was left out at {next:x}");
    }
    let left_out = left_out.len();
    let mut n = 0;
    let mut after_calls = Vec::new();
    for (k, (at, text)) in found.iter().enumerate() {
        let next = found.get(k + 1).map_or(end, |f| f.0);
        if text.starts_with("call") {
            after_calls.push(next);
            continue;
        }
        if !text.starts_with('j') {
            continue;
        }
        let to = target(text);
        assert_eq!(follow(to), follow(all[n].1), "jump {n} at {at:x}: {text}");
        let d = to as i64 - next as i64;
        match next - at {
            2 => short += 1,
            _ => {
                long += 1;
                missed += (-128..=127).contains(&d) as u32;
            }
        }
        n += 1;
    }
    assert_eq!(n, all.len());
    assert_eq!(after_calls, calls, "places of calls after the move");
    assert_eq!(a.relocs.iter().map(|r| r.at + 4).collect::<Vec<_>>(), calls);
    println!("jumps: {short} short, {long} long, {missed} of them could be short, {left_out} left out, {} calls", calls.len());
    assert!(missed * 20 < short);
    assert!(rooms > 100);
    assert!(short > 500 && long > 500 && left_out > 100);
}

#[test]
fn gaps() {
    let mut a = Asm::default();
    let mut ends = Vec::new();
    for n in 1..40 {
        let from = a.len();
        a.nop(n);
        assert_eq!(a.len() - from, n);
        ends.push(a.len());
    }
    let found = disassemble("gaps", &a.code);
    assert!(found.iter().all(|f| f.1.contains("nop")), "{found:?}");
    let starts = found.iter().map(|f| f.0).collect::<Vec<_>>();
    assert!(ends[..ends.len() - 1].iter().all(|e| starts.contains(e)));
}
