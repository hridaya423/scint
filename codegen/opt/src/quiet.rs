//! Catches a panic without the compiler's hook, which would tell the user of a bug and leave a `rustc-ice` file. LLVM compiles what
//! panicked here, so the build goes on. `FILL_TRACE=1` lets the hook speak as well.
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
    static WHAT: RefCell<String> = const { RefCell::new(String::new()) };
}
static HOOK: std::sync::Once = std::sync::Once::new();

/// What `f` returns, or where it panicked and with which message, in one line.
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    catch_unless(f, |_| false)
}
/// The same, but what `passes` knows goes on: the compiler ends itself that way after an error in the user's program.
pub fn catch_unless<T>(f: impl FnOnce() -> T, passes: impl FnOnce(&(dyn std::any::Any + Send)) -> bool) -> Result<T, String> {
    HOOK.call_once(|| {
        let before = take_hook();
        let loud = form::switch_os("FILL_TRACE").is_some();
        set_hook(Box::new(move |info| {
            if INSIDE.try_with(Cell::get).unwrap_or(false) {
                let at = info.location().map_or(String::new(), |l| format!("{}:{}", l.file().rsplit('/').next().unwrap(), l.line()));
                let text = info.payload_as_str().unwrap_or("no message").replace(['\n', '\t'], " ");
                WHAT.with(|w| *w.borrow_mut() = format!("{at}: {text}"));
                if !loud {
                    return;
                }
            }
            before(info);
        }));
    });
    let outer = INSIDE.replace(true);
    let r = catch_unwind(AssertUnwindSafe(f));
    INSIDE.set(outer);
    r.map_err(|e| {
        if passes(&*e) {
            std::panic::resume_unwind(e);
        }
        WHAT.take()
    })
}
