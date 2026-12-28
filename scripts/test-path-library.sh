#!/bin/bash
# test-path-library.sh STOCK OURS: a library that only `#[link(name = "sub/value")]` names (rustc looks for libsub/value.a).
# Each line: what the program prints, whether Cargo compiled, whether app.d names the library.
set -u; W=$(mktemp -d "${TMPDIR:-/tmp}/pathlib.XXXXXX"); trap 'rm -rf "$W"' EXIT; unset CARGO_TARGET_DIR
one() { tc=$1; kind=$2; prof=$3; d=$W/$tc/$kind$prof/p; mkdir -p "$d/src" "$d/sub" "$d/libsub" "$d/own/src"; cd "$d" || exit 1
  lib() { echo "int value(void){return $1;}" > sub/v.c; cc -c sub/v.c -o sub/v.o; rm -f sub/libvalue.a; ar crs sub/libvalue.a sub/v.o; rm -f libsub/value.a; cp sub/libvalue.a libsub/value.a; }
  attr='#[link(name = "sub/value", kind = "static")]'; [ $kind = verbatim ] && attr='#[link(name = "sub/libvalue.a", kind = "static", modifiers = "+verbatim")]'
  code="$attr extern \"C\" { fn value() -> i32; } pub fn get() -> i32 { unsafe { value() } }"
  [ $kind = macro ] && code="macro_rules! named { (\$n:literal) => { #[link(name = \$n, kind = \"static\")] extern \"C\" { fn value() -> i32; } } } named!(\"sub/value\"); pub fn get() -> i32 { unsafe { value() } }"
  [ $kind = asm ] && code="std::arch::global_asm!(\"/* nothing */\"); $code"
  printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\nbuild="build.rs"\n[dependencies]\nown={path="own"}\n' > Cargo.toml; printf '[package]\nname="own"\nversion="0.1.0"\nedition="2021"\n' > own/Cargo.toml
  echo 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native={}",std::env::var("CARGO_MANIFEST_DIR").unwrap());}' > build.rs
  f=src/main.rs; echo 'pub fn get()->i32{0}' > own/src/lib.rs
  if [ $kind = dependency ]; then cp build.rs own/build.rs; sed -i 's/"CARGO_MANIFEST_DIR").unwrap()/"CARGO_MANIFEST_DIR").unwrap()+"\/.."/' own/build.rs; echo "$code" > own/src/lib.rs; f=own/src/lib.rs; echo 'fn main(){println!("{}",own::get())}' > src/main.rs
  else echo "$code fn main(){println!(\"{}\",get()+own::get())}" > src/main.rs; fi
  step() { out=$(cargo +$tc run $prof 2> err); c=$(grep -c Compiling err); b=debug; [ -n "$prof" ] && b=release; n=$(grep -c "value\.a" target/$b/app.d); echo "$kind $prof | $1 | prints $out | compiled $c | named $n"; grep -E '^error' err; }
  lib 1; step first; sleep 1.1; step again; lib 2; step "library changed"; sleep 1.1; touch $f; step "source touched"; lib 3; echo '// note' >> $f; step "library and comment"; sleep 1.1
  lib 4; echo 'pub fn more(){}' >> $f; step "library and code"; sleep 1.1; lib 5; rm -rf target; step "target removed"; lib 6; sleep 1.1; cargo +$tc clean -q; step "cleaned"; }
for tc in "$1" "$2"; do for k in plain verbatim dependency macro asm; do for p in "" --release; do one "$tc" $k "$p" > "$W/$tc.$k$p" 2>&1 & done; done; done; wait
for i in 1 2; do eval "t=\$$i"; cat "$W/$t".* > "$W/all.$i"; done
diff "$W/all.1" "$W/all.2" > "$W/diff" && echo "same as stock: $(wc -l < "$W/all.1") lines" || cat "$W/diff"
[ -z "${SHOW:-}" ] || cat "$W/all.1"
