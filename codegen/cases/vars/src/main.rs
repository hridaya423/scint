//! Every kind of type and variable that a debugger can be asked for. A line with `STOP` gets a breakpoint.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;

static WORDS: [&str; 2] = ["a", "bc"];
static mut COUNT: u32 = 7;
thread_local!(static LOCAL: Cell<i32> = const { Cell::new(5) });

#[derive(Clone, Copy, Debug)]
enum Plain { One = 1, Minus = -5, Big = 300 }
#[derive(Clone, Debug)]
enum Data { Empty, Pair(u8, u64), Named { x: i16, s: String } }
#[derive(Debug)]
enum Wide { A(u128), B }
#[derive(Debug)]
enum Only { This(i32) }
#[derive(Clone, Copy)]
union Both { i: u32, f: f32 }
#[derive(Clone, Copy, Debug)]
struct Point { x: f32, y: f64 }
struct Tuple(i8, char);
struct Unit;
#[repr(C, packed)]
struct Tight { a: u8, b: u32 }
struct Node { value: i32, next: Option<Box<Node>> }
struct Generic<T, const N: usize> { all: [T; N], one: T }
struct Large { a: [u64; 6], b: bool }
trait Speak { fn speak(&self) -> usize; }
impl Speak for Point {
    fn speak(&self) -> usize {
        let twice = self.x * 2.0;
        black_box(twice) as usize // STOP
    }
}
impl<T: Copy, const N: usize> Generic<T, N> {
    fn last(&self, by: usize) -> T {
        let at = N - by;
        black_box(self.all[at]) // STOP
    }
}
mod inner {
    pub mod deep {
        pub struct Hidden { pub v: Vec<u16> }
        pub fn count(h: &Hidden, extra: (u8, bool)) -> usize {
            let n = h.v.len();
            super::super::black_box(n + extra.0 as usize) // STOP
        }
    }
}

#[inline(never)]
fn numbers(a: i8, b: u16, c: i32, d: u64, e: i128, f: f32, g: f64, h: bool, i: char, j: usize) -> i64 {
    let sum = a as i64 + b as i64 + c as i64 + d as i64;
    let unit = ();
    black_box((sum, unit, e, f, g, h, i, j)).0 // STOP
}
#[inline(never)]
fn large(l: Large, p: Point, t: Tuple, u: Unit, both: Both) -> Large {
    let k = l.a[2] + p.x as u64;
    let _ = (&t.0, &t.1, &u, &both);
    black_box(k); // STOP
    Large { a: [k; 6], b: !l.b }
}
#[inline(never)]
fn enums(p: [Plain; 3], d: &[Data], o: Only) -> usize {
    let (first, some, none) = (&d[0], Some(3u32), None::<Box<i32>>);
    let result: Result<String, i32> = Err(-4);
    let nested = Some(Some(false));
    let order = 1.cmp(&2);
    black_box((&p, first, some, &none, &result, &o, nested, order)); // STOP
    d.len()
}
/// gdb 17.1 dies when it prints a tag of 128 bits, also with stock's program, so nothing stops here.
fn wide(a: Wide, b: Wide) -> usize {
    black_box((&a, &b));
    0
}
#[inline(never)]
fn pointers(s: &str, sl: &[i32], dynamic: &dyn Speak, boxed: Box<dyn Fn(i32) -> i32>, f: fn(i32) -> i32, raw: *const u8, m: &mut i32) -> i32 {
    *m += 1;
    let node = Node { value: 1, next: Some(Box::new(Node { value: 2, next: None })) };
    let string: Box<str> = "boxed".into();
    black_box((&string, raw, &node.next.as_ref().unwrap().value, &node.value)); // STOP
    s.len() as i32 + sl[0] + dynamic.speak() as i32 + boxed(1) + f(2) + *m
}
#[inline(never)]
fn library(v: Vec<i32>, s: String, m: BTreeMap<i32, &str>, h: HashMap<u8, u8>, q: VecDeque<u8>) -> usize {
    let (rc, arc, cell) = (Rc::new(5), Arc::new(String::from("arc")), RefCell::new(9));
    black_box((&rc, &arc, &cell, &v, &s, &m, &h, &q)); // STOP
    v.len()
}
fn shadow(x: i32) -> i32 {
    let y = x + 1;
    let y = black_box(y as i64 * 2); // STOP
    {
        let y = "text";
        let z = y.len();
        black_box(z); // STOP
    }
    for i in 0..2 {
        let y = i * 10;
        black_box(y); // STOP
    }
    y as i32
}
fn closures(k: i32, name: String) -> i32 {
    let mut total = 0;
    let mut add = |by: i32| {
        let before = total;
        total += by * k + name.len() as i32;
        black_box(before); // STOP
    };
    add(1);
    add(2);
    let owned = move |q: u8| {
        black_box(&name); // STOP
        q as i32 + k
    };
    owned(1) + total
}
async fn wait(a: u32) -> u32 {
    let b = a + 1;
    let text = String::from("kept");
    std::future::ready(()).await;
    black_box(&text); // STOP
    b
}
fn run<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn main() {
    let p = Point { x: 1.5, y: -2.25 };
    let mut m = 3;
    let tight = Tight { a: 1, b: 0x01020304 };
    let r = numbers(-1, 2, -3, 4, -5, 0.5, 0.25, true, 'ß', 10);
    let l = large(Large { a: [1, 2, 3, 4, 5, 6], b: true }, p, Tuple(-7, 'x'), Unit, Both { f: 1.0 });
    let e = enums([Plain::One, Plain::Minus, Plain::Big], &[Data::Pair(1, 2), Data::Empty, Data::Named { x: -3, s: "named".into() }], Only::This(8)) + wide(Wide::A(1 << 100), Wide::B);
    let q = pointers("str", &[4, 5, 6], &p, Box::new(|x| x + 1), |x| x * 2, WORDS[1].as_ptr(), &mut m);
    let n = library(vec![1, 2, 3], "text".into(), BTreeMap::from([(1, "one"), (2, "two")]), HashMap::from([(1, 2)]), VecDeque::from([1, 2]));
    let g = Generic { all: [1u16, 2, 3], one: 9 }.last(1);
    let c = inner::deep::count(&inner::deep::Hidden { v: vec![1, 2] }, (4, false));
    let w = shadow(4) + closures(2, "ab".into()) + run(wait(6)) as i32;
    unsafe { COUNT += 1 };
    LOCAL.set(w);
    println!("{r} {} {e} {q} {n} {g} {c} {w} {} {}", l.a[0], tight.a, unsafe { black_box(COUNT) }); // STOP
}
