use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
#[linkme::distributed_slice]
pub static ALL: [fn() -> &'static str];
#[linkme::distributed_slice(ALL)]
static ONE: fn() -> &'static str = || "linkme one";
pub struct Item(pub &'static str);
inventory::collect!(Item);
inventory::submit! { Item("inventory one") }
pub static EARLY: AtomicU32 = AtomicU32::new(0);
extern "C" fn early() { EARLY.fetch_add(5, Relaxed); }
#[used]
#[unsafe(link_section = ".init_array")]
static BEFORE_MAIN: extern "C" fn() = early;
#[used]
#[unsafe(link_section = "my_notes")]
static NOTE: [u8; 9] = *b"kept-note";
#[used]
static LONELY: [u8; 11] = *b"lonely-used";
#[unsafe(no_mangle)]
pub extern "C" fn plug_exported(x: i32) -> i32 { x * 7 }
#[unsafe(no_mangle)]
pub static PLUG_NUMBER: i32 = 42;
#[unsafe(export_name = "other.name")]
pub fn renamed() -> i32 { 9 }
unsafe extern "C" { fn c_side(f: extern "C" fn(i32) -> i32, x: i32) -> i32; fn c_reads_ours() -> i32; }
pub fn through_c(x: i32) -> i32 { unsafe { c_side(plug_exported, x) + c_reads_ours() } }
