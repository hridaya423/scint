# Scint's code generator

Scint v0.1.0 generates native code for both dev and release builds on [Linux](#standalone-linux-compiler) and [Apple Silicon](#standalone-apple-silicon-compiler). The compiler reports unsupported inputs as errors.
Use stock Rust in a separate target directory to check a result.

The older plugin replaces LLVM for eligible unoptimized crates. In that configuration
rustc loads a library built by `toolchain/dist-opt/build-generator.sh`. The plugin
supports `SCINT_CODEGEN=0`. That switch cannot turn v0.1.0 into an LLVM toolchain.

## Plugin tests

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

## Standalone Apple Silicon compiler

The Mac preview ships a patched Cargo, rustc, rustdoc and a standard library built by Scint.
The driver emits ARM64 Mach-O objects directly. Apple’s linker joins them into the executable.
The standalone driver has no LLVM fallback.

On an Apple Silicon Mac with Xcode Command Line Tools, rustup, Homebrew OpenSSL and Python 3.11 or later, run these commands from the repository root. Choose a new build directory outside the source tree.

```sh
rustup toolchain install 1.100.0 --profile minimal --component llvm-tools
export RUSTUP_TOOLCHAIN=1.100.0
work=$(mktemp -d)
python3 toolchain/dist-opt/build-standalone-macos.py "$work/boot" "$work/standalone" --train --thin-lto
OPENSSL_DIR=$(brew --prefix openssl) bash scripts/build-macos.sh "$work/cargo"
cp "$work/cargo/target/release/cargo" "$work/standalone/bin/cargo"
python3 scripts/apple/compare.py "$work/standalone" "$work/check.jsonl" --projects hexyl --rounds 1
```

Training records which paths the compiler takes while building fd, mini-redis, serde and heapless.
The bootstrap compiler uses those counts to optimize the Scint driver. Omit `--train` and
`--thin-lto` for a shorter edit cycle. Use both for the [published comparison](../benchmarks/apple-silicon).

To package that build, run `python3 toolchain/dist-opt/package-macos.py "$work/standalone" "$work/boot/rust" HEAD "$work/dist"`.
The packaging step checks the backend revision, library paths and ad hoc signatures, then writes a tarball and its SHA-256 checksum.
[The installer test](../scripts/test-macos-preview.sh) expects the exact archive pinned by the installer.

## Standalone Linux compiler

The experimental x86-64 Linux package links the Scint backend into the compiler.
It can compile optimized code and rebuild rustc, rustdoc, the standard library and
Cargo. Unsupported features stop the build. Keep stock Rust available for
other targets, LLVM bitcode and sanitizers.

For source coverage, compile with `-Cinstrument-coverage`. The standalone
backend emits coverage maps and counters directly. The build takes the profile
runtime from the matching bootstrap toolchain. To compare program output and
coverage reports against stock Rust, install the 1.100.0 `llvm-tools` component
and run the test below. The readers are only needed to inspect the reports.

```sh
python3 codegen/cases/coverage.py /path/to/standalone
```

With `--mimalloc`, the standalone Linux compiler asks the kernel for
transparent huge pages. Allocations larger than 2 MiB bypass mimalloc's
arenas by default. This limit applies to individual allocations inside the
compiler. Set `MIMALLOC_ARENA_MAX_OBJECT_SIZE=2GiB` to restore the previous
limit or `MIMALLOC_ALLOW_THP=0` to turn off huge page requests.

With full debug info, the standalone compiler records where optimized variables
live in general-purpose registers within a basic block. GDB may show a variable
as optimized out when its location changes or control flow merges. With the
native-only plugin and GDB, the following command checks the reported values
at each instruction with embedded, unpacked (`.dwo`) and packed (`.dwp`) debug
information. Set `DWARFDUMP` to the absolute path to `llvm-dwarfdump` to verify
the DWARF 4 and 5 objects too.

```sh
SO=/path/to/libfill.so bash codegen/cases/vars-registers.sh
```

Use a matching Scint 1.100.0 package with Wild 0.11.0 as the seed. Prepare a fresh
source directory for each build. The first pass uses stock Rust 1.100.0 and its
`llvm-tools` component. Profile training requires the pinned projects and their
locked dependencies to be available offline. With `--pgo`, the builder profiles
the compiler and Cargo separately. Cargo also runs metadata queries and repeated
checks and builds on the same three projects. Neither profile uses benchmark data.

Wild handles ordinary links. To keep explicit LLD requests working on machines
without LLVM, the Linux package includes a standalone build of Rust's pinned
LLD. Build it once and reuse the same directory for both passes. On Debian
you need Clang, LLD, CMake, Ninja, zlib1g-dev and libzstd-dev.

```sh
dist=toolchain/dist-opt
bash "$dist/build-lld.sh" link-build
bash "$dist/prepare-sources.sh" stage1
python3 "$dist/build-standalone-linux.py" stage1 "$SCINT_SEED" --native-std --pgo --thin-lto --lld link-build/portable
bash "$dist/prepare-sources.sh" stage2
python3 "$dist/build-standalone-linux.py" stage2 stage1/standalone --self-host --tools --build-wild --lld link-build/portable
stage2/standalone/bin/rustc -vV
python3 scripts/native-abi/check.py stage2/standalone
```

The second pass uses stage one's Cargo and compiler. Both passes copy the seed's
linker by default. Add `--build-wild` to rebuild the pinned, patched Wild checkout
with the newly built Cargo and compiler. The builder checks the source tree
before compiling and installs the resulting linker in both locations.

Add `--thin-lto` to the second pass to optimize across compiler crates with Scint.
Scint joins their stored representations into one program object. This option
requires a first pass that supports protected ELF symbols through LTO.
Keep `--pgo` and `--bolt` on the first pass.

The package still requires a system C toolchain and the native libraries
that Cargo links against. Check dynamic dependencies with `ldd -r` on the intended host.

Add `--tools` to either pass to build Clippy and rustfmt. The builder links
them against that pass's driver, includes `cargo-clippy` and `cargo-fmt`,
and checks that all four executables start. Fetch the tool dependencies
before building offline.

To package the second pass, run the following from the same Scint checkout.
The standalone packager verifies the checkout, generator and driver identities
and copies the matching standard library sources and debugger helpers.
It rejects a missing tool or a runtime dependency on LLVM.

```sh
rustup component add --toolchain 1.100.0 rust-src
archive=scint-native-x86_64-unknown-linux-gnu.tar.gz
SCINT_RUST_SRC=$PWD/stage2/rust WILD_SRC=$PWD/stage2/wild \
  bash "$dist/package-linux.sh" --standalone stage2/standalone "$archive"
bash scripts/test-linux-package.sh "$archive" "$(sha256sum "$archive" | cut -d' ' -f1)"
```

Add `--mimalloc` to build the compiler with the bundled mimalloc allocator.
This requires CMake on the build host. The default is jemalloc. The choice
affects rustc itself and leaves the allocator in user programs alone.

For a faster stage one compiler, run `bash "$dist/get-bolt.sh" bolt` and add
`--bolt bolt` to the stage one build command. This profiles the driver on
mini-redis, Serde and heapless, then reorders it before Cargo is built. Use a
machine with at least 24 GiB of RAM and set `TMPDIR` to a volume with room for
the profiles. BOLT is a build tool. The installed compiler runs without it.
The self-hosted stage embeds jump tables in its functions, which BOLT 22
cannot reliably disassemble. The builder rejects `--self-host --bolt`.
