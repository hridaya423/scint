#!/bin/bash
# Tests in documentation with LTO on: rustdoc compiles them, and they read our libraries. Each result and message as stock's.
# Not compared: rustdoc.sh needs RUSTC_BOOTSTRAP=1, and the tests can see that. Scint's own rustdoc must choose the back end without it.
# OURS="cargo +NAME" tests a toolchain that has the code generator built in.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} FILL_LTO=1 LOG=$t/log
ours=${OURS:-bash $here/cargo.sh}
mkdir -p "$t/dep/src" "$t/src"; cd "$t"; bad=0
printf '[package]\nname = "dep"\nversion = "0.0.0"\nedition = "2024"\n' >dep/Cargo.toml; echo 'pub fn twice(n: u32) -> u32 { n.checked_mul(2).expect("too large") }' >dep/src/lib.rs
cat >src/lib.rs <<'R'
//! ```
//! assert_eq!(told::four(1), 4);
//! ```
/// ```
/// assert_eq!(told::four(2), 8);
/// ```
/// ```should_panic
/// told::four(u32::MAX);
/// ```
/// ```compile_fail
/// told::four("one");
/// ```
/// ```no_run
/// loop { told::four(1); }
/// ```
/// ```
/// assert_eq!(told::four(3), 13);
/// ```
pub fn four(n: u32) -> u32 { dep::twice(dep::twice(n)) }
R
for e in 2021 2024; do for l in false true '"thin"' '"off"'; do
  printf '[package]\nname = "told"\nversion = "0.0.0"\nedition = "%s"\n[dependencies]\ndep = { path = "dep" }\n[workspace]\n[profile.release]\nlto = %s\n' $e "$l" >Cargo.toml
  for w in stock ours; do c=cargo; [ $w = stock ] || c=$ours; CARGO_TARGET_DIR=$t/$w-$e $c test --release --doc -- --test-threads=1 --nocapture >$w.txt 2>&1 || true; sed -E 's/(finished in|merged doctests|compilation took|all doctests ran in) [^;]*//g; s/\([0-9]+\) panicked/panicked/; s/rustdoctest[A-Za-z0-9]+/rustdoctest/; /Compiling|Finished|Locking|Adding|Blocking/d' $w.txt >$w.said; done
  grep -q "left: 12" ours.said || { echo "edition $e, lto $l: not the expected results"; cat ours.said; bad=1; }
  cmp -s stock.said ours.said || { echo "edition $e, lto $l: not as stock"; diff stock.said ours.said | head -20; bad=1; }
done; done
# What users set for themselves, each with fat LTO: flags for rustdoc, a runner, a back end of their own.
printf '#!/bin/sh\necho "runner: $(basename "$1" | sed s/[0-9]*//g)" >>"$RAN"\nexec "$@"\n' >runner.sh; chmod +x runner.sh
sed -i 's/^lto = .*/lto = true/' Cargo.toml; export RAN=$t/ran
own() { # NAME VARIABLE=VALUE...
  local name=$1; shift
  for w in stock ours; do c=cargo; [ $w = stock ] || c=$ours; : >ran; rm -f log; env "$@" CARGO_TARGET_DIR=$t/$w-own $c test --release --doc -- --test-threads=1 --nocapture >$w.txt 2>&1 || true; sed -E 's/(finished in|merged doctests|compilation took|all doctests ran in) [^;]*//g; s/\([0-9]+\) panicked/panicked/; s/rustdoctest[A-Za-z0-9]+/rustdoctest/; /Compiling|Finished|Locking|Adding|Blocking/d' $w.txt >$w.said; cp ran $w.ran; done
  grep -q "left: 12\|cannot find\|unused" ours.said || { echo "$name: not the expected results"; cat ours.said; bad=1; }
  cmp -s stock.said ours.said && cmp -s stock.ran ours.ran || { echo "$name: not as stock"; diff stock.said ours.said | head -20; diff stock.ran ours.ran; bad=1; }
}
own "RUSTDOCFLAGS with a cfg and a lint" RUSTDOCFLAGS="--cfg mine -Dwarnings"
own "RUSTDOCFLAGS with an opt-level" RUSTDOCFLAGS="-Copt-level=1"
own "a runner" CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=$t/runner.sh; [ -s ours.ran ] || { echo "the runner did not run"; bad=1; }
own "a back end for rustc" RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zcodegen-backend=llvm; ! grep -qs "ours$" log || { echo "our code generator worked beside the user's"; bad=1; }
own "a back end for one crate" RUSTC_BOOTSTRAP=1 CARGO_UNSTABLE_CODEGEN_BACKEND=true CARGO_PROFILE_RELEASE_CODEGEN_BACKEND=llvm
own "a back end for rustdoc" RUSTC_BOOTSTRAP=1 RUSTDOCFLAGS=-Zcodegen-backend=llvm; ! grep -qs "ours$" log || { echo "our code generator worked beside the user's"; bad=1; }
[ $bad = 0 ] && echo "tests in documentation as stock: 2 editions, 4 kinds of LTO, 6 settings of the user"
exit $bad
