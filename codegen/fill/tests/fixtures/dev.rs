use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Debug)]
enum Shape {
    Unit,
    Pair(i64, i64),
    Data { name: &'static str, values: Vec<u32> },
}

#[inline(never)]
fn classify(n: i64) -> &'static str {
    match n {
        0 => "zero",
        1..=9 => "small",
        -9..=-1 => "negative small",
        _ if n % 2 == 0 => "even",
        _ => "odd",
    }
}

#[inline(never)]
fn sum_slice(xs: &[i64]) -> i64 {
    let mut total = 0i64;
    for &x in xs {
        total = total.wrapping_add(x);
    }
    total
}

#[inline(never)]
fn make_point(x: i32, y: i32) -> Point {
    Point { x, y }
}

#[inline(never)]
fn bump(p: &mut Point, by: i32) -> i32 {
    p.x += by;
    p.y -= by;
    p.x * 31 + p.y
}

#[inline(never)]
fn divide(a: i64, b: i64) -> Option<i64> {
    if b == 0 {
        None
    } else {
        Some(a / b)
    }
}

#[inline(never)]
fn floats(x: f64) -> (f64, f32) {
    let a = x.sqrt() + 0.25;
    let b = (x as f32) * 1.5 - 2.0;
    (a, b)
}

#[inline(never)]
fn wide(a: u128, b: i128) -> i128 {
    let x = a.wrapping_mul(3) as i128;
    x.wrapping_add(b.rotate_left(17))
}

#[inline(never)]
fn shape_value(s: &Shape) -> u64 {
    match s {
        Shape::Unit => 1,
        Shape::Pair(a, b) => (*a as u64) ^ ((*b as u64) << 8),
        Shape::Data { name, values } => name.len() as u64 + values.iter().map(|&v| v as u64).sum::<u64>(),
    }
}

fn main() {
    let mut p = make_point(10, 20);
    let k = bump(&mut p, 7);
    println!("point {:?} score {}", p, k);

    println!("classify {}", [classify(0), classify(5), classify(-3), classify(42), classify(7)].join("|"));
    let xs: Vec<i64> = (0..100).map(|i| i * 3 - 70).collect();
    println!("sum {}", sum_slice(&xs));

    println!("divide {:?} {:?}", divide(100, 7), divide(1, 0));

    let (f, g) = floats(9.0);
    println!("floats {:.3} {:.3}", f, g);
    println!("wide {}", wide(1u128 << 80, -1234567890123456789i128));

    let shapes = [
        Shape::Unit,
        Shape::Pair(4, 9),
        Shape::Data { name: "abcdef", values: vec![1, 2, 3, 4] },
    ];
    for s in &shapes {
        println!("shape {:?} -> {}", s, shape_value(s));
    }

    let mut map = HashMap::new();
    for i in 0..50 {
        map.insert(format!("key{i}"), i * i);
    }
    let mut acc = 0;
    for (k, v) in &map {
        if k.ends_with('7') {
            acc += *v;
        }
    }
    println!("map {} {}", map.len(), acc);

    let f = |a: i64, b: i64| -> i64 { a * b + 1 };
    println!("closure {}", f(6, 7));

    let mut text = String::new();
    for i in 0..5 {
        text.push_str(&format!("[{}]", i));
    }
    println!("text {}", text);

    // Use a trait object: its indirect metadata argument is outside the proven ABI subset.
    let d: &dyn std::fmt::Display = &12345;
    println!("dyn {}", d);
}
