mod c { pub fn go(x: u64) -> u64 { low::by_assembly(x + 2) } }
fn main() {
    println!("{} {} {} {:?}", split::a::go(5), split::b::go(6), c::go(7), shared::many(&[1, 2, 13]));
    println!("{:?}", low::state());
}
