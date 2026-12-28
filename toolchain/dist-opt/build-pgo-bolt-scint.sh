#!/usr/bin/env bash
# usage: build-pgo-bolt-scint.sh   (called by build-linux.sh)
# Builds the compiler with counters, trains it on the projects of training.txt and nothing else, builds it again with
# the profile, reorders librustc_driver with BOLT after a second training run, and assembles the toolchain.
# Needs SCINT_RUST_SRC, TRAINING_DIR, SCINT_BUILD_DIR, WILD_LD, LLVM_BOLT, MERGE_FDATA and BOLT_RUNTIME, and a
# linker that keeps librustc_driver's relocations (build-portable.sh sets one up).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
unset SCINT_BUNDLED_RUSTC
host=x86_64-unknown-linux-gnu
jobs=${JOBS:-16}
command -v ld.lld >/dev/null || { echo "Bootstrap requires ld.lld on PATH" >&2; exit 1; }
stock=$(rustc +1.100.0 --print sysroot)
wild=${WILD_LD:-$(command -v wild-ld || command -v wild || :)}
[[ $wild == /* && -x $wild ]] || { echo "Set WILD_LD to an absolute path to Wild" >&2; exit 1; }
"$wild" --version
bolt=$(realpath "${LLVM_BOLT:?}") merge=$(realpath "${MERGE_FDATA:?}")
# BOLT prepends its library directory even to absolute runtime paths.
runtime=$(realpath --relative-to="$(dirname "$bolt")/../lib" "$(realpath "${BOLT_RUNTIME:?}")")
cd "${SCINT_RUST_SRC:?set SCINT_RUST_SRC to the dedicated pinned Rust checkout}"
while read -r name _; do
    [[ $name == \#* || -z $name ]] || test -f "${TRAINING_DIR:?}/$name/Cargo.lock"
done <"$here/training.txt"

out=${SCINT_BUILD_DIR:?}
[[ $out == /* && -f library/backtrace/Cargo.toml ]]
mkdir -p "$out"
stage=$out/$host/stage2
llvm=$out/$host/ci-llvm
x=(python3 x.py build --config "$here/bootstrap-fast-dist.toml" --build-dir "$out" --stage 2 -j "$jobs")
if [[ ! -x $llvm/bin/llvm-config ]]; then
    "${x[@]}" src/llvm-project/llvm
fi
# The profiler build looks in the submodule even with downloaded CI LLVM.
if [[ ! -e src/llvm-project/compiler-rt ]]; then
    test -f "$llvm/compiler-rt/CMakeLists.txt"
    mkdir -p src/llvm-project
    ln -s "$llvm/compiler-rt" src/llvm-project/compiler-rt
fi
train() {
    local manifest=$1 target status=0
    shift
    target=$(mktemp -d "$work/target.XXXXXXXX")
    RUSTC="$compiler" RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' \
        CARGO_INCREMENTAL=0 SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0 \
        cargo +1.100.0 "$@" --locked -j "$jobs" --manifest-path "$manifest" --target-dir "$target" || status=$?
    rm -rf "$target"
    return "$status"
}
# Every project in training.txt: check, dev build, tests' build, release, then a build, an edit and the
# rebuild with incremental compilation. A command that fails is reported and the rest still train.
workloads() {
    local name repository commit edit extra projects target failed=0 done=0
    # Outside the checkout, whose workspace would claim a project that declares none.
    projects=$(mktemp -d)
    while read -r name repository commit edit extra <&3; do
        [[ $name == \#* || -z $name ]] && continue
        cp -a "$TRAINING_DIR/$name" "$projects/$name"
        local manifest=$projects/$name/Cargo.toml
        for command in check build "test --no-run" "build --release"; do
            # shellcheck disable=SC2086
            if train "$manifest" $command $extra; then done=$((done + 1)); else
                echo "training failed: $name $command" >&2; failed=$((failed + 1)); fi
        done
        target=$(mktemp -d "$work/target.XXXXXXXX")
        # shellcheck disable=SC2086
        if incremental "$manifest" "$target" $extra &&
            printf '\n#[allow(dead_code)]\nfn scint_training_edit() {}\n' >>"$projects/$name/$edit" &&
            incremental "$manifest" "$target" $extra; then done=$((done + 1)); else
            echo "training failed: $name edited rebuild" >&2; failed=$((failed + 1)); fi
        rm -rf "$target"
        # A fresh copy: the edit above is not part of the next commands.
        rm -rf "$projects/$name" && cp -a "$TRAINING_DIR/$name" "$projects/$name"
        more_commands "$projects/$name"
    done 3<"$here/training.txt"
    more_doctests
    rm -rf "$projects"
    echo "training: $done commands ran, $failed failed"
    (( done > 4 * failed ))
}
incremental() {
    local manifest=$1 target=$2
    shift 2
    RUSTC="$compiler" RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' \
        CARGO_INCREMENTAL=1 SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0 \
        cargo +1.100.0 build "$@" --locked -j "$jobs" --manifest-path "$manifest" --target-dir "$target"
}

source "$here/training-more.sh"
targets=(compiler/rustc library src/tools/rustdoc cargo src/tools/rustfmt src/tools/clippy)
work=$(mktemp -d "$out/train.XXXXXXXX")
mkdir "$work/raw"
"${x[@]}" --set "pgo.rustc.generate=$work/raw" --set "pgo.rustdoc.generate=$work/raw" --set "pgo.clippy.generate=$work/raw" \
    compiler/rustc library src/tools/rustdoc cargo src/tools/clippy
compiler=$stage/bin/rustc
for tool in cargo cargo-clippy clippy-driver; do install -m755 "$out/$host/stage2-tools-bin/$tool" "$stage/bin/"; done
LLVM_PROFILE_FILE="$work/raw/%8m.profraw" workloads
"$llvm/bin/llvm-profdata" merge -o "$work/rustc.profdata" "$work/raw"
test -s "$work/rustc.profdata"
rm -rf "$work/raw"
use=(--set "pgo.rustc.use=$work/rustc.profdata" --set "pgo.rustdoc.use=$work/rustc.profdata" --set "pgo.clippy.use=$work/rustc.profdata")
# Cargo keeps the version of the compiler it calls by the wrapper's path.
rm -f "$out/$host"/stage*/.rustc_info.json
SCINT_BUNDLED_RUSTC="$stage/bin/rustc" "${x[@]}" "${use[@]}" "${targets[@]}"
driver_sum() { sha256sum "$stage"/lib/librustc_driver-*.so; }
before=$(driver_sum)
# rust-analyzer's proc macro server and the sanitizer runtimes, which stock's rustc and rust-std components hold.
SCINT_BUNDLED_RUSTC="$stage/bin/rustc" "${x[@]}" "${use[@]}" proc-macro-srv-cli
if [[ ! -f src/llvm-project/compiler-rt/lib/asan/CMakeLists.txt ]]; then
    llvm_commit=$(git ls-tree HEAD src/llvm-project | awk '{print $3}')
    rm -rf src/llvm-project && git init -q src/llvm-project
    git -C src/llvm-project sparse-checkout set compiler-rt cmake llvm/cmake llvm-libgcc third-party
    git -C src/llvm-project fetch -q --depth=1 --filter=blob:none https://github.com/rust-lang/llvm-project.git "$llvm_commit"
    git -C src/llvm-project checkout -q --detach FETCH_HEAD
fi
SCINT_BUNDLED_RUSTC="$stage/bin/rustc" "${x[@]}" "${use[@]}" --set build.sanitizers=true library
# rustc-dev and the standard library of this build, to compile our code generator against.
python3 x.py dist "${x[@]:3}" "${use[@]}" rustc-dev rust-std
[[ $(driver_sum) == "$before" ]] || { echo "the compiler was rebuilt after its final build" >&2; exit 1; }

dist=$(mktemp -d "$out/dist.XXXXXXXX")
cp -a "$stage/." "$dist/"
# Bootstrap adds absolute source links pointing back into the checkout.
for path in "$dist/lib/rustlib/"{src,rustc-src}/rust; do
    if [[ -L $path ]]; then unlink "$path"; fi
done
install -m755 "$out/$host/stage2-tools-bin/cargo" "$dist/bin/cargo"
python3 - "$dist/bin" <<'PY'
import pathlib, sys
bin_dir = pathlib.Path(sys.argv[1])
launcher = (bin_dir / "rustc").read_bytes()
if not launcher or launcher not in (bin_dir / "cargo").read_bytes():
    sys.exit("Cargo was built without the matching stage 2 rustc launcher")
PY
install -m755 src/etc/rust-{gdb,gdbgui,lldb} "$dist/bin/"
# Not install -D: coreutils 8.22 (CentOS 7) does not create a -t directory.
install -d "$dist/lib/rustlib/etc"
install -m644 -t "$dist/lib/rustlib/etc" src/etc/{rust_types,gdb_load_rust_pretty_printers,{gdb,lldb}_{lookup,providers}}.py
bin=lib/rustlib/$host/bin
cp -a "$stock/$bin/." "$dist/$bin/"
install -Dm755 "$wild" "$dist/$bin/wild-ld/ld.bfd"
bash "$here/check-llvm.sh" "$dist/lib" "$stock"
# A build script may ask for -fuse-ld=lld, which stock finds in gcc-ld.
install -m755 "$dist/$bin/gcc-ld/ld.lld" "$dist/$bin/wild-ld/ld.lld"
install -m755 "$wild" "$dist/bin/wild-ld"
drivers=("$dist"/lib/librustc_driver*.so)
[[ ${#drivers[@]} == 1 && -f ${drivers[0]} ]]
driver=${drivers[0]}
# BOLT stops on the .cold symbols of libstdc++'s static copy unless they are renamed and given a file symbol.
readelf -sW "$driver" | awk '$8 ~ /\.cold(\.[0-9]+)?$/ {n=$8; m=n; gsub(/\.cold/,"_coldpart",m); print n, m}' | sort -u >"$work/cold.txt"
"$llvm/bin/llvm-objcopy" --redefine-syms="$work/cold.txt" --add-symbol scint.c=0,local,file "$driver" "$work/original.so"
mkdir "$work/fdata" "$work/parts"
"$bolt" "$work/original.so" -instrument --runtime-instrumentation-lib="$runtime" \
    -instrumentation-file="$work/fdata/profile" -instrumentation-file-append-pid -o "$driver"
# Each compiler process writes about 30 MB, so the files are merged while the training runs.
merge_ready() {
    local k=0 files
    while :; do
        mapfile -t files < <(if [[ -e $work/trained ]]; then find "$work/fdata" -name 'profile*'; else find "$work/fdata" -name 'profile*' -mmin +0.3; fi | head -60)
        if ((${#files[@]} == 0)); then [[ -e $work/trained ]] && break; sleep 5; continue; fi
        if ((${#files[@]} < 60)) && [[ ! -e $work/trained ]]; then sleep 5; continue; fi
        "$merge" "${files[@]}" >"$work/parts/p.$k" 2>/dev/null && rm "${files[@]}" || touch "$work/failed"
        k=$((k + 1))
    done
}
merge_ready & merger=$!
compiler=$dist/bin/rustc
workloads
touch "$work/trained"
wait $merger
"$merge" "$work"/parts/* >"$work/merged.fdata" 2>/dev/null
[[ ! -e $work/failed ]]
test -s "$work/merged.fdata"
rm -rf "$work/fdata" "$work/parts"
"$bolt" "$work/original.so" -data="$work/merged.fdata" -reorder-blocks=ext-tsp -reorder-functions=cdsort \
    -split-functions -split-all-cold -split-strategy=cdsplit -jump-tables=move -icf=all -dyno-stats -o "$driver"
for tool in cargo-fmt rustfmt cargo-clippy clippy-driver; do test -x "$dist/bin/$tool"; done
for tool in rustc cargo rustdoc; do "$dist/bin/$tool" --version; done
test "$("$dist/bin/rustc" --print sysroot)" = "$dist"
bash "$here/install-rust-src.sh" "$dist"
test -z "$(find "$dist" -type l -print -quit)"
printf 'SCINT_DIST=%s\n' "$dist"
