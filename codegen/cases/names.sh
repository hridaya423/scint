#!/bin/bash
# LTO through our join: names that somebody outside of Rust's view needs. linkme, inventory, constructors, #[used], sections, exports, C that calls back,
# a weak name of C's, a proc macro in the graph, a cdylib and a staticlib that C links, and the user's own -Clinker-plugin-lto.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} FILL_LTO=1 LOG=$t/log
cp -r "$here/cases/names/." "$t/"; cd "$t"; bad=0
look() { # DIR: what the programs say, and what is in them
  local r=$t/$1/release; "$r/app"
  cc -DFN=from_shared use.c "$r/libshared.so" -Wl,-rpath,"$r" -o "$1/a" && "$1/a"
  cc -DFN=from_fixed use.c "$r/libfixed.a" -lpthread -ldl -lm -lgcc_s -o "$1/b" && "$1/b"
  nm -D --defined-only "$r/libshared.so" | awk '{print $2, $3}' | sort
  for s in kept-note lonely-used; do echo "$s app $(grep -ac $s "$r/app") shared $(grep -ac $s "$r/libshared.so")"; done
  readelf -SW "$r/app" | grep -o "my_notes\|linkme_ALL" | sort -u
}
for l in fat thin; do for p in unwind abort; do
  printf '[workspace]\nmembers = ["plug", "mac", "app", "shared", "fixed"]\nresolver = "3"\n[profile.release]\nlto = "%s"\npanic = "%s"\n' $l $p >Cargo.toml; rm -rf s o; : >log
  CARGO_TARGET_DIR=$t/s cargo build --release >s.out 2>&1 || { cat s.out; exit 1; }
  CARGO_TARGET_DIR=$t/o bash "$here/cargo.sh" build --release >o.out 2>&1 || { echo "$l $p: does not build"; tail -30 o.out; bad=1; continue; }
  grep "^warning\|^error" s.out >s.said || true; grep "^warning\|^error" o.out >o.said || true; cmp s.said o.said || bad=1
  look s >s.txt 2>&1; look o >o.txt 2>&1; diff s.txt o.txt >d || { echo "WRONG $l $p"; cat d; bad=1; }
  echo "$l $p: $(wc -l <o.txt) lines, joins $(grep -c '^lto' log)"
done; done
# rustc's own lld reads the bitcode. Given in the environment and in a file.
sed -i '/^lto\|^panic/d' Cargo.toml; rm -rf s o; export RUSTFLAGS=-Clinker-plugin-lto
CARGO_TARGET_DIR=$t/s cargo build --release -p app >s.out 2>&1 || { cat s.out; exit 1; }; s/release/app >s.txt
CARGO_TARGET_DIR=$t/o bash "$here/cargo.sh" build --release -p app >o.out 2>&1 && o/release/app >o.txt && cmp s.txt o.txt && echo "the user's own linker-plugin-lto: same" || { echo "WRONG: the user's own linker-plugin-lto"; tail -5 o.out; bad=1; }
unset RUSTFLAGS; rm -rf o; mkdir .cargo; printf '[build]\nrustflags = ["-C", "linker-plugin-lto"]\n' >.cargo/config.toml
CARGO_TARGET_DIR=$t/o bash "$here/cargo.sh" build --release -p app >o.out 2>&1 && o/release/app >o.txt && cmp s.txt o.txt && echo "the same from a file: same" || { echo "WRONG: linker-plugin-lto from a file"; tail -5 o.out; bad=1; }
exit $bad
