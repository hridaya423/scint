#![feature(rustc_private)]
extern crate rustc_data_structures;
extern crate rustc_driver;

#[path = "../src/same.rs"]
mod same;

use form::{Body, Conv, Inst, Op, Ref, Sym, Ty};
use same::{One, same};

fn caller(to: u64) -> Body {
    let mut b = Body::default();
    let sig = b.add_sig(Conv::Rust, 0, &[], &[]);
    b.begin(false, false);
    let f = b.sym(Sym::Global(to));
    let c = b.add_list(&[]);
    b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a: f, b: sig, c }, 0);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, 0);
    b.end();
    b
}

#[test]
fn folding_a_callee_invalidates_its_callers() {
    // Three chains. Two end at the same symbol, but the preferred name switches sides at each level.
    let bodies = [100, 100, 101, 0, 1, 2, 3, 4, 5].map(caller);
    let functions: Vec<_> = bodies.iter().enumerate().map(|(i, body)| One {
        sym: i as u32, align: 4, body: Some(body), shown: matches!(i, 1 | 3 | 7), name: "caller",
    }).collect();
    assert_eq!(same(&functions, functions.len()), [1, 1, 2, 3, 3, 5, 7, 7, 8]);
}
