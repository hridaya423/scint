#!/usr/bin/env bash
# Compares target-loss sequences on a candidate toolchain with a clean stock build,
# and proves that the candidate really reused compiler invocations.
# usage: test-action-cache.sh TOOLCHAIN [CASE...]
set -euo pipefail
tc=${1:?supply a rustup toolchain name}
shift
stock=${STOCK:-1.100.0}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR
# Every result is stored at once, also one that is not worth it.
export SCINT_ACTION_CACHE=1
# A unit with incremental state is never stored or restored. case_incremental is about that.
export CARGO_INCREMENTAL=0
export CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never
# Bash exports it, and a macro that reads the whole environment sees it change with each cd.
declare +x OLDPWD
# A program linked over an earlier one is not stored, because Wild may patch it in place.
# Only case_incremental is about that. The others count hits, so they link in full.
export WILD_INCREMENTAL=0

fail() { echo "FAIL $name: $*" >&2; exit 1; }
pkg() {
    mkdir -p "$1/src"
    printf '[package]\nname="%s"\nversion="0.1.0"\nedition="2021"\n' "${1##*/}" >"$1/Cargo.toml"
}
# Replaces a file without changing its size or modification time.
swap() { touch -r "$1" "$root/stamp"; printf '%s' "$2" >"$1"; touch -r "$root/stamp" "$1"; }
C() { SCINT_ACTION_TRACE=1 CARGO_HOME=$home cargo "+$T" "$@"; }
B() { C build "$@" 2>"$root/err" && ./target/debug/app; }
expect() { [[ $1 == "$2" ]] || { cat "$root/err" >&2; fail "$T printed '$1', expected '$2'"; }; }
rejects() {
    local code=$1
    shift
    if C "$@" >"$root/out" 2>"$root/err"; then fail "$T accepted $code"; fi
    grep -q "$code" "$root/err" || { cat "$root/err" >&2; fail "$T did not report $code"; }
}
hits() { sed -n 's/^action cache: \([0-9]*\) hits.*/\1/p' "$root/err" | tail -1; }
misses() { sed -n 's/^action cache: .* \([0-9]*\) misses.*/\1/p' "$root/err" | tail -1; }
reused() { [[ $T == "$stock" ]] || [[ $(misses) == 0 && $(hits) -gt 0 ]] || { cat "$root/err" >&2; fail "nothing was reused"; }; }
rebuilt() { [[ $T == "$stock" ]] || [[ $(misses) -gt 0 ]] || { cat "$root/err" >&2; fail "stale reuse"; }; }
app() { pkg app; cd app; }
dep() {
    pkg "$1"; grep -q '^\[dependencies' Cargo.toml || echo '[dependencies]' >>Cargo.toml
    printf '%s={path="%s"}\n' "$1" "$1" >>Cargo.toml
}

case_basic() {
    app; dep d
    printf 'pub fn n()->u8{1}' >d/src/lib.rs
    echo 'fn unused(){} fn main(){println!("{}",d::n())}' >src/main.rs
    expect "$(B)" 1
    grep -q 'function `unused` is never used' "$root/err" || fail "no warning"
    grep -v '^action\|Finished\|Compiling\|Locking' "$root/err" >"$root/first"
    rm -rf target; expect "$(B)" 1; reused
    grep -v '^action\|Finished\|Compiling\|Locking' "$root/err" | cmp - "$root/first" || fail "warnings differ"
    B >/dev/null; grep -q Compiling "$root/err" && fail "a restored target was not fresh"
    swap d/src/lib.rs 'pub fn n()->u8{2}'; rm -rf target; expect "$(B)" 2; rebuilt
    swap d/src/lib.rs 'pub fn n()->u8{1}'; rm -rf target; expect "$(B)" 1; reused
    swap d/src/lib.rs 'pub fn n()->u8{x}'; rm -rf target; rejects E0425 build; rejects E0425 build
    swap d/src/lib.rs 'pub fn n()->u8{1}'; rm -rf target; expect "$(B)" 1; reused
    for command in check test build; do
        extra=(); [[ $command == test ]] && extra=(--no-run)
        [[ $command == build ]] && extra=(--release)
        C "$command" "${extra[@]}" 2>"$root/err"; rm -rf target
        C "$command" "${extra[@]}" 2>"$root/err"; reused
    done
}

# `target` is deleted right after a build, before the watcher would store anything.
case_soon() {
    local value=1 off
    app; dep d; echo 'pub fn n()->u8{1}' >d/src/lib.rs
    edit() { value=$((value + 1)); echo "fn main(){println!(\"{} $value\",d::n())}" >src/main.rs; }
    edit; expect "$(B)" "1 $value"; sleep 1; rm -rf target; expect "$(B)" "1 $value"; reused
    # After an edit the result may be lost with target. That costs a compilation and
    # nothing else.
    edit; expect "$(B)" "1 $value"; edit; expect "$(B)" "1 $value"; sleep 1; rm -rf target; expect "$(B)" "1 $value"
    [[ $T == "$stock" ]] || [[ $(hits) -gt 0 ]] || fail "the dependency was not reused"
    # Without a watcher, or if it cannot start, Cargo stores what a first build compiles
    # and nothing of a build after an edit.
    for off in SCINT_ON_SAVE=0 XDG_CACHE_HOME=/dev/null; do
        # The setting is part of the key, so each starts from nothing.
        local -x "$off"; rm -rf target; B >/dev/null
        edit; expect "$(B)" "1 $value"
        [[ $T == "$stock" ]] || ! grep -q '^action stored' "$root/err" || fail "$off: an edited build was stored"
        edit; expect "$(B)" "1 $value"; rm -rf target; expect "$(B)" "1 $value"
        [[ $T == "$stock" ]] || [[ $(hits) -gt 0 ]] || fail "$off: the dependency was not reused"
        rm -rf target; expect "$(B)" "1 $value"; reused
        unset "${off%%=*}"
    done
}

# The assembler can open files that rustc never hears about. Such a unit says so in
# its dep-info, and may be neither stored nor answered. Stock Cargo does not notice
# a changed file while target exists, so it is asked only after target is deleted.
case_asm_input() {
    local how cmd dir
    run() { C $cmd 2>"$root/err" >"$root/out" || { cat "$root/err" >&2; fail "cargo $cmd"; }
        if [[ $cmd == test* ]]; then "$(find target -path '*debug*' -name 'app-*' -type f -perm -u+x -newer "$root/begun" | head -n 1)" --nocapture | grep -oE 'byte [0-9]+'
        elif [[ $cmd != check* ]]; then "./target/$dir/app"; fi; }
    for how in global generic include; do
        cd "$root"; rm -rf "$root/$how" "$root/blob.bin"; app; mv "$root/app" "$root/$how"; cd "$root/$how"; dep d
        case $how in
        global) cat >d/src/lib.rs <<RS
core::arch::global_asm!(".pushsection .rodata", ".globl BYTES", "BYTES:", ".incbin \"$root/blob.bin\"", ".popsection");
unsafe extern "C" { static BYTES: u8; }
#[inline] pub fn get(_: u64) -> u64 { unsafe { *(&raw const BYTES) as u64 } }
RS
        ;;
        generic) cat >d/src/lib.rs <<RS
pub fn get<T>(_: T) -> u64 { let x: u64; unsafe { core::arch::asm!("lea {x}, [rip + 2f]", "movzx {x:e}, byte ptr [{x}]", "jmp 3f", "2: .incbin \"$root/blob.bin\"", "3:", x = out(reg) x) }; x }
RS
        ;;
        include) cat >d/src/lib.rs <<RS
core::arch::global_asm!(".include \"$root/blob.bin\"");
unsafe extern "C" { static BYTES: u8; }
#[inline] pub fn get(_: u64) -> u64 { unsafe { *(&raw const BYTES) as u64 } }
RS
        ;;
        esac
        put() { if [[ $how == include ]]; then printf '.pushsection .rodata\n.globl BYTES\nBYTES: .byte %s\n.popsection\n' "$1"; else printf "\\x$(printf %x "$1")"; fi >"$root/blob.bin"; }
        printf 'fn main() { println!("byte {}", d::get(1u64)) }\n#[test] fn t() { println!("byte {}", d::get(1u64)) }\n' >src/main.rs
        for cmd in build 'build --release' 'test --no-run' check; do
            dir=debug; [[ $cmd != *release* ]] || dir=release
            want() { [[ $cmd == check* ]] || expect "$1" "byte $2"; }
            rm -rf target; touch "$root/begun"; sleep 0.02; put 65; want "$(run)" 65; sleep 1
            rm -rf target; touch "$root/begun"; sleep 0.02; put 66; want "$(run)" 66; sleep 1
            [[ $T != "$stock" ]] || continue
            touch "$root/begun"; sleep 0.02; put 67; want "$(run)" 67
            touch -r "$root/blob.bin" "$root/blob.stamp"
            put 68; touch -r "$root/blob.stamp" "$root/blob.bin"
            want "$(run)" 68; want "$(run)" 68
        done
    done
}

# With LTO a library keeps its assembly as text, and the files that the text names are read only
# when the program is linked. The library stays the same when they change, the program does not.
case_lto_program_reads_assembly_files_of_its_libraries() {
    local lto how links flags value
    for lto in fat thin plugin; do for how in incbin include macro; do for links in no yes; do
        cd "$root"; rm -rf "$root/ltoasm"; pkg ltoasm; cd ltoasm; dep d; dep n
        printf '[profile.release]\ncodegen-units=1\n' >>Cargo.toml; flags=
        if [[ $lto == plugin ]]; then command -v ld.lld >/dev/null || continue; flags='-Clinker-plugin-lto -Clink-arg=-fuse-ld=lld'; else echo "lto=\"$lto\"" >>Cargo.toml; fi
        echo 'pub fn n() {}' >n/src/lib.rs
        # Cargo passes other options to a program when a build script adds something to its link.
        [[ $links == no ]] || echo 'fn main() { println!("cargo:rerun-if-changed=build.rs"); println!("cargo:rustc-link-search=native=/usr/lib"); println!("cargo:rustc-link-lib=m") }' >n/build.rs
        case $how in
        incbin) echo "core::arch::global_asm!(\".pushsection .rodata\", \".globl BYTES\", \"BYTES:\", \".incbin \\\"$root/ltoasm.in\\\"\", \".popsection\");";;
        include) echo "core::arch::global_asm!(\".include \\\"$root/ltoasm.in\\\"\");";;
        macro) echo "core::arch::global_asm!(\".macro take f\", \".pushsection .rodata\", \".globl BYTES\", \"BYTES:\", \".inc\\\\()bin \\\"\\\\f\\\"\", \".popsection\", \".endm\", \"take $root/ltoasm.in\");";;
        esac >d/src/lib.rs
        echo 'unsafe extern "C" { static BYTES: u8; } pub fn get() -> u8 { unsafe { *(&raw const BYTES) } }' >>d/src/lib.rs
        echo 'fn main() { n::n(); println!("byte {}", d::get()) }' >src/main.rs
        for value in 65 66; do
            if [[ $how == include ]]; then printf '.pushsection .rodata\n.globl BYTES\nBYTES: .byte %s\n.popsection\n' $value; else printf "\\x$(printf %x $value)"; fi >"$root/ltoasm.in"
            rm -rf target; RUSTFLAGS=$flags C build --release >"$root/out" 2>"$root/err" || { cat "$root/err" >&2; fail "build with lto=$lto $how"; }
            [[ $(./target/release/ltoasm) == "byte $value" ]] || { cat "$root/err" >&2; fail "lto=$lto, $how, link arguments of a script: $links: $T kept the old file"; }
            sleep 1
        done
    done; done; done
    # Assembly that names no file must not cost the program its reuse.
    cd "$root"; rm -rf "$root/ltoasm"; pkg ltoasm; cd ltoasm; dep d; dep n; printf '[profile.release]\nlto="fat"\ncodegen-units=1\n' >>Cargo.toml
    echo 'pub fn n() {}' >n/src/lib.rs; echo 'fn main() { println!("cargo:rerun-if-changed=build.rs"); println!("cargo:rustc-link-search=native=/usr/lib"); println!("cargo:rustc-link-lib=m") }' >n/build.rs
    echo '#[inline] pub fn v() -> u32 { let x: u32; unsafe { core::arch::asm!("mov {0:e}, 7", out(reg) x, options(pure, nomem, nostack, preserves_flags)) }; x }' >d/src/lib.rs
    echo 'fn main() { n::n(); println!("{}", d::v()) }' >src/main.rs
    C build --release 2>"$root/err"; sleep 1; rm -rf target; C build --release 2>"$root/err"; expect "$(./target/release/ltoasm)" 7
    [[ $T == "$stock" ]] || grep -q '^action hit ltoasm ltoasm' "$root/err" || { cat "$root/err" >&2; fail "the program was not reused"; }
}

# Assembly that names no file stays reusable, in the crate and in the program.
case_asm_known() {
    app; dep d
    echo '#[inline] pub fn n() -> u32 { let x: u32; unsafe { core::arch::asm!("mov {0:e}, 7", out(reg) x, options(pure, nomem, nostack, preserves_flags)) }; x }' >d/src/lib.rs
    echo 'fn main(){println!("{}",d::n())}' >src/main.rs
    expect "$(B)" 7; sleep 1; rm -rf target; expect "$(B)" 7; reused
}

# The store may share a file with target. Tools that change it in place must not
# change what a later build gets.
case_shared_file() {
    local change wait file files n=0 store=$home/scint-action-cache/v1/objects shared=0
    app; dep d; echo 'pub fn n()->u8{1}' >d/src/lib.rs; echo 'fn main(){println!("{}",d::n())}' >src/main.rs
    listing() { find target -name incremental -prune -o -type f \( -name 'libd*.rlib' -o -name 'libd*.rmeta' -o -name app \) -printf '%p %m %s ' -exec bash -c 'LC_ALL=C sed -E "s/[.][0-9a-z]{7}[.]rcgu[.]o/.rcgu.o/g" "$1" | sha256sum' _ {} \; | sort; }
    # A build without the store shows what a fresh one gives.
    # rustc puts a random part into the name of an object in an rlib, stock too.
    SCINT_ACTION_CACHE=0 B >/dev/null; listing >"$root/fresh"; grep -q '/app ' "$root/fresh"; grep -q rlib "$root/fresh"
    for wait in 0 3; do while IFS= read -r change; do
        n=$((n + 1)); rm -rf target; rm -rf "$home/scint-action-cache"; expect "$(B)" 1; sleep "$wait"
        files=(target/debug/app $(find target -name 'libd*.rlib' -o -name 'libd*.rmeta'))
        [[ $T == "$stock" ]] || for file in "${files[@]}"; do [[ -z $(find "$store" -samefile "$file") ]] || shared=$((shared + 1)); done
        for file in "${files[@]}"; do F=$file bash -c "$change" || fail "could not run: $change"; done
        rm -rf target; touch "$root/begun"; sleep 0.02; expect "$(B)" 1; listing >"$root/after"
        cmp "$root/fresh" "$root/after" || { diff "$root/fresh" "$root/after" >&2; fail "change $n ($change) after $wait s came back"; }
        [[ -z $(find target -name app -type f ! -newer "$root/begun") ]] || fail "change $n ($change): old time"
        [[ -z $(find target -name app -type f -exec python3 -c 'import os,sys; print(*os.listxattr(sys.argv[1]))' {} \; | tr -d '[:space:]') ]] || fail "change $n ($change): attributes came back"
        B >/dev/null; ! grep -q Compiling "$root/err" || fail "change $n ($change): the next build was not fresh"
    done <<'V'
printf x >>"$F"
touch -r "$F" /tmp/ref.$$; printf x | dd of="$F" bs=1 seek=200 conv=notrunc status=none; touch -r /tmp/ref.$$ "$F"; rm /tmp/ref.$$
case $F in *app) strip "$F";; *) strip --strip-debug "$F" 2>/dev/null || true;; esac
cp "$F" /tmp/s.$$; strip /tmp/s.$$ 2>/dev/null; cat /tmp/s.$$ >"$F"; rm /tmp/s.$$
objcopy --add-section .extra=/etc/hostname "$F" 2>/dev/null || truncate -s 100 "$F"
chmod 600 "$F"
chmod 000 "$F"
touch -d 2001-01-01 "$F"
python3 -c 'import os; os.setxattr(os.environ["F"], "user.x", b"y")'
setcap cap_net_raw+ep "$F"
python3 -c 'import mmap,os,time;f=open(os.environ["F"],"r+b");m=mmap.mmap(f.fileno(),0);m[300]^=255;m.flush()'
V
    done
    echo "$name ($T): $n changes, $shared files were shared with the store"
}

case_inputs() {
    app; mkdir src/sub
    echo 'pub const S:&str=include_str!("../../text");' >src/sub/mod.rs; printf a >text
    echo 'mod sub; fn main(){println!("{}{:?}",sub::S,option_env!("HIDDEN"))}' >src/main.rs
    expect "$(B)" aNone; rm -rf target; expect "$(B)" aNone; reused
    swap text b; rm -rf target; expect "$(B)" bNone; rebuilt
    rm -rf target; expect "$(HIDDEN=1 B)" 'bSome("1")'; rebuilt
    touch src/sub.rs; rm -rf target; rejects E0761 build; rm src/sub.rs
    rm -rf target; expect "$(B)" bNone; reused
    mv text gone; rm -rf target; rejects "couldn't read" build; mv gone text
    rm -rf target; expect "$(B)" bNone; reused
}

case_a() {
    app
    cat >build.rs <<'RS'
fn main(){
    let v=std::fs::read("../hidden").unwrap();
    std::fs::write(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("n"),v).unwrap();
    // A file written in the clock tick in which rustc starts is not trusted.
    std::thread::sleep(std::time::Duration::from_millis(20));
    println!("cargo::rerun-if-changed=gate");
}
RS
    echo 'fn main(){println!("{}",include_str!(concat!(env!("OUT_DIR"),"/n")))}' >src/main.rs
    touch gate; printf 1 >../hidden; expect "$(B)" 1
    rm -rf target; expect "$(B)" 1; reused
    swap ../hidden 2; rm -rf target; expect "$(B)" 2; rebuilt
    swap ../hidden 1; sleep 0.02; touch gate; expect "$(B)" 1
    rm ../hidden; sleep 0.02; touch gate; rejects 'failed to run custom build' build
    printf 1 >../hidden; expect "$(B)" 1
}

case_b() {
    app
    cat >build.rs <<'RS'
use std::io::Write;
fn main(){
    let p=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("n");
    let n:u8=std::fs::read_to_string(&p).map_or(0,|s|s.parse().unwrap());
    std::fs::write(p,(n+1).to_string()).unwrap();
    std::fs::OpenOptions::new().append(true).create(true).open("../calls").unwrap().write_all(b"x").unwrap();
    println!("cargo::rerun-if-changed=gate");
}
RS
    echo 'fn main(){println!("{}",include_str!(concat!(env!("OUT_DIR"),"/n")))}' >src/main.rs
    touch gate
    expect "$(B)" 1; expect "$(B)" 1; sleep 0.02; touch gate; expect "$(B)" 2
    C clean -p app 2>/dev/null; expect "$(B)" 1; expect "$(cat ../calls)" xxx
    rm -rf target; expect "$(B)" 1; reused; expect "$(cat ../calls)" xxxx
}

case_c() {
    # Each value starts without target, because an edited build stores nothing.
    local -x SCINT_ON_SAVE=0
    app; dep d
    sed -i 's/^edition/links="sample"\nedition/' d/Cargo.toml
    cat >d/build.rs <<'RS'
fn main(){
    println!("cargo::rerun-if-env-changed=VALUE");
    println!("cargo::metadata=number={}",std::env::var("VALUE").unwrap());
}
RS
    touch d/src/lib.rs
    echo 'fn main(){println!("cargo::rustc-env=N={}",std::env::var("DEP_SAMPLE_NUMBER").unwrap())}' >build.rs
    echo 'fn main(){println!("{}",env!("N"))}' >src/main.rs
    expect "$(VALUE=1 B)" 1; rm -rf target; expect "$(VALUE=2 B)" 2
    rm -rf target; expect "$(VALUE=1 B)" 1; reused
    rm -rf target; expect "$(VALUE=2 B)" 2; reused
    rm -rf target; expect "$(VALUE=3 B)" 3; rebuilt
}

macro_crate() {
    dep m; printf '[lib]\nproc-macro=true\n' >>m/Cargo.toml; cat >m/src/lib.rs
}

case_d() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
use std::io::Write;
#[proc_macro]
pub fn pick(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let _ = input;
    std::fs::OpenOptions::new().append(true).create(true)
        .open("../calls").unwrap().write_all(b"x").unwrap();
    std::fs::copy("../value", "../emitted").unwrap();
    r#"include_str!("../../emitted")"#.parse().unwrap()
}
RS
    echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
    printf A >../value; expect "$(B)" A; expect "$(cat ../calls)" x
    printf B >../value; sleep 0.02; touch src/main.rs; expect "$(B)" B; expect "$(cat ../calls)" xx
    C clean -p app 2>/dev/null; printf A >../value; expect "$(B)" A; expect "$(cat ../calls)" xxx
    rm -rf target; swap ../value B; expect "$(B)" B; expect "$(cat ../calls)" xxxx; rebuilt
    rm -rf target; expect "$(B)" B; expect "$(cat ../calls)" xxxxx
}

# Each body reaches something outside its tokens by a different route.
case_opaque() {
    local body kind=0
    while IFS= read -r body; do
        kind=$((kind + 1)); mkdir "o$kind"; pushd "o$kind" >/dev/null
        app; printf 1 >../value
        macro_crate <<RS
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream { $body }
RS
        echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
        B >/dev/null || { cat "$root/err" >&2; fail "opaque $kind"; }
        rm -rf target; B >/dev/null; rebuilt
        [[ $T == "$stock" ]] || grep -q '^action miss app app' "$root/err" || fail "reused opaque macro $kind"
        popd >/dev/null
    done <<'RS'
std::thread::spawn(||std::fs::read_to_string("../value").unwrap()).join().unwrap().parse().unwrap()
String::from_utf8(std::process::Command::new("cat").arg("../value").output().unwrap().stdout).unwrap().parse().unwrap()
{ let t=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(); format!("{t}u128").parse().unwrap() }
{ let t=std::time::Instant::now(); let _=t.elapsed(); "1".parse().unwrap() }
{ let t=unsafe{std::arch::x86_64::_rdtsc()}; format!("{t}u64").parse().unwrap() }
{ extern "C"{fn time(t:*mut i64)->i64;} let t=unsafe{time(std::ptr::null_mut())}; format!("{t}").parse().unwrap() }
{ #[repr(C)] struct T(i64,i64); extern "C"{fn clock_gettime(c:i32,t:*mut T)->i32;} let mut t=T(0,0); unsafe{clock_gettime(5,&mut t)}; format!("{}",t.0).parse().unwrap() }
{ let p=std::process::id(); format!("{p}").parse().unwrap() }
RS
}

case_constructor() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
static mut SEEN: u8 = 0;
extern "C" fn init(){ unsafe { SEEN = std::fs::read("../value").unwrap()[0]; } }
#[used] #[link_section=".init_array"] static INIT: extern "C" fn() = init;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream { unsafe{SEEN-48}.to_string().parse().unwrap() }
RS
    echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
    printf 1 >../value; expect "$(B)" 1
    swap ../value 2; rm -rf target; expect "$(B)" 2; rebuilt
}

# What the macro receipt says about each way of seeing state outside the token stream.
case_attacks() {
    local kind want body got
    printf 1 >"$root/$T.value"
    while IFS='|' read -r kind want body; do
        mkdir "$kind"; pushd "$kind" >/dev/null
        app
        macro_crate <<RS
extern crate proc_macro;
static mut SEEN: u8 = 0;
extern "C" { static environ: *const *const std::ffi::c_char; fn read(f:i32,b:*mut u8,n:usize)->isize; }
unsafe fn walk()->u8 { let mut p=environ; while !(*p).is_null() { let b=std::ffi::CStr::from_ptr(*p).to_bytes(); if b.starts_with(b"PICK=") { return b[5]-48; } p=p.add(1); } 0 }
$([[ $kind != constructor ]] || echo '#[used] #[link_section=".init_array"] static INIT: extern "C" fn() = { extern "C" fn init(){ unsafe { SEEN = walk(); } } init };')
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream { let v: u8 = unsafe { $body }; format!("{v}u8").parse().unwrap() }
RS
        echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
        PICK=1 B >"$root/out" 9<"$root/$T.value" || { cat "$root/err" >&2; fail "$kind"; }
        got=$(find target -name 'app*.d' -exec sed -n 's/^# scint-macros-v2:\([a-z]*\).*/\1/p' {} + | sort -u)
        [[ $T == "$stock" ]] || echo "receipt $kind: ${got:-none}"
        [[ $T == "$stock" || ${got:-none} == "$want" ]] || fail "$kind has receipt '${got:-none}', expected $want"
        case $kind in environ|constructor|getenv|all_vars|set_after_get)
            expect "$(cat "$root/out")" 1; rm -rf target; expect "$(PICK=2 B)" 2; rebuilt ;;
        descriptor)
            expect "$(cat "$root/out")" 1; printf 2 >"$root/$T.value"; rm -rf target
            expect "$(B 9<"$root/$T.value")" 2; rebuilt ;;
        esac
        popd >/dev/null
    done <<'RS'
environ|context|walk()
tsc|none|(std::arch::x86_64::_rdtsc() & 1) as u8
constructor|none|SEEN
descriptor|none|{ let mut b=0u8; assert_eq!(read(9,&mut b,1),1); b-48 }
getenv|env|std::env::var("PICK").unwrap().parse().unwrap()
getenv_missing|env|{ let a=std::env::var_os("NOT_SET").is_none(); (a && std::env::var("PICK").is_ok()) as u8 }
all_vars|context|std::env::vars().find(|v|v.0=="PICK").unwrap().1.parse().unwrap()
setenv|context|{ std::env::set_var("PICK_NEW","7"); std::env::var("PICK_NEW").unwrap().parse().unwrap() }
set_after_get|context|{ let a:u8=std::env::var("PICK").unwrap().parse().unwrap(); std::env::set_var("PICK","7"); let b:u8=std::env::var("PICK").unwrap().parse().unwrap(); assert_eq!(b,7); a }
stack|pure|{ let x=0u8; ((std::hint::black_box(&x) as *const u8 as usize >> 12) & 1) as u8 }
thread_handle|pure|{ let _=std::thread::current().id(); 1 }
signal_mask|pure|{ extern "C"{fn sigfillset(s:*mut [u64;16])->i32; fn pthread_sigmask(h:i32,s:*const [u64;16],o:*mut [u64;16])->i32;} let (mut all,mut old,mut now)=([0u64;16],[9u64;16],[9u64;16]); sigfillset(&mut all); assert_eq!(pthread_sigmask(2,&all,&mut old),0); let v=vec![1u8;1<<22]; let _=std::collections::HashSet::from([1]); pthread_sigmask(2,&old,&mut now); assert!(old[0]==0&&now[0]!=0); pthread_sigmask(0,std::ptr::null(),&mut now); assert_eq!(now[0],0); v[9] }
signal_then_read|file|{ extern "C"{fn sigfillset(s:*mut [u64;16])->i32; fn pthread_sigmask(h:i32,s:*const [u64;16],o:*mut [u64;16])->i32;} let (mut all,mut old)=([0u64;16],[0u64;16]); sigfillset(&mut all); pthread_sigmask(2,&all,&mut old); let n=std::fs::read("Cargo.toml").unwrap().len().min(1); pthread_sigmask(2,&old,&mut all); n as u8 }
signal_then_env|context|{ extern "C"{fn sigfillset(s:*mut [u64;16])->i32; fn pthread_sigmask(h:i32,s:*const [u64;16],o:*mut [u64;16])->i32;} let (mut all,mut old)=([0u64;16],[0u64;16]); sigfillset(&mut all); pthread_sigmask(2,&all,&mut old); let n=walk(); pthread_sigmask(2,&old,&mut all); n }
open_write|none|std::fs::OpenOptions::new().append(true).open("Cargo.toml").is_ok() as u8
create|none|std::fs::write("made","x").is_ok() as u8
list_dir|none|std::fs::read_dir("src").unwrap().count() as u8
device|none|{ use std::io::Read; let mut b=[1u8]; std::fs::File::open("/dev/zero").unwrap().read(&mut b).unwrap(); b[0] }
proc_file|none|std::fs::read("/proc/uptime").unwrap().len().min(1) as u8
proc_exists|none|std::path::Path::new("/proc/self/maps").exists() as u8
map_file|none|{ use std::os::fd::AsRawFd; extern "C"{fn mmap(a:usize,n:usize,p:i32,f:i32,d:i32,o:i64)->*const u8;} let f=std::fs::File::open("Cargo.toml").unwrap(); *mmap(0,4096,1,2,f.as_raw_fd(),0) }
env_and_file|env|{ let a:u8=std::env::var("PICK").unwrap().parse().unwrap(); a+std::fs::read("Cargo.toml").unwrap().len().min(1) as u8 }
signal_handler|none|{ extern "C"{fn signal(s:i32,h:usize)->usize;} let old=signal(10,1); signal(10,old); 1 }
signal_raise|none|{ extern "C"{fn raise(s:i32)->i32; fn signal(s:i32,h:usize)->usize;} let old=signal(10,1); raise(10); signal(10,old); 1 }
signal_send|none|{ extern "C"{fn raise(s:i32)->i32;} raise(0) as u8 }
thread_proc|none|{ extern "C"{fn gettid()->i32;} let t=gettid(); std::fs::read(format!("/proc/self/task/{t}/stat")).unwrap().len().min(1) as u8 }
thread_signal|none|{ extern "C"{fn gettid()->i32; fn kill(p:i32,s:i32)->i32;} let t=gettid(); (kill(t,0)==0) as u8 }
process_id|none|(std::process::id()&1) as u8
process_proc|none|std::fs::read(format!("/proc/{}/stat",std::process::id())).unwrap().len().min(1) as u8
hash_order|pure|*std::collections::HashSet::from([0u8,1,2,3,4,5,6,7]).iter().next().unwrap()
RS
}

case_pure_macro() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
use proc_macro::*;
#[proc_macro]
pub fn pick(input: TokenStream) -> TokenStream {
    let mut seen = std::collections::HashMap::new();
    for (i, t) in input.into_iter().enumerate() { seen.insert(t.to_string(), vec![i; 100_000]); }
    let env = std::env::var("PICK").unwrap_or_default();
    format!("\"{}{env}\"", seen.len()).parse().unwrap()
}
#[proc_macro_attribute]
pub fn same(_: TokenStream, item: TokenStream) -> TokenStream { item }
#[proc_macro_derive(Nothing)]
pub fn nothing(_: TokenStream) -> TokenStream { TokenStream::new() }
RS
    echo '#[derive(m::Nothing)] struct S; #[m::same] fn main(){let _=S;println!("{}",m::pick!(a b c))}' >src/main.rs
    expect "$(B)" 3; rm -rf target; expect "$(B)" 3; reused
    rm -rf target; expect "$(PICK=x B)" 3x; rebuilt
    rm -rf target; expect "$(B)" 3; reused
}

case_e() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    input.into_iter().nth(if std::path::Path::new("../second").exists(){1}else{0}).unwrap().into()
}
RS
    printf '#[deprecated] fn old(){} fn main(){m::pick!(old\nold)();}\n' >src/main.rs
    C check 2>"$root/err"; grep -q 'src/main.rs:1:' "$root/err" || fail "first line"
    touch ../second; rm -rf target; C check 2>"$root/err"
    grep -q 'src/main.rs:2:' "$root/err" || { cat "$root/err" >&2; fail "the warning did not move"; }
    printf 'fn main(){m::pick!(missing\nmissing)();}\n' >src/main.rs
    rm -rf target; rejects 'src/main.rs:2:' check; rm ../second; rm -rf target; rejects 'src/main.rs:1:' check
}

archive() { printf 'int v(void){return %s;}' "$2" | cc -xc -c - -o "$1/v.o"; rm -f "$1/libv.a"; ar rcs "$1/libv.a" "$1/v.o"; }
case_f() {
    app; mkdir ../a ../b; archive ../b 7
    cat >build.rs <<'RS'
fn main(){
    let d=std::env::current_dir().unwrap();
    for p in ["a","b"]{println!("cargo::rustc-link-search=native={}",d.parent().unwrap().join(p).display());}
    println!("cargo::rustc-link-lib=static=v");
}
RS
    echo 'extern "C"{fn v()->i32;} fn main(){println!("{}",unsafe{v()})}' >src/main.rs
    expect "$(B)" 7; rm -rf target; expect "$(B)" 7
    archive ../a 9; rm -rf target; expect "$(B)" 9
    touch -r ../a/libv.a ../stamp; archive ../a 3; touch -r ../stamp ../a/libv.a
    rm -rf target; expect "$(B)" 3
    mv ../a/libv.a ../a/x; mv ../b/libv.a ../b/x; rm -rf target
    if B >/dev/null; then fail "linked without an archive"; fi
}

case_g() {
    local side
    for side in A B; do
        mkdir "$side"; pushd "$side" >/dev/null; app; dep d
        echo 'include!(concat!(env!("CARGO_MANIFEST_DIR"),"/part.rs")); pub fn n()->(&'"'"'static str,&'"'"'static str){(file!(),env!("CARGO_MANIFEST_DIR"))}' >d/src/lib.rs
        echo 'pub const P:&str=file!();' >d/part.rs
        echo 'fn main(){println!("{:?} {}",d::n(),d::P)}' >src/main.rs
        popd >/dev/null
    done
    local dir to
    for side in A B A; do
        cd "$side/app"; dir=$PWD
        rm -rf target; B | sed "s#$dir#HERE#g" >"$root/$side.plain"; grep -q HERE "$root/$side.plain" || fail "wrong checkout"
        strings -a target/debug/app | grep "/$([[ $side == A ]] && echo B || echo A)/app" && fail "names the other checkout"
        for to in /src /other; do
            rm -rf target; RUSTFLAGS="--remap-path-prefix=$dir=$to" B 2>&1 | sed "s#$dir#HERE#g" >"$root/$side-${to#/}.out"
            [[ $T == "$stock" ]] || cmp "$root/$side-${to#/}.out" "$root/stock-$side-${to#/}.out"
            [[ $T != "$stock" ]] || cp "$root/$side-${to#/}.out" "$root/stock-$side-${to#/}.out"
        done
        cd ../..
    done
    cmp "$root/A.plain" "$root/B.plain"
}

case_h() {
    local side
    for side in A B; do
        mkdir "$side"; pushd "$side" >/dev/null; app; dep d
        echo 'pub fn n()->u8{1}' >d/src/lib.rs; echo 'fn main(){println!("{}",d::n())}' >src/main.rs
        popd >/dev/null
    done
    cd A/app; expect "$(B)" 1
    local lib; lib=$(find target -name 'libd*.rlib' | head -1)
    printf 'X' | dd of="$lib" bs=1 seek=100 conv=notrunc 2>/dev/null
    cd ../../B/app; expect "$(B)" 1
    cd ../../A/app; C clean -p d 2>/dev/null; expect "$(B)" 1
    rm -rf target; expect "$(B)" 1; rm -rf target; expect "$(B)" 1; reused
    find target -type f -links +1 -printf '%i\n' | sort -u >"$root/target.inodes"
    if [[ -d $home/scint-action-cache ]]; then
        find "$home/scint-action-cache" -type f -printf '%i\n' | sort -u >"$root/store.inodes"
        [[ -z $(comm -12 "$root/target.inodes" "$root/store.inodes") ]] || fail "restored files share the store"
        # Damaged objects and entries must never be used.
        find "$home/scint-action-cache" -path '*/objects/*' -type f -exec sh -c 'printf X | dd of="$1" bs=1 seek=9 conv=notrunc 2>/dev/null' _ {} \;
        rm -rf target; expect "$(B)" 1; rebuilt
        find "$home/scint-action-cache" -path '*/actions/*' -type f -exec truncate -s 40 {} \;
        rm -rf target; expect "$(B)" 1; rebuilt
        rm -rf target; expect "$(B)" 1; reused
    fi
    # Interrupt publication and race two builds of the same crates.
    local i
    for i in 1 2 3 4; do
        rm -rf target ../../B/app/target; echo "pub fn n()->u8{$i}" | tee d/src/lib.rs >../../B/app/d/src/lib.rs
        (cd ../../B/app; C build >/dev/null 2>&1) & local other=$!
        C build >/dev/null 2>&1 & local victim=$!
        sleep "0.$((i * 7))"; kill -9 "$victim" 2>/dev/null || true
        wait "$victim" 2>/dev/null || true; wait "$other" || fail "concurrent build"
        expect "$(../../B/app/target/debug/app)" "$i"; expect "$(B)" "$i"
    done
}

sums() { (cd "$1"; find . -name incremental -prune -o -type f \( -name '*.rlib' -o -name '*.rmeta' -o -name '*.d' -o -name app \) -exec sha256sum {} + | sort); }
# A second target directory reuses the first one's work, with the bytes of a real build there.
case_relocate() {
    app; dep d; dep o
    echo '#[derive(Debug)] pub struct N(pub u8); pub fn n<T>(_:T)->N{N(1)}' >d/src/lib.rs
    printf 'fn main(){let d=std::env::var("OUT_DIR").unwrap();std::fs::write(d+"/g.rs","pub fn g()->&'"'"'static str{file!()}").unwrap()}' >o/build.rs
    echo 'include!(concat!(env!("OUT_DIR"),"/g.rs"));' >o/src/lib.rs
    echo 'fn unused(){} fn main(){println!("{:?} {}",d::n(1),o::g())}' >src/main.rs
    local t n
    for t in one two one; do
        C build --target-dir "$root/$name-$T/$t" 2>"$root/err" || { cat "$root/err" >&2; fail build; }
        [[ $("../$t/debug/app") == "N(1) $root/$name-$T/$t/"*/g.rs ]] || fail "OUT_DIR of another target"
        [[ $T == "$stock" || $t == one ]] || grep -q '^action hit d ' "$root/err" || { cat "$root/err" >&2; fail "no reuse across target directories"; }
        sums "../$t" >"$root/reused"
        rm -rf "../$t"
        # Compilers may write different bytes every time, so compare what two real builds agree on.
        for n in 1 2; do
            SCINT_ACTION_CACHE=0 C build --target-dir "$root/$name-$T/$t" 2>/dev/null
            sums "../$t" >"$root/real$n"; rm -rf "../$t"
        done
        comm -12 "$root/real1" "$root/real2" >"$root/stable"
        [[ $T == "$stock" ]] || grep -q libd- "$root/stable" || fail "nothing to compare"
        [[ $T == "$stock" ]] || [[ -z $(comm -13 "$root/reused" "$root/stable") ]] || { comm -13 "$root/reused" "$root/stable" >&2; fail "bytes differ from a real build"; }
    done
}

# Macros share results between target directories and environments they do not look at.
case_context() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
use proc_macro::*;
#[proc_macro] pub fn plain(t: TokenStream) -> TokenStream { t }
RS
    pkg v; printf '[lib]\nproc-macro=true\n' >>v/Cargo.toml; cp -r v w; sed -i 's/"v"/"w"/' w/Cargo.toml
    echo 'use proc_macro::*; extern crate proc_macro; #[proc_macro] pub fn var(_: TokenStream) -> TokenStream { format!("{:?}",std::env::var("SEEN").unwrap_or_default()).parse().unwrap() }' >v/src/lib.rs
    echo 'use proc_macro::*; extern crate proc_macro; #[proc_macro] pub fn args(_: TokenStream) -> TokenStream { format!("{:?}",std::env::args().collect::<Vec<_>>().join(" ")).parse().unwrap() }' >w/src/lib.rs
    local crate
    for crate in p q r; do dep $crate; done
    printf '[dependencies]\nm={path="../m"}\n' >>p/Cargo.toml; echo 'pub fn p()->u8{m::plain!(7)}' >p/src/lib.rs
    printf '[dependencies]\nv={path="../v"}\n' >>q/Cargo.toml; echo 'pub fn q()->&'"'"'static str{v::var!()}' >q/src/lib.rs
    printf '[dependencies]\nw={path="../w"}\n' >>r/Cargo.toml; echo 'pub fn r()->&'"'"'static str{w::args!()}' >r/src/lib.rs
    echo 'fn main(){println!("{} {} {}",p::p(),q::q(),r::r().contains("/two/"))}' >src/main.rs
    [[ $(SEEN=a C run --target-dir ../one 2>/dev/null) == "7 a false" ]] || fail first
    [[ $(SEEN=b C run --target-dir ../two 2>"$root/err") == "7 b true" ]] || { cat "$root/err" >&2; fail second; }
    if [[ $T != "$stock" ]]; then
        grep -q '^action hit p ' "$root/err" || { cat "$root/err" >&2; fail "an unrelated change lost a macro user"; }
        grep -q '^action miss q ' "$root/err" && grep -q '^action miss r ' "$root/err" || fail "stale macro input"
        rm -rf ../two; SEEN=b C run --target-dir ../two >/dev/null 2>"$root/err"; reused
    fi
}

# Two builds at once compile each crate once.
# A macro that asks for one variable depends on that one only.
case_macro_env() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream { format!("{:?}", std::env::var("PICK")).parse().unwrap() }
RS
    echo 'fn main(){println!("{:?}",m::pick!() as Result<&str,&str>)}' >src/main.rs
    sed -i 's/format!("{:?}", std::env::var("PICK"))/format!("{:?}", std::env::var("PICK").map_err(|_|"none"))/' m/src/lib.rs
    expect "$(PICK=1 B)" 'Ok("1")'
    rm -rf target; expect "$(PICK=1 UNRELATED=2 B)" 'Ok("1")'; reused
    rm -rf target; expect "$(PICK=2 B)" 'Ok("2")'; rebuilt
    rm -rf target; expect "$(PICK= B)" 'Ok("")'; rebuilt
    rm -rf target; expect "$(B)" 'Err("none")'; rebuilt
    rm -rf target; expect "$(UNRELATED=3 B)" 'Err("none")'; reused
    rm -rf target; expect "$(PICK=$'a\nb,=' B)" 'Ok("a\nb,=")'; rebuilt
    rm -rf target; expect "$(PICK=1 B)" 'Ok("1")'; reused
}

# A macro that opens ordinary files depends on them, and on files it did not find.
case_macro_file() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let first = std::path::Path::new("../first").exists();
    format!("\"{first} {}\"", std::fs::read_to_string("../value").unwrap()).parse().unwrap()
}
RS
    echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
    printf 1 >../value; sleep 1.1
    expect "$(B)" 'false 1'; rm -rf target; expect "$(B)" 'false 1'; reused
    swap ../value 2; sleep 1.1; rm -rf target; expect "$(B)" 'false 2'; rebuilt
    rm -rf target; expect "$(B)" 'false 2'; reused
    cp -a ../value ../copy; rm ../value; mv ../copy ../value; rm -rf target; expect "$(B)" 'false 2'; reused
    printf 3 >../new; mv ../new ../value; sleep 1.1; rm -rf target; expect "$(B)" 'false 3'; rebuilt
    touch ../first; rm -rf target; expect "$(B)" 'true 3'; rebuilt
    rm ../first; rm -rf target; expect "$(B)" 'false 3'
    mv ../value ../real; ln -s real ../value; printf 4 >../other; sleep 1.1
    rm -rf target; expect "$(B)" 'false 3'
    ln -sfn other ../value; rm -rf target; expect "$(B)" 'false 4'; rebuilt
    # A file that is written while the macro may read it is never recorded.
    echo 'fn main(){println!("{}!",m::pick!())}' >src/main.rs; rm -rf target
    (while [[ ! -e ../stop ]]; do printf 4 >../next; mv ../next ../other; sleep 0.002; done) & local writer=$!
    expect "$(B)" 'false 4!'; touch ../stop; wait $writer
    rm -rf target; expect "$(B)" 'false 4!'; rebuilt
}

# A macro that asks for the working directory depends on its real path.
case_macro_cwd() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    format!("{:?}", std::env::current_dir().unwrap().file_name().unwrap()).parse().unwrap()
}
RS
    echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
    expect "$(B)" app; rm -rf target; expect "$(B)" app; reused
    cd ..; mv app one; cp -a one two; ln -s one link
    L() { C build --manifest-path link/Cargo.toml --target-dir target 2>"$root/err" && ./target/debug/app; }
    expect "$(L)" one; rm -rf target; expect "$(L)" one; reused
    ln -sfn two link; rm -rf target; expect "$(L)" two; rebuilt
    ln -sfn one link; rm -rf target; expect "$(L)" one; reused
    # A second worktree does not share this unit.
    (cd two; rm -rf target; expect "$(B)" two; rebuilt)
}
# The same crate in two folders, with a file that its macro finds through the working directory
# and one that the compiler finds next to the source.
case_macro_relative() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    use std::io::Read;
    let mut text = String::new();
    let path = std::env::current_dir().unwrap().join("text");
    std::fs::File::open(path).unwrap().read_to_string(&mut text).unwrap();
    format!("{text:?}").parse().unwrap()
}
RS
    echo 'fn main(){println!("{} {}",m::pick!(),include_str!("../near"))}' >src/main.rs
    printf a >text; printf 1 >near
    cd ..; mv app one; cp -a one two; printf b >two/text; printf 2 >two/near; sleep 1.1
    local dir want
    for dir in one two; do
        [[ $dir == one ]] && want='a 1' || want='b 2'
        (cd $dir; expect "$(B)" "$want"; rm -rf target; expect "$(B)" "$want"; reused)
    done
    # Equal files again, then the other folder's contents with the old size and time.
    cp -p one/text one/near two/; (cd two; rm -rf target; expect "$(B)" 'a 1')
    swap one/text b; sleep 1.1; (cd one; rm -rf target; expect "$(B)" 'b 1'; rebuilt)
    swap one/near 2; sleep 1.1; (cd one; rm -rf target; expect "$(B)" 'b 2'; rebuilt; rm -rf target; expect "$(B)" 'b 2'; reused)
}

# Relative names would have two meanings after this.
case_macro_chdir() {
    app
    macro_crate <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn pick(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir("sub").unwrap();
    let text = std::fs::read_to_string("t").unwrap();
    std::env::set_current_dir(old).unwrap();
    format!("{:?}", text.trim()).parse().unwrap()
}
RS
    mkdir sub; echo one >sub/t; echo 'fn main(){println!("{}",m::pick!())}' >src/main.rs
    expect "$(B)" one; echo two >sub/t; rm -rf target; expect "$(B)" two; rebuilt; rm -rf target; expect "$(B)" two; rebuilt
}

case_race() {
    app; dep d; echo 'pub fn n()->u8{1}' >d/src/lib.rs
    for i in $(seq 3000); do echo "pub fn f$i(x:&[u8])->Vec<String>{x.iter().map(|b|b.to_string()).collect()}"; done >>d/src/lib.rs
    echo 'fn main(){println!("{}",d::n())}' >src/main.rs
    local n; : >"$root/err"
    for n in 1 2 3; do C build --target-dir "../t$n" 2>"$root/race$n" & done; wait
    for n in 1 2 3; do expect "$("../t$n/debug/app")" 1; done
    [[ $T == "$stock" ]] && return
    # Builds that start together do not wait for each other's results, so each may compile
    # the same crate: a wait costs the later ones more than it saves. No more than once each.
    n=$(cat "$root"/race? | grep -c '^action miss d ')
    ((n >= 1 && n <= 3)) || fail "three builds compiled the crate $n times"
    # What they stored at the same time has to be whole.
    C build --target-dir ../t4 2>"$root/err"; expect "$(../t4/debug/app)" 1; reused
}

big_app() {
    app; dep d
    for i in $(seq 1500); do echo "pub fn f$i(x:&[u8])->Vec<String>{x.iter().map(|b|b.to_string()).collect()}"; done >d/src/lib.rs
    echo 'pub fn n()->u8{0}' >>d/src/lib.rs; echo 'fn main(){println!("{}",d::n())}' >src/main.rs
}
renumber() { sed -i "s/pub fn n()->u8{.*}/pub fn n()->u8{$1}/" d/src/lib.rs; }

# The store has no incremental state. Restoring only the outputs would make the next edit
# compile the whole crate again.
case_incremental() {
    [[ $T != "$stock" ]] || return 0
    local -x CARGO_INCREMENTAL=1 WILD_INCREMENTAL=1
    local step
    app; dep d; echo 'pub fn n()->u8{1}' >d/src/lib.rs; echo 'fn main(){println!("{}",d::n())}' >src/main.rs
    for step in build "check build" build; do
        rm -rf target
        [[ $step == build ]] || C check 2>/dev/null
        expect "$(B)" 1
        ! grep -q '^action hit' "$root/err" || { cat "$root/err" >&2; fail "restored without its incremental state"; }
        [[ $(find target -path '*/incremental/*' -name 'query-cache.bin' | wc -l) -ge 2 ]] || fail "no incremental state"
    done
}

# The store stays under its limit, keeps the newest entry and drops leftovers of dead builds.
case_limit() {
    big_app
    local i store=$home/scint-action-cache/v1 limit=0
    renumber 1; expect "$(B)" 1
    if [[ $T != "$stock" ]]; then limit=$(($(du -sb "$store/objects" | cut -f1) * 5 / 2)); fi
    export SCINT_ACTION_CACHE_LIMIT=$limit
    for i in 2 3 4 5 6; do renumber "$i"; rm -rf target; expect "$(B)" "$i"; done
    if [[ $T != "$stock" ]]; then
        (($(du -sb "$store/objects" | cut -f1) > limit)) || fail "the test does not reach the limit"
        : >"$store/tmp/999999999-0"; touch -d '1 hour ago' "$store/tmp/999999999-0"
        sleep 62; renumber 7; rm -rf target; expect "$(B)" 7
        # Objects changed in the last minute may belong to a build that is about to publish.
        # A watcher stores and cleans up only after 10 idle seconds.
        local size try
        for try in {1..30}; do
            size=$(find "$store/objects" -type f -cmin +1 -printf '%s\n' | awk '{n+=$1} END {print n+0}')
            ((size > limit)) || break
            sleep 1
        done
        echo "limit ($T): $size of $limit bytes after $try tries"
        ((size <= limit)) || fail "$size bytes are over the limit of $limit"
        size=$(du -sb "$store/objects" | cut -f1); ((size <= limit * 5 / 4)) || fail "$size bytes with recent ones"
        [[ ! -e $store/tmp/999999999-0 ]] || fail "leftovers stay"
        rm -rf target; expect "$(B)" 7; reused
    fi
    unset SCINT_ACTION_CACHE_LIMIT
}

# A full disk under the store costs reuse, never a build.
case_full() {
    [[ $T != "$stock" ]] || return 0
    big_app; local store=$home/scint-action-cache i
    mkdir -p "$store"
    export -f C B expect fail renumber hits misses; export T home root name stock store
    unshare -rm bash -euc '
        mount -t tmpfs -o size=6m none "$store"
        for i in 1 2 3; do
            renumber $i; rm -rf target; expect "$(B)" $i
            rm -rf target; expect "$(B)" $i
        done
        df --output=pcent "$store" | tail -1
        [[ -z $(find "$store/v1/tmp" -type f) ]] || fail "partial files stay"
        dd if=/dev/zero of="$store/fill" bs=64k 2>/dev/null || true
        renumber 4; rm -rf target; expect "$(B)" 4; rm -rf target; expect "$(B)" 4
        rm "$store/fill"; rm -rf target; expect "$(B)" 4; rm -rf target; expect "$(B)" 4
    ' || fail "a full disk broke the build"
    [[ $(./target/debug/app) == 4 ]]
}

# The same clean rebuild after a change of environment, flags or directory. Each result is
# compared at the same path with a real build (bytes) and with stock (output, messages).
case_variants() {
    [[ $T != "$stock" ]] || return 0
    app
    macro_crate <<'RS'
extern crate proc_macro;
use proc_macro::*;
#[proc_macro] pub fn var(_: TokenStream) -> TokenStream { format!("{:?}",std::env::var("SEEN").unwrap_or_default()).parse().unwrap() }
RS
    dep s
    cat >s/build.rs <<'RS'
fn main() {
    println!("cargo:rerun-if-env-changed=ASKED");
    let v = std::env::var("ASKED").unwrap_or_default();
    std::fs::write(std::env::var("OUT_DIR").unwrap() + "/v.rs", format!("pub const V:&str={v:?};")).unwrap();
    // A file written in the clock tick in which rustc starts is not trusted.
    std::thread::sleep(std::time::Duration::from_millis(20));
    println!("cargo:rustc-check-cfg=cfg(asked)");
    if !v.is_empty() { println!("cargo:rustc-cfg=asked"); }
}
RS
    echo 'include!(concat!(env!("OUT_DIR"),"/v.rs")); pub const A:bool=cfg!(asked); fn idle(){}' >s/src/lib.rs
    dep k; echo 'pub const F:bool=cfg!(debug_assertions); pub fn at()->&'"'"'static str{concat!(env!("CARGO_MANIFEST_DIR"),"|",file!())}' >k/src/lib.rs
    echo 'fn main(){println!("{} {:?} {} {} {}",m::var!(),s::V,s::A,k::F,k::at())}' >src/main.rs
    git init -q .; printf 'target\n' >.gitignore; C generate-lockfile 2>/dev/null; git add .
    git -c user.name=t -c user.email=t@invalid commit -qm t; git worktree add -q ../other
    local dir vars n=0 clean='/^action\|Finished\|Compiling/d'
    while IFS='|' read -r dir vars; do
        n=$((n + 1)); cd "$root/$name-$T/$dir"
        local -a set=(SEEN=1 ASKED=); [[ -z $vars ]] || IFS=, read -ra set <<<"$vars"
        rm -rf target; env "${set[@]}" SCINT_ACTION_TRACE=1 CARGO_HOME=$home cargo "+$T" build 2>"$root/err" || { cat "$root/err" >&2; fail "variant $n"; }
        ./target/debug/app >"$root/got"; sed "$clean" "$root/err" | sort >"$root/got.err"
        # Rustc writes this note only into its own dep-info, whether the cache is on or not.
        ! grep -q scint-macros target/debug/app.d || fail "variant $n: note in the user's dep-info"
        noted() { find target -name '*.d' -exec sed -i '/^# scint-macros-v2:/d' {} +; sums target; }
        noted >"$root/reused"
        rm -rf target; env "${set[@]}" SCINT_ACTION_CACHE=0 CARGO_HOME=$home cargo "+$T" build 2>/dev/null
        noted >"$root/real1"; rm -rf target; env "${set[@]}" SCINT_ACTION_CACHE=0 CARGO_HOME=$home cargo "+$T" build 2>/dev/null
        noted >"$root/real2"; comm -12 "$root/real1" "$root/real2" >"$root/stable"
        grep -q '/app$' "$root/stable" || fail "variant $n: nothing to compare"
        [[ -z $(comm -13 "$root/reused" "$root/stable") ]] || { comm -13 "$root/reused" "$root/stable" >&2; fail "variant $n: bytes differ from a real build"; }
        rm -rf target; env "${set[@]}" CARGO_HOME=$root/home-$name-stock cargo "+$stock" build 2>"$root/want.err"
        ./target/debug/app | cmp - "$root/got" || { cat "$root/got" >&2; fail "variant $n: output differs from stock"; }
        sed "$clean" "$root/want.err" | sort | cmp - "$root/got.err" || fail "variant $n: messages differ from stock"
        # Every second line repeats the one before it, and must come from the store.
        if ((n % 2 == 0)); then
            reused
            [[ $n == 2 ]] || ! cmp -s "$root/got" "$root/last" || fail "variant $n has the output of another"
            cp "$root/got" "$root/last"
        fi
    done <<'V'
app|
app|
app|SEEN=2,ASKED=
app|SEEN=2,ASKED=
app|SEEN=1,ASKED=x
app|SEEN=1,ASKED=x
app|SEEN=1,ASKED=,RUSTFLAGS=-Cdebug-assertions=no
app|SEEN=1,ASKED=,RUSTFLAGS=-Cdebug-assertions=no
other|
other|
app|
app|
V
    [[ $n == 12 ]] || fail "ran $n variants"
}

# A dependency that reports something may be compiled a second time on one thread.
# Only one result may be stored, and a restored one must report the same.
case_repeat() {
    app; dep local; mkdir .cargo
    printf '[source.crates-io]\nreplace-with="v"\n[source.v]\ndirectory="vendor"\n' >.cargo/config.toml
    printf 'inc="0.1.0"\nmid="0.1.0"\n' >>Cargo.toml
    pkg vendor/inc; pkg vendor/mid; printf '[dependencies]\ninc="0.1.0"\n' >>vendor/mid/Cargo.toml
    echo '{"files":{}}' | tee vendor/inc/.cargo-checksum.json >vendor/mid/.cargo-checksum.json
    { echo 'macro_rules! m { () => { 0u8; } } pub fn fi() -> u8 { m!() }'
      for i in {1..60}; do echo "pub mod a$i { pub async fn g(x: &u8) -> u8 { let h = async |z: u8| z + *x; let k = async move || *x; h(1).await + k().await } }"; done; } >vendor/inc/src/lib.rs
    echo 'pub fn f()->u8{inc::fi()}' >vendor/mid/src/lib.rs
    echo 'fn idle(){} pub fn l()->u8{1}' >local/src/lib.rs
    echo 'fn main(){println!("{}",inc::fi()+mid::f()+local::l())}' >src/main.rs
    local clean='/^action\|Finished\|Compiling\|Locking\|Adding/d' n
    messages() { sed "$clean" "$root/err" | sort >"$1"; C report future-incompatibilities 2>/dev/null >>"$1" || fail "no report"; sed -i "s|$PWD|APP|g" "$1"; }
    if [[ $T == "$stock" ]]; then
        expect "$(B)" 1; messages "$root/want-repeat"; grep -q 'inc v0.1.0' "$root/want-repeat" || fail "stock reports nothing"
        return
    fi
    for n in 1 2 3; do
        rm -rf target "$home/scint-action-cache"
        SCINT_ACTION_TRACE=1 CARGO_HOME=$home strace -f -qq -s 300 -e trace=execve -o "$root/exec" cargo "+$T" build 2>"$root/err" || { cat "$root/err" >&2; fail build; }
        # Both the attempt and its repeat name the crate; a search along PATH fails and does not count.
        echo "compiles of inc: $(grep -- '"--crate-name", "inc"' "$root/exec" | grep -vc ' = -1 ')"
        [[ $(grep -c '^action stored inc ' "$root/err") == 1 ]] || { cat "$root/err" >&2; fail "inc was not stored exactly once"; }
        [[ $(./target/debug/app) == 1 ]] || fail "wrong program"
        messages "$root/got"; diff "$root/want-repeat" "$root/got" >&2 || fail "messages differ from stock"
        sums target >"$root/first"
        rm -rf target; expect "$(B)" 1; reused
        messages "$root/got"; diff "$root/want-repeat" "$root/got" >&2 || fail "restored messages differ from stock"
        sums target | diff "$root/first" - >&2 || fail "restored files differ"
        [[ -z $(find target -name 'scint-repeat*') ]] || fail "scratch files stay"
    done
}

# Cargo links these through a driver of its own, which must not keep them out of the store.
case_programs_next_to_a_library() {
    app; printf 'pub fn n()->u8{1}' >src/lib.rs
    mkdir src/bin; echo 'fn main(){println!("{}",app::n())}' >src/main.rs; echo 'fn main(){println!("alone")}' >src/bin/alone.rs
    R() { C build --release 2>"$root/err" && ./target/release/app && ./target/release/alone; }
    expect "$(R)" $'1\nalone'; rm -rf target; expect "$(R)" $'1\nalone'; reused
    swap src/lib.rs 'pub fn n()->u8{2}'; rm -rf target; expect "$(R)" $'2\nalone'; rebuilt
    swap src/lib.rs 'pub fn n()->u8{1}'; rm -rf target; expect "$(R)" $'1\nalone'; reused
    echo 'fn main(){println!("edited")}' >src/bin/alone.rs; expect "$(R)" $'1\nedited'
    rm -rf target; expect "$(R)" $'1\nedited'
}

# The key holds what the toolchain contains. The same files unpacked again are the same compiler,
# and a compiler with other contents is another one, even with the old version, size and time.
case_toolchain() {
    local dir=$root/toolchain link=scint-test-$$ from file
    [[ $T != "$stock" ]] || return 0
    from=$(rustc "+$T" --print sysroot)
    unpack() { rm -rf "$dir"; mkdir "$dir"; tar -C "$from" --exclude=lib/rustlib/src -cf - . | tar -xf - -C "$dir"; }
    app; dep d
    echo 'pub fn n()->u8{1}' >d/src/lib.rs
    echo 'fn main(){println!("{}",d::n())}' >src/main.rs
    unpack; rustup toolchain link "$link" "$dir" 2>/dev/null
    trap "rustup toolchain uninstall $link 2>/dev/null" EXIT
    T=$link
    expect "$(B)" 1; rm -rf target; expect "$(B)" 1; reused
    unpack; rm -rf target; expect "$(B)" 1; reused
    find "$dir" -type f -exec touch {} +; rm -rf target; expect "$(B)" 1; reused
    for file in "$dir"/lib/librustc_driver-*.so "$dir"/lib/libLLVM*.so* "$dir"/lib/rustlib/*/lib/libtest-*.rlib "$dir"/lib/rustlib/*/bin/wild-ld/ld.bfd "$dir"/bin/rustc; do
        [[ -e $file ]] || continue
        file=$(readlink -f "$file")
        [[ $file == "$dir"/* ]] || fail "$file is outside the toolchain"
        touch -r "$file" "$root/stamp"
        # Nothing loads the last byte of these files.
        printf '\1' | dd of="$file" bs=1 seek=$(($(stat -c %s "$file") - 1)) conv=notrunc status=none
        touch -r "$root/stamp" "$file"
        rm -rf target; expect "$(B)" 1; [[ $(hits) == 0 || -z $(hits) ]] || fail "reused after a change of ${file##*/}"
        # Cargo stores nothing for a launcher that it does not know.
        [[ $file == */bin/rustc ]] || { rm -rf target; expect "$(B)" 1; reused; }
        echo "changed ${file##*/}"
    done
}

all=(basic soon toolchain programs_next_to_a_library lto_program_reads_assembly_files_of_its_libraries asm_input asm_known shared_file inputs a b c d opaque constructor attacks pure_macro macro_env macro_file macro_cwd macro_relative macro_chdir e f g h relocate context variants repeat race incremental limit full)
(($#)) || set -- "${all[@]}"
for name in "$@"; do
    for T in "$stock" "$tc"; do
        home=$root/home-$name-${T//[^a-z0-9]/-}; mkdir -p "$home" "$root/$name-$T"
        (cd "$root/$name-$T"; "case_$name")
    done
    echo "ok $name"
done
