//! A small assembler for x86-64: Intel's syntax with registers, numbers, addresses made of registers, and jumps to numbered labels
//! nearby. A line with anything else is no instruction to it.
//! `cases/asm.sh` compares every form with the system's assembler.
pub const GENERAL: [[&str; 4]; 16] = [
    ["al", "ax", "eax", "rax"], ["cl", "cx", "ecx", "rcx"], ["dl", "dx", "edx", "rdx"], ["bl", "bx", "ebx", "rbx"],
    ["spl", "sp", "esp", "rsp"], ["bpl", "bp", "ebp", "rbp"], ["sil", "si", "esi", "rsi"], ["dil", "di", "edi", "rdi"],
    ["r8b", "r8w", "r8d", "r8"], ["r9b", "r9w", "r9d", "r9"], ["r10b", "r10w", "r10d", "r10"], ["r11b", "r11w", "r11d", "r11"],
    ["r12b", "r12w", "r12d", "r12"], ["r13b", "r13w", "r13d", "r13"], ["r14b", "r14w", "r14d", "r14"], ["r15b", "r15w", "r15d", "r15"],
];
/// Those that a function gives back unchanged.
pub const KEPT: u32 = 1 << 3 | 1 << 5 | 0xf << 12;

/// A general register, or 16 and more for xmm.
pub type R = u8;

#[derive(Clone, Copy, PartialEq)]
pub enum Arg {
    /// Register, and the logarithm of its width in bytes; 4 for xmm.
    Reg(R, u8),
    Number(i64),
    /// Base, index with the logarithm of its scale, distance, and the width if the text says it.
    At(R, Option<(R, u8)>, i32, Option<u8>),
}

pub fn argument(s: &str) -> Option<Arg> {
    if let Some(s) = s.strip_suffix(']') {
        let (size, s) = s.split_once('[')?;
        let mut size = size.split_whitespace();
        let width = match size.next() {
            None => None,
            Some(w) => Some(["byte", "word", "dword", "qword", "xmmword"].iter().position(|n| *n == w)? as u8),
        };
        if width.is_some() && size.next() != Some("ptr") || size.next().is_some() {
            return None;
        }
        let (mut base, mut index, mut by) = (None, None, 0i64);
        for part in s.replace('-', "+-").split('+').map(str::trim).filter(|p| !p.is_empty()) {
            if let Some((r, n)) = part.split_once('*') {
                let (Arg::Reg(r, 3), Arg::Number(n @ (1 | 2 | 4 | 8))) = (argument(r.trim())?, argument(n.trim())?) else { return None };
                if index.replace((r, n.trailing_zeros() as u8)).is_some() {
                    return None;
                }
                continue;
            }
            match argument(&part.replace("- ", "-"))? {
                Arg::Reg(r, 3) if base.is_none() => base = Some(r),
                Arg::Reg(r, 3) if index.is_none() => index = Some((r, 0)),
                Arg::Number(n) => by = by.checked_add(n)?,
                _ => return None,
            }
        }
        // The stack is not where the text expects it: the instructions are in a function of their own.
        if base == Some(4) || index.is_some_and(|i| i.0 == 4) {
            return None;
        }
        return Some(Arg::At(base?, index, by.try_into().ok()?, width));
    }
    if let Some(n) = s.strip_prefix("xmm") {
        return n.parse().ok().filter(|n| *n < 16).map(|n: u8| Arg::Reg(16 + n, 4));
    }
    for (r, names) in GENERAL.iter().enumerate() {
        if let Some(w) = names.iter().position(|n| *n == s) {
            return Some(Arg::Reg(r as u8, w as u8));
        }
    }
    let (minus, n) = s.strip_prefix('-').map_or((false, s), |n| (true, n));
    let n = n.strip_prefix("0x").map_or_else(|| n.parse::<i64>().ok(), |h| i64::from_str_radix(h, 16).ok())?;
    Some(Arg::Number(if minus { -n } else { n }))
}

fn high(rm: Arg) -> (u8, u8) {
    match rm {
        Arg::Reg(r, _) => (r >> 3 & 1, 0),
        Arg::At(b, i, ..) => (b >> 3, i.map_or(0, |i| i.0 >> 3)),
        Arg::Number(_) => (0, 0),
    }
}
/// The bytes that name the two operands.
fn operands(o: &mut Vec<u8>, reg: u8, rm: Arg) {
    let reg = (reg & 7) << 3;
    match rm {
        Arg::Reg(r, _) => o.push(0xc0 | reg | r & 7),
        Arg::At(b, index, by, _) => {
            let long = i8::try_from(by).is_err();
            let mode = if by == 0 && b & 7 != 5 { 0 } else if long { 0x80 } else { 0x40 };
            if index.is_some() || b & 7 == 4 {
                let (i, scale) = index.unwrap_or((4, 0));
                o.extend([mode | reg | 4, scale << 6 | (i & 7) << 3 | b & 7]);
            } else {
                o.push(mode | reg | b & 7);
            }
            match mode {
                0 => {}
                0x40 => o.push(by as u8),
                _ => o.extend(by.to_le_bytes()),
            }
        }
        Arg::Number(_) => {}
    }
}
/// Prefix, REX, opcode, operands.
fn put(o: &mut Vec<u8>, prefix: u8, op: &[u8], wide: bool, byte: bool, reg: u8, rm: Arg) {
    if prefix != 0 {
        o.push(prefix);
    }
    let (b, x) = high(rm);
    let rex = 0x40 | (wide as u8) << 3 | (reg >> 3 & 1) << 2 | x << 1 | b;
    if rex != 0x40 || byte {
        o.push(rex);
    }
    o.extend_from_slice(op);
    operands(o, reg, rm);
}
/// The newer encoding with a third operand. `map` 1 is 0f, 2 is 0f38, 3 is 0f3a.
fn vex(o: &mut Vec<u8>, prefix: u8, map: u8, op: u8, wide: bool, reg: u8, third: u8, rm: Arg) {
    let (b, x) = high(rm);
    let p = [0, 0x66, 0xf3, 0xf2].iter().position(|q| *q == prefix).unwrap() as u8;
    let r = (!reg >> 3 & 1) << 7;
    let last = (!third & 15) << 3 | p;
    if map == 1 && !wide && b == 0 && x == 0 {
        o.extend([0xc5, r | last]);
    } else {
        o.extend([0xc4, r | (x ^ 1) << 6 | (b ^ 1) << 5 | map, (wide as u8) << 7 | last]);
    }
    o.push(op);
    operands(o, reg, rm);
}

pub const PLAIN: [(&str, &[u8]); 24] = [
    ("rdpmc", &[0x0f, 0x33]),
    ("lahf", &[0x9f]), ("sahf", &[0x9e]),
    ("syscall", &[0x0f, 0x05]), ("cpuid", &[0x0f, 0xa2]), ("nop", &[0x90]), ("pause", &[0xf3, 0x90]), ("mfence", &[0x0f, 0xae, 0xf0]),
    ("lfence", &[0x0f, 0xae, 0xe8]), ("sfence", &[0x0f, 0xae, 0xf8]), ("rdtsc", &[0x0f, 0x31]), ("rdtscp", &[0x0f, 0x01, 0xf9]),
    ("xgetbv", &[0x0f, 0x01, 0xd0]), ("ud2", &[0x0f, 0x0b]), ("int3", &[0xcc]), ("cld", &[0xfc]), ("std", &[0xfd]), ("emms", &[0x0f, 0x77]),
    ("rep movsb", &[0xf3, 0xa4]), ("rep stosb", &[0xf3, 0xaa]), ("rep movsd", &[0xf3, 0xa5]), ("rep stosd", &[0xf3, 0xab]),
    ("rep movsq", &[0xf3, 0x48, 0xa5]), ("rep stosq", &[0xf3, 0x48, 0xab]),
];
/// The place in the list is the number in the opcode.
pub const TWO: [&str; 8] = ["add", "or", "adc", "sbb", "and", "sub", "xor", "cmp"];
pub const SHIFTS: [&str; 8] = ["rol", "ror", "rcl", "rcr", "shl", "shr", "", "sar"];
pub const ONE: [&str; 8] = ["", "", "not", "neg", "mul", "imul", "div", "idiv"];
pub const CONDITIONS: [&[&str]; 16] = [
    &["o"], &["no"], &["b", "c", "nae"], &["ae", "nc", "nb"], &["e", "z"], &["ne", "nz"], &["be", "na"], &["a", "nbe"],
    &["s"], &["ns"], &["p", "pe"], &["np", "po"], &["l", "nge"], &["ge", "nl"], &["le", "ng"], &["g", "nle"],
];
/// On vectors: prefix, bytes before the opcode after 0f, opcode, and whether a number follows.
pub const VECTORS: [(&str, u8, u8, u8, bool); 114] = [
    ("pshufb", 0x66, 0x38, 0x00, false), ("phaddw", 0x66, 0x38, 0x01, false), ("phaddd", 0x66, 0x38, 0x02, false), ("phaddsw", 0x66, 0x38, 0x03, false),
    ("pmaddubsw", 0x66, 0x38, 0x04, false), ("phsubw", 0x66, 0x38, 0x05, false), ("phsubd", 0x66, 0x38, 0x06, false), ("phsubsw", 0x66, 0x38, 0x07, false),
    ("psignb", 0x66, 0x38, 0x08, false), ("psignw", 0x66, 0x38, 0x09, false), ("psignd", 0x66, 0x38, 0x0a, false), ("pmulhrsw", 0x66, 0x38, 0x0b, false),
    ("packusdw", 0x66, 0x38, 0x2b, false), ("ptest", 0x66, 0x38, 0x17, false), ("phminposuw", 0x66, 0x38, 0x41, false),
    ("aesimc", 0x66, 0x38, 0xdb, false), ("aesenc", 0x66, 0x38, 0xdc, false), ("aesenclast", 0x66, 0x38, 0xdd, false), ("aesdec", 0x66, 0x38, 0xde, false),
    ("aesdeclast", 0x66, 0x38, 0xdf, false), ("aeskeygenassist", 0x66, 0x3a, 0xdf, true), ("pclmulqdq", 0x66, 0x3a, 0x44, true), ("mpsadbw", 0x66, 0x3a, 0x42, true),
    ("pcmpestri", 0x66, 0x3a, 0x61, true), ("pcmpistri", 0x66, 0x3a, 0x63, true),
    ("sha1rnds4", 0, 0x3a, 0xcc, true), ("sha1nexte", 0, 0x38, 0xc8, false), ("sha1msg1", 0, 0x38, 0xc9, false), ("sha1msg2", 0, 0x38, 0xca, false),
    ("sha256rnds2", 0, 0x38, 0xcb, false), ("sha256msg1", 0, 0x38, 0xcc, false), ("sha256msg2", 0, 0x38, 0xcd, false),
    ("pmaddwd", 0x66, 0, 0xf5, false), ("psadbw", 0x66, 0, 0xf6, false), ("packsswb", 0x66, 0, 0x63, false), ("packuswb", 0x66, 0, 0x67, false),
    ("packssdw", 0x66, 0, 0x6b, false), ("pmulhuw", 0x66, 0, 0xe4, false), ("pmulhw", 0x66, 0, 0xe5, false), ("pmuludq", 0x66, 0, 0xf4, false),
    ("pcmpgtb", 0x66, 0, 0x64, false), ("pcmpgtw", 0x66, 0, 0x65, false), ("pcmpgtd", 0x66, 0, 0x66, false),
    ("pcmpeqb", 0x66, 0, 0x74, false), ("pcmpeqw", 0x66, 0, 0x75, false), ("pcmpeqd", 0x66, 0, 0x76, false),
    ("pand", 0x66, 0, 0xdb, false), ("pandn", 0x66, 0, 0xdf, false), ("por", 0x66, 0, 0xeb, false), ("pxor", 0x66, 0, 0xef, false),
    ("paddb", 0x66, 0, 0xfc, false), ("paddw", 0x66, 0, 0xfd, false), ("paddd", 0x66, 0, 0xfe, false), ("paddq", 0x66, 0, 0xd4, false),
    ("psubb", 0x66, 0, 0xf8, false), ("psubd", 0x66, 0, 0xfa, false), ("psubw", 0x66, 0, 0xf9, false), ("psubq", 0x66, 0, 0xfb, false),
    ("psllw", 0x66, 0, 0xf1, false), ("pslld", 0x66, 0, 0xf2, false), ("psllq", 0x66, 0, 0xf3, false),
    ("psrlw", 0x66, 0, 0xd1, false), ("psrld", 0x66, 0, 0xd2, false), ("psrlq", 0x66, 0, 0xd3, false),
    ("psraw", 0x66, 0, 0xe1, false), ("psrad", 0x66, 0, 0xe2, false), ("pshufd", 0x66, 0, 0x70, true),
    ("pcmpestrm", 0x66, 0x3a, 0x60, true), ("pcmpistrm", 0x66, 0x3a, 0x62, true),
    ("dpps", 0x66, 0x3a, 0x40, true), ("dppd", 0x66, 0x3a, 0x41, true), ("insertps", 0x66, 0x3a, 0x21, true),
    ("roundps", 0x66, 0x3a, 0x08, true), ("roundpd", 0x66, 0x3a, 0x09, true), ("roundss", 0x66, 0x3a, 0x0a, true), ("roundsd", 0x66, 0x3a, 0x0b, true),
    ("addss", 0xf3, 0, 0x58, false), ("addsd", 0xf2, 0, 0x58, false), ("mulss", 0xf3, 0, 0x59, false), ("mulsd", 0xf2, 0, 0x59, false),
    ("subss", 0xf3, 0, 0x5c, false), ("subsd", 0xf2, 0, 0x5c, false), ("divss", 0xf3, 0, 0x5e, false), ("divsd", 0xf2, 0, 0x5e, false),
    ("minps", 0, 0, 0x5d, false), ("minpd", 0x66, 0, 0x5d, false), ("minss", 0xf3, 0, 0x5d, false), ("minsd", 0xf2, 0, 0x5d, false),
    ("maxps", 0, 0, 0x5f, false), ("maxpd", 0x66, 0, 0x5f, false), ("maxss", 0xf3, 0, 0x5f, false), ("maxsd", 0xf2, 0, 0x5f, false),
    ("sqrtps", 0, 0, 0x51, false), ("sqrtpd", 0x66, 0, 0x51, false), ("sqrtss", 0xf3, 0, 0x51, false), ("sqrtsd", 0xf2, 0, 0x51, false),
    ("rsqrtps", 0, 0, 0x52, false), ("rsqrtss", 0xf3, 0, 0x52, false), ("rcpps", 0, 0, 0x53, false), ("rcpss", 0xf3, 0, 0x53, false),
    ("cvtps2dq", 0x66, 0, 0x5b, false), ("cvttps2dq", 0xf3, 0, 0x5b, false), ("cvtpd2dq", 0xf2, 0, 0xe6, false), ("cvttpd2dq", 0x66, 0, 0xe6, false),
    ("cvtsd2ss", 0xf2, 0, 0x5a, false), ("cvtss2sd", 0xf3, 0, 0x5a, false),
    ("comiss", 0, 0, 0x2f, false), ("comisd", 0x66, 0, 0x2f, false), ("ucomiss", 0, 0, 0x2e, false), ("ucomisd", 0x66, 0, 0x2e, false),
    ("cmpps", 0, 0, 0xc2, true), ("cmppd", 0x66, 0, 0xc2, true), ("cmpss", 0xf3, 0, 0xc2, true), ("cmpsd", 0xf2, 0, 0xc2, true),
];

/// Between vector registers and memory: prefix, the opcode for each direction, and the width of the memory.
pub const MOVES: [(&str, u8, u8, u8, u8); 9] = [
    ("movdqa", 0x66, 0x6f, 0x7f, 4), ("movdqu", 0xf3, 0x6f, 0x7f, 4), ("movaps", 0, 0x28, 0x29, 4), ("movups", 0, 0x10, 0x11, 4),
    ("movapd", 0x66, 0x28, 0x29, 4), ("movupd", 0x66, 0x10, 0x11, 4), ("movss", 0xf3, 0x10, 0x11, 2), ("movsd", 0xf2, 0x10, 0x11, 3),
    ("movntdq", 0x66, 0, 0xe7, 4),
];
/// Three vectors: prefix, map, opcode, wide, the width of the third in memory, and whether a number follows.
pub const THREE: [(&str, u8, u8, u8, bool, u8, bool); 18] = [
    ("vfmadd132ss", 0x66, 2, 0x99, false, 2, false), ("vfmadd213ss", 0x66, 2, 0xa9, false, 2, false), ("vfmadd231ss", 0x66, 2, 0xb9, false, 2, false),
    ("vfmadd132sd", 0x66, 2, 0x99, true, 3, false), ("vfmadd213sd", 0x66, 2, 0xa9, true, 3, false), ("vfmadd231sd", 0x66, 2, 0xb9, true, 3, false),
    ("vfmadd132ps", 0x66, 2, 0x98, false, 4, false), ("vfmadd213ps", 0x66, 2, 0xa8, false, 4, false), ("vfmadd231ps", 0x66, 2, 0xb8, false, 4, false),
    ("vfmadd132pd", 0x66, 2, 0x98, true, 4, false), ("vfmadd213pd", 0x66, 2, 0xa8, true, 4, false), ("vfmadd231pd", 0x66, 2, 0xb8, true, 4, false),
    ("vcmpps", 0, 1, 0xc2, false, 4, true), ("vcmppd", 0x66, 1, 0xc2, false, 4, true), ("vcmpss", 0xf3, 1, 0xc2, false, 2, true),
    ("vcmpsd", 0xf2, 1, 0xc2, false, 3, true), ("vpermilps", 0x66, 2, 0x0c, false, 4, false), ("vpermilpd", 0x66, 2, 0x0d, false, 4, false),
];
/// Three general registers: prefix, map, opcode, and whether the third is the one that may be in memory.
pub const BITS: [(&str, u8, u8, u8, bool); 9] = [
    ("andn", 0, 2, 0xf2, true), ("pdep", 0xf2, 2, 0xf5, true), ("pext", 0xf3, 2, 0xf5, true), ("mulx", 0xf2, 2, 0xf6, true), ("bzhi", 0, 2, 0xf5, false),
    ("bextr", 0, 2, 0xf7, false), ("shlx", 0x66, 2, 0xf7, false), ("shrx", 0xf2, 2, 0xf7, false), ("sarx", 0xf3, 2, 0xf7, false),
];
/// Between a vector and a general register: prefix, opcode, and whether the general one is written.
pub const ACROSS: [(&str, u8, u8, bool); 6] = [
    ("cvtss2si", 0xf3, 0x2d, true), ("cvttss2si", 0xf3, 0x2c, true), ("cvtsd2si", 0xf2, 0x2d, true), ("cvttsd2si", 0xf2, 0x2c, true),
    ("cvtsi2ss", 0xf3, 0x2a, false), ("cvtsi2sd", 0xf2, 0x2a, false),
];

/// Prefix, opcode and whether the one before it is 0f38, for two general registers of which the second may be in memory.
pub const COUNTS: [(&str, u8, u8, bool); 7] = [
    ("popcnt", 0xf3, 0xb8, false), ("tzcnt", 0xf3, 0xbc, false), ("lzcnt", 0xf3, 0xbd, false), ("bsf", 0, 0xbc, false), ("bsr", 0, 0xbd, false),
    ("adcx", 0x66, 0xf6, true), ("adox", 0xf3, 0xf6, true),
];

/// The machine code of lines in Intel's syntax, or nothing if there is a word in it that is not known here.
pub fn assemble(text: &str) -> Option<Vec<u8>> {
    let mut o = Vec::new();
    let mut labels: Vec<(String, usize)> = vec![];
    // Where a distance is missing, and the label it leads to.
    let mut open: Vec<(usize, String)> = vec![];
    for line in text.split(['\n', ';']) {
        let mut line = line.to_string();
        while let Some(a) = line.find("/*") {
            let b = a + 2 + line[a + 2..].find("*/")?;
            line.replace_range(a..b + 2, " ");
        }
        let mut line = line.split('#').next().unwrap().split("//").next().unwrap().trim().to_ascii_lowercase();
        while let Some((l, rest)) = line.split_once(':') {
            if l.is_empty() || !l.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut k = 0;
            while k < open.len() {
                if open[k].1 == l {
                    let at = open.swap_remove(k).0;
                    o[at] = i8::try_from(o.len() - at - 1).ok()? as u8;
                } else {
                    k += 1;
                }
            }
            labels.push((l.to_string(), o.len()));
            line = rest.trim().to_string();
        }
        if line.is_empty() {
            continue;
        }
        if let Some((name, to)) = line.split_once(char::is_whitespace) && name.starts_with('j') {
            let to = to.trim();
            o.push(if name == "jmp" { 0xeb } else { 0x70 | condition(&name[1..])? });
            if let Some(l) = to.strip_suffix('f') {
                open.push((o.len(), l.to_string()));
                o.push(0);
            } else {
                let l = to.strip_suffix('b')?;
                let to = labels.iter().rev().find(|x| x.0 == l)?.1;
                o.push(i8::try_from(to as i64 - o.len() as i64 - 1).ok()? as u8);
            }
            continue;
        }
        one(&line, &mut o)?;
    }
    open.is_empty().then_some(o)
}

/// AT&T register operands put the destination last. Check explicit size suffixes before dropping them.
pub fn assemble_att(text: &str) -> Option<Vec<u8>> {
    let mut code = Vec::new();
    for line in text.split(['\n', ';']) {
        let line = line.split('#').next()?.trim().to_ascii_lowercase();
        if line.is_empty() {
            continue;
        }
        let Some((mnemonic, args)) = line.split_once(char::is_whitespace) else {
            one(&line, &mut code)?;
            continue;
        };
        let (prefix, mnemonic, args) = if mnemonic == "lock" {
            let (name, rest) = args.trim().split_once(char::is_whitespace)?;
            ("lock ", name, rest)
        } else {
            ("", mnemonic, args)
        };
        let (src, dst) = args.split_once(',')?;
        let src = src.trim().strip_prefix('%')?;
        let Arg::Reg(0..16, w) = argument(src)? else { return None };
        let valid = |name: &str| TWO.contains(&name) || matches!(name, "mov" | "xchg" | "test" | "xadd" | "cmpxchg");
        let name = if valid(mnemonic) { mnemonic } else { mnemonic.strip_suffix(['b', 'w', 'l', 'q'][w as usize])? };
        if !valid(name) {
            return None;
        }
        let dst = dst.trim();
        if let Some(base) = dst.strip_prefix("(%").and_then(|s| s.strip_suffix(')')) {
            if !matches!(argument(base)?, Arg::Reg(0..16, 3)) {
                return None;
            }
            one(&format!("{prefix}{name} [{base}],{src}"), &mut code)?;
        } else {
            let dst = dst.strip_prefix('%')?;
            if !matches!(argument(dst)?, Arg::Reg(0..16, width) if width == w) {
                return None;
            }
            one(&format!("{prefix}{name} {dst},{src}"), &mut code)?;
        }
    }
    Some(code)
}

fn one(line: &str, o: &mut Vec<u8>) -> Option<()> {
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((_, code)) = PLAIN.iter().find(|p| p.0 == words) {
        o.extend_from_slice(code);
        return Some(());
    }
    let (mut name, mut rest) = line.split_once(char::is_whitespace)?;
    let lock = name == "lock";
    if lock {
        (name, rest) = rest.trim().split_once(char::is_whitespace)?;
    }
    let args = rest.split(',').map(|a| argument(a.trim())).collect::<Option<Vec<_>>>()?;
    if lock {
        let writes = TWO[..7].contains(&name) || matches!(name, "inc" | "dec" | "not" | "neg" | "xchg" | "xadd" | "cmpxchg" | "cmpxchg8b" | "cmpxchg16b");
        if !writes || !matches!(args[0], Arg::At(..)) {
            return None;
        }
        o.push(0xf0);
    }
    use Arg::{At, Number, Reg};
    // An xmm register or memory of that width.
    let x = |a: Arg, width: u8| matches!(a, Reg(_, 4)) || matches!(a, At(.., w) if w.is_none_or(|w| w == width));
    // A general register of that width, or memory.
    let g = |a: Arg, width: u8| matches!(a, Reg(_, w) if w == width) || matches!(a, At(.., w) if w.is_none_or(|w| w == width));
    let byte_of = |n: i64| (0..256).contains(&n).then_some(n as u8);
    if let Some(&(_, prefix, load, store, width)) = MOVES.iter().find(|v| v.0 == name) {
        match args[..] {
            [Reg(d, 4), s] if load != 0 && x(s, width) => put(o, prefix, &[0x0f, load], false, false, d, s),
            [d @ At(..), Reg(s, 4)] if x(d, width) => put(o, prefix, &[0x0f, store], false, false, s, d),
            _ => return None,
        }
        return Some(());
    }
    if let Some(&(_, prefix, load, store, _)) = name.strip_prefix('v').and_then(|n| MOVES[..6].iter().find(|v| v.0 == n)) {
        match args[..] {
            [Reg(d, 4), s] if x(s, 4) => vex(o, prefix, 1, load, false, d, 0, s),
            [d @ At(..), Reg(s, 4)] if x(d, 4) => vex(o, prefix, 1, store, false, s, 0, d),
            _ => return None,
        }
        return Some(());
    }
    if let Some(&(_, prefix, map, op, number)) = VECTORS.iter().find(|v| v.0 == name) {
        // Of the scalar ones only registers, and the rest reads 16 bytes from memory.
        let whole = matches!(prefix, 0 | 0x66) && !name.ends_with("ss") && !name.ends_with("sd") || name.starts_with("sha");
        let (&Reg(d, 4), &s, last) = (args.first()?, args.get(1)?, args.get(2)) else { return None };
        if !matches!(s, Reg(_, 4)) && !(whole && x(s, 4)) {
            return None;
        }
        let code: &[u8] = if map == 0 { &[0x0f, op] } else { &[0x0f, map, op] };
        put(o, prefix, code, false, false, d, s);
        match (number, last) {
            (false, None) => {}
            (true, Some(&Number(n))) if args.len() == 3 => o.push(byte_of(n)?),
            _ => return None,
        }
        return Some(());
    }
    if let Some(&(_, prefix, map, op, wide, width, number)) = THREE.iter().find(|v| v.0 == name) {
        let (&Reg(d, 4), &Reg(a, 4), &b, last) = (args.first()?, args.get(1)?, args.get(2)?, args.get(3)) else { return None };
        if !x(b, width) {
            return None;
        }
        vex(o, prefix, map, op, wide, d, a, b);
        match (number, last) {
            (false, None) => {}
            (true, Some(&Number(n))) if args.len() == 4 => o.push(byte_of(n)?),
            _ => return None,
        }
        return Some(());
    }
    if let Some(&(_, prefix, map, op, third)) = BITS.iter().find(|v| v.0 == name) {
        let [Reg(d, w @ 2..=3), a, b] = args[..] else { return None };
        let (rm, Reg(r, v)) = (if third { (b, a) } else { (a, b) }) else { return None };
        if v != w || !g(rm, w) {
            return None;
        }
        vex(o, prefix, map, op, w == 3, d, r, rm);
        return Some(());
    }
    if let Some(&(_, prefix, op, out)) = ACROSS.iter().find(|v| v.0 == name) {
        let (r, x, w) = match args[..] {
            [Reg(d, w @ 2..=3), s @ Reg(_, 4)] if out => (d, s, w),
            [Reg(d, 4), s @ Reg(_, w @ 2..=3)] if !out => (d, s, w),
            _ => return None,
        };
        put(o, prefix, &[0x0f, op], w == 3, false, r, x);
        return Some(());
    }
    // 16 bits: a prefix. 8 bits: the opcode before, and always REX, so that sil is not dh.
    let head = |w: u8| (if w == 1 { 0x66 } else { 0 }, (w != 0) as u8, w == 3, w == 0);
    match args[..] {
        [Reg(d, 4), Reg(a, 4), Reg(b, 4), Reg(c, 4)] if name == "vfmaddss" || name == "vfmaddsd" => {
            vex(o, 0x66, 3, if name == "vfmaddss" { 0x6a } else { 0x6b }, true, d, a, Reg(c, 4));
            o.push((b & 15) << 4);
        }
        [Reg(d, 2..=3), s @ Reg(_, 4)] if name == "pmovmskb" => put(o, 0x66, &[0x0f, 0xd7], false, false, d, s),
        [Reg(x, 4), r @ Reg(_, w @ 2..=3)] if name == ["movd", "movq"][w as usize - 2] => put(o, 0x66, &[0x0f, 0x6e], w == 3, false, x, r),
        [r @ Reg(_, w @ 2..=3), Reg(x, 4)] if name == ["movd", "movq"][w as usize - 2] => put(o, 0x66, &[0x0f, 0x7e], w == 3, false, x, r),
        [Reg(d, w @ 2..=3), s @ Reg(_, v)] if name == "crc32" && (w == 2 && v < 3 || w == 3 && (v == 0 || v == 3)) => {
            if v == 1 {
                o.push(0x66);
            }
            put(o, 0xf2, &[0x0f, 0x38, 0xf0 | (v != 0) as u8], w == 3, v == 0, d, s);
        }
        [Reg(d, w @ 1..=3), s @ At(..)] if name == "lea" => {
            let (p, _, wide, _) = head(w);
            put(o, p, &[0x8d], wide, false, d, s);
        }
        [Reg(d, w @ 2..=3), s] if g(s, w) && COUNTS.iter().any(|c| c.0 == name) => {
            let &(_, prefix, op, far) = COUNTS.iter().find(|c| c.0 == name)?;
            let (near, long) = ([0x0f, op], [0x0f, 0x38, op]);
            put(o, prefix, if far { &long } else { &near }, w == 3, false, d, s);
        }
        [Reg(d, w @ 1..=3), s] if (name == "imul" || name.starts_with("cmov")) && g(s, w) => {
            let (p, _, wide, _) = head(w);
            let op = if name == "imul" { 0xaf } else { 0x40 | condition(&name[4..])? };
            put(o, p, &[0x0f, op], wide, false, d, s);
        }
        [Reg(d, w @ 2..=3), s @ (Reg(_, v @ 0..=1) | At(.., Some(v @ 0..=1)))] if name == "movzx" => put(o, 0, &[0x0f, 0xb6 | v], w == 3, true, d, s),
        [d @ (Reg(_, w) | At(.., Some(w))), Reg(1, 0)] if w < 4 && SHIFTS.contains(&name) => {
            let (p, more, wide, byte) = head(w);
            put(o, p, &[0xd2 | more], wide, byte, SHIFTS.iter().position(|x| *x == name)? as u8, d);
        }
        // To the first operand, which may be in memory.
        [d, Reg(s, w)] if w < 4 && g(d, w) => {
            let (p, more, wide, byte) = head(w);
            if let Some(k) = TWO.iter().position(|n| *n == name) {
                put(o, p, &[(k as u8) << 3 | more], wide, byte, s, d);
            } else if let Some(op) = [("mov", 0x88), ("test", 0x84), ("xchg", 0x86)].iter().find(|x| x.0 == name) {
                put(o, p, &[op.1 | more], wide, byte, s, d);
            } else if let Some(op) = [("xadd", 0xc0), ("cmpxchg", 0xb0)].iter().find(|x| x.0 == name) {
                put(o, p, &[0x0f, op.1 | more], wide, byte, s, d);
            } else {
                return None;
            }
        }
        // From memory.
        [Reg(d, w), s @ At(..)] if w < 4 && g(s, w) => {
            let (p, more, wide, byte) = head(w);
            let op = match name {
                "mov" => 0x8a,
                "test" => 0x84,
                "xchg" => 0x86,
                _ => (TWO.iter().position(|n| *n == name)? as u8) << 3 | 2,
            };
            put(o, p, &[op | more], wide, byte, d, s);
        }
        [d @ (Reg(_, w) | At(.., Some(w))), Number(n)] if w < 4 => {
            let (p, more, wide, byte) = head(w);
            let number = |o: &mut Vec<u8>| -> Option<()> {
                match w {
                    0 => o.push(i8::try_from(n).map(|n| n as u8).or(u8::try_from(n)).ok()?),
                    1 => o.extend(i16::try_from(n).map(|n| n as u16).or(u16::try_from(n)).ok()?.to_le_bytes()),
                    2 => o.extend(i32::try_from(n).map(|n| n as u32).or(u32::try_from(n)).ok()?.to_le_bytes()),
                    _ => o.extend(i32::try_from(n).ok()?.to_le_bytes()),
                }
                Some(())
            };
            if let Some(k) = SHIFTS.iter().position(|x| *x == name) {
                if !(0..64).contains(&n) {
                    return None;
                }
                put(o, p, &[0xc0 | more], wide, byte, k as u8, d);
                o.push(n as u8);
            } else if name == "mov" && w == 3 && i32::try_from(n).is_err() {
                let Reg(r, _) = d else { return None };
                o.extend([0x48 | r >> 3, 0xb8 | r & 7]);
                o.extend(n.to_le_bytes());
            } else if name == "mov" || name == "test" {
                put(o, p, &[if name == "mov" { 0xc6 } else { 0xf6 } | more], wide, byte, 0, d);
                number(o)?;
            } else {
                let k = TWO.iter().position(|x| *x == name)?;
                if w != 0 && let Ok(n) = i8::try_from(n) {
                    put(o, p, &[0x83], wide, byte, k as u8, d);
                    o.push(n as u8);
                } else {
                    put(o, p, &[0x80 | more], wide, byte, k as u8, d);
                    number(o)?;
                }
            }
        }
        [d @ At(.., w)] if name == "cmpxchg16b" && w.is_none_or(|w| w == 4) => put(o, 0, &[0x0f, 0xc7], true, false, 1, d),
        [d @ At(.., w)] if name == "cmpxchg8b" && w.is_none_or(|w| w == 3) => put(o, 0, &[0x0f, 0xc7], false, false, 1, d),
        [d @ At(.., w)] if (name == "ldmxcsr" || name == "stmxcsr") && w.is_none_or(|w| w == 2) => put(o, 0, &[0x0f, 0xae], false, false, 2 + (name == "stmxcsr") as u8, d),
        [d @ (Reg(_, w) | At(.., Some(w)))] if w < 4 => {
            let (p, more, wide, byte) = head(w);
            if let Some(c) = name.strip_prefix("set") {
                if w != 0 {
                    return None;
                }
                put(o, 0, &[0x0f, 0x90 | condition(c)?], false, true, 0, d);
            } else if name == "rdrand" || name == "rdseed" {
                if w == 0 || !matches!(d, Reg(..)) {
                    return None;
                }
                put(o, p, &[0x0f, 0xc7], wide, false, 6 + (name == "rdseed") as u8, d);
            } else if name == "bswap" && w >= 2 {
                let Reg(d, _) = d else { return None };
                let rex = 0x40 | (wide as u8) << 3 | d >> 3;
                if rex != 0x40 {
                    o.push(rex);
                }
                o.extend([0x0f, 0xc8 | d & 7]);
            } else if name == "inc" || name == "dec" {
                put(o, p, &[0xfe | more], wide, byte, (name == "dec") as u8, d);
            } else {
                let k = ONE.iter().position(|x| *x == name)?;
                put(o, p, &[0xf6 | more], wide, byte, k as u8, d);
            }
        }
        _ => return None,
    }
    Some(())
}
fn condition(c: &str) -> Option<u8> {
    CONDITIONS.iter().position(|n| n.contains(&c)).map(|k| k as u8)
}

/// Load or store of a whole register at a small distance from an address.
pub fn access(o: &mut Vec<u8>, r: R, base: R, at: u32, store: bool) {
    let (reg, xmm) = (r & 15, r >= 16);
    let rex = 0x40 | (!xmm as u8) << 3 | reg >> 3 << 2 | base >> 3;
    if rex != 0x40 {
        o.push(rex);
    }
    if xmm {
        o.extend([0x0f, 0x10 | store as u8]);
    } else {
        o.push(if store { 0x89 } else { 0x8b });
    }
    o.push(0x80 | (reg & 7) << 3 | base & 7);
    if base & 7 == 4 {
        o.push(0x24);
    }
    o.extend(at.to_le_bytes());
}
