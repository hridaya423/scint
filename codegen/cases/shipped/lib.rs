pub fn f(x: u32) -> u32 { x * 2 }
pub fn g(v: &[u32]) -> Vec<u32> { v.iter().map(|x| x * x).collect() }
