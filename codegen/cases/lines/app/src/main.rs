use std::hint::black_box;

fn main() {
    let v = [3, 1, 4];
    println!("{}", near::go(black_box(0), &v, 1));
    for kind in 0..7 {
        let r = std::panic::catch_unwind(|| near::go(black_box(kind), black_box(&v), black_box(3)));
        println!("{kind}: {r:?}");
    }
    let t = std::thread::spawn(|| far::through(&[1, 2], black_box(9)));
    println!("{}", t.join().is_err());
}
