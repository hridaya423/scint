<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img alt="Scint" src=".github/assets/banner-light.svg" width="100%">
</picture>

<p align="center"><strong>Current preview · Scint v0.1.0</strong><br>Rust 1.100.0 for x86-64 Linux with glibc, including WSL 2.</p>

<p align="center">
  <a href="https://tryscint.dev/">Website</a> ·
  <a href="https://github.com/hridaya423/scint/releases/tag/v0.1.0">Download v0.1.0</a> ·
  <a href="https://tryscint.dev/#results">Benchmarks</a> ·
  <a href="#how-it-works">How it works</a>
</p>

We waited just over a minute for a clean release build of [Just](https://github.com/casey/just) with stock Rust. With Scint, we waited seven seconds. Then we ran Just. All four commands we timed ran a little slower.

That's why we time both sides of the build. Across nine projects, Scint built releases **3.03× as fast** as Rust 1.100.0 and dev builds **1.85× as fast**. Just was our biggest win at **68.68 s to 7.13 s**. The four commands took **4.4% to 5.8% longer**.

Scint is a free, open-source Rust toolchain. It keeps Cargo and rustc, generates x86-64 machine code without LLVM and links with Wild. You can [try it](#try-it-on-your-project) on one command without changing your project's manifest, lockfile or default toolchain.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/builds-dark.svg">
  <img alt="Clean release build times for nine projects. The table below lists the same figures in seconds." src=".github/assets/builds-light.svg" width="100%">
</picture>

Clean release builds on x86-64 Linux with eight vCPUs and dependencies already downloaded. Each bar shows the median of six fresh builds after one warmup.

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

## Try it on your project

Use [Scint v0.1.0](https://github.com/hridaya423/scint/releases/tag/v0.1.0), published 30 December 2026. On Windows, run these commands inside an x86-64 Ubuntu shell in WSL 2. The current preview has no native macOS or Windows build.

Install [rustup](https://rustup.rs/), a C toolchain, `curl`, `tar`, `sha256sum`, OpenSSL 3, and zlib first.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh
```

The [installer](scripts/install-preview.sh) checks the archive against the pinned SHA-256 digest `70c43ba320480c8998943ae85c98d393309c5ddd66c06d3aa6ad103659341049`, verifies every extracted file, and links `scint-0.1.0` in rustup. Your default toolchain stays unchanged. You can also [download the files yourself](https://github.com/hridaya423/scint/releases/tag/v0.1.0).

If you already installed v0.1.0, run the install command again to update. Run `rustc +scint-0.1.0 -vV` and confirm that `commit-hash` starts with `37763b0b`.

From a project directory, give Scint its own target directory so its artifacts stay separate from stock Cargo. Run your test suite first, then try a release build.

```sh
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 test
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 build --release
```

Omit `+scint-0.1.0` to return to your usual toolchain. Keep stock Rust for production while you compare results.

## Benchmarks

We timed whole Cargo commands from launch to exit, including the rustup proxy, on Debian 13 Linux VMs with eight AMD EPYC vCPUs. Every run used `--frozen -j8`, local downloaded sources, and each project's own build profiles. Measured release runs started after one warmup with fresh targets and empty build caches. Each row reports the geometric mean of per-project medians across six alternating runs, giving small and large crates equal weight.

| Cargo task | Projects | Rust 1.100.0 | Scint v0.1.0 | Speedup |
|:--|--:|--:|--:|--:|
| Clean release build | 9 | 16.41 s | 5.42 s | **3.03×** |
| Clean dev build | 9 | 8.29 s | 4.48 s | **1.85×** |
| Clean check | 9 | 5.75 s | 3.36 s | **1.71×** |
| Compile tests | 2 | 9.86 s | 4.83 s | **2.04×** |
| Compile and run tests | 2 | 10.75 s | 6.02 s | **1.79×** |
| Repeat dev build | 9 | 55.5 ms | 37.4 ms | **1.48×** |
| Repeat check | 9 | 55.8 ms | 38.4 ms | **1.45×** |
| Repeat tests | 2 | 1.17 s | 1.15 s | **1.02×** |

After a one-line edit in ripgrep, a dev build fell from **595 ms** to **317 ms**. A check fell from **215 ms** to **140 ms**. Without an edit, the first check after a dev build fell from **3.40 s to 30 ms** because Scint reuses dependency metadata saved by the build. Read [why the order matters](https://tryscint.dev/how-it-works).

Across [ten workloads](benchmarks/v0.1.0#running-the-programs), Scint release binaries took **1.0% less time** overall (95% interval −1.4% to −0.6%). Four ran faster, four ran slower, and two were too close to call. In ripgrep, regex search took **23.6% less time** (62.08 ms to 47.42 ms) and literal search took **1.4% less time**. All four Just workloads ran **4.4% to 5.8% slower**. All 1,440 timed launches matched the expected output.

All raw measurements live in [benchmarks/v0.1.0](benchmarks/v0.1.0), including first runs on restored machines (2.92× on clean release builds) and a [comparison with Forge](https://tryscint.dev/scint-vs-forge). Run `python3 benchmarks/v0.1.0/verify.py` to check the timings, build orders, test counts, and output hashes using only the Python standard library. You can also run [builds.py](benchmarks/v0.1.0/builds.py) locally or browse the [interactive results](https://tryscint.dev/#results).

Want to measure your own project? [Find out what’s taking time in Cargo](https://tryscint.dev/faster-rust-builds).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/architecture-dark.svg">
  <img alt="Cargo plans the build. rustc checks and lowers changed code. Scint emits x86-64 code. Wild links it with fresh dependencies." src=".github/assets/architecture-light.svg" width="100%">
</picture>

Cargo plans the build, skips fresh dependencies, and shares saved dependency metadata between `build` and `check`. When few crates are ready to compile, Cargo lends idle cores to rustc.

Inside rustc, Scint cuts repeated work during method lookup and type resolution. Clean `cargo check` runs **1.71× as fast** even though rustc skips machine code generation for the checked crate.

For dev and release builds, the [Scint backend](codegen) lowers Rust MIR to x86-64 ELF objects through its own optimizer. It optimizes parts of a large crate in parallel, writes DWARF debug information, and emits `-Cinstrument-coverage` maps directly. The installed compiler runs without LLVM.

A patched [Wild](https://github.com/wild-linker/wild) linker joins the compiled objects and fresh dependency libraries into the final executable.

## Tradeoffs and limits

v0.1.0 ships only for x86-64 Linux with glibc (including WSL 2), with no native macOS or Windows builds. The compiler rejects unsupported target features, sanitizers, and LLVM bitcode requests because v0.1.0 has no automatic LLVM fallback.

Across the seven binary projects, Scint release executables were **18.0% larger** on average, ranging from +0.2% on Tokei to +40.7% on hyperfine. Faster builds can still produce slower binaries, as in the four Just workloads above. Keep stock Rust for production builds.

We measured Cargo and its child processes together by proportional set size during clean release builds. Scint used **1.4% less peak RAM** than stock Rust by default. The compiler bypasses mimalloc arenas for allocations larger than 2 MiB and keeps transparent huge pages enabled. If RAM is tight, turn off huge pages for the compiler.

```sh
MIMALLOC_ALLOW_THP=0 cargo +scint-0.1.0 build --release
```

With that setting, peak RAM fell to **12.3% less** than stock Rust across the nine projects (lower on eight of nine). Builds took **4.2% more time** than default Scint and emitted identical machine code. See [whole-build memory](benchmarks/v0.1.0#whole-build-memory) for per-project peaks.

A wrong answer matters more than a slow build. If a build fails or behaves differently from stock Rust, [open an issue](https://github.com/hridaya423/scint/issues) with a small reproduction, both commands and their outputs, `cargo +scint-0.1.0 -vV`, and `rustc +scint-0.1.0 -vV`.

<details>
<summary>Remove Scint</summary>

```sh
rustup toolchain uninstall scint-0.1.0
```

Rustup removes only the toolchain link. The extracted files remain in `${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-x86_64-unknown-linux-gnu-37763b0b`, and the installer keeps earlier versions in their own directories. Delete those directories and your project's `target/scint-0.1.0` when you are finished.

</details>

## Build from source

Start with the [Linux compiler guide](codegen/README.md#standalone-linux-compiler). The [source preparation script](toolchain/dist-opt/prepare-sources.sh) applies [the patches](toolchain/patches/v1) to pinned revisions of Rust, Cargo, and Wild. Bootstrapping and profile training use stock Rust 1.100.0 and LLVM tools.

[Website source](website) · [Apache 2.0 license](LICENSE) · [Credits and upstream licenses](NOTICE)
