#!/usr/bin/env bash
# Run with SO set to the shared library built by build-backend.py --native-only.
set -euo pipefail
so=$(realpath "$SO")
cases=$(cd "$(dirname "$0")" && pwd)
export RUSTUP_TOOLCHAIN=1.100.0 RUSTC_BOOTSTRAP=1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
native() { rustc -Zcodegen-backend="$so" "$@"; }
rustc --print cfg >stock.cfg
native --print cfg >native.cfg 2>diagnostics
diff -u stock.cfg native.cfg
test ! -s diagnostics
for flag in -Ctarget-cpu={x86-64,x86-64-v2,x86-64-v3,native} -Ctarget-feature=+avx2 -Ctarget-feature=+avx2,-avx -Ctarget-feature=+popcnt,+aes,+sha; do
    rustc "$flag" --print cfg >stock.cfg
    native "$flag" --print cfg >native.cfg 2>diagnostics
    diff -u stock.cfg native.cfg
    test ! -s diagnostics
done
cat >simd.rs <<'RS'
use std::arch::x86_64::*;
#[target_feature(enable = "avx2")]
unsafe fn masks(input: &[u8; 64], key: u8) -> (i32, i32) {
    unsafe {
        let q = _mm256_set1_epi8(key as i8);
        let read = |i| _mm256_loadu_si256(input.as_ptr().add(i).cast());
        let mask = |x| _mm256_movemask_epi8(_mm256_cmpeq_epi8(x, q));
        (mask(read(0)), mask(read(32)))
    }
}
#[inline(never)]
fn select(flag: u8, mut a: u64, b: u64) -> u64 {
    unsafe {
        core::arch::asm!("test {0}, {0}", "cmovnz {1:r}, {2:r}", in(reg_byte) flag,
            inlateout(reg) a, in(reg) b, options(pure, nomem, nostack));
    }
    a
}
fn main() {
    if std::hint::black_box(false) {
        unsafe { core::arch::asm!("ud2", options(noreturn)); }
    }
    for flag in 0..=255u8 {
        let a = u64::MAX - u64::from(flag);
        let b = 1_u64 << (flag & 63);
        assert_eq!(select(flag, a, b), if flag == 0 { a } else { b });
    }
    if is_x86_feature_detected!("avx2") {
        for start in 0..256 {
            let bytes = std::array::from_fn(|i| ((i * 13 + start) % 19) as u8);
            for key in 0..20 {
                let expected = bytes.iter().enumerate().fold(0u64, |b, (i, &x)| b | (u64::from(x == key) << i));
                let (lo, hi) = unsafe { masks(&bytes, key) };
                assert_eq!((lo as u32 as u64) | ((hi as u64) << 32), expected);
            }
        }
        println!("AVX2 masks matched");
    } else {
        println!("AVX2 compiled, execution skipped on this CPU");
    }
}
RS
for o in 0 3 s z; do
    FILL_CHECK=1 native --edition 2024 -Copt-level="$o" -Ccodegen-units=8 simd.rs -o simd
    ./simd
done
for o in 0 3; do
    FILL_CHECK=1 native --edition 2024 -Copt-level="$o" "$cases/asm/att.rs" -o att
    ./att
    FILL_CHECK=1 native --edition 2024 -Copt-level="$o" "$cases/asm/avx2.rs" -o avx2
    ./avx2
done
for provider in rustc native; do
    consumer=rustc
    if [ "$provider" = rustc ]; then consumer=native; fi
    "$provider" --edition 2024 -O --crate-name short --cfg provider --crate-type=rlib "$cases/asm/short.rs"
    "$consumer" --edition 2024 -O --extern short=libshort.rlib "$cases/asm/short.rs" -o short-call
    ./short-call
done
objdump -d -Mintel --disassemble=slide avx2 >slide.s
grep -q 'vpalignr.*ymm' slide.s
native --edition 2024 -Ctarget-cpu=native -O "$cases/asm/avx2.rs" -o host
./host
sed '/^#\[target_feature/d' "$cases/asm/avx2.rs" >global-avx2.rs
native --edition 2024 -Ctarget-feature=+avx2 -O global-avx2.rs -o global-avx2
objdump -d -Mintel --disassemble=slide global-avx2 >global-avx2.s
grep -q 'vpalignr.*ymm' global-avx2.s
if grep -qw avx2 /proc/cpuinfo; then ./global-avx2; fi
FILL_CHECK=1 native --edition 2024 -O "$cases/asm/wide.rs" -o wide
./wide
if native --edition 2024 -O -Ctarget-feature=+avx512f -Cembed-bitcode=no --cfg wide_abi --crate-type=lib --emit=obj "$cases/asm/wide.rs" -o wide.o 2>wide.err; then
    exit 1
fi
grep -Fq 'a wide vector passed directly in registers' wide.err
for lto in no thin fat; do
    native --edition 2024 -O -Clto="$lto" "$cases/sections/main.rs" -o sections
    ./sections
    objdump -t sections >symbols
    grep -E '\.alpha[[:space:]].* first$' symbols
    grep -E '\.beta[[:space:]].* second$' symbols
done
cat >align.rs <<'RS'
#![feature(fn_align)]
#[inline(never)]
#[rustc_align(16)]
fn a() -> usize { a as *const () as usize }
#[inline(never)]
#[rustc_align(128)]
fn b() -> usize { b as *const () as usize }
fn main() { assert_eq!((a() % 16, b() % 128), (0, 0)); }
RS
for o in s z; do
    for lto in no fat thin; do
        native --edition 2024 -Copt-level="$o" -Clto="$lto" align.rs -o align
        ./align
    done
done
FILL_CHECK=1 native --edition 2024 -O "$cases/sha/main.rs" -o sha
if grep -qw sha_ni /proc/cpuinfo && grep -qw sse4_1 /proc/cpuinfo; then
    test "$(./sha)" = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
fi
cat >section.rs <<'RS'
#[used]
#[unsafe(link_section=".scint.mark")]
static PROBE: [u8; 8] = *b"SCNT_OK!";
fn main() { assert_eq!(std::hint::black_box(&PROBE), b"SCNT_OK!"); }
RS
native --edition 2024 -Ccodegen-units=8 -Cdebuginfo=2 section.rs -o section
./section
objcopy --dump-section .scint.mark=actual section
printf 'SCNT_OK!' | cmp - actual
cat >switches_main.rs <<'RS'
fn main() {
    for i in (0..=10).chain([u32::MAX]) {
        println!("{} {}", switches::dispatch(i, i.wrapping_mul(86341)), switches::lookup(i));
    }
}
RS
rustc --edition 2024 --crate-type rlib "$cases/shipped/switches.rs"
rustc --edition 2024 --extern switches=libswitches.rlib switches_main.rs -o reference
./reference >expected
for tables in yes no; do
    native --edition 2024 -O -Cjump-tables="$tables" --crate-type rlib "$cases/shipped/switches.rs"
    app=no
    if [[ $tables == no ]]; then app=yes; fi
    for mode in off thin fat; do
        native --edition 2024 -O -Clto="$mode" -Cjump-tables="$app" --extern switches=libswitches.rlib switches_main.rs -o switches
        ./switches | cmp expected -
        objdump -d --disassemble=dispatch switches >branch.s
        objdump -d --disassemble=lookup switches >lookup.s
        grep -q '<dispatch>:' branch.s
        grep -q '<lookup>:' lookup.s
        if grep -Eq 'jmp[[:space:]]+\*' branch.s; then test "$tables" = yes; else test "$tables" = no; fi
        if grep -q 'switch.table' lookup.s; then test "$tables" = yes; else test "$tables" = no; fi
    done
done
cat >frames_main.rs <<'RS'
fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let run = |x| frames::parent(5, 2, 3, 4, 6, 7, 8, std::hint::black_box(x));
    assert!(std::panic::catch_unwind(|| run(0)).is_err());
    assert_eq!(run(9), (5_u64 ^ 2 ^ 3 ^ 4 ^ 6 ^ 7 ^ 8 ^ 9).rotate_left(13) + 5);
}
RS
for fp in yes non-leaf no; do
    app=no
    if [[ $fp == no ]]; then app=yes; fi
    for conf in 0:off 3:thin 3:fat; do
        FILL_CHECK=1 native --edition 2024 -Zunstable-options -Copt-level="${conf%:*}" -Cforce-frame-pointers="$fp" --crate-type rlib "$cases/shipped/frames.rs"
        FILL_CHECK=1 native --edition 2024 -Copt-level="${conf%:*}" -Clto="${conf#*:}" -Cforce-frame-pointers="$app" --extern frames=libframes.rlib frames_main.rs -o frames
        ./frames
        for fun in leaf parent; do
            objdump -d -Mintel --disassemble="$fun" frames >frame.s
            grep -q "<$fun>:" frame.s
            if grep -Eq 'mov[[:space:]]+rbp,rsp' frame.s; then
                [[ $fp == yes || $fp == non-leaf && $fun == parent ]]
            else
                [[ $fp == no || $fp == non-leaf && $fun == leaf ]]
            fi
        done
    done
done
cat >allocate.rs <<'RS'
use std::alloc::{alloc, dealloc, Layout};
#[inline(never)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn allocate(size: usize) -> *mut u8 {
    unsafe { alloc(Layout::from_size_align(size, 64).unwrap()) }
}
fn main() {
    unsafe {
        let p = allocate(std::hint::black_box(37));
        assert!(!p.is_null() && p.addr() % 64 == 0);
        dealloc(p, Layout::from_size_align(37, 64).unwrap());
        assert!(allocate(std::hint::black_box(isize::MAX as usize - 63)).is_null());
        #[cfg(wrapped)]
        assert!(allocate(std::hint::black_box(113)).is_null());
    }
}
RS
native --edition 2024 -O -Clto=off allocate.rs -o identify
sym=$(nm identify | awk '/__rust_alloc$/ { s=$NF } END { print s }')
[[ $sym = _R*__rust_alloc ]]
cat >wrap.c <<EOF
#include <stddef.h>
void *__real_$sym(size_t, size_t);
void *__wrap_$sym(size_t size, size_t align) {
    return size == 113 && align == 64 ? NULL : __real_$sym(size, align);
}
EOF
cc -c wrap.c -o wrap.o
for mode in thin fat; do
    native --edition 2024 -O -Clto="$mode" allocate.rs -o allocate
    ./allocate
    objdump -Cd --disassemble=allocate allocate >allocation.s
    grep -q '<allocate>:' allocation.s
    if grep -Eq '__rust_no_alloc_shim_is_unstable|__rust_alloc>' allocation.s; then exit 1; fi
    native --edition 2024 -O -Clto="$mode" --cfg wrapped -Clink-arg=wrap.o -Clink-arg="-Wl,--wrap=$sym" allocate.rs -o wrapped
    ./wrapped
    native --edition 2024 -O -Clto="$mode" --crate-name custom "$cases/hostile/13-own-allocator.rs" -o custom
    ./custom | grep -Eq '^true true 104 \[[1-9][0-9]*, [1-9][0-9]*, [1-9][0-9]*, [1-9][0-9]*\]$'
done
native --edition 2024 --crate-type rlib --crate-name l -O "$cases/shipped/lib.rs" -o libdual.rlib
objdump -h libdual.rlib >sections
grep -q '[.]text' sections
grep -q '[.]scint[.]form' sections
for mode in off fat thin; do
    native --edition 2024 -O -Clto="$mode" --extern l=libdual.rlib "$cases/shipped/main.rs" -o dual
    test "$(./dual)" = "42 [1, 4, 9]"
    objdump -h dual >sections
    if grep -q '[.]scint[.]form' sections; then exit 1; fi
done
for mode in yes thin fat; do
    native --edition 2024 --crate-type rlib --crate-name l -O -Clto="$mode" "$cases/shipped/lib.rs" -o libdual.rlib 2>diagnostics
    test ! -s diagnostics
    native --edition 2024 -O -Clto="$mode" --extern l=libdual.rlib "$cases/shipped/main.rs" -o dual
    test "$(./dual)" = "42 [1, 4, 9]"
done
cat >visibility.rs <<'RS'
#[inline(never)]
pub fn kept_in_rust(a: u64) -> u64 { a.wrapping_mul(7) }
pub static SCINT_PUBLIC_DATA: u64 = 73;
#[unsafe(no_mangle)]
pub extern "C" fn scint_entry(a: u64) -> u64 { kept_in_rust(a) + SCINT_PUBLIC_DATA }
RS
linker=()
if command -v ld.bfd >/dev/null; then
    linker=(-Zunstable-options -Clinker-flavor=gnu-cc -Clink-arg=-fuse-ld=bfd)
fi
for mode in off thin fat; do
    native "${linker[@]}" --edition 2024 --crate-type dylib -O -Ccodegen-units=1 -Clto="$mode" -Zdylib-lto -Cembed-bitcode=yes \
        -Cprefer-dynamic=no -Zdefault-visibility=protected visibility.rs -o libvisibility.so
    readelf -W --dyn-syms libvisibility.so >visibility.syms
    grep -Eq 'FUNC +GLOBAL +PROTECTED .*kept_in_rust' visibility.syms
    grep -Eq 'OBJECT +GLOBAL +PROTECTED .*SCINT_PUBLIC_DATA' visibility.syms
    grep -Eq 'FUNC +GLOBAL +DEFAULT .* scint_entry$' visibility.syms
done
native --edition 2024 --crate-type rlib --crate-name l -O -Clinker-plugin-lto -Cdebuginfo=1 "$cases/shipped/lib.rs" -o libl.rlib
objdump -h libl.rlib >sections
grep -q '[.]scint[.]form' sections
cat >builtins.rs <<'RS'
#![no_builtins]
#[inline(never)]
pub fn answer() -> u64 { 42 }
RS
native --edition 2024 --crate-type rlib -O -Clinker-plugin-lto builtins.rs -o libbuiltins.rlib
objdump -h libbuiltins.rlib >sections
grep -q '[.]text' sections
if grep -q '[.]scint[.]form' sections; then exit 1; fi
echo 'fn main() { assert_eq!(builtins::answer(), 42); }' >call.rs
for mode in fat thin; do
    native --edition 2024 -O -Clto="$mode" --extern builtins=libbuiltins.rlib call.rs -o call
    ./call
    native --edition 2024 -O -Clto="$mode" -Cdebuginfo=1 --extern l=libl.rlib "$cases/shipped/main.rs" -o joined 2>diagnostics
    test ! -s diagnostics
    test "$(./joined)" = "42 [1, 4, 9]"
    native --edition 2024 -O -Clto="$mode" section.rs -o section
    ./section
    rm -f actual
    objcopy --dump-section .scint.mark=actual section
    printf 'SCNT_OK!' | cmp - actual
done
rustc --edition 2024 --crate-type rlib --crate-name l -O -Clinker-plugin-lto "$cases/shipped/lib.rs" -o libforeign.rlib
if native --edition 2024 -O -Clto=fat --extern l=libforeign.rlib "$cases/shipped/main.rs" -o mixed >out 2>diagnostics; then
    echo "Unexpected success with a bitcode-only dependency" >&2
    exit 1
fi
grep -q 'cannot read LLVM bitcode' diagnostics
test ! -f mixed
echo 'fn main() {}' >unsupported.rs
for flag in --emit=llvm-ir -Clinker-plugin-lto -Ctarget-cpu=unknown-cpu -Ctarget-feature=-sse2 -Ctarget-feature=+unknown-feature -Ztls-model=local-exec; do
    if native "$flag" unsupported.rs >out 2>diagnostics; then
        echo "Unexpected success with $flag" >&2
        exit 1
    fi
    grep -q 'native-only Scint' diagnostics
    if grep -Eq 'internal compiler error|panicked' diagnostics; then exit 1; fi
done
test ! -f unsupported.ll
test ! -f unsupported
cat >scope.rs <<'RS'
#[inline(always)]
fn mix(x: u64) -> u64 {
    let x = x.wrapping_add(9);
    std::hint::black_box(x) ^ x.rotate_left(8)
}
#[unsafe(no_mangle)]
pub fn check(x: u64) -> u64 {
    let y = mix(x);
    let x = y.wrapping_mul(7);
    std::hint::black_box(y ^ x)
}
RS
for mode in limited line-tables-only full; do
    native --edition 2024 -Copt-level=3 -Ccodegen-units=1 --emit=obj -Cdebuginfo="$mode" --crate-type=lib scope.rs -o scope.o
    readelf --debug-dump=info scope.o >scope.info
    grep -q DW_TAG_inlined_subroutine scope.info
    if [[ $mode = full ]]; then
        grep -q DW_TAG_lexical_block scope.info
        grep -q DW_TAG_variable scope.info
    elif grep -q DW_TAG_lexical_block scope.info; then
        echo "Unexpected lexical block with $mode debug info" >&2
        exit 1
    fi
done
cp "$cases/asm/files.rs" files.rs
printf 'AB' >'Data #1.Bin'
truncate -s 257 'Data #1.Bin'
rustc --edition 2024 files.rs -o reference
./reference
for units in 1 8; do
    FILL_CHECK=1 native --edition 2024 -Ccodegen-units="$units" files.rs -o files
    ./files
done
for mode in fat thin; do
    FILL_CHECK=1 native --edition 2024 -O -Clto="$mode" -Ccodegen-units=8 files.rs -o files
    ./files
done
mkdir asm-tools
cat >asm-tools/as <<'SH'
#!/bin/sh
echo called >>as.calls
exec "$REAL_AS" "$@"
SH
chmod +x asm-tools/as
REAL_AS=$(command -v as) PATH="$PWD/asm-tools:$PATH" native --edition 2024 --crate-type=rlib \
    -Cembed-bitcode=yes --emit=obj -Ccodegen-units=1 files.rs -o files.o
test "$(cat as.calls)" = called
nm -g files.o >files.symbols
if grep -q __scint_inline files.symbols; then
    echo "Inline assembly helper leaked from codegen unit" >&2
    exit 1
fi
rm 'Data #1.Bin'
if native --edition 2024 --emit=obj files.rs -o absent.o 2>diagnostics; then
    echo "Missing inline assembly input was ignored" >&2
    exit 1
fi
grep -Fq 'Data #1.Bin' diagnostics
if grep -Eq 'internal compiler error|panicked' diagnostics; then exit 1; fi
echo "inline assembly with file inputs matched"
cp "$cases/global/main.rs" global.rs
rustc --edition 2024 global.rs -o reference
./reference >expected
for units in 1 8; do
    for o in 0 3; do
        FILL_CHECK=1 native --edition 2024 -Copt-level="$o" -Ccodegen-units="$units" global.rs -o global
        ./global | cmp expected -
    done
done
native --edition 2024 --emit=obj -Ccodegen-units=1 global.rs -o global.o
nm global.o >symbols
grep -q ' T from_asm$' symbols
grep -q ' T negate$' symbols
grep -q ' R label$' symbols
sed 's/^fn main()/pub fn run()/' global.rs >with_asm.rs
cat >>with_asm.rs <<'RS'
global_asm!(".pushsection .rodata.mark,\"a\",@progbits", ".globl mark", "mark: .incbin \"byte.bin\"", ".popsection");
unsafe extern "C" { static mark: u8; }
pub fn read() -> u8 { unsafe { mark } }
RS
echo 'fn main() { with_asm::run(); assert_eq!(with_asm::read(), 65); }' >consumer.rs
printf A >byte.bin
native --edition 2024 -O --crate-type rlib -Clinker-plugin-lto with_asm.rs -o libwith_asm.rlib
rm byte.bin
for mode in fat thin; do
    native --edition 2024 -O -Clto="$mode" global.rs -o global
    ./global | cmp expected -
    native --edition 2024 -O -Clto="$mode" --extern with_asm=libwith_asm.rlib consumer.rs -o consumer
    ./consumer | cmp expected -
    nm consumer >symbols
    grep -q ' t .*5twice$' symbols
done
for k in 9 4 9; do
    printf 'core::arch::global_asm!(".globl value", "value:", "mov eax, %d", "ret"); unsafe extern "C" {fn value() -> i32;} fn main(){println!("{}",unsafe {value()});}\n' "$k" >value.rs
    native --edition 2024 -Cincremental=cache value.rs -o value
    test "$(./value)" = "$k"
done
rm global
for len in 2 3 3 2; do
    cat >const-edit.rs <<RS
fn main() {
    let row = [40u32; $len];
    let ptr = std::ptr::from_ref(&row);
    assert_eq!(ptr, std::ptr::from_ref(&row));
    println!("{}", row.len());
}
RS
    native --edition 2024 -Cincremental=const-cache -Ccodegen-units=8 const-edit.rs -o const-edit
    test "$(./const-edit)" = "$len"
done
for mode in packed unpacked; do
    for version in 4 5; do
        (
            mkdir "$mode-$version"
            cd "$mode-$version"
            native -g -Cdwarf-version="$version" -Csplit-debuginfo="$mode" ../const-edit.rs -o probe
            test "$(./probe)" = "$len"
            if [[ $mode = packed ]]; then
                readelf -SW probe.dwp >sections
                grep -q '\.debug_cu_index ' sections
            else
                readelf -SW ./*.dwo >sections
            fi
            grep -q '\.debug_info\.dwo ' sections
            readelf -SW --debug-dump=no-follow-links probe >sections
            grep -q '\.debug_addr ' sections
        )
    done
done
for bad in invalid_scint_instruction '.byte 300'; do
    printf 'core::arch::global_asm!("%s"); fn main() {}\n' "$bad" >global.rs
    if native global.rs >out 2>diagnostics; then
        echo "Unexpected success with invalid global assembly" >&2
        exit 1
    fi
    grep -q 'global assembly.*as exited' diagnostics
    if grep -Eq 'internal compiler error|panicked' diagnostics; then exit 1; fi
    test ! -f global
done
echo "global and naked assembly matched"
"${CC:-cc}" -std=gnu17 -O2 -c "$cases/float/abi.c" -o abi.o
for o in 0 3; do
    args=(--edition 2024 -Copt-level="$o" -Clink-arg=abi.o "$cases/float/main.rs")
    rustc "${args[@]}" -o reference
    ./reference >expected
    FILL_CHECK=1 native "${args[@]}" -o floats
    ./floats | cmp expected -
done
echo "half and quad precision matched"
for o in 0 3; do
    for model in default global-dynamic initial-exec; do
        flags=()
        if [[ $model != default ]]; then flags+=(-Ztls-model="$model"); fi
        FILL_CHECK=1 native --edition=2024 --crate-type=lib --emit=obj -Cpanic=abort -Copt-level="$o" "${flags[@]}" "$cases/tls/vars.rs" -o vars.o
        readelf -Wr vars.o >relocs
        if [[ $model == initial-exec ]]; then
            grep -q R_X86_64_GOTTPOFF relocs
            if grep -q __tls_get_addr relocs; then exit 1; fi
        else
            grep -q __tls_get_addr relocs
        fi
        "${CC:-cc}" -shared -o libvars.so vars.o
        "${CC:-cc}" -pthread "$cases/tls/call.c" -L. -lvars -Wl,-rpath,'$ORIGIN' -o tls
        ./tls
    done
done
echo "thread-local addresses matched"
"${CC:-cc}" -c "$cases/variadic/call.c" -o variadic.o
for o in 0 3; do
    FILL_CHECK=1 native --edition=2024 -Copt-level="$o" -Clink-arg=variadic.o "$cases/variadic/main.rs" -o variadic
    ./variadic
done
echo "variadic functions matched"
