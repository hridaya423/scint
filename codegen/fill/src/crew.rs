//! Threads beside rustc's own, each with a token of Cargo's job server, so that a build never runs more than it was allowed.
use std::any::Any;
use std::sync::{Arc, Mutex};

use rustc_data_structures::jobserver::{self, Acquired};

/// Tokens that no thread uses at the moment. `None` once the crew has gone home; what still arrives then goes back at once.
type Free = Arc<Mutex<Option<Vec<Acquired>>>>;
pub struct Crew {
    free: Free,
    /// Waits for tokens on a thread of its own.
    helper: Option<Box<dyn Any>>,
    fixed: Option<opt::team::Fixed>,
}
impl Crew {
    /// Asks for as many threads as are worth it for this many instructions. `FILL_THREADS=N` takes exactly N and no tokens, for tests.
    pub fn new(insts: usize) -> Crew {
        let free: Free = Arc::new(Mutex::new(Some(vec![])));
        if let Some(n) = form::switch("FILL_THREADS").ok().and_then(|v| v.parse::<usize>().ok()) {
            return Crew { free, helper: None, fixed: Some(opt::team::Fixed::new(n.max(1) - 1)) };
        }
        if insts < 2_000 {
            return Crew { free, helper: None, fixed: None };
        }
        let want = (insts / 2_000).min(std::thread::available_parallelism().map_or(1, |n| n.get()) - 1);
        let to = free.clone();
        let helper = (want > 0).then(|| {
            jobserver::client().into_helper_thread(move |t| {
                if let (Ok(t), Some(f)) = (t, to.lock().unwrap().as_mut()) {
                    f.push(t);
                }
            })
        });
        let helper = helper.and_then(Result::ok).map(|h| {
            (0..want).for_each(|_| h.request_token());
            Box::new(h) as Box<dyn Any>
        });
        Crew { free, helper, fixed: None }
    }
    pub fn parallel(&self) -> bool {
        self.helper.is_some() || self.fixed.is_some()
    }
}
impl Drop for Crew {
    fn drop(&mut self) {
        *self.free.lock().unwrap() = None;
    }
}
struct Leave(Option<Acquired>, Free);
impl Drop for Leave {
    fn drop(&mut self) {
        if let Some(f) = self.1.lock().unwrap().as_mut() {
            f.extend(self.0.take());
        }
    }
}
impl opt::team::Crew for Crew {
    fn more(&mut self) -> Option<Box<dyn Send>> {
        if let Some(f) = &mut self.fixed {
            return f.more();
        }
        self.helper.as_ref()?;
        let t = self.free.lock().unwrap().as_mut()?.pop()?;
        Some(Box::new(Leave(Some(t), self.free.clone())))
    }
}
