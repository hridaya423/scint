# Scint's code generator

Makes machine code for unoptimized crates in place of LLVM. rustc loads it as a library that
`toolchain/dist-opt/build-generator.sh` builds with the compiler it ships with. `cases/` holds its test programs.
`SCINT_CODEGEN=0` turns it off.

## Native backend tests

The emitter shares the optimizer, symbol handling and debug conversion across hosts.
The x86-64 backend writes ELF on Linux and COFF on Windows. The Apple Silicon backend
writes Mach-O with compact unwind records and DWARF. Unsupported calling conventions,
operations or debug settings fall back to LLVM. On Apple Silicon the development backend
accepts unpacked and embedded debug information. On Windows it writes CodeView line tables for
`debug = "line-tables-only"` and also supports builds without debug information. Full
Windows debug information still requires LLVM.

Use the same Rust 1.100.0 compiler and rustc-dev libraries to build and test a plugin. The commands
below use Bash, including Git Bash on Windows. Run them from the repository root with a fresh output
directory. Keep test plugins separate from installed toolchains.

```sh
rustup component add rustc-dev llvm-tools --toolchain 1.100.0
tc=$(rustc +1.100.0 --print sysroot)
cargo=$(rustup which --toolchain 1.100.0 cargo)
"$cargo" fetch --locked --manifest-path codegen/fill/Cargo.toml
python3 toolchain/dist-opt/build-backend.py "$tc" "$cargo" backend --release
python3 scripts/native-abi/check.py "$tc" --backend backend/*hostcodegen-*
```

Add `--require-backend` to fail if LLVM compiled every function.
Use `--no-debug-info` to test dependency builds. The release build uses LLVM as a control.
