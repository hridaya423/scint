#!/usr/bin/env bash
# usage: test-package.sh PACKAGE.tar.gz DOCS.tar.gz
# Every check on a packed toolchain. Needs rustup's stock 1.100.0 (profile default plus rust-src and llvm-tools) as
# the comparison, and a C compiler. Prints every FAIL, not only the first.
set -uo pipefail
pkg=$(realpath "$1") docs=$(realpath "$2") repo=$(cd "$(dirname "$0")/.." && pwd)
export HOME=${HOME:-/root}
stock=$(rustc +1.100.0 --print sysroot)
h=x86_64-unknown-linux-gnu fails=0
check() { local name=$1; shift; if "$@" >"/tmp/check-$name.log" 2>&1; then echo "PASS $name"; else echo "FAIL $name"; tail -15 "/tmp/check-$name.log"; fails=$((fails + 1)); fi; }
rm -rf /tmp/v && mkdir /tmp/v && tar xzf "$pkg" -C /tmp/v
t=$(echo /tmp/v/*/toolchain) l=$(echo /tmp/v/*/toolchain)/lib/rustlib/$h/lib
tar tzf "$pkg" >/tmp/v.list
check package-files bash "$repo/scripts/test-package-files.sh" "$stock" "$pkg" "$docs"
check package-tools bash "$repo/scripts/test-package-tools.sh" "$pkg"
check stable-rt-8 test "$(grep -c 'librustc-stable_rt\..*\.a$' /tmp/v.list)" = 8
for f in bin/wild-ld/ld.lld bin/wild-ld/ld.bfd bin/llvm-strip bin/wasm-component-ld; do
    check "file-${f##*/}" grep -q "toolchain/lib/rustlib/$h/$f\$" /tmp/v.list
done
check rust-src grep -q 'toolchain/lib/rustlib/src/rust/library/core/src/option.rs$' /tmp/v.list
check one-generator-library test "$(grep -c "lib/rustlib/$h/scint/libhostcodegen-.*\.so\$" /tmp/v.list)" = 1
check cargo-no-openssl bash -c "! ldd $t/bin/cargo | grep -E 'libssl|libcrypto'"
lddir="$t/lib/rustlib/$h/bin/wild-ld"
check wild-copies cmp "$t/bin/wild-ld" "$lddir/ld.bfd"
check wild-executable test -x "$lddir/ld.bfd"
for f in "$t/bin/rustc" "$t/bin/cargo" "$t/bin/wild-ld" "$t"/lib/librustc_driver-*.so "$lddir/ld.lld" "$t"/lib/rustlib/$h/scint/*.so; do
    if ! top=$(readelf -W --dyn-syms "$f" | awk 'match($0, /GLIBC_[0-9.]+/) {print substr($0, RSTART, RLENGTH)}' | sort -Vu | tail -1); then
        check "readelf-${f##*/}" false
        continue
    fi
    check "glibc-${f##*/}-${top:-none}" test "$(printf '%s\nGLIBC_2.17\n' "${top:-GLIBC_2.0}" | sort -V | tail -1)" = GLIBC_2.17
done
rmeta() {
    local want got m bad=0
    want=$("$t/bin/rustc" -vV | sed -n 1p)
    for m in "$l"/*.rmeta; do
        [[ -e ${m%.rmeta}.rlib || -e ${m%.rmeta}.so ]] || { echo "${m##*/} has no library"; bad=1; }
        got=$(strings -n 8 "$m" | grep -m1 -oE 'rustc [0-9.]+ \([0-9a-f]+ [0-9-]+\)')
        [[ $got == "$want" ]] || { echo "${m##*/} names '$got', the compiler is '$want'"; bad=1; }
    done
    return $bad
}
check rmeta-versions rmeta
crates() { ls "$1"/*.rlib | sed 's|.*/||; s/-[0-9a-f]*\.rlib$//' | sort; }
check std-crate-list diff <(crates "$l") <(crates "$stock/lib/rustlib/$h/lib")
rm -rf /tmp/cov && mkdir /tmp/cov && echo 'fn main(){println!("hi")}' >/tmp/cov/m.rs
built() { (cd /tmp/cov && "$t/bin/rustc" "$@" m.rs -o m && LLVM_PROFILE_FILE=/tmp/cov/c.profraw ./m && rm m); }
check coverage built -Cinstrument-coverage
check profile-generate built -Cprofile-generate=/tmp/cov/p
check linker-plugin-lto built -Clinker-plugin-lto -Copt-level=3
check relocated bash "$repo/scripts/test-linux-package.sh" "$pkg" "$(sha256sum "$pkg" | cut -d' ' -f1)"
grep -h . /tmp/v/*/BUILD-INFO
echo "CHECKS-DONE $fails failed"
exit $((fails > 0))
