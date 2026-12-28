//! Threads that share a list of jobs. The caller's own thread always works; more join as soon as the crew allows them.
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Says how many threads may work. Asked before each job of the first thread, so it must not wait.
pub trait Crew {
    /// Leave for one more thread, given back when that thread is done.
    fn more(&mut self) -> Option<Box<dyn Send>>;
}
/// A fixed number of threads besides the first.
pub struct Fixed(std::sync::Arc<AtomicUsize>);
impl Fixed {
    pub fn new(more: usize) -> Self {
        Fixed(std::sync::Arc::new(AtomicUsize::new(more)))
    }
}
struct Back(std::sync::Arc<AtomicUsize>);
impl Drop for Back {
    fn drop(&mut self) {
        self.0.fetch_add(1, Relaxed);
    }
}
impl Crew for Fixed {
    fn more(&mut self) -> Option<Box<dyn Send>> {
        self.0.try_update(Relaxed, Relaxed, |n| n.checked_sub(1)).ok()?;
        Some(Box::new(Back(self.0.clone())))
    }
}

/// `work` runs once per thread and gets a function that hands out the numbers below `jobs` in order, each to one thread.
pub fn each<R: Send>(crew: &mut dyn Crew, jobs: usize, work: impl Fn(&mut dyn FnMut() -> Option<usize>) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let take = || Some(next.fetch_add(1, Relaxed)).filter(|&k| k < jobs);
    let (take, work) = (&take, &work);
    std::thread::scope(|s| {
        let mut others = vec![];
        let own = work(&mut || {
            // The last job is this thread's own.
            while next.load(Relaxed) + 1 < jobs
                && let Some(leave) = crew.more()
            {
                others.push(s.spawn(move || {
                    let r = work(&mut || take());
                    drop(leave);
                    r
                }));
            }
            take()
        });
        let mut all = vec![own];
        all.extend(others.into_iter().map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))));
        all
    })
}
