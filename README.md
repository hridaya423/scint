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

Across nine Rust projects, Scint finished clean release builds **3.03× as fast** as stock Rust and clean dev builds **1.85× as fast**. Just saved the most time on a clean release build, going from 68.68 to 7.13 seconds.

## Try it on your project

v0.1.0 is a preview for **x86-64 Linux with glibc**, including Ubuntu on WSL 2. You’ll need [rustup](https://rustup.rs/), a C toolchain, curl, tar, sha256sum, OpenSSL 3 and zlib.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh
```

The [installer](scripts/install-preview.sh) checks the archive against a pinned SHA-256 digest, verifies the extracted files and registers a local toolchain with rustup. You can also [download the files yourself](https://github.com/hridaya423/scint/releases/tag/v0.1.0).

If you already installed v0.1.0, run the command above again to update it. Check `rustc +scint-0.1.0 -vV` for a `commit-hash` starting with `37763b0b`.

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
| Just | 68.68 | 7.13 | **9.63×** |
| Dufs | 38.73 | 7.12 | **5.44×** |
| mdBook | 25.43 | 11.89 | **2.14×** |
| hyperfine | 23.16 | 5.66 | **4.09×** |
| StyLua | 21.01 | 8.38 | **2.51×** |
| Tokei | 15.02 | 7.77 | **1.93×** |
| pest | 14.92 | 6.55 | **2.28×** |
| ripgrep | 10.01 | 4.32 | **2.32×** |
| bstr | 1.17 | 0.64 | **1.83×** |

</details>

We timed whole Cargo commands on Linux with eight vCPUs and the dependencies already downloaded. For the release comparison we ran a warmup, then used fresh targets and empty build caches for every measured build. We took the median of six runs per tool and gave each project equal weight in the geometric mean.

| Cargo task | Projects | Stock | Scint | Speedup |
|:--|--:|--:|--:|--:|
| Clean release build | 9 | 16.41 s | 5.42 s | **3.03×** |
| Clean dev build | 9 | 8.29 s | 4.48 s | **1.85×** |
| Clean check | 9 | 5.75 s | 3.36 s | **1.71×** |
| Compile tests | 2 | 9.86 s | 4.83 s | **2.04×** |
| Compile and run tests | 2 | 10.75 s | 6.02 s | **1.79×** |
| Repeat dev build | 9 | 55.5 ms | 37.4 ms | **1.48×** |
| Repeat check | 9 | 55.8 ms | 38.4 ms | **1.45×** |
| Repeat tests | 2 | 1.17 s | 1.15 s | **1.02×** |

**What about the edit loop?** After a one-line edit in ripgrep, a dev build went from 595 to 317 ms. A check went from 215 to 140 ms. When we ran a check immediately after a dev build without making any edits, Scint could reuse the dependency metadata from that build. That check took 30 ms with Scint and 3.40 s with stock Rust. [See why the order matters](https://tryscint.dev/how-it-works).

**What about the program itself?** Across [ten workloads](benchmarks/v0.1.0#running-the-programs), Scint’s binaries took 1.0% less time overall. Four ran faster, four ran slower and two were too close to call. In ripgrep, regex search took 23.6% less time and literal search took 1.4% less. All 1,440 timed runs matched the expected output.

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

This preview targets Linux x86-64. It can reject target features, sanitizers and requests for LLVM bitcode. There’s no automatic LLVM fallback. The seven release executables were **18.0% larger** on average.

Across nine projects, Scint used **1.4% less peak RAM** than stock Rust during clean release builds. We measured Cargo and its child processes together. The compiler now sends allocations larger than 2 MiB outside mimalloc’s arenas and keeps transparent huge pages enabled. If RAM is tight, try `MIMALLOC_ALLOW_THP=0 cargo +scint-0.1.0 build --release`. With that setting we saw **12.3% less peak RAM** than stock. The builds took **4.2% more time** than default Scint. [See the measurements for each project](benchmarks/v0.1.0#whole-build-memory).

If a build fails or behaves differently, [open an issue](https://github.com/hridaya423/scint/issues) with a small reproduction, the two commands and their outputs. Include `cargo +scint-0.1.0 -vV` and `rustc +scint-0.1.0 -vV`. A wrong answer matters more than a slow build.

<details>
<summary>Remove Scint</summary>

```sh
rustup toolchain uninstall scint-0.1.0
```

Rustup removes the link. The files remain in `${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-x86_64-unknown-linux-gnu-37763b0b`. The installer keeps earlier versions in their own directories. You can remove those files and your project’s `target/scint-0.1.0` when you’re finished.

</details>

## Build from source

Start with the [Linux compiler guide](codegen/README.md#standalone-linux-compiler). The [source preparation script](toolchain/dist-opt/prepare-sources.sh) applies [the patches](toolchain/patches/v1) to pinned versions of Rust, Cargo and Wild. Bootstrapping and profiling the compiler use a stock Rust toolchain and LLVM tools.

[Website source](website) · [Apache 2.0 license](LICENSE) · [Credits and upstream licenses](NOTICE)
