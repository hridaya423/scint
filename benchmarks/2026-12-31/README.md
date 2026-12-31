# Scint benchmarks, 31 December 2026

On nine Linux projects, a clean release build took **17.99 seconds with stock Rust and 6.69 seconds with the [31 December download](https://github.com/hridaya423/scint/releases/tag/v0.1.0)**. The [30 December build](../v0.1.0) took 6.67 seconds on the same machines. On [WSL 2](#wsl-2), the 31 December build ran clean release builds 2.62× as fast as its predecessor across three projects.

We timed the whole toolchain. This revision includes changes to Cargo, the compiler and the linker. The build numbers cannot tell us how much time any one change saved. The [interactive charts](https://tryscint.dev/#results) let you pick a project and task.

## Check the numbers

From the repository root, run `python3 benchmarks/2026-12-31/verify.py` with Python 3.10 or newer. It reads local files, checks the run orders and sample counts, and recomputes the comparisons and runtime intervals. It needs no Rust installation or third-party Python packages.

| Experiment | Data | What to look for |
|:--|:--|:--|
| Linux | [commands.csv](commands.csv) · [linux.json](linux.json) | Individual commands in nanoseconds and grouped timings in milliseconds. The JSON includes the source revision, tool versions and SHA-256 of the tested archive. |
| WSL 2 | [wsl.jsonl](wsl.jsonl) | Each row follows a single target directory through one or more commands. Times are in milliseconds. |
| Memory | [memory.jsonl](memory.jsonl) | 288 instrumented builds and 108 separate timing runs. Only the sampled builds have `group_kib`. |
| Programs | [programs.csv](programs.csv) · [programs.json](programs.json) | Launch order, CPU, timings, output hashes and intervals. |
| Forge | [forge.json](forge.json) | Separate ripgrep experiment, including both builds and searches. |

Both downloads used the name v0.1.0. We kept the labels from the experiment in the raw files.

| Raw label | Build |
|:--|:--|
| `stock` | Rust 1.100.0 |
| `v0.1.0` | 30 December preview, rustc `37763b0b` |
| `scint` | [31 December preview](https://github.com/hridaya423/scint/commit/93dfcfe616d129b0f137fa79da1f52ed69f875a8), rustc `8202312f` and Cargo `d703c373` |

The current archive has SHA-256 `4cce6cad50c397696a2d8d9e25c13cc738edd1ffee399292c77f25b1ef0357fe`.

## Linux

We ran `cargo +<toolchain> … --frozen -j8` on x86-64 Debian 13 VMs with eight AMD EPYC vCPUs each. The timer includes the rustup proxy and ends when Cargo exits. We used [pinned commits and lockfiles](../v0.1.0/projects.json) with sources already downloaded. Clean runs got fresh targets, homes and build caches. Repeat commands and edits reused their own preceding build.

For each task we ran all six orders of the three toolchains. We took each project's median time for each tool, then the geometric mean across projects. The last column divides the stock time by the 31 December time. All times in the table are milliseconds.

| Task | Projects | Rust 1.100.0 | 30 Dec | 31 Dec | vs stock |
|:--|--:|--:|--:|--:|--:|
| Clean release | 9 | 17,993.43 | 6,665.80 | 6,689.74 | 2.69× |
| Release before warmup | 9 | 18,917.18 | 7,525.42 | 7,461.36 | 2.54× |
| Clean dev | 9 | 9,340.47 | 5,438.43 | 5,467.97 | 1.71× |
| Repeat dev | 9 | 64.42 | 42.20 | 39.71 | 1.62× |
| Dev after edit | 1 | 966.40 | 388.43 | 413.99 | 2.33× |
| Clean check | 9 | 5,921.32 | 3,872.32 | 3,796.35 | 1.56× |
| Repeat check | 9 | 63.56 | 41.86 | 41.39 | 1.54× |
| Check after edit | 1 | 245.60 | 152.51 | 159.86 | 1.54× |
| Check after dev build | 1 | 3,322.37 | 28.94 | 34.27 | 96.94× |
| Compile tests | 2 | 11,289.67 | 6,537.17 | 6,081.75 | 1.86× |
| Compile and run tests | 2 | 11,953.50 | 7,737.86 | 7,356.96 | 1.62× |
| Repeat tests | 2 | 1,361.34 | 1,324.87 | 1,300.32 | 1.05× |

The release series started with six rounds before warmup. We then ran one warmup per project and tool (`turn = -1`), discarded those 27 warmup times and measured six more rounds with fresh targets. The CSV includes all 1,152 timed commands plus those warmups. We kept slow runs. Linux recorded no swap activity during timed commands.

- **Release builds.** The 31 December build beat stock in all 54 measured comparisons after warmup. The two Scint builds differed by 0.36% in aggregate here. Host load varied. Median CPU steal during release runs was 17.3% for the 31 December build and 16.8% for the 30 December build. The [original preview measurements](../v0.1.0) ran on different VMs, so use the 30 Dec column above for comparisons.
- **Edits and reuse.** We inserted `std::hint::black_box(283usize);` in ripgrep’s `main` for the two edit measurements. In a separate sequence we timed a dev build (`before-check`), then ran `cargo check` with no edits. Scint reused work from the build. A clean check measures a different workload.
- **Tests.** We used ripgrep (504 tests) and hyperfine (132). The six first and six repeat runs gave 7,632 passes per toolchain. The compile-only row uses `cargo test --no-run`.
- **Outputs.** We checked for the expected libraries in bstr and pest, ran a search in ripgrep and compared help output for the other binaries. The seven release executables were 18.0% larger overall with the 31 December build. File size includes more than executable code.

## WSL 2

We ran 468 Cargo commands on Ubuntu under WSL 2 on an Intel Core i9-13900K. We used eight jobs, kept the projects on the Linux filesystem and left Windows directories on `PATH`. We used the same ripgrep and Just revisions as on Linux. For [hexyl](https://github.com/sharkdp/hexyl/tree/abc20a380c8c2d9d76c1976222725d3211cef809) we used line tables for dev builds and disabled dependency debug information. Only hexyl ran tests here.

Times are in milliseconds, with the same six tool orders and equal project weighting as above. Clean release builds ran **2.62× as fast as the 30 December build** on this host. The host and project mix differ from the Linux VM experiment.

| Task | Rust 1.100.0 | 30 Dec | 31 Dec | vs stock |
|:--|--:|--:|--:|--:|
| Clean release | 18,939.31 | 13,805.59 | 5,276.41 | 3.59× |
| Clean dev | 7,913.17 | 13,472.91 | 4,027.63 | 1.96× |
| Repeat dev | 30.94 | 368.17 | 21.74 | 1.42× |
| Clean check | 5,547.95 | 10,597.40 | 2,781.22 | 1.99× |
| Repeat check | 31.99 | 375.05 | 20.52 | 1.56× |
| Check after dev build | 2,509.46 | 611.39 | 26.73 | 93.89× |
| Check with a type error | 150.12 | 958.66 | 114.90 | 1.31× |
| Check after restoring the file | 188.06 | 648.73 | 152.00 | 1.24× |
| Compile and run hexyl tests | 4,952.50 | 11,717.43 | 3,220.04 | 1.54× |
| Repeat hexyl tests | 101.09 | 397.37 | 67.10 | 1.51× |

All 54 deliberate type errors produced `E0308`. Every check after restoring the file succeeded. Each first hexyl test run passed 50 tests. The `_io` fields measure time when at least one task anywhere in the VM was waiting for I/O. In 29 of 162 clean build and check runs that figure exceeded a quarter of elapsed time. We kept those runs. That counter includes other work on the machine.

## Whole-build memory

During each release build we summed the proportional set size (PSS) of Cargo and its process group, then kept the highest sum. PSS divides shared pages among processes. We read `/proc/*/smaps_rollup`, waited 30 ms and sampled again. Brief peaks can fall between scans. Each entry is a median of eight peaks in MiB. We balanced the order so each configuration ran twice in each position.

| Project | Rust 1.100.0 | 30 Dec | 31 Dec | 31 Dec with THP off |
|:--|--:|--:|--:|--:|
| bstr | 333.6 | 344.5 | 364.0 | 274.1 |
| dufs | 1,467.0 | 1,162.8 | 1,051.6 | 975.9 |
| hyperfine | 1,070.0 | 1,364.8 | 1,280.0 | 1,180.8 |
| just | 1,215.6 | 1,151.2 | 1,071.4 | 955.6 |
| mdBook | 1,499.7 | 1,642.4 | 1,527.0 | 1,411.2 |
| pest | 1,289.9 | 1,373.9 | 1,327.5 | 1,212.7 |
| ripgrep | 888.7 | 983.1 | 890.9 | 750.7 |
| StyLua | 1,193.7 | 1,109.6 | 1,019.3 | 855.0 |
| tokei | 1,048.5 | 1,104.4 | 1,033.8 | 950.7 |

The 31 December build used **3.4% less peak memory** than stock across the whole build. Linux also reports the largest resident set of any one process (`peak_kib` in the command CSV). That rose 15.9%. A single process can use more memory even when fewer processes overlap.

The default keeps transparent huge pages (THP) enabled and bypasses mimalloc’s arenas for allocations larger than 2 MiB. With `MIMALLOC_ALLOW_THP=0`, peak PSS fell to 15.1% below stock. We timed the two settings separately without memory sampling. Disabling THP added 7.2% to build time. The `.text` hashes matched across settings for all seven executables.

## Running the programs

We built four applications and timed ten tasks, including process startup. Each task ran in 18 blocks distributed evenly across CPUs 0, 3 and 6. A block ran two copies of each binary in shuffled order, then reversed the order. That gives 72 launches per tool and task. All 2,160 launches matched the expected exit status, stdout and stderr.

The table shows geometric means in milliseconds. A positive change means the program took longer. Overall time changed by **−0.39%** against stock, with a 95% interval from **−0.97% to +0.18%**. Five tasks ran measurably slower, two faster and three had intervals spanning zero.

| Task | Rust 1.100.0 | 31 Dec | Time change | 95% interval |
|:--|--:|--:|--:|--:|
| ripgrep · literal | 29.17 | 32.29 | +10.69% | +8.75% to +12.60% |
| ripgrep · alternation | 41.82 | 38.48 | −7.97% | −8.88% to −7.09% |
| ripgrep · regex | 50.08 | 39.92 | −20.30% | −21.24% to −19.44% |
| ripgrep · Unicode | 85.94 | 85.24 | −0.82% | −1.97% to +0.18% |
| just · list | 43.41 | 45.68 | +5.23% | +3.43% to +7.14% |
| just · summary | 33.94 | 34.91 | +2.87% | +0.25% to +5.83% |
| just · dump | 43.85 | 45.12 | +2.89% | +1.51% to +4.06% |
| just · dry run | 33.33 | 33.45 | +0.36% | −1.19% to +1.93% |
| StyLua · format | 22.36 | 22.76 | +1.79% | −0.04% to +3.76% |
| Tokei · count | 4.91 | 5.15 | +4.92% | +1.38% to +8.54% |

We used the [same tasks and inputs as on 30 December](../v0.1.0#running-the-programs). We resampled paired log ratios 5,000 times, keeping both copies and tasks from the same application together within each CPU. Each interval describes repeated launches on this host. We made no adjustment for multiple comparisons.

## Forge

This separate comparison used [ripgrep 15.1.0](https://github.com/BurntSushi/ripgrep/tree/af60c2de9d85e7f3d81c78601669468cf02dabab) in Debian 13 on WSL 2 with a RAM filesystem and eight pinned logical CPUs. We built [Forge 0.3.0](https://github.com/0xtlt/forge/tree/8c138bdd015732478a8384ad46eb0735d962d50d) locally and disabled LLVM fallback. `forge doctor` reported a missing build marker but loaded the plugin. Every clean Forge build compiled 41 units and restored zero.

| Median time, ms | Rust 1.100.0 | Forge | 31 Dec |
|:--|--:|--:|--:|
| Clean release | 7,198.13 | 4,578.77 | 2,659.54 |
| Unchanged | 23.34 | 23.53 | 16.24 |
| Comment edit | 2,420.90 | 697.62 | 639.35 |
| Print a marker | 2,374.24 | 1,862.30 | 636.00 |
| Literal search | 7.06 | 7.92 | 6.99 |
| Regex search | 77.42 | 66.01 | 72.29 |
| Alternation | 10.94 | 10.50 | 12.27 |

We ran 72 build commands, six per tool and scenario. We ran the binaries from all 18 clean builds on a million generated lines. Each search used one thread. All 324 searches returned the expected counts. Scint built faster on this project. Forge’s binaries ran the regex and alternation searches faster.

## Repeat the Linux builds

Install Rust 1.100.0 and the current v0.1.0 download. Follow [the fixture setup](../v0.1.0#try-it-locally) for ripgrep. From the repository root with the fixture in `fixtures/ripgrep`, run a two-way comparison against stock Rust.

```sh
python3 benchmarks/v0.1.0/builds.py release.jsonl --projects ripgrep --tasks release --warmup
```

To reproduce the three-way run, you also need the earlier compiler. The installer preserves it under the old data directory on upgrade. If you still have that directory, the following commands give the two builds separate names in an isolated rustup home. They leave your normal links alone. The [patch](builds.patch) recreates the runner used for the memory measurements.

```sh
bench=$(mktemp -d)
old="${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-x86_64-unknown-linux-gnu-37763b0b/toolchain"
stock=$(rustc +1.100.0 --print sysroot)
current=$(rustc +scint-0.1.0 --print sysroot)
(
  set -e
  export RUSTUP_HOME="$bench/rustup"
  mkdir -p "$RUSTUP_HOME/toolchains"
  ln -s "$stock" "$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu"
  rustup toolchain link scint-0.1.0 "$old"
  rustup toolchain link scint-new "$current"
  rustc +scint-0.1.0 -vV | grep '^commit-hash: 37763b0b'
  rustc +scint-new -vV | grep '^commit-hash: 8202312f'
  cp benchmarks/v0.1.0/projects.json "$bench/"
  patch -o "$bench/builds.py" benchmarks/v0.1.0/builds.py < benchmarks/2026-12-31/builds.patch
  python3 "$bench/builds.py" "$bench/release.jsonl" --projects ripgrep --tasks release --warmup \
    --tools 1.100.0 scint-0.1.0 scint-new --rounds 6 -j8
  python3 "$bench/builds.py" "$bench/memory.jsonl" --projects ripgrep --memory sample --rounds 8 -j8
  python3 "$bench/builds.py" "$bench/time.jsonl" --projects ripgrep --memory time --rounds 6 -j8
)
```

For the other command series, use separate output files with `--tasks dev check` or `--tasks test-build test` and drop `--warmup`. The runner checks the Git revision and lockfile and times commands on a temporary copy. The memory runs use GNU `objcopy`. Machine load, filesystem and compiler build options all affect wall time.
