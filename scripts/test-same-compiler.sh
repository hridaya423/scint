#!/bin/bash
# test-same-compiler.sh STOCK OURS: which changes around an unchanged project make Cargo compile again.
# The same compiler by another path, a wrapper that comes and goes, and variables that change no output.
set -u; W=$(mktemp -d "${TMPDIR:-/tmp}/samec.XXXXXX"); trap 'rm -rf "$W"' EXIT; unset CARGO_TARGET_DIR
printf '#!/bin/sh\nexec "$@"\n' > "$W/wrap"; cp "$W/wrap" "$W/wrap2"; echo '# other' >> "$W/wrap2"; chmod +x "$W"/wrap*
one() { tc=$1; c=$2; d=$W/$tc/${c// /}; T=$(rustc "+$tc" --print sysroot); T=$(readlink -f "$T"); mkdir -p "$d/src" "$d/own/src"; cd "$d" || exit 1
  printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nserde={version="1",features=["derive"]}\nown={path="own"}\n' > Cargo.toml; printf '[package]\nname="own"\nversion="0.1.0"\nedition="2021"\n' > own/Cargo.toml
  echo 'fn main(){}' > own/build.rs; echo 'pub fn f(){}' > own/src/lib.rs; echo '#[derive(serde::Serialize)] pub struct S; fn main(){own::f()}' > src/main.rs
  s() { l=$1; shift; echo "$c | $l | $(env "$@" $c 2>&1 | grep -oE '(Dirty|Compiling|Checking) [a-z_0-9-]+|^error.*' | sort | tr '\n' ' ')"; }
  P=(cargo "+$tc"); s first A=1 "${P[@]}"; s again A=1 "${P[@]}"
  s "rustup run" A=1 rustup run "$tc" cargo; s "toolchain in PATH" "PATH=$T/bin:$PATH" "$T/bin/cargo"; s "its cargo, rustup's rustc" "RUSTUP_TOOLCHAIN=$tc" "$T/bin/cargo"
  s "RUSTC" "RUSTC=$T/bin/rustc" "${P[@]}"; s "back" A=1 "${P[@]}"; s "RUSTC_WRAPPER" "RUSTC_WRAPPER=$W/wrap" "${P[@]}"; s "another wrapper" "RUSTC_WRAPPER=$W/wrap2" "${P[@]}"; s "back" A=1 "${P[@]}"
  s "RUSTC_WORKSPACE_WRAPPER" "RUSTC_WORKSPACE_WRAPPER=$W/wrap" "${P[@]}"; s "back" A=1 "${P[@]}"
  s "RUST_BACKTRACE" RUST_BACKTRACE=1 "${P[@]}"; s "back" A=1 "${P[@]}"; s "RUST_BACKTRACE" RUST_BACKTRACE=1 "${P[@]}"
  if [ "$c" = check ]; then mkdir -p "$W/$tc/cb"; cp -r "$d"/{Cargo.toml,src,own} "$W/$tc/cb"; cd "$W/$tc/cb"; "${P[@]}" build >/dev/null 2>&1; "${P[@]}" check > /dev/null 2>&1; c="check after build"; o=$c; c=check; for v in RUST_BACKTRACE=1 A=1 RUST_BACKTRACE=1 A=1; do echo "$o | $v | $(env $v "${P[@]}" check 2>&1 | grep -oE '(Dirty|Compiling|Checking) [a-z_0-9-]+|^error.*' | sort | tr '\n' ' ')"; done; fi; }
for tc in "$1" "$2"; do for c in build check "build --release"; do one "$tc" "$c" > "$W/$tc.${c// /}" 2>&1 & done; done; wait
for i in 1 2; do eval "t=\$$i"; cat "$W/$t".* > "$W/all.$i"; done
diff "$W/all.1" "$W/all.2" > "$W/diff" && echo "same as stock: $(wc -l < "$W/all.1") lines" || cat "$W/diff"
[ -z "${SHOW:-}" ] || cat "$W/all.1"
