#!/usr/bin/env bash
# usage: check-llvm.sh LIB_DIR STOCK_SYSROOT   (Linux)
# LIB_DIR's libLLVM must be stock's: same version string in the file name, same bytes. A checkout with more
# history than one commit can make the bootstrap download the LLVM of another branch.
set -euo pipefail
want=$(echo "$2"/lib/libLLVM.so.*)
[[ -f $want ]] || { echo "check-llvm: no libLLVM in $2/lib" >&2; exit 1; }
got=$1/${want##*/}
[[ -f $got ]] || { echo "check-llvm: $1 has no ${want##*/}: $(cd "$1" && echo libLLVM*)" >&2; exit 1; }
cmp -s "$got" "$want" || { echo "check-llvm: $got differs from stock's" >&2; exit 1; }
