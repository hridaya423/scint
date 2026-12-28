#!/bin/bash
# options.sh: no option of rustc is ignored in silence. Each is in `all_llvm` or `changed` of fill/src/lib.rs, or in options.txt: those are
# done by the front end, the linker or us, or only print something. Then: options that change the code do send the crate to LLVM.
here=$(cd "$(dirname "$0")" && pwd); export RUSTUP_TOOLCHAIN=1.100.0 RUSTC_BOOTSTRAP=1; d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; c=0
sed -n '/^fn all_llvm/,/^\/\/\/ One line in/p' "$here/../fill/src/lib.rs" | grep -oE '[a-z0-9_]+' | sort -u >"$d/ours"
{ rustc -C help | grep -oE '^ *-C +[a-z0-9-]+='; rustc -Z help | grep -oE '^ *-Z +[a-z0-9-]+='; } | tr -d '=' | sed -E 's/^ *-([CZ]) +/\1 /' | sort -u | tr - _ >"$d/all"
[ "$(wc -l <"$d/all")" -gt 250 ] || { echo "only $(wc -l <"$d/all") options found"; c=1; }
while read -r k n; do grep -qx "$n" "$d/ours" || grep -qx "$k $n" "$here/options.txt" || { echo "nobody decided about -$k $n"; c=1; }; done <"$d/all"
echo 'fn main() { let v: Vec<u32> = std::env::args().map(|a| a.len() as u32).collect(); println!("{}", v.len()); }' >"$d/a.rs"
try() { local want=$1; shift; rm -f "$d/log"; FILL_LOG=$d/log rustc -Zcodegen-backend="$here/../fill/target/release/libfill.so" "$d/a.rs" -o "$d/a" "$@" >"$d/out" 2>&1 || { echo "failed: $*"; head -3 "$d/out"; c=1; }
  if grep -q 'whole crate' "$d/log"; then got=llvm; else got=ours; fi; [ $got = "$want" ] || { echo "$* is $got, not $want"; c=1; }; [ "$("$d/a")" = 1 ] || { echo "wrong output: $*"; c=1; }; }
for o in '-O' '-Copt-level=1' '-Copt-level=2' '-O -Ccodegen-units=1' '-O -Coverflow-checks=yes' '-O -Cdebug-assertions=yes' '-O -Cpanic=abort' '-O -Cstrip=symbols' '-O -Cdebuginfo=1' '-O -Cdebuginfo=line-tables-only' '-O -Cdebuginfo=limited' '-Cdebuginfo=2' '-g' '-Copt-level=0 -g'; do try ours $o; done
for o in '-O -g' '-O -Cdebuginfo=2' '-Copt-level=1 -Cdebuginfo=full' '-Copt-level=3 -g -Ccodegen-units=1' '-Copt-level=s' '-Copt-level=z' '-O -Clto=fat' '-O -Clto=thin' '-O -Ctarget-cpu=native' '-O -Ctarget-feature=+avx2' '-O -Crelocation-model=static' '-O -Cforce-frame-pointers=yes' '-O -Cforce-unwind-tables=no' '-O -Cno-vectorize-loops' '-O -Cno-vectorize-slp' '-O -Cllvm-args=-unroll-count=2' '-O -Cdebuginfo=line-directives-only' '-O -Csplit-debuginfo=unpacked -g' '-O -Zmin-function-alignment=64' '-O -Zinline-llvm=no'; do try llvm $o; done
# The rule for a debugger's variables holds for each crate of a build, with LTO too: PROFILES, then who makes `low` and who makes `app`.
mkdir -p "$d/w/low/src" "$d/w/src"; printf '[package]\nname = "low"\nversion = "0.1.0"\nedition = "2024"\n' >"$d/w/low/Cargo.toml"
echo '#[inline(never)] pub fn sum(v: &[u32]) -> u32 { let mut s = 7u32; for (k, x) in v.iter().enumerate() { let y = x.wrapping_mul(k as u32 + 3); s = s.rotate_left(5) ^ y; } s }' >"$d/w/low/src/lib.rs"
echo 'fn main() { let v: Vec<u32> = (0..40u32).map(|k| k * k + std::env::args().count() as u32).collect(); let t = low::sum(&v); println!("{t}"); }' >"$d/w/src/main.rs"
mixed() { local low=$1 app=$2 text=$3; printf '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\nexclude = ["low"]\n[dependencies]\nlow = { path = "low" }\n%b\n' "$text" >"$d/w/Cargo.toml"; rm -rf "$d/t" "$d/log"
  (cd "$d/w"; FILL_LTO=1 LOG=$d/log CARGO_TARGET_DIR=$d/t bash "$here/../cargo.sh" build $4 >"$d/out" 2>&1; CARGO_TARGET_DIR=$d/s cargo build $4 >/dev/null 2>&1) || { echo "does not build: $text"; tail -3 "$d/out"; c=1; return; }
  for n in low app; do w=${!n}; if grep -q "^$n[.	].*whole crate: variables" "$d/log"; then got=llvm; else got=ours; fi; [ $got = $w ] || { echo "$n is $got, not $w: $text"; c=1; }; done
  k=debug; [ -z "$4" ] || k=release; [ "$("$d/t/$k/app")" = "$("$d/s/$k/app")" ] || { echo "WRONG output: $text"; c=1; }; }
mixed llvm ours '[profile.dev.package."*"]\nopt-level = 3' ''
mixed ours ours '[profile.dev.package."*"]\nopt-level = 3\ndebug = 1' ''
mixed ours llvm '[profile.release.package.app]\ndebug = 2' --release
mixed llvm ours '[profile.release.package.low]\ndebug = 2' --release
mixed llvm ours '[profile.release]\nlto = "fat"\n[profile.release.package.low]\ndebug = 2' --release
mixed llvm ours '[profile.release]\nlto = "thin"\n[profile.release.package.low]\ndebug = 2\nopt-level = 0' --release
mixed ours llvm '[profile.release]\nlto = "fat"\n[profile.release.package.app]\ndebug = 2' --release
mixed llvm llvm '[profile.release]\nlto = "fat"\ndebug = 2' --release
[ $c = 0 ] && echo "options: $(wc -l <"$d/all") known"; exit $c
