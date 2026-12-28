extern crate abi_lib;
use abi_lib::{Big, Mixed, Small};

#[inline(never)]
fn rust_callback(s: Small) -> Big {
    Big { a: s.a as i64 + 1, b: s.b as i64 + 2, c: 7 }
}

#[inline(never)]
fn rust_mixed_cb(a: i64, b: f64) -> Mixed {
    Mixed { a: a + 4, b: b + 5.5 }
}

#[inline(never)]
extern "C" fn c_u8_cb(x: u8) -> u8 {
    x.wrapping_mul(3).wrapping_add(7)
}

#[inline(never)]
extern "C" fn c_i16_cb(x: i16) -> i16 {
    x.wrapping_neg().wrapping_add(2)
}

#[inline(never)]
extern "C" fn c_callback(s: Small) -> Small {
    Small { a: s.a * 3, b: s.b * 5 }
}

fn main() {
    let s = abi_lib::make_small(3, 4);
    assert_eq!(s, Small { a: 6, b: 7 });
    let s2 = abi_lib::sum_small(s);
    assert_eq!(s2, Small { a: 16, b: 28 });
    let b = abi_lib::make_big(9, 4);
    assert_eq!(b, Big { a: 13, b: 5, c: 36 });
    assert_eq!(abi_lib::sum_big(b), 13 * 3 + 5 * 5 + 36);
    assert_eq!(abi_lib::make_u128(1 << 80, -12345), (1u128 << 80).wrapping_mul(7).wrapping_add((-12345i128) as u128));
    let p = abi_lib::make_pair(7, 8);
    assert_eq!(p, (7 ^ 0x55, 108));
    assert_eq!(abi_lib::sum_pair(p), (7 ^ 0x55) * 31 + 108);
    assert_eq!(abi_lib::pick_ref(true), Some(&4242));
    assert_eq!(abi_lib::pick_ref(false), None);
    let cb = abi_lib::call_cb(rust_callback, s);
    assert_eq!(cb, Big { a: 7, b: 9, c: 7 });
    let c = abi_lib::c_make_small(2, 5);
    assert_eq!(c, Small { a: 102, b: -95 });
    let c2 = abi_lib::c_call_small(c_callback, c);
    assert_eq!(c2, Small { a: 306, b: -475 });
    let m = abi_lib::make_mixed(10, 2.5);
    assert_eq!(m.a, 13);
    assert_eq!(m.b, 5.0);
    assert_eq!(abi_lib::sum_mixed(m), 18.0);
    let f2 = abi_lib::make_f2(1.5, 2.5);
    assert_eq!(f2, (2.5, 4.5));
    assert_eq!(abi_lib::sum_f2(f2), 2.5 * 3.0 + 4.5);
    let m2 = abi_lib::make_mixed2(20, 1.5);
    assert_eq!(m2, abi_lib::Mixed2 { b: 4.5, a: 13 });
    assert_eq!(abi_lib::sum_mixed2(m2), 8.5);
    let mc = abi_lib::call_mixed_cb(rust_mixed_cb, 6, 1.25);
    assert_eq!(mc, Mixed { a: 10, b: 6.75 });
    let fm = abi_lib::make_f2mix(1.0, 3.0);
    assert_eq!(fm, abi_lib::F2Mix { x: 2.5, y: 6.0 });
    assert_eq!(abi_lib::sum_f2mix(fm), 8.5);
    assert_eq!(abi_lib::c_u8(100), 44);
    assert_eq!(abi_lib::c_i16(1200), 200);
    assert_eq!(abi_lib::c_i16(-200), -1200);
    assert!(!abi_lib::c_bool(true));
    assert!(abi_lib::c_bool(false));
    assert_eq!(abi_lib::rust_u8(200), 67);
    assert_eq!(abi_lib::rust_i16(30000), 30500);
    assert_eq!(abi_lib::c_call_u8(c_u8_cb, 90), 21u8);
    assert_eq!(abi_lib::c_call_i16(c_i16_cb, 50), -48);
    println!("abi client ok {}", abi_lib::sum_big(cb));
}
