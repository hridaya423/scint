# Scint v0.1.0 on Apple Silicon

Across hexyl, ripgrep and Just on an Apple M1 (Virtual) runner, clean release builds ran **4.39× as fast** as stock Rust 1.100.0. Dev builds ran **1.73× as fast** and clean checks ran **1.53× as fast**.

The three executables used **50.5% more disk space**. Across nine tasks they took **7.5% more time** to run. All 432 timed launches matched stock on standard output and standard error.

[Changes and upgrade instructions](preview.md) · [Open the charts](https://tryscint.dev/#apple-silicon) · [Download the preview](https://github.com/hridaya423/scint/releases/tag/v0.1.0) · [Inspect the run](https://github.com/hridaya423/scint/actions/runs/53265233363)

## Build time

Each cell shows **stock / Scint** in seconds, followed by the speed ratio. A ratio above 1 means you waited less with Scint. These are medians of six runs per tool.

| Project | Release, s | Dev, s | Check, s |
|---|---:|---:|---:|
| hexyl | 21.41 / 5.12 (4.19×) | 10.07 / 5.70 (1.77×) | 6.00 / 3.92 (1.53×) |
| ripgrep | 38.78 / 10.60 (3.66×) | 13.04 / 8.77 (1.49×) | 7.46 / 4.91 (1.52×) |
| just | 121.30 / 21.94 (5.53×) | 33.89 / 17.17 (1.97×) | 22.07 / 14.18 (1.56×) |

The [command log](mac.jsonl) includes every timed command. We used the same three projects as the [WSL 2 run](../2026-12-31#wsl-2). Compare each tool with stock on its own machine. The Linux suite uses nine projects and different hardware.

### A second look on an M4 Pro

We ran the same compiler on a physical M4 Pro with macOS 27.0.1, limiting Cargo to two jobs. Across the three projects, release builds ran **3.73× as fast** as stock, dev builds **1.67×** and checks **1.45×**.

| Project | Release, s | Dev, s | Check, s |
|---|---:|---:|---:|
| hexyl | 9.97 / 3.36 (2.97×) | 4.76 / 3.12 (1.53×) | 3.84 / 2.60 (1.48×) |
| ripgrep | 23.37 / 6.14 (3.81×) | 9.41 / 5.33 (1.77×) | 4.96 / 3.53 (1.41×) |
| just | 63.67 / 13.91 (4.58×) | 21.11 / 12.26 (1.72×) | 13.05 / 8.98 (1.45×) |

Each cell shows stock seconds, Scint seconds and their ratio. The [M4 Pro log](m4.jsonl) contains two runs per tool in opposite orders. We repeated the first Just release pair after background activity paused one command. We discarded both timings for that pair and marked both replacements with `retake`. We checked the sample outputs and used fresh targets with downloaded dependencies. This small sample stays separate from the six-round comparison.

### Back at the terminal

| Command | Project | Stock, ms | Scint, ms | Speed ratio |
|---|---|---:|---:|---:|
| Repeat dev build | hexyl | 102.69 | 103.37 | 0.99× |
| Repeat dev build | ripgrep | 84.97 | 83.17 | 1.02× |
| Repeat dev build | just | 246.97 | 232.39 | 1.06× |
| Check after a dev build | hexyl | 3,167.54 | 249.70 | 12.69× |
| Check after a dev build | ripgrep | 5,160.36 | 75.39 | 68.45× |
| Check after a dev build | just | 14,364.72 | 1,692.60 | 8.49× |
| Repeat check | hexyl | 66.59 | 70.75 | 0.94× |
| Repeat check | ripgrep | 101.67 | 61.16 | 1.66× |
| Repeat check | just | 173.16 | 172.06 | 1.01× |
| Report a type error | hexyl | 206.24 | 232.67 | 0.89× |
| Report a type error | ripgrep | 589.02 | 671.82 | 0.88× |
| Report a type error | just | 2,288.24 | 1,981.28 | 1.15× |
| Check after repair | hexyl | 339.79 | 253.86 | 1.34× |
| Check after repair | ripgrep | 535.88 | 514.10 | 1.04× |
| Check after repair | just | 2,663.27 | 1,660.86 | 1.60× |
| Run tests from scratch | hexyl | 12,965.12 | 8,180.26 | 1.58× |
| Repeat tests | hexyl | 299.61 | 189.58 | 1.58× |

Both tools passed 50 tests on each hexyl test run. An unchanged command uses the same directory as the one immediately before it. The check after a dev build follows the first two builds. We also introduced a type error, checked for Cargo exit code 101 and Rust error E0308 at the inserted line, restored the source and checked again.

## Running the programs

We kept the release executables from the first pair. The [program harness](../../scripts/apple/programs.py) warms each task once, then shuffles tasks and tool order with a fixed seed. Every pair runs again in reverse. Each row is the median of 24 launches per compiler, including process startup. The [raw log](programs.jsonl) records nanoseconds and both output hashes. Positive changes mean a longer wait.

| Workload | Stock, ms | Scint, ms | Change |
|---|---:|---:|---:|
| ripgrep · alt | 49.62 | 51.84 | +4.5% |
| just · summary | 36.72 | 40.34 | +9.9% |
| just · dry-run | 37.81 | 40.46 | +7.0% |
| ripgrep · unicode | 94.48 | 102.72 | +8.7% |
| hexyl · hexdump | 10.96 | 11.93 | +8.9% |
| just · dump | 56.28 | 58.38 | +3.7% |
| ripgrep · literal | 37.80 | 41.54 | +9.9% |
| ripgrep · regex | 56.55 | 56.55 | +0.0% |
| just · list | 47.78 | 55.26 | +15.7% |

These short runs can pick up noise on a shared host. Treat small differences as estimates. The speed of a clean build tells you little about the speed of the resulting program.

### File size

We measured the files Cargo produced without an extra stripping step.

| Executable | Stock, MiB | Scint, MiB | Change |
|---|---:|---:|---:|
| hexyl | 0.954 | 1.582 | +65.8% |
| ripgrep | 5.611 | 6.905 | +23.1% |
| just | 5.428 | 9.074 | +67.2% |

## Compatibility checks

Both compilers passed the same **1,946 release tests** across five projects. The harness compared the sorted list of test names and their passing or ignored status for hexyl (7), ripgrep (958), just (650), bstr (46), pest (285). See [release-tests.jsonl](release-tests.jsonl). For ripgrep the run includes workspace library and binary tests except grep-pcre2. The other four use library tests. Each suite ran once per tool with a single test thread.

The [startup diagnostics test](../../scripts/test-early-start-errors.py) compared 91 cases with stock Rust. All 91 agreed. The same run checked a workspace across a cold build, an unchanged repeat, a failing edit and a repair. The [procedural macro tests](../../scripts/apple/receipts.py) checked that changes to source and environment invalidate reused results.

We also ran [two pairs on seven more projects](ecosystem.jsonl) on a separate runner. We checked that bstr and pest produced their libraries and compared the other programs’ help output. Across those seven projects, clean release builds ran **3.02× as fast** as stock, dev builds **1.82×** and checks **1.69×**. These two-round results carry no weight in the six-round comparison above.

| Project | Release, s | Dev, s | Check, s |
|---|---:|---:|---:|
| bstr | 2.74 / 0.81 (3.37×) | 1.46 / 0.77 (1.88×) | 1.45 / 0.56 (2.59×) |
| pest | 76.00 / 23.89 (3.18×) | 44.43 / 18.43 (2.41×) | 28.29 / 14.47 (1.95×) |
| hyperfine | 41.25 / 16.03 (2.57×) | 25.08 / 11.48 (2.18×) | 17.50 / 10.05 (1.74×) |
| StyLua | 69.98 / 21.36 (3.28×) | 35.45 / 20.23 (1.75×) | 22.07 / 13.60 (1.62×) |
| tokei | 57.14 / 23.92 (2.39×) | 33.37 / 22.69 (1.47×) | 28.12 / 19.14 (1.47×) |
| mdBook | 110.50 / 39.36 (2.81×) | 50.32 / 32.83 (1.53×) | 30.32 / 24.50 (1.24×) |
| dufs | 102.21 / 26.70 (3.83×) | 48.24 / 28.08 (1.72×) | 25.81 / 16.90 (1.53×) |

This is an early ARM64 preview. These checks cover specific crates and inputs. Unsupported inline assembly can still stop a build. Keep your usual toolchain for production and compare your own tests before relying on a result.

## Reproduce it

The [Apple Silicon workflow](../../.github/workflows/apple-silicon.yml) benchmarked [Scint dccc0f4](https://github.com/hridaya423/scint/commit/dccc0f4cee28d0c71ded25ddeb2fe0615c9a7599) on 2 January 2027. The main comparison ran on macOS with 3 logical CPUs and eight Cargo jobs. Both tools ran on that runner. The patched compiler reports `5f867dc8`. [Build metadata](build.json) includes its full ID, the source revision, and the checksums of the archive, file manifest and installer.

The hosted runner was busy. The one-minute load average recorded with each sample ranged from 7.8 to 74.5, with a median of 17.9. Load includes the benchmark itself. We kept every scheduled pair. See the [M4 Pro run](#a-second-look-on-an-m4-pro) for a second machine with a different job count.

The [harness](../../scripts/apple/compare.py) checks the [project revisions and lockfiles](../v0.1.0/projects.json). It pins hexyl separately and sets line tables for hexyl’s dev build and no debug information for its dependencies. Both tools use the same settings. We enabled `grammar-extras` on pest. We downloaded sources in advance, then timed whole `cargo +toolchain` commands with `--frozen -j8`. Each cold command started in a fresh home with a shared source registry, an empty build cache and an empty target directory. We left the operating system’s file cache alone. Stock went first in even-numbered rounds, starting at zero. Scint went first in odd-numbered rounds.

Build speed is the geometric mean of stock time divided by Scint time, using each project’s medians. The size and runtime changes use Scint divided by stock, then subtract one from the geometric mean. Each project or task has equal weight.

Check the published files from the repository root. Python 3.11 or later needs no extra packages.

```sh
python3 benchmarks/apple-silicon/verify.py
```

To repeat the smaller M4 Pro comparison, use `--projects hexyl ripgrep just --tasks release dev check --rounds 2 -j 2` with `scripts/apple/compare.py`.

To collect a fresh sample, install the [Mac preview](../../README.md#apple-silicon) and stock Rust 1.100.0. Run these commands on an idle Apple Silicon Mac with network access for the initial fetch.

```sh
toolchain=$(rustc +scint-0.1.0 --print sysroot)
out=$(mktemp -d)
python3 scripts/apple/compare.py "$toolchain" "$out/mac.jsonl" --samples "$out/apps"
python3 scripts/apple/programs.py "$out/apps" "$out/programs.jsonl"
python3 scripts/apple/compare.py "$toolchain" "$out/release-tests.jsonl" \
  --projects hexyl ripgrep just bstr pest --tasks lib-tests --rounds 1
for project in bstr pest hyperfine StyLua tokei mdBook dufs
do
  python3 scripts/apple/compare.py "$toolchain" "$out/$project.jsonl" \
    --projects "$project" --tasks check dev release --rounds 2 || exit 1
  cat "$out/$project.jsonl" >> "$out/ecosystem.jsonl"
done
```
