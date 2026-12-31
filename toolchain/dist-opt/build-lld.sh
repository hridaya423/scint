#!/usr/bin/env bash
# Build once per Rust version. Reuse WORK/portable across compiler builds.
set -euo pipefail
work=${1:?usage: build-lld.sh WORK [JOBS]}
jobs=${2:-$(nproc)}
mkdir -p "$work"
cd "$work"
# Rust 1.100.0's src/llvm-project gitlink.
rev=0a5579eb649d3634a9c30ac873300cc2944fa070
src=llvm-project-$rev
if [[ ! -f src.tgz ]]; then
    curl -fsSL --retry 3 "https://codeload.github.com/rust-lang/llvm-project/tar.gz/$rev" -o src.tgz.tmp
    mv src.tgz.tmp src.tgz
fi
echo "7091936a040073d4ac7d9a150f558c1e488eadd8ae3565b654fed3b7be17a576  src.tgz" | sha256sum -c -
tar xzf src.tgz --exclude='*/test' --exclude='*/unittests' --exclude='*/benchmarks' \
    "$src"/{cmake,llvm,lld,third-party,libc,libcxx,libcxxabi,libunwind/include}
cmake -G Ninja -S "$src/llvm" -B build \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
    -DCMAKE_CXX_FLAGS_RELEASE="-O2 -DNDEBUG" -DCMAKE_EXE_LINKER_FLAGS="-static" \
    -DLLVM_ENABLE_PROJECTS=lld -DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_USE_LINKER=lld \
    -DLLVM_ENABLE_ZLIB=FORCE_ON -UZLIB_LIBRARY -DZLIB_USE_STATIC_LIBS=ON -DZLIB_LIBRARY_RELEASE:FILEPATH="$(clang -print-file-name=libz.a)" \
    -DLLVM_ENABLE_ZSTD=FORCE_ON -DLLVM_USE_STATIC_ZSTD=ON \
    -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_CURL=OFF \
    -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF \
    -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_ENABLE_BINDINGS=OFF -DLLVM_PARALLEL_LINK_JOBS=2
cmake --build build --target lld --parallel "$jobs"
mkdir -p portable/licenses
strip --strip-unneeded build/bin/lld -o portable/rust-lld
if readelf -d portable/rust-lld | grep NEEDED; then
    echo "Expected a standalone linker" >&2
    exit 1
fi
portable/rust-lld -flavor gnu --version
install -m644 "$src/lld/LICENSE.TXT" portable/licenses/LLD.txt
install -m644 "$src/llvm/LICENSE.TXT" portable/licenses/LLVM.txt
for package in zlib1g-dev libzstd-dev libc6; do
    install -m644 "/usr/share/doc/$package/copyright" "portable/licenses/$package.txt"
done
