//! Branches and switches whose lists look alike: both ways to one block, the arguments swapped, one side without any, and lists that fall
//! into two equal halves although the ways differ. The last kind needs values whose numbers are those of blocks and counts, so
//! arguments are mostly the function's own parameters, which keep the numbers 0 to 7 in every pass.
use form::random::Rng;
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const OWN: usize = 8;

fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg; OWN], &[arg]);
    let call = b.add_sig(Conv::Rust, 0, &[arg; 2], &[arg]);
    let n = 3 + r.next(6) as u32;
    let params: Vec<usize> = (0..=n).map(|k| if k == 0 { 0 } else { r.next(4) }).collect();
    let some = |to: u32, r: &mut Rng, own: &[Ref], l: &mut Vec<u32>| {
        l.extend([to, params[to as usize] as u32]);
        for _ in 0..params[to as usize] {
            l.push(if !own.is_empty() && r.next(4) == 0 { own[r.next(own.len())].0 } else { r.next(OWN) as u32 });
        }
    };
    for k in 0..=n {
        b.begin(false, false);
        let mut own = vec![];
        for p in 0..if k == 0 { OWN } else { params[k as usize] } {
            own.push(b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: NONE, b: NONE, c: p as u32 }, 1));
        }
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
        // A third of the blocks only jump on.
        let only = k > 0 && k < n && r.next(3) == 0;
        if only {
            own.clear();
        }
        if !only && k > 0 {
            let mut sum = Ref::int(k as i64).unwrap();
            for &p in &own {
                let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                sum = put(&mut b, Op::Add, Ty::I64, 0, m, p, 0);
            }
            let (f, l) = (b.sym(Sym::Global(1)), b.add_list(&[sum.0, Ref::int(k as i64).unwrap().0]));
            put(&mut b, Op::Call, Ty::I64, 0, f, call, l);
        }
        if k == n {
            let l = b.add_list(&[r.next(OWN) as u32]);
            put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
            b.end();
            break;
        }
        let to = |r: &mut Rng| k + 1 + r.next((n - k).min(3) as usize) as u32;
        let mut l = vec![];
        if only {
            some(to(r), r, &own, &mut l);
            let l = b.add_list(&l);
            put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
        } else {
            let x = Ref(r.next(OWN) as u32);
            let first = to(r);
            some(first, r, &own, &mut l);
            let second = if r.next(3) == 0 { first } else { to(r) };
            if r.next(4) == 0 {
                l.push(Ref::int(r.next(4) as i64).unwrap().0);
                some(second, r, &own, &mut l);
                let l = b.add_list(&l);
                put(&mut b, Op::Switch, Ty::I64, 0, x, NONE, l);
            } else {
                let half = l.len();
                some(second, r, &own, &mut l);
                if first == second && r.next(2) == 0 {
                    // The same arguments the other way round.
                    let mut back = l[2..half].to_vec();
                    back.reverse();
                    l.splice(half + 2.., back);
                }
                let y = Ref(r.next(OWN) as u32);
                let c = put(&mut b, Op::Cmp, Ty::I64, [Cond::ULt, Cond::Eq, Cond::SGt][r.next(3)] as u16, x, y, 0);
                let l = b.add_list(&l);
                put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
            }
        }
        b.end();
    }
    let mut out = Body::default();
    opt::thread::layout(&b, &mut out);
    halves(&mut out, r);
    out
}

/// Gives branches arguments that make the two halves of the list equal, as it reads once blocks that only jump are left out.
fn halves(b: &mut Body, r: &mut Rng) {
    for k in 0..b.blocks.len() {
        let i = b.insts[b.blocks[k].end as usize - 1];
        if i.op != Op::Branch || r.next(2) == 0 {
            continue;
        }
        // Place in `lists`, and whether an argument stands there.
        let mut words = vec![];
        let mut at = i.c as usize + 1;
        for _ in 0..2 {
            let (mut from, count) = (at, b.lists[at + 1] as usize);
            at += 2 + count;
            loop {
                let q = b.blocks[b.lists[from] as usize];
                let j = b.insts[q.start as usize];
                if q.params != 0 || j.op != Op::Jump {
                    break;
                }
                from = j.c as usize + 1;
            }
            words.extend((from..from + 2 + b.lists[from + 1] as usize).map(|w| (w, w >= from + 2)));
        }
        let h = words.len() / 2;
        for _ in 0..2 {
            for w in 0..h {
                let ((x, free), (y, loose)) = (words[w], words[w + h]);
                if free && b.lists[y] < OWN as u32 {
                    b.lists[x] = b.lists[y];
                } else if loose && b.lists[x] < OWN as u32 {
                    b.lists[y] = b.lists[x];
                }
            }
        }
    }
}

fn observe(b: &Body, seed: u64) -> (End, Vec<(u64, Vec<u64>)>) {
    let mut r = Rng(seed * 77 + 5);
    let args: Vec<u64> = (0..OWN).map(|_| r.next(4) as u64).collect();
    let mut calls = vec![];
    let end = run(b, &args, &mut [], &mut |f, a| { calls.push((f, a.to_vec())); Ok([0, 0]) }, 4000).unwrap();
    (end, calls)
}

#[test]
fn ways_that_look_alike() {
    let mut o = opt::Opt::default();
    let mut equal = 0;
    for s in 0..if cfg!(debug_assertions) { 40_000 } else { 400_000 } {
        let mut r = Rng(s * 0x9e37_79b9 + 3);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        for q in &b.blocks {
            let i = b.insts[q.end as usize - 1];
            if i.op == Op::Branch {
                let l = b.list(i.c);
                equal += (l.len() % 2 == 0 && l[1] as usize * 2 + 4 != l.len() && l[..l.len() / 2] == l[l.len() / 2..]) as u32;
            }
        }
        let mut c = b.clone();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| o.run(&mut c)));
        assert!(done.is_ok(), "seed {s}: a panic\n{}", write(&b));
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&b), write(&c)));
        for i in 0..4 {
            assert_eq!(observe(&b, s * 4 + i), observe(&c, s * 4 + i), "seed {s}\n{}\n{}", write(&b), write(&c));
        }
    }
    assert!(equal > 100, "only {equal} lists with equal halves");
    println!("{equal} lists fell into equal halves although the ways differ");
}
