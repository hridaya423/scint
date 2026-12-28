//! Every form that the assembler knows: `list` prints the lines, `code` our bytes for each.
#[path = "../../fill/src/assembler.rs"]
#[allow(dead_code)]
mod assembler;
use assembler::*;
fn main() {
    let mut all: Vec<String> = PLAIN.iter().map(|p| p.0.to_string()).collect();
    let regs = [0usize, 1, 3, 4, 5, 6, 7, 8, 12, 13, 15];
    for (n, _, _, _, number) in VECTORS {
        for (a, b) in [(0, 1), (7, 8), (9, 2), (15, 14)] {
            all.push(format!("{n} xmm{a}, xmm{b}{}", if number { if n.starts_with("cmp") { ", 6" } else { ", 17" } } else { "" }));
        }
    }
    for w in 0..4 {
        for (k, &d) in regs.iter().enumerate() {
            let (d, s) = (GENERAL[d][w], GENERAL[regs[(k * 5 + 3) % regs.len()]][w]);
            for n in TWO.iter().chain(&["mov", "test", "xchg"]) {
                all.push(format!("{n} {d}, {s}"));
                if TWO.contains(n) { all.push(format!("{n} {d}, -7")); }
            }
            for n in SHIFTS.iter().filter(|n| !n.is_empty()) { all.push(format!("{n} {d}, 5")); }
            for n in ONE.iter().filter(|n| !n.is_empty()).chain(&["inc", "dec"]) { all.push(format!("{n} {d}")); }
            if w > 0 {
                all.push(format!("imul {d}, {s}"));
                for c in CONDITIONS.iter().flat_map(|c| c.iter()) { all.push(format!("cmov{c} {d}, {s}")); }
            }
            if w >= 2 {
                all.push(format!("bswap {d}"));
                all.push(format!("movzx {d}, {}", GENERAL[regs[(k * 3 + 1) % regs.len()]][0]));
                all.push(format!("pmovmskb {d}, xmm{k}"));
                all.push(format!("crc32 {d}, {}", GENERAL[regs[(k * 3 + 1) % regs.len()]][0]));
                all.push(format!("crc32 {d}, {s}"));
            } else if w == 1 {
                all.push(format!("crc32 {}, {s}", GENERAL[regs[k]][2]));
            } else {
                for c in CONDITIONS.iter().flat_map(|c| c.iter()) { all.push(format!("set{c} {d}")); }
            }
        }
    }
    let at = ["[rax]", "[rbp]", "[r13]", "[r12]", "[rdi + 8]", "[r8 - 0x90]", "[rcx + rdx*8 + 4096]", "[r9 + r13]", "[rbp + r12*2 - 1]", "[rbx+rax*4]"];
    let size = ["byte", "word", "dword", "qword", "xmmword"];
    for (k, a) in at.iter().enumerate() {
        let r = GENERAL[regs[k]];
        for w in 0..4 {
            let (r, p) = (r[w], size[w]);
            for n in TWO.iter().chain(&["mov"]) { all.push(format!("{n} {r}, {a}")); all.push(format!("{n} {p} ptr {a}, {r}")); all.push(format!("{n} {p} ptr {a}, 100")); }
            for n in ["test", "xchg", "xadd", "cmpxchg"] { all.push(format!("{n} {a}, {r}")); }
            for n in TWO[..7].iter().chain(&["xadd", "cmpxchg"]) { all.push(format!("lock {n} {p} ptr {a}, {r}")); }
            for n in SHIFTS.iter().filter(|n| !n.is_empty()) { all.push(format!("{n} {p} ptr {a}, 5")); all.push(format!("{n} {p} ptr {a}, cl")); all.push(format!("{n} {r}, cl")); }
            for n in ONE.iter().filter(|n| !n.is_empty()).chain(&["inc", "dec"]) { all.push(format!("{n} {p} ptr {a}")); }
            for n in ["inc", "dec", "not", "neg"] { all.push(format!("lock {n} {p} ptr {a}")); }
            if w > 0 { all.push(format!("lea {r}, {a}")); all.push(format!("imul {r}, {a}")); all.push(format!("cmovl {r}, {p} ptr {a}")); all.push(format!("rdrand {r}")); all.push(format!("rdseed {r}")); }
            if w < 2 { all.push(format!("movzx ecx, {p} ptr {a}")); all.push(format!("movzx r9, {p} ptr {a}")); all.push(format!("movzx r10d, {r}")); }
            for n in ["mov", "add", "cmp", "test"] { all.push(format!("{n} {r}, 0x64")); if w > 1 { all.push(format!("{n} {r}, 305419896")); all.push(format!("{n} {r}, -70000")); } }
            if w == 1 { all.push(format!("add {r}, 1000")); all.push(format!("mov {r}, 65535")); }
            if w > 1 {
                let s = GENERAL[regs[(k * 7 + 2) % regs.len()]][w];
                for (n, _, _, _, third) in BITS {
                    all.push(format!("{n} {r}, {s}, {}", GENERAL[k][w]));
                    all.push(if third { format!("{n} {r}, {s}, {a}") } else { format!("{n} {r}, {a}, {s}") });
                }
                for (n, ..) in COUNTS { all.push(format!("{n} {r}, {s}")); all.push(format!("{n} {r}, {a}")); }
                for (n, _, _, out) in ACROSS { all.push(if out { format!("{n} {r}, xmm{}", 15 - k) } else { format!("{n} xmm{}, {r}", 15 - k) }); }
                let m = ["movd", "movq"][w - 2];
                all.push(format!("{m} {r}, xmm{}", 15 - k)); all.push(format!("{m} xmm{}, {r}", k + 4));
            }
        }
        all.push(format!("mov {}, 0x1122334455667788", r[3]));
        for n in ["cmpxchg16b", "lock cmpxchg16b"] { all.push(format!("{n} xmmword ptr {a}")); }
        for n in ["cmpxchg8b", "lock cmpxchg8b", ] { all.push(format!("{n} qword ptr {a}")); }
        for n in ["ldmxcsr", "stmxcsr"] { all.push(format!("{n} dword ptr {a}")); }
        for (j, (n, _, load, _, _)) in MOVES.iter().enumerate() {
            if *load != 0 { all.push(format!("{n} xmm{}, {a}", k + 5)); all.push(format!("{n} xmm{}, xmm{k}", k + 5)); }
            all.push(format!("{n} {a}, xmm{}", k + 5));
            if j < 6 { all.push(format!("v{n} xmm{}, {a}", k + 5)); all.push(format!("v{n} {a}, xmm{}", k + 5)); }
        }
        for (n, _, _, _, _, _, number) in THREE {
            let n8 = if number { ", 17" } else { "" };
            all.push(format!("{n} xmm{}, xmm{}, xmm{k}{n8}", k + 5, 15 - k)); all.push(format!("{n} xmm{}, xmm{}, {a}{n8}", k + 5, 15 - k));
        }
        for n in ["vfmaddss", "vfmaddsd"] { all.push(format!("{n} xmm{}, xmm{}, xmm{k}, xmm{}", k + 5, 15 - k, (k * 3) % 16)); }
        for (n, prefix, map, _, number) in VECTORS {
            if matches!(prefix, 0 | 0x66) && !(map == 0 && (n.ends_with("ss") || n.ends_with("sd"))) && !["roundss", "roundsd"].contains(&n) && k % 3 == 0 { all.push(format!("{n} xmm{}, {a}{}", k + 5, if number { if n.starts_with("cmp") { ", 6" } else { ", 17" } } else { "" })); }
        }
    }
    for c in CONDITIONS.iter().flat_map(|c| c.iter()) { all.push(format!("2: nop; j{c} 2b; j{c} 3f; add rax, 1; 3: nop; j{c} 2b")); }
    all.push("2: nop; jmp 2b; jmp 2f; 2: nop; jmp 2b".into());
    let list = std::env::args().nth(1).as_deref() == Some("list");
    for l in all {
        if list { println!("{l}"); } else { println!("{}", assemble(&l).map_or("unknown".into(), |c| c.iter().map(|b| format!("{b:02x}")).collect::<String>())); }
    }
}
