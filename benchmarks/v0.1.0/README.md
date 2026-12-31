# Scint v0.1.0 benchmarks, 30 December 2026

These are the results for the 30 December preview. The [v0.1.0 download](https://github.com/hridaya423/scint/releases/tag/v0.1.0) now ships the [31 December build](../2026-12-31). The [interactive tables](https://tryscint.dev/#results) show the newer build.

The 30 December archive had SHA-256 `70c43ba320480c8998943ae85c98d393309c5ddd66c06d3aa6ad103659341049`. Its `rustc +scint-0.1.0 -vV` reported `37763b0bf28a53a74f4a8a9ee4faaacd9944cd1e` on the `commit-hash` line. The [Forge experiment](#forge) used a different host and a different ripgrep revision.

## Check the numbers

From this directory, run `python3 verify.py`. It checks the recorded times, test counts, build order, output hashes from the build probes and the figures in this report. You only need the Python standard library.

| Files | Contents |
|:--|:--|
| [commands.csv](commands.csv) · [linux.json](linux.json) | All 786 Cargo observations for these two tools, including warmups and setup builds. The JSON groups the six timed samples in milliseconds. |
| [memory.jsonl](memory.jsonl) | 162 release builds with memory sampling and 108 separate builds to time the allocator setting. |
| [projects.json](projects.json) · [locks](locks) | Project commits and SHA-256 hashes of the lockfiles. We supply the lockfiles for bstr and pest. |
| [programs.csv](programs.csv) · [programs.json](programs.json) | 1,440 timed launches of the two sets of release binaries, binary hashes, elapsed time and paired intervals. |
| [forge.json](forge.json) | Three tools, 72 Cargo or Forge commands and 324 searches. |

## Timing Cargo

We used five Debian 13 virtual machines with eight AMD EPYC vCPUs each. Machine A built Just and bstr, B built Dufs and pest, C built mdBook and StyLua, D built ripgrep, hyperfine and Tokei, and E ran tests and measured the programs. Each project ran on the same machine for both toolchains.

We timed the process from launching Cargo until it exited, including the rustup proxy. We used `--frozen -j8` with local dependencies and the projects’ own build profiles. For pest we enabled `grammar-extras`. Each clean build got a new home, target directory and cache. Downloaded registry and Git sources stayed available. This measures the time to build the project once its sources are on disk.

In six rounds, each tool ran before the other three times. The CSV records the first tool as 0 and the second as 1. We calculated each speedup by dividing the stock median by the Scint median before rounding. The headline number is the geometric mean of those ratios. A project that takes a minute counts as much as one that takes a second.

| Command | Starting point |
|:--|:--|
| `cargo build --release` | `release` starts after one warmup per project and tool. Each measured run uses fresh build caches. The CSV records the warmups as turn −1. |
| `cargo build` or `cargo check` | Start fresh, repeat without an edit, then for ripgrep add `std::hint::black_box(283usize);` to `main` and run again. The runner restores the original file. |
| `cargo check` after a build | Run a separate clean dev build of ripgrep, then time the first check in that target directory. `before-check` records the setup build. |
| `cargo test --no-run` | Start fresh and compile the tests. |
| `cargo test` | In another empty target, compile and run the tests. Repeat without changes. Each run passed 504 tests on ripgrep or 132 on hyperfine. |

**Why we show two release passes.** On a freshly restored VM, the first build can spend extra time reading files. We kept all six initial rounds as `first-release`, ran one warmup per tool and project, then recorded six more rounds as `release`. Scint built 2.92× as fast as stock Rust on the first pass and 3.03× as fast after warmup. Every clean build started with empty build caches.

**Variability.** The virtual machines share physical hardware. The CSV records CPU seconds, Linux steal ticks at 100 Hz and swap activity. We checked the clock on each core before and after each series and kept all the timings, including slow runs.

**What the build checked.** After each binary build we ran a small ripgrep search or requested help from the executable. The output hashes agreed. For bstr and pest we checked the expected library files. Only ripgrep and hyperfine ran their test suites. A successful build or help message says little about behavior under load.

**Executable size.** Scint’s seven release executables were 18.0% larger on average. We took the median of six file sizes for each project, then the geometric mean of the seven ratios. The two library projects, bstr and pest, also appear in the memory table.

## Whole-build memory

Scint used **1.4% less peak RAM** than stock Rust by default. The compiler keeps transparent huge pages enabled and bypasses mimalloc’s arenas for allocations larger than 2 MiB. With `MIMALLOC_ALLOW_THP=0`, Scint used 11.0% less peak RAM than default Scint and **12.3% less than stock** overall. We saw a lower peak than stock in 8 of 9 projects. In separate timing runs it took **4.2% more build time** than default Scint. Each Scint executable had the same size and machine code with either setting.

| Median peak in MiB | Rust 1.100.0 | Scint | Scint with huge pages off |
|:--|--:|--:|--:|
| StyLua | 1191.4 | 1050.2 | 923.3 |
| bstr | 340.5 | 325.7 | 254.2 |
| dufs | 1418.5 | 1138.6 | 1043.0 |
| hyperfine | 1118.8 | 1336.2 | 1198.8 |
| just | 1314.5 | 1134.6 | 1053.0 |
| mdBook | 1515.8 | 1614.7 | 1487.5 |
| pest | 1295.0 | 1371.3 | 1281.7 |
| ripgrep | 878.9 | 971.5 | 835.4 |
| tokei | 1085.3 | 1094.5 | 993.2 |

How much RAM does a build need while several crates compile at once? In a separate run on one Debian 13 VM with eight AMD EPYC vCPUs and 16 GiB of RAM, we launched each Cargo command in a fresh process group. We added up the proportional set size (PSS) of the processes in that group at each sample and kept the highest sum. A shared page contributes a fraction to each process that uses it. The peak of the sum accounts for overlapping work without counting that page in full for every process.

The sampler reads `/proc/<pid>/smaps_rollup` and sleeps 30 ms between sweeps. A sweep takes time. It can miss a short peak or a child that exits between reads. The estimate excludes processes outside the group and filesystem cache outside their mappings. The `peak_kib` column records Linux’s `wait4` high-water mark for a single process. The website uses `group_kib` for the whole build.

We ran all six orders of stock Rust (`stock`), default Scint (`scint`) and Scint with `MIMALLOC_ALLOW_THP=0` (`no-thp`). That variable asks mimalloc to skip transparent huge pages. The guest’s kernel policy was `madvise`. Each row compares the medians of six fresh builds. We give each project the same weight in the geometric mean of the ratios.

We timed both Scint configurations on a second VM of the same size with the sampler off, alternating the order for six rounds per project. Those records omit `group_kib` and `pss_samples`. We recorded 41,785 process group samples across the 162 instrumented builds. None of the 270 builds in this experiment used swap. The website’s clean build timings come from the separate runs with default Scint.

## Try it locally

The commands below use whichever build is linked as `scint-0.1.0`. To repeat the original comparison, check that the compiler hash matches the 30 December build above. From this directory, use a fresh scratch directory for the source checkout. The [runner](builds.py) checks the commit and lockfile, works on a temporary copy, and refuses to overwrite an output file.

```sh
mkdir -p fixtures
git clone --revision=496a9db8afade4e21334133af92fabff15f7cf4e \
  https://github.com/BurntSushi/ripgrep.git fixtures/ripgrep
cargo +1.100.0 fetch --locked --manifest-path fixtures/ripgrep/Cargo.toml
python3 builds.py release.jsonl --projects ripgrep --tasks release --warmup
python3 builds.py dev.jsonl --projects ripgrep --tasks dev check
python3 builds.py tests.jsonl --projects ripgrep --tasks test-build test
python3 builds.py memory-samples.jsonl --projects ripgrep --memory sample
python3 builds.py memory-times.jsonl --projects ripgrep --memory time
```

The two memory runs use GNU `objcopy` to hash the `.text` section of each executable. To reproduce the full memory run, give `--projects` the list `ripgrep just tokei StyLua hyperfine dufs mdBook bstr pest` for both commands.

Use a recent Git with `clone --revision`. For other projects, check out the matching revision from [projects.json](projects.json) under `fixtures/<name>`. For bstr or pest, copy the corresponding file from [locks](locks) to `Cargo.lock` before fetching. If your Cargo cache is elsewhere, pass its directory with `--cache`.

## Running the programs

We timed a separate set of release binaries on the same Linux platform. Each task ran in 18 blocks spread evenly across CPUs 0, 3 and 6. Each block used two copies of each binary in a shuffled order and then in reverse. That gives 72 launches per tool per task. We captured stdout, stderr and the exit status. All 1,440 launches matched the expected output.

| Task | Rust 1.100.0 | Scint v0.1.0 | Time change | 95% interval |
|:--|--:|--:|--:|--:|
| ripgrep · literal | 32.62 | 32.16 | −1.42% | −2.47% to −0.35% |
| ripgrep · alternation | 46.63 | 45.27 | −2.91% | −3.96% to −1.80% |
| ripgrep · regex | 62.08 | 47.42 | −23.61% | −24.11% to −23.09% |
| ripgrep · Unicode | 98.53 | 98.99 | +0.47% | −0.05% to +0.90% |
| just · list | 49.89 | 52.42 | +5.08% | +2.92% to +6.81% |
| just · summary | 38.44 | 40.41 | +5.13% | +4.31% to +5.88% |
| just · dump | 52.47 | 55.52 | +5.81% | +5.01% to +6.54% |
| just · dry run | 37.82 | 39.49 | +4.40% | +2.97% to +5.90% |
| StyLua · format | 24.90 | 24.62 | −1.13% | −1.95% to −0.23% |
| Tokei · count | 4.40 | 4.47 | +1.64% | −0.05% to +3.29% |

Times are geometric means in milliseconds, including process startup. Negative percentages mean less elapsed time. We averaged paired log ratios within each block, then across tasks. We resampled blocks 5,000 times within each CPU and kept tasks from the same program together. The overall change was **−1.04%** with a 95% interval of **−1.44% to −0.65%**. These intervals describe repeated runs of these binaries on this host. They do not measure variation across other machines, inputs or rebuilds.

- ripgrep ran with one thread and counted matching lines in 800,000 copies of `12023 alphabet-soup 11 watermelon abcd αéöß 中`. The four patterns were `watermelon`, `alphabet|watermelon|X12345`, `\b[0-9]+[a-z]*\b` and `\p{Greek}\p{L}+ﻩ?`.
- Just listed, summarized and dumped a file with 4,000 recipes, then ran one recipe with `--dry-run`.
- StyLua formatted 900 copies of `local function join(a,b) return a..b end` from standard input.
- Tokei counted the files under ripgrep’s `crates/regex/src` with JSON output. We used one Rayon thread.

## Forge

We built [ripgrep 15.1.0](https://github.com/BurntSushi/ripgrep/tree/af60c2de9d85e7f3d81c78601669468cf02dabab) on a RAM filesystem in a Debian 13 container under WSL 2 with eight logical CPUs on an Intel Core i9-13900K. We used [Forge 0.3.0](https://github.com/0xtlt/forge/tree/8c138bdd015732478a8384ad46eb0735d962d50d) with its backend built for Rust 1.100.0 and LLVM fallback disabled. We built the plugin locally. `forge doctor` loaded it and warned that the build marker was missing. Forge reported zero restored units and 41 compiled units on every clean build.

| Median time | Rust 1.100.0 | Forge | Scint v0.1.0 |
|:--|--:|--:|--:|
| Clean release | 6,916.46 ms | 4,370.45 ms | 2,454.71 ms |
| Unchanged | 21.85 ms | 23.24 ms | 16.10 ms |
| Comment edit | 2,360.54 ms | 656.40 ms | 617.65 ms |
| Print a marker | 2,343.72 ms | 1,818.78 ms | 624.44 ms |
| Literal search | 7.01 ms | 6.94 ms | 7.11 ms |
| Regex search | 76.51 ms | 65.20 ms | 71.89 ms |
| Alternation | 11.60 ms | 11.00 ms | 12.38 ms |

We tried all six tool orders. Each tool started with a fresh target and cache, then ran `build --release --locked --offline -j8` four times. We built once, rebuilt without changes, added a comment and finally replaced that change with a line that printed a marker to stderr. We checked both output streams and confirmed the lockfile stayed unchanged.

Each clean binary searched a million generated lines using a single thread. We ran one warmup and six timed searches per pattern per binary. All 324 results matched the expected counts. Scint took 43.8% less time than Forge on a clean build and 65.7% less time after a code edit. These figures apply to this project and host.
