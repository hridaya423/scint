# Scint 1.0.0-rc.1

Scint is a Rust 1.100.0 toolchain for testing changes to Cargo and the compiler. It installs beside your existing Rust toolchain. Select it for one command with `cargo +scint-rc1`.

[Download RC1 and its checksums](https://github.com/hridaya423/scint/releases/tag/v1.0.0-rc.1)

| Host | What's in the archive |
|---|---|
| Apple Silicon macOS | Native arm64 Scint Cargo, upstream rustc 1.100.0, LLVM, rustfmt and Clippy. Uses the Apple linker. The Linux compiler flags, code generator, link cache and file watcher are unavailable. |
| x86-64 Linux and WSL 2 | Scint Cargo, Scint rustc with profile feedback and BOLT, rustdoc, the dev code generator and Wild. LLVM handles optimized builds and LTO. Tested on Ubuntu 22.04 with OpenSSL 3 and zlib. |

RC1 is for functional testing. There are no validated performance claims for either archive. The Mac build uses Cargo's compatibility path with stock rustc. It does not have the compiler optimizations of the Linux build.

## Test the native Scint compiler on Apple Silicon

The `macos-compiler` branch adds an optimized build of Scint rustc, the standard library, rustdoc, Clippy, rustfmt and the proc-macro server. It uses LLVM and the Apple linker. The x86-64 generator, Wild, Linux worker processes and Linux training data are excluded.

Install the Mac RC1 below first for its Cargo and platform utilities. From this branch, use a recent Git with `clone --revision`, Python 3 and the Xcode Command Line Tools. Choose unused paths and a free toolchain name. The default is an optimized stage 1 build. Set `SCINT_STAGE=2` for a self-hosted build.

```sh
(
  set -eu
  build="$HOME/honey/scint-compiler-build"
  dest="$HOME/.local/share/scint/native-rc1"
  bash scripts/build-macos-compiler.sh "$build"
  bash scripts/assemble-macos-compiler.sh "$build/toolchain" "$dest"
  rustup toolchain link scint "$dest"
  bash scripts/test-macos-rc1.sh scint
)
```

Run `cargo +scint test` in your project. The smoke test also needs upstream Rust 1.100.0 installed through rustup for comparison.

## Install

You need rustup and a native C toolchain. On macOS install the Xcode Command Line Tools. The Mac binaries are not notarized. Run the commands below in a shell with an unused `scint-rc1` toolchain name.

```sh
(
  set -eu
  case "$(uname -sm)" in
    "Darwin arm64") host=aarch64-apple-darwin ;;
    "Linux x86_64") host=x86_64-unknown-linux-gnu ;;
    *) echo "Unsupported host" >&2; exit 1 ;;
  esac
  pkg=scint-1.0.0-rc.1-$host.tar.gz
  url=https://github.com/hridaya423/scint/releases/download/v1.0.0-rc.1
  dest="$HOME/.local/share/scint/1.0.0-rc.1-$host"
  mkdir -p "$(dirname "$dest")"
  mkdir "$dest"
  cd "$dest"
  curl -fLO "$url/$pkg"
  curl -fLO "$url/$pkg.sha256"
  verify() {
    if command -v sha256sum >/dev/null; then sha256sum -c "$1"
    else shasum -a 256 -c "$1"; fi
  }
  verify "$pkg.sha256"
  tar -xzf "$pkg" --strip-components=1
  verify FILES.sha256 > /dev/null
  rustup toolchain link scint-rc1 "$dest/toolchain"
  cargo +scint-rc1 -V
)
```

## Test a project

```sh
CARGO_TARGET_DIR=target/scint-rc1 cargo +scint-rc1 test
CARGO_TARGET_DIR=target/scint-rc1 cargo +scint-rc1 build --release
```

Run the same commands with `+1.100.0` and a separate target directory. Compare the output after editing a dependency and after reverting it. If the results differ, report the OS, `cargo +scint-rc1 -vV`, exact commands and a minimal example. On Linux, repeat with `SCINT_CODEGEN=0` in a fresh target directory to isolate the dev generator. Leave custom backend paths unset. Forcing the bundled generator to optimize code can produce an incorrect result.

An earlier Linux integration build differed from Cargo in three file timestamp tests and one `clean -p` test. Full suite parity on RC1 is unverified. Use stock Cargo for production builds.

To return to your usual toolchain, omit `+scint-rc1`. To remove the link, run `rustup toolchain uninstall scint-rc1`. The extracted files stay in the directory created above.

## Source

The patches in [toolchain/patches/v1](toolchain/patches/v1) apply to Rust `0ef1bc386059596dada8fb65b50425aab2ea637a`, Cargo `3acc79c0c841844675bc53a605922dbfc441e750` and Wild `e856d81f6683cad80b9fe0ebf1a0c3c403c6fe11`. The Mac patch applies after the common Cargo patch. [Build native Mac Cargo](scripts/build-macos.sh) with Rust 1.100.0 and Homebrew OpenSSL 4. The Linux [source preparation](toolchain/dist-opt/prepare-sources.sh) and [build scripts](toolchain/dist-opt/build-linux.sh) are experimental. RC1 reused a trained compiler and rebuilt Cargo separately. A clean build will produce different commit IDs and binary hashes.

Scint is licensed under Apache 2.0. See [NOTICE](NOTICE) for upstream projects and licenses.
