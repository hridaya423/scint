<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img alt="Scint" src=".github/assets/banner-light.svg" width="100%">
</picture>

<p align="center"><strong>Current preview · Scint v0.1.0</strong><br>Rust 1.100.0 for Linux, WSL 2 and <a href="#apple-silicon">Apple Silicon</a>.</p>

<p align="center">
  <a href="https://tryscint.dev/">Website</a> ·
  <a href="https://github.com/hridaya423/scint/releases/tag/v0.1.0">Download v0.1.0</a> ·
  <a href="https://tryscint.dev/#results">Benchmarks</a> ·
  <a href="#how-it-works">How it works</a>
</p>

Building [Just](https://github.com/casey/just) from scratch took a minute and seven seconds with stock Rust. Scint finished in eight and a half. Then we ran `just --list`. The Scint binary took 5.2% longer.

That’s why we time both the build and the program. Across nine Linux projects, [Scint v0.1.0](benchmarks/2026-12-31) ran clean release builds **2.69× as fast** as Rust 1.100.0 and dev builds **1.71× as fast**.

Scint is a free, open-source Rust toolchain. It keeps Cargo and rustc and generates x86-64 and ARM64 machine code without LLVM. You can [try it](#try-it-on-your-project) on one command without changing your project's manifest, lockfile or default toolchain.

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

Choose your platform. Both [v0.1.0 downloads](https://github.com/hridaya423/scint/releases/tag/v0.1.0) install alongside [rustup](https://rustup.rs/) and leave your default toolchain alone.

### Apple Silicon

Open a native ARM64 terminal on your Mac. You’ll need rustup and the Xcode Command Line Tools. Run `xcode-select --install` if you don’t have them.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install-macos.sh | sh
```

The [Mac installer](scripts/install-macos.sh) checks the archive and the extracted files before linking the toolchain. If you already installed the Mac preview, rerun the command above for the [linker fix](benchmarks/apple-silicon/preview.md). It keeps the original files for rollback. If you used `target/scint-0.1.0` before, use `target/scint-5f867dc8` in the commands below for a fresh build.

### Linux and WSL 2

Use an x86-64 Linux shell with glibc, rustup, a C toolchain, `curl`, `tar`, `sha256sum`, OpenSSL 3 and zlib. On Windows, use Ubuntu under WSL 2.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install.sh | sh
```

The [Linux installer](scripts/install-preview.sh) verifies the archive and every extracted file. Rerun it to update an older preview.

### Run your own code

Check `rustc +scint-0.1.0 -vV`. The commit hash starts with `8202312f` on Linux and `5f867dc8` on Apple Silicon.

From a project directory, give Scint its own target directory so its artifacts stay separate from stock Cargo. Run your test suite first, then try a release build.

```sh
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 test
CARGO_TARGET_DIR=target/scint-0.1.0 cargo +scint-0.1.0 build --release
```

Omit `+scint-0.1.0` to return to your usual toolchain. Keep stock Rust for production while you compare results.

## Benchmarks

### Apple Silicon preview

Across hexyl, ripgrep and Just on an Apple M1 (Virtual) runner, clean release builds ran **4.39× as fast** as stock Rust 1.100.0. Dev builds ran **1.73× as fast** and clean checks ran **1.53× as fast**.

The three executables used **50.5% more disk space**. Across nine tasks they took **7.5% more time** to run. All 432 timed launches matched stock on standard output and standard error.

[Mac timings and test results](benchmarks/apple-silicon) · [Interactive Mac charts](https://tryscint.dev/#apple-silicon)

### Linux and WSL 2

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

The diagram shows the Linux build. On a Mac, Scint generates ARM64 objects and calls Apple’s linker.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/architecture-dark.svg">
  <img alt="Cargo plans the build. rustc checks and lowers changed code. Scint emits x86-64 code. Wild links it with fresh dependencies." src=".github/assets/architecture-light.svg" width="100%">
</picture>

Cargo plans the build, skips fresh dependencies, and shares saved dependency metadata between `build` and `check`. When few crates are ready to compile, Cargo lends idle cores to rustc.

Inside rustc, Scint cuts repeated work during method lookup and type resolution. On Linux, a clean `cargo check` ran **1.56× as fast** as stock Rust even though rustc skips machine code generation for the checked crate.

For dev and release builds, the [Scint backend](codegen) lowers Rust MIR through its own optimizer and emits x86-64 ELF on Linux or ARM64 Mach-O on Apple Silicon. It optimizes parts of a large crate in parallel, writes DWARF debug information, and emits `-Cinstrument-coverage` maps directly. The installed compiler runs without LLVM.

On Linux, a patched [Wild](https://github.com/wild-linker/wild) linker joins the compiled objects and fresh dependency libraries into the final executable.

## Tradeoffs and limits

Scint supports x86-64 Linux with glibc, WSL 2 and Apple Silicon. Intel Macs and native Windows builds are outside this preview. Some crates use assembly the Mac backend can’t translate yet. The native backend rejects unsupported target features, sanitizers and LLVM bitcode requests, including `-Clinker-plugin-lto` on executables.

Across seven Linux projects, the release executables from Scint were **18.0% larger** on average, ranging from +0.1% for Tokei to +40.7% for hyperfine. Keep stock Rust for production builds.

On Linux we measured Cargo and its child processes together by proportional set size. Across nine projects, Scint used **3.4% less peak RAM** than stock Rust on average. Its largest individual process used **15.9% more**. The compiler keeps transparent huge pages enabled and bypasses mimalloc arenas for allocations larger than 2 MiB.

Setting `MIMALLOC_ALLOW_THP=0` brought peak RAM to **15.1% below stock**. Builds took **7.2% longer** than default Scint and produced identical machine code in all seven executables. See [whole-build memory](benchmarks/2026-12-31#whole-build-memory) for per-project peaks.

A wrong answer matters more than a slow build. If a build fails or behaves differently from stock Rust, [open an issue](https://github.com/hridaya423/scint/issues) with a small reproduction, both commands and their outputs, `cargo +scint-0.1.0 -vV`, and `rustc +scint-0.1.0 -vV`.

<details>
<summary>Remove Scint</summary>

```sh
rustup toolchain uninstall scint-0.1.0
```

Rustup removes only the toolchain link. Scint keeps extracted files under `${XDG_DATA_HOME:-$HOME/.local/share}/scint/`, in a directory for each build. Once you’ve checked which versions you still use, you can remove the others and your project’s `target/scint-0.1.0`.

</details>

## Build from source

Follow the [Apple Silicon](codegen/README.md#standalone-apple-silicon-compiler) or [Linux](codegen/README.md#standalone-linux-compiler) build instructions. The [source preparation script](toolchain/dist-opt/prepare-sources.sh) applies [the patches](toolchain/patches/v1) to pinned revisions of Rust, Cargo, and Wild. Bootstrapping and profile training use stock Rust 1.100.0 and LLVM tools.

[Website source](website) · [Apache 2.0 license](LICENSE) · [Credits and upstream licenses](NOTICE)
