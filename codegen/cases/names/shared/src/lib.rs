#[unsafe(no_mangle)]
pub extern "C" fn from_shared(x: i32) -> i32 { let v: Vec<i32> = (0..x).collect(); v.iter().sum::<i32>() + plug::through_c(x) }
#[unsafe(no_mangle)]
pub extern "C" fn maybe() -> i32 { 1 }
