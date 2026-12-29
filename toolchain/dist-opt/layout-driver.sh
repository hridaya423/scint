#!/usr/bin/env bash
# layout-driver.sh DIST SCRATCH OBJCOPY BOLT MERGE RUNTIME TRAIN [ARG...]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dist=$1 work=$2 objcopy=$3 bolt=$4 merge=$5 runtime=$6
shift 6
drivers=("$dist"/lib/librustc_driver*.so)
[[ ${#drivers[@]} == 1 && -f ${drivers[0]} ]]
driver=${drivers[0]}
readelf -WS "$driver" | grep ' \.rela.text '
# BOLT stops on libstdc++'s .cold symbols unless they have a new name and a file symbol.
readelf -sW "$driver" | awk '$8 ~ /\.cold(\.[0-9]+)?$/ {n=$8; m=n; gsub(/\.cold/,"_coldpart",m); print n, m}' | sort -u >"$work/cold.txt"
"$objcopy" --redefine-syms="$work/cold.txt" --add-symbol scint.c=0,local,file "$driver" "$work/original.so"
mkdir "$work/fdata" "$work/parts"
stage=$(mktemp -d "$dist/lib/.layout.XXXXXXXX")
cleanup() {
    if [[ -e "$stage/original" && ! "$stage/original" -ef "$driver" ]]; then
        mv -f "$stage/original" "$driver"
    fi
    rm -rf "$stage"
}
trap cleanup EXIT
"$bolt" "$work/original.so" -instrument --runtime-instrumentation-lib="$runtime" \
    -instrumentation-file="$work/fdata/profile" -instrumentation-file-append-pid -o "$stage/instrumented"
ln "$driver" "$stage/original"
mv "$stage/instrumented" "$driver"
python3 "$here/merge-bolt.py" "$work" "$merge" "$@"
rmdir "$work/fdata" "$work/parts"
"$bolt" "$work/original.so" -data="$work/merged.fdata" -reorder-blocks=ext-tsp -reorder-functions=cdsort \
    -split-functions -split-all-cold -split-strategy=cdsplit -jump-tables=move -icf=all -dyno-stats -o "$stage/optimized"
mv "$stage/optimized" "$driver"
"$dist/bin/rustc" -vV
"$dist/bin/rustdoc" -vV
rm "$stage/original"
