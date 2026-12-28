//! The optimizer between the form and machine code. Reasons and sources: ../DESIGN.md sections 3 and 9.
pub mod alike;
pub mod bundle;
pub mod bytes;
pub mod carry;
pub mod halves;
pub mod data;
pub mod down;
pub mod fold;
pub mod hoist;
pub mod idle;
pub mod inline;
pub mod join;
pub mod lanes;
pub mod match3;
pub mod near;
pub mod origin;
pub mod peek;
pub mod pick;
pub mod price;
pub mod quiet;
pub mod real;
pub mod rest;
pub mod round;
pub mod share;
pub mod sides;
pub mod sink;
pub mod slots;
pub mod span;
pub mod table;
pub mod team;
pub mod thread;
pub mod tidy;
pub mod touch;
pub mod unit;
pub mod walk;
pub mod wide;

/// Everything done to one body, with the memory that is kept between bodies.
#[derive(Default)]
pub struct Opt {
    pub slots: slots::Slots,
    pub inline: inline::Inline,
    pub walk: walk::Walk,
    pub thread: thread::Thread,
    pub hoist: hoist::Hoist,
    pub join: join::Join,
    pub bytes: bytes::Bytes,
    pub price: price::Price,
    touch: touch::Touch,
    spare: form::Body,
}
/// The rules of the form, and that no pass since the last call missed a value.
pub fn verify(b: &form::Body) -> Result<(), String> {
    let lost = LOST.take();
    form::verify::verify_final(b)?;
    if lost { Err("a value was lost on the way".into()) } else { Ok(()) }
}
/// After a pass that something else than the walk may follow. Unless `FILL_CHECK=0`, a missing operand is noticed here, because the next pass may turn it into something
/// that looks right. Everywhere else the walk notices it, which reads every operand.
pub fn check_late(pass: &str, b: &mut form::Body) {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("FILL_CHECK").as_deref() != Ok("0"));
    check(pass, b);
    if *ON && b.lost() {
        LOST.set(true);
    }
}
/// After every pass. With `FILL_CHECK=1`, and in the tests, the form must keep all its rules; the message names the pass.
pub fn check(pass: &str, b: &mut form::Body) {
    let wreck = WRECK.get();
    if !wreck.is_empty() {
        let (name, n) = wreck.split_once('@').map_or((wreck, 0), |(a, n)| (a, n.parse().unwrap_or(0)));
        let mut all = b.insts.iter_mut().rev().filter(|i| i.op.operands()[0] && matches!(i.a.kind(), form::Kind::Value(_)));
        if (name == pass || name == "all") && let Some(i) = all.nth(n) {
            i.a = form::Ref::NONE;
        }
    }
    if CAREFUL.get() {
        LAST.with_borrow_mut(|(last, dropped)| match verify(b) {
            Ok(()) => last.clone_from(b),
            Err(e) => {
                b.clone_from(last);
                dropped.push(format!("{pass}: {e}"));
            }
        });
        return;
    }
    static ALL: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| cfg!(feature = "plant") || std::env::var("FILL_CHECK").is_ok_and(|v| v == "1"));
    if *ALL && let Err(e) = verify(b) {
        let text = if cfg!(feature = "plant") { form::text::write(b) } else { String::new() };
        panic!("a wrong form after {pass}: {e}\n{text}");
    }
}

thread_local! {
    /// For a test: after the pass with this name (`all`: after each) the function in work loses an operand; `PASS@N`: the N-th from the end.
    pub static WRECK: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    /// A pass wanted a value that is not there. What it made of that can look right later, so the form counts as wrong from here on.
    pub static LOST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CAREFUL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LAST: std::cell::RefCell<(form::Body, Vec<String>)> = Default::default();
}
/// Runs the passes in `f` over `b`, which has to be right, and takes back every pass that breaks a rule. For a function that came out wrong
/// where LLVM cannot take over. Returns what was taken back. After a panic `b` is of no use.
pub fn carefully(b: &mut form::Body, f: impl FnOnce(&mut form::Body)) -> Result<Vec<String>, String> {
    LAST.with_borrow_mut(|(last, dropped)| {
        last.clone_from(b);
        dropped.clear();
    });
    LOST.set(false);
    CAREFUL.set(true);
    let r = quiet::catch(|| {
        f(b);
        check("the last pass", b);
    });
    CAREFUL.set(false);
    LAST.with_borrow_mut(|(last, dropped)| {
        *last = form::Body::default();
        r.map(|()| std::mem::take(dropped))
    })
}

impl Opt {
    pub fn run(&mut self, b: &mut form::Body) {
        let mut spare = std::mem::take(&mut self.spare);
        self.slots.run(b, &mut spare);
        check("slots", b);
        self.walk.run(b, &mut spare);
        check_late("walk", b);
        self.ways(b, &mut spare, 2, 3);
        self.bytes(b, &mut spare);
        self.close(b, &mut spare);
        self.spare = spare;
    }
    /// Blocks that only jump go, which can bring a loop's counters into sight.
    pub fn close(&mut self, b: &mut form::Body, out: &mut form::Body) {
        walk::close(b, out);
        check("close", b);
        if self.walk.loops && walk::paired(b) {
            // The second walk joins the counter's step with the one that the comparison at the end asks for now.
            for _ in 0..2 {
                self.walk.run(b, out);
                check_late("walk", b);
            }
        }
    }
    pub fn bytes(&mut self, b: &mut form::Body, out: &mut form::Body) {
        if self.bytes.run(b, out) > 0 {
            check("bytes", b);
            self.walk.run(b, out);
            check_late("walk", b);
        }
    }
    /// Slots that can share a place. Only for a body that is not inlined any more: there, a copy may be what lets the values of a slot
    /// go on without it. `told`: see `origin::Own`.
    pub fn join(&mut self, b: &mut form::Body, out: &mut form::Body, told: bool) {
        if self.join.run(b, out, told) {
            check("join", b);
            self.walk.run(b, out);
            check_late("walk", b);
            self.close(b, out);
        }
    }
    /// Ways through blocks, then loops.
    pub fn ways(&mut self, b: &mut form::Body, out: &mut form::Body, threads: u32, loops: u32) {
        if match3::matches(b, out) {
            check("match", b);
            self.walk.run(b, out);
            check_late("walk", b);
        }
        for _ in 0..3 {
            if !match3::asks(b, out) {
                break;
            }
            check("ask", b);
            self.walk.run(b, out);
            check_late("walk", b);
        }
        for (name, times) in [("ways", threads), ("loops", loops)] {
            for _ in 0..times {
                // The walk always runs last, so it knows.
                if name == "loops" && !self.walk.loops {
                    break;
                }
                let slots = b.slots.len();
                if !(if name == "ways" { self.thread.run(b, out) } else { self.thread.loops(b, out) }) {
                    break;
                }
                check(name, b);
                // Where a loop was written out, the walk finds the places of array elements, and then they can become values.
                let wrote = name == "loops" && self.thread.wrote && !b.slots.is_empty();
                if wrote {
                    self.walk.run(b, out);
                    check_late("walk", b);
                }
                // Values that two ways bring have become slots.
                if wrote || b.slots.len() != slots {
                    self.slots.run(b, out);
                    check("slots", b);
                }
                self.walk.run(b, out);
                check_late("walk", b);
            }
        }
        if self.walk.loops && idle::idle(b) {
            check("idle", b);
            self.walk.run(b, out);
            check_late("walk", b);
        }
        if loops > 0 && self.walk.loops && self.hoist.run(b, out) {
            check("hoist", b);
            self.walk.run(b, out);
            check_late("walk", b);
        }
    }
}
