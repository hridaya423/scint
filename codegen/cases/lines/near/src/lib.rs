use far::{Act, Holder};

#[inline]
pub fn go(kind: u32, v: &[u32], at: usize) -> u32 {
    match kind {
        0 => far::through(v, at),
        1 => Holder(v.to_vec()).take(at),
        2 => {
            let h: Box<dyn Act> = Box::new(Holder(v.to_vec()));
            h.act(at)
        }
        3 => std::hint::black_box("x7").parse::<u32>().expect("a number"),
        4 => {
            println!("{}", std::backtrace::Backtrace::force_capture());
            0
        }
        // Neither the same call as in 2 nor the last thing here: LLVM would make one of two, or a jump, and the frame would be gone.
        5 => farther::deep::fall(v, at - 1) + kind,
        _ => u32::try_from(v.len() as u64 - at as u64 + (1 << 40)).unwrap(),
    }
}
