//! What debug info adds to a callee changes nothing about its price, also where a value is lost and has no operand.
use form::*;
use opt::price::Price;

const N: Ref = Ref::NONE;
fn i(op: Op, ty: Ty, a: Ref, b: Ref, c: u32) -> Inst {
    Inst { op, ty, aux: 0, a, b, c }
}
fn arg(ty: Ty) -> Arg {
    Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 }
}

/// `fn(p, x) { *p = x; *p + x }`, with or without debug info.
fn callee(debug: bool) -> Body {
    let mut b = Body::default();
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let p = b.push(i(Op::Param, Ty::Ptr, N, N, 0), 0);
    let x = b.push(i(Op::Param, Ty::I64, N, N, 1), 0);
    if debug {
        b.push(i(Op::Watch, Ty::None, p, N, 1), 0);
        b.push(i(Op::Watch, Ty::None, N, N, 2), 0);
    }
    b.push(i(Op::Store, Ty::I64, p, x, 0), 0);
    let y = b.push(i(Op::Load, Ty::I64, p, N, 0), 0);
    let z = b.push(i(Op::Add, Ty::I64, y, x, 0), 0);
    let l = b.add_list(&[z.0]);
    b.push(i(Op::Return, Ty::None, N, N, l), 0);
    b.end();
    b
}

#[test]
fn debug_info_is_free() {
    let mut b = Body::default();
    let sig = b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.slots.push(Slot { size: Const::Bits(8), align: Const::Bits(8) });
    let f = b.sym(Sym::Global(7));
    b.begin(false, false);
    let s = b.push(i(Op::SlotAddr, Ty::Ptr, N, N, 0), 0);
    let l = b.add_list(&[s.0, Ref::int(5).unwrap().0]);
    let call = i(Op::Call, Ty::I64, f, sig, l);
    let data = Default::default();
    let [plain, debug] = [false, true].map(|d| Price::default().of(&b, &call, &callee(d), &data));
    assert_eq!(plain, debug);
}
