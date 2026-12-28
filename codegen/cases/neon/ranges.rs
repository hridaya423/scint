// Reproduces invalid DWARF DW_AT_ranges on --gc-sections in both DWARF 4 and DWARF 5.
// Run on Linux x86-64:
//   RUSTC_BOOTSTRAP=1 rustc -Z codegen-backend=/root/gen-debug/fill/target/release/libfill.so \
//     -C debuginfo=2 -C opt-level=0 repro_dwarf_ranges.rs -o /tmp/dw4
//   llvm-dwarfdump --verify /tmp/dw4
//   RUSTC_BOOTSTRAP=1 rustc -Z codegen-backend=/root/gen-debug/fill/target/release/libfill.so \
//     -C debuginfo=2 -C opt-level=0 -Z dwarf-version=5 repro_dwarf_ranges.rs -o /tmp/dw5
//   llvm-dwarfdump --verify /tmp/dw5
// Reference (zero errors in unit 1):
//   rustc -C debuginfo=2 -C opt-level=0 repro_dwarf_ranges.rs -o /tmp/dw4_stock
//   llvm-dwarfdump --verify /tmp/dw4_stock

fn main() {
    let a = std::hint::black_box(1.0_f32).copysign(-1.0);
    let b = std::hint::black_box(1.0_f64).copysign(-1.0);
    let _ = std::panic::catch_unwind(|| a as f64 + b);
}
