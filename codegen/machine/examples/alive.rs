//! What registers have to deal with in real functions: how many values are alive at once, and what lives across calls.
use form::*;

fn main() {
    let files = std::env::args().skip(1).collect::<Vec<_>>();
    let mut p = form::world::Program::default();
    for f in &files {
        p.read(f, &std::fs::read_to_string(f).unwrap()).unwrap();
    }
    let mut s = Stats::default();
    p.bodies().for_each(|b| s.add(b));
    s.print();
}

#[derive(Default)]
struct Stats {
    insts: Vec<usize>,
    most: Vec<usize>,
    most_float: Vec<usize>,
    values: usize,
    over_hot_call: usize,
    over_cold_call: usize,
    calls: [usize; 2],
    loops: usize,
    loop_most: Vec<usize>,
    loop_calls: usize,
    compares: [usize; 2],
    loads: [usize; 2],
    slots: usize,
    slot_ops: usize,
    memory: usize,
    ops: std::collections::HashMap<&'static str, usize>,
}
impl Stats {
    fn add(&mut self, b: &Body) {
        let n = b.insts.len();
        let words = n.div_ceil(64);
        let is_float = |v: usize| matches!(b.insts[v].ty, Ty::F32 | Ty::F64 | Ty::V128 | Ty::V256) && b.insts[v].op != Op::Cmp;
        let mut uses = Vec::new();
        b.count_uses(&mut uses);
        let mut live_in = vec![0u64; words * b.blocks.len()];
        let read = |i: &Inst, f: &mut dyn FnMut(u32)| {
            let mut g = |r: Ref| if let Kind::Value(v) = r.kind() { if r != Ref::NONE { f(v) } };
            let [x, y, z] = i.op.operands();
            if x && i.op != Op::Watch { g(i.a) }
            if y { g(i.b) }
            if z { g(Ref(i.c)) }
            if i.op.has_list() { let l = b.list(i.c); b.list_operands(i, |k| g(Ref(l[k]))) }
        };
        let mut at = vec![0u64; words];
        let mut count = |live_in: &mut Vec<u64>, k: usize, mut see: Option<&mut dyn FnMut(usize, &[u64])>| {
            let block = b.blocks[k];
            at.fill(0);
            let last = &b.insts[block.end as usize - 1];
            b.edges(last, |to, _, _, _| { let to = to as usize; for w in 0..words { at[w] |= live_in[to * words + w] } });
            for v in (block.start..block.end).rev() {
                at[v as usize / 64] &= !(1 << (v % 64));
                if let Some(see) = &mut see { see(v as usize, &at) }
                read(&b.insts[v as usize], &mut |u| at[u as usize / 64] |= 1 << (u % 64));
            }
            let was = &mut live_in[k * words..][..words];
            let changed = was != &at[..];
            was.copy_from_slice(&at);
            changed
        };
        while (0..b.blocks.len()).rev().fold(false, |c, k| count(&mut live_in, k, None) | c) {}
        // Loops: from a block to an earlier one or itself.
        let mut depth = vec![0u32; b.blocks.len()];
        let mut found = Vec::new();
        for (k, block) in b.blocks.iter().enumerate() {
            b.edges(&b.insts[block.end as usize - 1], |to, _, _, _| if to as usize <= k { found.push((to as usize, k)) });
        }
        found.iter().for_each(|&(from, to)| (from..=to).for_each(|k| depth[k] += 1));
        let (mut most, mut most_float) = (0, 0);
        let mut hot = vec![0u64; words];
        let mut cold = vec![0u64; words];
        let mut per_block = vec![0; b.blocks.len()];
        for k in 0..b.blocks.len() {
            let is_cold = b.blocks[k].cold != 0;
            let mut m = 0;
            let mut calls = 0;
            count(&mut live_in, k, Some(&mut |v, live| {
                let mut c = [0, 0];
                for (w, bits) in live.iter().enumerate() {
                    let mut bits = *bits;
                    while bits != 0 { c[is_float(w * 64 + bits.trailing_zeros() as usize) as usize] += 1; bits &= bits - 1; }
                }
                if !is_cold { m = m.max(c[0]); most_float = most_float.max(c[1]) }
                if matches!(b.insts[v].op, Op::Call | Op::Invoke) {
                    calls += 1;
                    let set = if is_cold { &mut cold } else { &mut hot };
                    // `live` still holds the call's own results; those of a call do not cross it.
                    set.iter_mut().zip(live).for_each(|(s, l)| *s |= l);
                }
            }));
            self.calls[is_cold as usize] += calls;
            per_block[k] = m;
            most = most.max(m);
        }
        self.insts.push(n);
        self.most.push(most);
        self.most_float.push(most_float);
        self.values += (0..n).filter(|&v| uses[v] > 0).count();
        self.over_hot_call += hot.iter().map(|w| w.count_ones() as usize).sum::<usize>();
        self.over_cold_call += cold.iter().zip(&hot).map(|(c, h)| (c & !h).count_ones() as usize).sum::<usize>();
        self.loops += found.len();
        for &(from, to) in &found {
            self.loop_most.push(per_block[from..=to].iter().copied().max().unwrap());
            self.loop_calls += (from..=to).any(|k| b.blocks[k].cold == 0 && b.insts[b.blocks[k].start as usize..b.blocks[k].end as usize].iter().any(|i| matches!(i.op, Op::Call | Op::Invoke))) as usize;
        }
        for block in &b.blocks {
            let e = b.insts[block.end as usize - 1];
            if e.op == Op::Branch {
                let joined = matches!(e.a.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::Cmp && uses[v as usize] == 1);
                self.compares[joined as usize] += 1;
            }
        }
        self.slots += b.slots.len();
        for i in &b.insts {
            *self.ops.entry(i.op.name()).or_default() += 1;
            if matches!(i.op, Op::Load | Op::Store) {
                self.memory += 1;
                self.slot_ops += matches!(i.a.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::SlotAddr) as usize;
            }
        }
        let _ = self.loads;
    }
    fn print(mut self) {
        let row = |name: &str, l: &mut Vec<usize>| {
            l.sort();
            let q = |p: usize| l[(l.len() - 1) * p / 1000];
            println!("{name}: median {} 90% {} 99% {} 99.9% {} most {}", q(500), q(900), q(990), q(999), q(1000));
        };
        let functions = self.insts.len();
        let total: usize = self.insts.iter().sum();
        println!("{functions} functions, {total} instructions, {} values that somebody reads", self.values);
        row("instructions", &mut self.insts);
        row("whole numbers and addresses alive at once (hot)", &mut self.most);
        row("floats alive at once (hot)", &mut self.most_float);
        for k in [6, 9, 14] {
            println!("  functions with more than {k}: {:.1}%", 100.0 * self.most.iter().filter(|m| **m > k).count() as f64 / functions as f64);
        }
        println!("calls: {} hot, {} cold; values alive over a hot call {:.1}%, only over a cold one {:.1}%", self.calls[0], self.calls[1], 100.0 * self.over_hot_call as f64 / self.values as f64, 100.0 * self.over_cold_call as f64 / self.values as f64);
        if self.loops > 0 {
            println!("loops: {}, {:.0}% with a hot call", self.loops, 100.0 * self.loop_calls as f64 / self.loops as f64);
            println!("  more than 14 alive in {:.1}%", 100.0 * self.loop_most.iter().filter(|m| **m > 14).count() as f64 / self.loops as f64);
            row("  alive at once in a loop", &mut self.loop_most);
        }
        println!("branches on a comparison that nobody else reads: {:.0}% of {}", 100.0 * self.compares[1] as f64 / (self.compares[0] + self.compares[1]) as f64, self.compares[0] + self.compares[1]);
        println!("slots: {} ({:.1} per function); loads and stores {}, straight to a slot {:.0}%", self.slots, self.slots as f64 / functions as f64, self.memory, 100.0 * self.slot_ops as f64 / self.memory as f64);
        let mut ops = self.ops.into_iter().collect::<Vec<_>>();
        ops.sort_by_key(|o| std::cmp::Reverse(o.1));
        println!("{}", ops.iter().take(24).map(|(n, c)| format!("{n} {:.1}%", 100.0 * *c as f64 / total as f64)).collect::<Vec<_>>().join(", "));
    }
}
