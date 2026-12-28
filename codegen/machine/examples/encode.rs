//! What encoding costs: a mix of instructions as in ordinary code, in functions of about 30 with four jumps, one thread.
use machine::x64::*;
use std::time::Instant;

fn main() {
    let mut a = Asm::default();
    let (functions, mut best) = (20_000u32, [f64::MAX; 2]);
    let mut count = 0;
    for _ in 0..15 {
        a.clear();
        count = 0;
        let mut finish = 0.0;
        let t = Instant::now();
        for f in 0..functions {
            let (from, first) = (a.len(), a.relocs.len());
            a.forget_labels();
            let l: [Label; 4] = std::array::from_fn(|_| a.label());
            let r = |k: u32| Reg(((f * 7 + k * 5) % 16) as u8);
            let i = |k: u32| Reg([0, 1, 2, 3, 6, 7, 8, 9][((f + k) % 8) as usize]);
            a.push(RBX);
            a.alu_ri(Alu::Sub, Size::Q, RSP, 32);
            for (n, &label) in l.iter().enumerate() {
                let n = n as u32 * 8 + f;
                a.mov_rr(Size::Q, r(n), r(n + 1));
                a.load(Size::Q, r(n + 2), Mem::at(r(n + 3), 8 * (n % 40) as i32));
                a.alu_rr(Alu::Add, Size::D, r(n), r(n + 2));
                a.lea(Size::Q, r(n + 1), Mem::indexed(r(n), i(n), 3, 16));
                a.alu_ri(Alu::Cmp, Size::Q, r(n + 1), (n % 300) as i32);
                a.jcc(Cond::ALL[(n % 16) as usize], l[(n % 4) as usize]);
                if n % 2 == 0 { a.call_sym(n) } else { a.store(Size::D, Mem::at(RSP, 8), r(n)) }
                a.place(label);
            }
            a.alu_ri(Alu::Add, Size::Q, RSP, 32);
            a.pop(RBX);
            a.plain(Plain::Ret);
            count += 5 + 28;
            let t = Instant::now();
            a.finish(from, first, |_, _| {});
            finish += t.elapsed().as_nanos() as f64;
        }
        let all = t.elapsed().as_nanos() as f64;
        best = [best[0].min(all - finish), best[1].min(finish)];
    }
    println!("{:.1} ns per instruction to encode, {:.0} ns per function to finish jumps (with the clock), {:.2} bytes per instruction", best[0] / count as f64, best[1] / functions as f64, a.len() as f64 / count as f64);
}
