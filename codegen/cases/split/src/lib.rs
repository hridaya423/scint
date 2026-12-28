pub mod a {
    pub fn go(x: u64) -> u64 { low::by_assembly(x) + shared::twice(x) }
}
pub mod b {
    pub fn go(x: u64) -> u64 { low::by_assembly(x + 1) + low::generic(&[x]) }
}
