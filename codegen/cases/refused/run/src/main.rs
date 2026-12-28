fn main() {
    let v: Vec<u64> = (0..4096u64).map(|k| k.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 13).collect();
    let rounds = std::env::args().nth(1).map_or(20, |a| a.parse().unwrap());
    println!("{} {}", hot::hot_loop(&v, rounds), hot::mix(v[3], v[9]));
}
