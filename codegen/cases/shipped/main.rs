fn main() { println!("{} {:?}", l::f(std::hint::black_box(21)), l::g(&[1, 2, 3])); }
