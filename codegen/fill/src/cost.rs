//! `FILL_COST=FILE`: one line per unit with time and user instructions of each stage. Off, it costs one look at the environment per unit.
use std::io::{Read, Write};
use std::time::Instant;

#[derive(Clone, Copy, Default)]
struct Stage {
    nanoseconds: u64,
    instructions: u64,
}
/// The stages of one unit: filling the form, machine code, object. A lap gives everything since the last one to a stage;
/// reading the counter itself is outside.
pub struct Cost {
    /// User instructions of this thread; none if the machine has no such counter or forbids it.
    counter: Option<std::fs::File>,
    stages: [Stage; 4],
    last: (Instant, u64),
}
impl Cost {
    pub fn new() -> Option<Cost> {
        form::switch_os("FILL_COST")?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let counter = {
            unsafe extern "C" {
                fn syscall(n: i64, ...) -> i64;
            }
            // perf_event_attr: hardware event 1 (instructions), 64 bytes, without kernel and hypervisor.
            let mut a = [0u64; 8];
            a[0] = 64 << 32;
            a[1] = 1;
            a[5] = 1 << 5 | 1 << 6;
            // SAFETY: perf_event_open reads the 64 bytes that the structure says it has, and returns a new descriptor or -1.
            let f = unsafe { syscall(298, a.as_ptr(), 0i64, -1i64, -1i64, 8i64) };
            use std::os::fd::FromRawFd;
            // SAFETY: the descriptor is new and nobody else has it.
            (f >= 0).then(|| unsafe { std::fs::File::from_raw_fd(f as i32) })
        };
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let counter = None;
        let mut c = Cost { counter, stages: Default::default(), last: (Instant::now(), 0) };
        c.last = (Instant::now(), c.count());
        Some(c)
    }
    fn count(&self) -> u64 {
        let mut b = [0; 8];
        self.counter.as_ref().and_then(|mut f| f.read_exact(&mut b).ok()).map_or(0, |()| u64::from_ne_bytes(b))
    }
    pub fn lap(&mut self, stage: usize) {
        let now = Instant::now();
        let n = self.count();
        self.stages[stage].nanoseconds += (now - self.last.0).as_nanos() as u64;
        self.stages[stage].instructions += n - self.last.1;
        self.last = (Instant::now(), n);
    }
    /// Crate, unit, functions, MIR statements, instructions of the form, then nanoseconds and user instructions of each stage.
    pub fn write(&self, krate: &str, unit: &str, counts: [usize; 3]) {
        let mut line = format!("{krate}\t{unit}\t{}\t{}\t{}", counts[0], counts[1], counts[2]);
        // The last one is the optimizer.
        for s in self.stages {
            line += &format!("\t{}\t{}", s.nanoseconds, if self.counter.is_some() { s.instructions.to_string() } else { "-".into() });
        }
        line.push('\n');
        if let Some(to) = form::switch_os("FILL_COST") {
            let _ = std::fs::OpenOptions::new().append(true).create(true).open(to).and_then(|mut f| f.write_all(line.as_bytes()));
        }
    }
}
