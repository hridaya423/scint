<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img alt="Scint" src=".github/assets/banner-light.svg" width="100%">
</picture>

<p align="center">
  <a href="https://tryscint.dev/">Website</a> ·
  <a href="https://github.com/hridaya423/scint/releases/tag/v0.1.0">Download v0.1.0</a> ·
  <a href="https://tryscint.dev/#results">Benchmarks</a> ·
  <a href="#how-it-works">How it works</a>
</p>

**Scint is a Rust toolchain that gets you from `cargo build` to a running program faster.** It pairs Cargo and rustc 1.100.0 with a new x86-64 code generator. You can try it on an existing project without changing a line of Rust or the toolchain your teammates use.

Across nine Rust projects, Scint built release binaries **2.87× as fast** as stock Rust and finished clean dev builds **1.75× as fast**. The biggest drop came on Just, where a clean release build went from 62.27 to 7.19 seconds.

## Try it on your project

v0.1.0 is a preview for **x86-64 Linux with glibc**, including Ubuntu on WSL 2. You’ll need [rustup](https://rustup.rs/), a C toolchain, curl, tar, sha256sum, OpenSSL 3 and zlib.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh
```

The [installer](scripts/install-preview.sh) checks the archive against a pinned SHA-256 digest, verifies the extracted files and registers a local toolchain with rustup. You can also [download the files yourself](https://github.com/hridaya423/scint/releases/tag/v0.1.0).

From the project directory, give Scint its own target directory. Run the tests you normally run, then try a release build.

```sh
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 test
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 build --release
```

Leave off `+scint-0.1.0` to use your usual toolchain. Keep using stock Rust for production while you compare the results.

## How much time does it save?

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/builds-dark.svg">
  <img alt="Clean release build times for nine projects. The table below lists the same figures in seconds." src=".github/assets/builds-light.svg" width="100%">
</picture>

<details>
<summary>All nine clean release builds in seconds</summary>

| Project | Rust 1.100.0 | Scint v0.1.0 | Speedup |
|:--|--:|--:|--:|
| Just | 62.27 | 7.19 | **8.66×** |
| Dufs | 41.97 | 8.10 | **5.18×** |
| mdBook | 24.07 | 10.38 | **2.32×** |
| hyperfine | 20.25 | 5.35 | **3.78×** |
| StyLua | 19.00 | 8.19 | **2.32×** |
| pest | 17.09 | 7.84 | **2.18×** |
| Tokei | 14.13 | 7.32 | **1.93×** |
| ripgrep | 9.25 | 4.38 | **2.11×** |
| bstr | 1.15 | 0.71 | **1.61×** |

</details>

We timed whole Cargo commands on Linux with eight vCPUs and the dependencies already downloaded. For the release comparison we ran a warmup, then used fresh targets and empty build caches for every measured build. We took the median of six runs per tool and gave each project equal weight in the geometric mean.

| Cargo task | Projects | Stock | Scint | Speedup |
|:--|--:|--:|--:|--:|
| Clean release build | 9 | 15.82 s | 5.52 s | **2.87×** |
| Clean dev build | 9 | 8.31 s | 4.74 s | **1.75×** |
| Clean check | 9 | 5.50 s | 3.46 s | **1.59×** |
| Compile tests | 2 | 8.60 s | 4.54 s | **1.89×** |
| Compile and run tests | 2 | 10.25 s | 5.77 s | **1.78×** |
| Repeat dev build | 9 | 56.2 ms | 39.9 ms | **1.41×** |
| Repeat check | 9 | 58.0 ms | 39.3 ms | **1.47×** |
| Repeat tests | 2 | 1.22 s | 1.21 s | **1.01×** |

**What about the edit loop?** After a one-line edit in ripgrep, a dev build went from 909 to 361 ms. A check went from 216 to 137 ms. Run a check immediately after a dev build with no edits and the difference gets much bigger. Scint can reuse the dependency metadata the build just produced. That check took 29 ms instead of 2.93 s. [See why the order matters](https://tryscint.dev/how-it-works).

**What about the program itself?** Across [ten workloads](benchmarks/v0.1.0#running-the-programs), Scint’s binaries took 1.9% less time overall. All 1,440 timed runs matched the expected output. Some programs ran slower. A ripgrep regex search took 21.1% less time, while literal search took 8.6% more. Test your own hot paths.

[Explore the results](https://tryscint.dev/#results) or [inspect the raw measurements](benchmarks/v0.1.0), including the first runs on restored machines and a separate [comparison with Forge](benchmarks/v0.1.0#forge).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/architecture-dark.svg">
  <img alt="Cargo plans the build. rustc checks and lowers changed code. Scint emits x86-64 code. Wild links it with fresh dependencies." src=".github/assets/architecture-light.svg" width="100%">
</picture>

A build starts in Cargo. When a dependency is still fresh, Cargo can leave it alone. When only a few crates are ready to build, Scint can lend idle cores to the compiler.

Inside rustc, Scint avoids repeating work when the compiler looks up methods and resolves types. You benefit from this even on a clean `cargo check`, which skips machine code generation for the crate you’re checking.

For dev and release builds, [Scint’s backend](codegen) turns Rust’s intermediate representation into x86-64 machine code. It can optimize parts of a large library in parallel. [Wild](https://github.com/wild-linker/wild) links the resulting objects into a binary. The installed compiler runs without LLVM.

## Where it can fall short

This preview targets Linux x86-64. It can reject target features, sanitizers and requests for LLVM bitcode. There’s no automatic LLVM fallback. The seven release executables were **32% larger** on average.

Across nine projects, clean release builds with Scint used **29% more peak RAM** than stock Rust when we measured Cargo and its child processes together. If RAM is tight, try `MIMALLOC_ALLOW_THP=0 cargo +scint-0.1.0 build --release`. With that setting we saw **3.7% less peak RAM** than stock. The builds took **5.5% longer** than default Scint. [See the measurements for each project](benchmarks/v0.1.0#whole-build-memory).

If a build fails or behaves differently, [open an issue](https://github.com/hridaya423/scint/issues) with a small reproduction, the two commands and their outputs. Include `cargo +scint-0.1.0 -vV` and `rustc +scint-0.1.0 -vV`. A wrong answer matters more than a slow build.

<details>
<summary>Remove Scint</summary>

```sh
rustup toolchain uninstall scint-0.1.0
```

Rustup removes the link. The files remain in `${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-x86_64-unknown-linux-gnu`. You can delete that directory and your project’s `target/scint-0.1.0` when you’re finished.

</details>

## Build from source

Start with the [Linux compiler guide](codegen/README.md#standalone-linux-compiler). The [source preparation script](toolchain/dist-opt/prepare-sources.sh) applies [the patches](toolchain/patches/v1) to pinned versions of Rust, Cargo and Wild. Bootstrapping and profiling the compiler use a stock Rust toolchain and LLVM tools.

[Website source](website) · [Apache 2.0 license](LICENSE) · [Credits and upstream licenses](NOTICE)
