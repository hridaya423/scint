#!/bin/bash
set -euo pipefail
[[ $(uname -sm) == 'Darwin arm64' && ( $# == 2 || $# == 3 ) ]] || { echo "Usage on Apple Silicon: $0 COMPILER_SYSROOT NEW_DIRECTORY [CARGO_BINARY]" >&2; exit 2; }
host=aarch64-apple-darwin
old=$(rustc +scint-rc1 --print sysroot)
"$old/bin/cargo" -V | grep 683074907
cargo=${3:-$old/bin/cargo}
"$cargo" -vV | grep -Fx 'host: aarch64-apple-darwin'
src=$(cd "$1" && pwd)
out=$2
for tool in rustc rustdoc rustfmt cargo-fmt clippy-driver cargo-clippy; do
  test -x "$src/bin/$tool" || { echo "Missing $tool" >&2; exit 1; }
done
test -x "$src/libexec/rust-analyzer-proc-macro-srv"
"$src/bin/rustc" --scint=public-api-hash --print sysroot
mkdir "$out"
mkdir -p "$out/bin" "$out/lib/rustlib/$host/lib" "$out/libexec"
cp -cR "$old/etc" "$old/share" "$out/"
cp -c "$old/bin/"{rust-gdb,rust-gdbgui,rust-lldb} "$out/bin/"
cp -c "$cargo" "$out/bin/cargo"
cp -cR "$old/lib/rustlib/etc" "$out/lib/rustlib/"
cp -cR "$old/lib/rustlib/$host/bin" "$out/lib/rustlib/$host/"
cp -c "$old/lib/rustlib/$host/lib"/librustc-stable_rt.* "$out/lib/rustlib/$host/lib/"
for tool in rustc rustdoc rustfmt cargo-fmt clippy-driver cargo-clippy; do
  cp -c "$src/bin/$tool" "$out/bin/"
done
cp -c "$src/libexec/rust-analyzer-proc-macro-srv" "$out/libexec/"
cp -c "$src"/lib/*.dylib "$out/lib/"
# rust-objcopy resolves LLVM relative to its own target-specific bin directory.
ln "$out/lib/libLLVM.dylib" "$out/lib/rustlib/$host/lib/libLLVM.dylib"
"$out/lib/rustlib/$host/bin/rust-objcopy" --version
cp -c "$src/lib/rustlib/$host/lib/"*.{rlib,rmeta} "$src/lib/rustlib/$host/lib/"libstd-*.dylib "$out/lib/rustlib/$host/lib/"
test -z "$(find "$out" -type l -print)"
for tool in "$out"/bin/{cargo,rustc,rustdoc,clippy-driver,rustfmt,cargo-fmt,cargo-clippy}; do
  file "$tool" | grep arm64
  codesign --verify "$tool"
  "$tool" --version
done
"$out/bin/rustc" --scint=public-api-hash --print sysroot
"$out/bin/rustc" -vV
