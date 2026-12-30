# Scint v0.1.0 benchmarks

On 30 December 2026 we timed [Scint v0.1.0](https://github.com/hridaya423/scint/releases/tag/v0.1.0) and Rust 1.100.0 on x86-64 Linux. The [interactive tables](https://tryscint.pages.dev/#results) cover builds, checks, tests, the size of the binaries and how they ran. The [Forge experiment](#forge) used a different host and a different ripgrep revision.

## Check the numbers

From this directory, run `python3 verify.py`. It checks the recorded times, test counts, build order, output hashes from the build probes and the figures used by the site. You only need the Python standard library.

| Files | Contents |
|:--|:--|
| [commands.csv](commands.csv) · [linux.json](linux.json) | All 786 Cargo observations for these two tools, including warmups and setup builds. The JSON groups the six timed samples in milliseconds. |
| [projects.json](projects.json) · [locks](locks) | Project commits and SHA-256 hashes of the lockfiles. We supply the lockfiles for bstr and pest. |
| [programs.csv](programs.csv) · [programs.json](programs.json) | 1,440 timed launches of the two sets of release binaries, binary hashes, elapsed time and paired intervals. |
| [forge.json](forge.json) | Three tools, 72 Cargo or Forge commands and 324 searches. |

## Timing Cargo

We used five Debian 13 virtual machines with eight AMD EPYC vCPUs each. Machine A built Just and bstr, B built Dufs and pest, C built mdBook and StyLua, D built ripgrep, hyperfine and Tokei, and E ran tests and measured the programs. Each project ran on the same machine for both toolchains.

We timed the process from launching Cargo until it exited, including the rustup proxy. We used `--frozen -j8` with local dependencies and the projects’ own build profiles. For pest we enabled `grammar-extras`. Each clean build got a new home, target directory and cache. Downloaded registry and Git sources stayed available. This measures the time to build the project once its sources are on disk.

In six rounds, each tool ran before the other three times. We kept the original launch positions in the CSV, so position numbers can have gaps. We calculated each speedup by dividing the stock median by the Scint median before rounding. The headline number is the geometric mean of those ratios. A project that takes a minute counts as much as one that takes a second.

| Command | Starting point |
|:--|:--|
| `cargo build --release` | `release` starts after one warmup per project and tool. Each measured run uses fresh build caches. The CSV records the warmups as turn −1. |
| `cargo build` or `cargo check` | Start fresh, repeat without an edit, then for ripgrep add `std::hint::black_box(283usize);` to `main` and run again. The runner restores the original file. |
| `cargo check` after a build | Run a separate clean dev build of ripgrep, then time the first check in that target directory. `before-check` records the setup build. |
| `cargo test --no-run` | Start fresh and compile the tests. |
| `cargo test` | In another empty target, compile and run the tests. Repeat without changes. Each run passed 504 tests on ripgrep or 132 on hyperfine. |

**Why we show two release passes.** On a freshly restored machine, the first stock ripgrep build took 64.21 seconds. The next five took 8 to 13 seconds each. We kept that entire pass as `first-release` and ran six more rounds for every project after warming the files. The geometric mean was 2.90× in the first pass and 2.87× after warmup. No build artifacts carried over between clean builds.

**Variability.** The virtual machines share physical hardware. The CSV records CPU seconds, Linux steal ticks at 100 Hz, and swap activity. We kept slow runs. One machine had a stalled timer on several cores. We discarded its affected timings, restarted it and measured tests and program runtime again, checking every core’s clock before and after.

**What the build checked.** After each binary build we ran a small ripgrep search or requested help from the executable. The output hashes agreed. For bstr and pest we checked the expected library files. Only ripgrep and hyperfine ran their test suites. A successful build or help message says little about behavior under load.

**Size and memory.** The site uses the median release file size in bytes and the Linux `wait4` peak resident set in KiB. It converts both to MiB. The latter tracks the largest reported process footprint, so adding up the memory of concurrent compiler processes could give a different result. The figures exclude warmups.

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
```

Use a recent Git with `clone --revision`. For other projects, check out the matching revision from [projects.json](projects.json) under `fixtures/<name>`. For bstr or pest, copy the corresponding file from [locks](locks) to `Cargo.lock` before fetching. If your Cargo cache is elsewhere, pass its directory with `--cache`.

## Running the programs

We timed a separate set of release binaries on the same Linux platform. Each task ran in 18 blocks spread evenly across CPUs 0, 3 and 6. Each block used two copies of each binary in a shuffled order and then in reverse. That gives 72 launches per tool per task. We captured stdout, stderr and the exit status. All 1,440 launches matched the expected output.

| Task | Rust 1.100.0 | Scint v0.1.0 | Time change | 95% interval |
|:--|--:|--:|--:|--:|
| ripgrep · literal | 24.19 | 26.26 | +8.57% | +6.20% to +10.53% |
| ripgrep · alternation | 36.08 | 32.49 | −9.97% | −10.70% to −9.21% |
| ripgrep · regex | 43.26 | 34.15 | −21.07% | −21.69% to −20.42% |
| ripgrep · Unicode | 76.25 | 76.91 | +0.87% | +0.11% to +1.81% |
| just · list | 35.28 | 35.24 | −0.13% | −5.14% to +3.02% |
| just · summary | 26.68 | 26.43 | −0.93% | −2.67% to +0.76% |
| just · dump | 36.28 | 37.23 | +2.63% | +1.29% to +4.07% |
| just · dry run | 26.14 | 26.50 | +1.38% | 0.00% to +2.77% |
| StyLua · format | 17.52 | 17.40 | −0.69% | −2.34% to +0.83% |
| Tokei · count | 3.96 | 4.11 | +3.72% | +1.21% to +6.39% |

Times are geometric means in milliseconds, including process startup. Negative percentages mean less elapsed time. We averaged paired log ratios within each block, then across tasks. We resampled blocks 5,000 times within each CPU and kept tasks from the same program together. The overall change was **−1.90%** with a 95% interval of **−2.55% to −1.27%**. These intervals describe repeated runs of these binaries on this host. They do not measure variation across other machines, inputs or rebuilds.

- ripgrep ran with one thread and counted matching lines in 800,000 copies of `12023 alphabet-soup 11 watermelon abcd αéöß 中`. The four patterns were `watermelon`, `alphabet|watermelon|X12345`, `\b[0-9]+[a-z]*\b` and `\p{Greek}\p{L}+ﻩ?`.
- Just listed, summarized and dumped a file with 4,000 recipes, then ran one recipe with `--dry-run`.
- StyLua formatted 900 copies of `local function join(a,b) return a..b end` from standard input.
- Tokei counted the files under ripgrep’s `crates/regex/src` with JSON output. We used one Rayon thread.

## Forge

We built [ripgrep 15.1.0](https://github.com/BurntSushi/ripgrep/tree/af60c2de9d85e7f3d81c78601669468cf02dabab) on a RAM filesystem in a Debian 13 container under WSL 2 with eight logical CPUs on an Intel Core i9-13900K. We used [Forge 0.3.0](https://github.com/0xtlt/forge/tree/8c138bdd015732478a8384ad46eb0735d962d50d) with its backend built for Rust 1.100.0 and LLVM fallback disabled. Forge reported zero restored units and 41 compiled units on every clean build.

| Median time | Rust 1.100.0 | Forge | Scint v0.1.0 |
|:--|--:|--:|--:|
| Clean release | 8,140.99 ms | 4,750.81 ms | 2,942.95 ms |
| Unchanged | 23.14 ms | 24.47 ms | 18.50 ms |
| Comment edit | 2,462.58 ms | 707.96 ms | 682.86 ms |
| Print a marker | 2,575.27 ms | 1,900.78 ms | 701.43 ms |
| Literal search | 8.39 ms | 7.98 ms | 8.39 ms |
| Regex search | 86.01 ms | 71.95 ms | 81.45 ms |
| Alternation | 12.19 ms | 11.52 ms | 13.40 ms |

We tried all six tool orders. Each tool started with a fresh target and cache, then ran `build --release --locked --offline -j8` four times. We built once, rebuilt without changes, added a comment and finally replaced that change with a line that printed a marker to stderr. We checked both output streams and confirmed the lockfile stayed unchanged. The first clean build with Scint took 7.69 seconds. That run is in the median.

Each clean binary searched a million generated lines using a single thread. We ran one warmup and six timed searches per pattern per binary. All 324 results matched the expected counts. Scint built ripgrep faster on this host. Forge’s binaries finished all three searches faster. This one project cannot establish a ranking across Rust projects.
