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

Building [Just](https://github.com/casey/just) from scratch took a minute and seven seconds with stock Rust. Scint finished in eight and a half. Then we ran `just --list`. The Scint binary took 5.2% longer.

That’s why we time both the build and the program. Across nine Linux projects, [Scint v0.1.0](benchmarks/2026-12-31) ran clean release builds **2.69× as fast** as Rust 1.100.0 and dev builds **1.71× as fast**.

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
| Just | 67.17 | 8.48 | **7.92×** |
| Dufs | 45.77 | 9.91 | **4.62×** |
| mdBook | 29.82 | 12.72 | **2.34×** |
| hyperfine | 22.38 | 6.43 | **3.48×** |
| pest | 21.77 | 9.62 | **2.26×** |
| StyLua | 21.26 | 10.56 | **2.01×** |
| Tokei | 17.31 | 8.94 | **1.94×** |
| ripgrep | 10.35 | 5.24 | **1.98×** |
| bstr | 1.16 | 0.82 | **1.42×** |

</details>

## Try it on your project

Use [Scint v0.1.0](https://github.com/hridaya423/scint/releases/tag/v0.1.0), updated 31 December 2026. On Windows, run these commands inside an x86-64 Ubuntu shell in WSL 2. The current preview has no native macOS or Windows build.

Install [rustup](https://rustup.rs/), a C toolchain, `curl`, `tar`, `sha256sum`, OpenSSL 3, and zlib first.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh
```

The [installer](scripts/install-preview.sh) checks the archive against the pinned SHA-256 digest `4cce6cad50c397696a2d8d9e25c13cc738edd1ffee399292c77f25b1ef0357fe`, verifies every extracted file, and links `scint-0.1.0` in rustup. Your default toolchain stays unchanged. You can also [download the files yourself](https://github.com/hridaya423/scint/releases/tag/v0.1.0).

Already using v0.1.0? Run the installer again. It keeps the earlier files and points the rustup link at the new build. Run `rustc +scint-0.1.0 -vV` and confirm that `commit-hash` starts with `8202312f`.

From a project directory, give Scint its own target directory so its artifacts stay separate from stock Cargo. Run your test suite first, then try a release build.

```sh
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 test
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 build --release
```

Omit `+scint-0.1.0` to return to your usual toolchain. Keep stock Rust for production while you compare results.

## Benchmarks

We timed whole Cargo commands from launch to exit, including the rustup proxy, on Debian 13 Linux VMs with eight AMD EPYC vCPUs. Every run used `--frozen -j8`, local downloaded sources, and each project's own build profiles. Measured release runs started after one warmup with fresh targets and empty build caches. Each row reports the geometric mean of per-project medians across all six orders of stock Rust and the 30 and 31 December builds of Scint, giving small and large crates equal weight.

| Cargo task | Projects | Rust 1.100.0 | Scint v0.1.0 | Speedup |
|:--|--:|--:|--:|--:|
| Clean release build | 9 | 17.99 s | 6.69 s | **2.69×** |
| Clean dev build | 9 | 9.34 s | 5.47 s | **1.71×** |
| Clean check | 9 | 5.92 s | 3.80 s | **1.56×** |
| Compile tests | 2 | 11.29 s | 6.08 s | **1.86×** |
| Compile and run tests | 2 | 11.95 s | 7.36 s | **1.62×** |
| Repeat dev build | 9 | 64.4 ms | 39.7 ms | **1.62×** |
| Repeat check | 9 | 63.6 ms | 41.4 ms | **1.54×** |
| Repeat tests | 2 | 1.36 s | 1.30 s | **1.05×** |

After a one-line edit in ripgrep, a dev build fell from **966 ms** to **414 ms**. A check fell from **246 ms** to **160 ms**. With no edits, the first check after a dev build fell from **3.32 s to 34 ms** because Scint could reuse all 37 units. Read [why the order matters](https://tryscint.dev/how-it-works).

On [Ubuntu under WSL 2](benchmarks/2026-12-31#wsl-2), clean release builds ran **3.59× as fast as stock Rust** and **2.62× as fast as the 30 December build** across hexyl, ripgrep and Just. We tested on the Linux filesystem with Windows directories on PATH. The Linux VM results above use a different machine and project set.

Across [ten workloads](benchmarks/2026-12-31#running-the-programs), Scint’s binaries took **0.4% less time** overall (95% interval −0.97% to +0.18%). Two ran faster, five ran slower and three were too close to call. In ripgrep, a regex search took 20.3% less time while a literal search took 10.7% more.

See the [raw measurements](benchmarks/2026-12-31), [interactive tables](https://tryscint.dev/#results), [Forge comparison](https://tryscint.dev/scint-vs-forge) or [30 December results](benchmarks/v0.1.0). Run `python3 benchmarks/2026-12-31/verify.py` to check the recorded times, build orders, test counts and runtime intervals.

Want to measure your own project? [Find out what’s taking time in Cargo](https://tryscint.dev/faster-rust-builds).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/architecture-dark.svg">
  <img alt="Cargo plans the build. rustc checks and lowers changed code. Scint emits x86-64 code. Wild links it with fresh dependencies." src=".github/assets/architecture-light.svg" width="100%">
</picture>

Cargo plans the build, skips fresh dependencies, and shares saved dependency metadata between `build` and `check`. When few crates are ready to compile, Cargo lends idle cores to rustc.

Inside rustc, Scint cuts repeated work during method lookup and type resolution. Clean `cargo check` ran **1.56× as fast** as stock Rust even though rustc skips machine code generation for the checked crate.

For dev and release builds, the [Scint backend](codegen) lowers Rust MIR to x86-64 ELF objects through its own optimizer. It optimizes parts of a large crate in parallel, writes DWARF debug information, and emits `-Cinstrument-coverage` maps directly. The installed compiler runs without LLVM.

A patched [Wild](https://github.com/wild-linker/wild) linker joins the compiled objects and fresh dependency libraries into the final executable.

## Tradeoffs and limits

The v0.1.0 download runs on x86-64 Linux with glibc, including WSL 2. There’s no native macOS or Windows package. The native backend rejects unsupported target features, sanitizers and LLVM bitcode requests, including `-Clinker-plugin-lto` on executables.

Across seven projects, the release executables from Scint were **18.0% larger** on average, ranging from +0.1% for Tokei to +40.7% for hyperfine. Keep stock Rust for production builds.

We measured Cargo and its child processes together by proportional set size. Across nine projects, Scint used **3.4% less peak RAM** than stock Rust on average. Its largest individual process used **15.9% more**. The compiler keeps transparent huge pages enabled and bypasses mimalloc arenas for allocations larger than 2 MiB.

Setting `MIMALLOC_ALLOW_THP=0` brought peak RAM to **15.1% below stock**. Builds took **7.2% longer** than default Scint and produced identical machine code in all seven executables. See [whole-build memory](benchmarks/2026-12-31#whole-build-memory) for per-project peaks.

A wrong answer matters more than a slow build. If a build fails or behaves differently from stock Rust, [open an issue](https://github.com/hridaya423/scint/issues) with a small reproduction, both commands and their outputs, `cargo +scint-0.1.0 -vV`, and `rustc +scint-0.1.0 -vV`.

<details>
<summary>Remove Scint</summary>

```sh
rustup toolchain uninstall scint-0.1.0
```

Rustup removes only the toolchain link. The extracted files remain in `${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-x86_64-unknown-linux-gnu-8202312f`, and the installer keeps earlier versions in their own directories. Delete those directories and your project's `target/scint-0.1.0` when you are finished.

</details>

## Build from source

Start with the [Linux compiler guide](codegen/README.md#standalone-linux-compiler). The [source preparation script](toolchain/dist-opt/prepare-sources.sh) applies [the patches](toolchain/patches/v1) to pinned revisions of Rust, Cargo, and Wild. Bootstrapping and profile training use stock Rust 1.100.0 and LLVM tools.

[Website source](website) · [Apache 2.0 license](LICENSE) · [Credits and upstream licenses](NOTICE)
