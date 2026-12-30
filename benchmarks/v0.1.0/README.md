# Scint v0.1.0 benchmarks

On 30 December 2026 we timed [Scint v0.1.0](https://github.com/hridaya423/scint/releases/tag/v0.1.0) and Rust 1.100.0 on x86-64 Linux. The [interactive tables](https://tryscint.dev/#results) cover builds, checks, tests, the size of the binaries and how they ran. The [Forge experiment](#forge) used a different host and a different ripgrep revision.

We used the [Linux archive](https://github.com/hridaya423/scint/releases/download/v0.1.0/scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz) with SHA-256 `766cb3934c4c93617e383eb35b7c36e35746554d25f996b10582e8737f74697b`. On this build, `rustc +scint-0.1.0 -vV` reports `cd621c132e2c6936d172bdeb8889aa5137befcf0` on its `commit-hash` line.

## Check the numbers

From this directory, run `python3 verify.py`. It checks the recorded times, test counts, build order, output hashes from the build probes and the figures used by the site. You only need the Python standard library.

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

**Why we show two release passes.** On a freshly restored VM, the first build can spend extra time reading files. We kept all six initial rounds as `first-release`, ran one warmup per tool and project, then recorded six more rounds as `release`. Scint built 3.08× as fast as stock Rust on the first pass and 3.12× as fast after warmup. Every clean build started with empty build caches.

**Variability.** The virtual machines share physical hardware. The CSV records CPU seconds, Linux steal ticks at 100 Hz and swap activity. We checked the clock on each core before and after each series and kept all the timings, including slow runs.

**What the build checked.** After each binary build we ran a small ripgrep search or requested help from the executable. The output hashes agreed. For bstr and pest we checked the expected library files. Only ripgrep and hyperfine ran their test suites. A successful build or help message says little about behavior under load.

**Executable size.** Scint’s seven release executables were 17.9% larger on average. We took the median of six file sizes for each project, then the geometric mean of the seven ratios. The two library projects, bstr and pest, also appear in the memory table.

## Whole-build memory

Scint used **18.8% more peak RAM** than stock Rust by default. With `MIMALLOC_ALLOW_THP=0`, Scint used 25.5% less peak RAM than default Scint and **11.5% less than stock** overall. We saw a lower peak than stock in 8 of 9 projects. In separate timing runs it took **4.7% more build time** than default Scint. Each Scint executable had the same size and machine code with either setting.

| Median peak in MiB | Rust 1.100.0 | Scint | Scint with huge pages off |
|:--|--:|--:|--:|
| StyLua | 1166.9 | 1367.5 | 913.6 |
| bstr | 339.7 | 424.4 | 257.5 |
| dufs | 1393.2 | 1293.0 | 1025.0 |
| hyperfine | 1125.6 | 1567.6 | 1222.6 |
| just | 1302.3 | 1310.6 | 1041.2 |
| mdBook | 1496.0 | 1830.1 | 1492.4 |
| pest | 1293.4 | 1561.2 | 1288.5 |
| ripgrep | 889.3 | 1267.6 | 832.8 |
| tokei | 1077.7 | 1269.9 | 1021.7 |

How much RAM does a build need while several crates compile at once? In a separate run on one Debian 13 VM with eight AMD EPYC vCPUs and 16 GiB of RAM, we launched each Cargo command in a fresh process group. We added up the proportional set size (PSS) of the processes in that group at each sample and kept the highest sum. A shared page contributes a fraction to each process that uses it. The peak of the sum accounts for overlapping work without counting that page in full for every process.

The sampler reads `/proc/<pid>/smaps_rollup` and sleeps 30 ms between sweeps. A sweep takes time. It can miss a short peak or a child that exits between reads. The estimate excludes processes outside the group and filesystem cache outside their mappings. The `peak_kib` column records Linux’s `wait4` high-water mark for a single process. The website uses `group_kib` for the whole build.

We ran all six orders of stock Rust (`stock`), default Scint (`scint`) and Scint with `MIMALLOC_ALLOW_THP=0` (`no-thp`). That variable asks mimalloc to skip transparent huge pages. The guest’s kernel policy was `madvise`. Each row compares the medians of six fresh builds. We give each project the same weight in the geometric mean of the ratios.

We timed both Scint configurations on a second VM of the same size with the sampler off, alternating the order for six rounds per project. Those records omit `group_kib` and `pss_samples`. We recorded 46,176 process group samples across the 162 instrumented builds. None of the 270 builds in this experiment used swap. The website’s clean build timings come from the separate runs with default Scint.

## Try it locally

Install both toolchains first. From this directory, use a fresh scratch directory for the source checkout. The [runner](builds.py) checks the commit and lockfile, works on a temporary copy, and refuses to overwrite an output file.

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
| ripgrep · literal | 29.06 | 31.48 | +8.35% | +5.69% to +10.81% |
| ripgrep · alternation | 40.84 | 37.36 | −8.52% | −9.25% to −7.85% |
| ripgrep · regex | 48.39 | 38.96 | −19.50% | −20.05% to −18.93% |
| ripgrep · Unicode | 81.94 | 82.72 | +0.95% | +0.49% to +1.48% |
| just · list | 41.09 | 42.46 | +3.34% | +2.13% to +4.46% |
| just · summary | 31.19 | 31.91 | +2.31% | +0.05% to +4.59% |
| just · dump | 40.99 | 41.80 | +1.99% | +0.70% to +3.28% |
| just · dry run | 30.90 | 31.41 | +1.67% | −0.17% to +3.50% |
| StyLua · format | 19.21 | 18.92 | −1.51% | −3.98% to +0.86% |
| Tokei · count | 4.18 | 4.33 | +3.52% | +0.67% to +6.29% |

Times are geometric means in milliseconds, including process startup. Negative percentages mean less elapsed time. We averaged paired log ratios within each block, then across tasks. We resampled blocks 5,000 times within each CPU and kept tasks from the same program together. The overall change was **−1.04%** with a 95% interval of **−1.70% to −0.39%**. These intervals describe repeated runs of these binaries on this host. They do not measure variation across other machines, inputs or rebuilds.

- ripgrep ran with one thread and counted matching lines in 800,000 copies of `12023 alphabet-soup 11 watermelon abcd αéöß 中`. The four patterns were `watermelon`, `alphabet|watermelon|X12345`, `\b[0-9]+[a-z]*\b` and `\p{Greek}\p{L}+ﻩ?`.
- Just listed, summarized and dumped a file with 4,000 recipes, then ran one recipe with `--dry-run`.
- StyLua formatted 900 copies of `local function join(a,b) return a..b end` from standard input.
- Tokei counted the files under ripgrep’s `crates/regex/src` with JSON output. We used one Rayon thread.

## Forge

We built [ripgrep 15.1.0](https://github.com/BurntSushi/ripgrep/tree/af60c2de9d85e7f3d81c78601669468cf02dabab) on a RAM filesystem in a Debian 13 container under WSL 2 with eight logical CPUs on an Intel Core i9-13900K. We used [Forge 0.3.0](https://github.com/0xtlt/forge/tree/8c138bdd015732478a8384ad46eb0735d962d50d) with its backend built for Rust 1.100.0 and LLVM fallback disabled. We built the plugin locally. `forge doctor` loaded it and warned that the build marker was missing. Forge reported zero restored units and 41 compiled units on every clean build.

| Median time | Rust 1.100.0 | Forge | Scint v0.1.0 |
|:--|--:|--:|--:|
| Clean release | 7,813.67 ms | 5,086.51 ms | 2,654.66 ms |
| Unchanged | 25.62 ms | 27.07 ms | 19.26 ms |
| Comment edit | 2,601.08 ms | 732.19 ms | 607.64 ms |
| Print a marker | 2,560.21 ms | 1,998.24 ms | 634.57 ms |
| Literal search | 7.71 ms | 7.92 ms | 7.67 ms |
| Regex search | 78.40 ms | 66.75 ms | 72.85 ms |
| Alternation | 12.45 ms | 11.82 ms | 12.59 ms |

We tried all six tool orders. Each tool started with a fresh target and cache, then ran `build --release --locked --offline -j8` four times. We built once, rebuilt without changes, added a comment and finally replaced that change with a line that printed a marker to stderr. We checked both output streams and confirmed the lockfile stayed unchanged.

Each clean binary searched a million generated lines using a single thread. We ran one warmup and six timed searches per pattern per binary. All 324 results matched the expected counts. Scint had the shortest median for each build and for literal search. Forge’s binaries finished the regex and alternation searches fastest. This one project cannot establish a ranking across Rust projects.
