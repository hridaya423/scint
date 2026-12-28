# Scint's code generator

Makes machine code for unoptimized crates in place of LLVM. rustc loads it as a library that
`toolchain/dist-opt/build-generator.sh` builds with the compiler it ships with. `cases/` holds its test programs.
`SCINT_CODEGEN=0` turns it off.

## Native backend tests

The experimental Windows x64 backend emits COFF objects and unwind records for supported functions.
It delegates crates with debug information to LLVM. This covers Cargo's default debug profile.
The Windows test repeats the Rust/C probe without debug information to exercise code generation for
dependencies built with debug data disabled. The Apple Silicon plugin currently delegates to LLVM.

Use the same Rust 1.100.0 compiler and rustc-dev libraries to build and test a plugin. The commands
below use Bash, including Git Bash on Windows. Run them from the repository root with a fresh output
directory. Keep test plugins separate from installed toolchains.

```sh
rustup component add rustc-dev llvm-tools --toolchain 1.100.0
tc=$(rustc +1.100.0 --print sysroot)
cargo=$(rustup which --toolchain 1.100.0 cargo)
python3 toolchain/dist-opt/build-backend.py "$tc" "$cargo" backend --release
python3 scripts/native-abi/check.py "$tc" --backend backend/*hostcodegen-*
```

Add `--require-backend` on Linux or `--no-debug-info --require-backend` on Windows
to fail if LLVM compiled every function. The release build uses LLVM as a control.
