# Scint v0.1.0 on Apple Silicon

Across hexyl, ripgrep and Just on an Apple M1 (Virtual) runner, clean release builds ran **4.03× as fast** as stock Rust 1.100.0. Dev builds ran **1.66× as fast** and clean checks ran **1.47× as fast**.

The three executables used **55.0% more disk space**. Across nine tasks they took **11.8% more time** to run. All 432 timed launches matched stock on standard output and standard error.

[Open the charts](https://tryscint.dev/#apple-silicon) · [Download the preview](https://github.com/hridaya423/scint/releases/tag/v0.1.0) · [Inspect the run](https://github.com/hridaya423/scint/actions/runs/53220558243)

## Build time

Each cell shows **stock / Scint** in seconds, followed by the speed ratio. A ratio above 1 means you waited less with Scint. These are medians of six runs per tool.

| Project | Release, s | Dev, s | Check, s |
|---|---:|---:|---:|
| hexyl | 20.97 / 5.93 (3.54×) | 8.30 / 5.45 (1.52×) | 6.17 / 4.19 (1.47×) |
| ripgrep | 39.10 / 11.16 (3.50×) | 15.15 / 8.53 (1.78×) | 8.58 / 5.92 (1.45×) |
| just | 124.76 / 23.64 (5.28×) | 35.99 / 21.37 (1.68×) | 22.49 / 15.16 (1.48×) |

The [command log](mac.jsonl) includes every timed command. We used the same three projects as the [WSL 2 run](../2026-12-31#wsl-2). Compare each tool with stock on its own machine. The Linux suite uses nine projects and different hardware.

### Back at the terminal

| Command | Project | Stock, ms | Scint, ms | Speed ratio |
|---|---|---:|---:|---:|
| Repeat dev build | hexyl | 89.72 | 83.38 | 1.08× |
| Repeat dev build | ripgrep | 78.87 | 81.36 | 0.97× |
| Repeat dev build | just | 220.43 | 217.77 | 1.01× |
| Check after a dev build | hexyl | 3,347.59 | 234.59 | 14.27× |
| Check after a dev build | ripgrep | 6,697.06 | 75.73 | 88.43× |
| Check after a dev build | just | 16,691.53 | 2,151.89 | 7.76× |
| Repeat check | hexyl | 71.45 | 65.83 | 1.09× |
| Repeat check | ripgrep | 86.20 | 73.24 | 1.18× |
| Repeat check | just | 149.00 | 178.08 | 0.84× |
| Report a type error | hexyl | 241.67 | 234.67 | 1.03× |
| Report a type error | ripgrep | 628.87 | 702.95 | 0.89× |
| Report a type error | just | 2,466.74 | 2,478.22 | 1.00× |
| Check after repair | hexyl | 364.20 | 228.14 | 1.60× |
| Check after repair | ripgrep | 641.16 | 598.70 | 1.07× |
| Check after repair | just | 2,397.17 | 1,920.65 | 1.25× |
| Run tests from scratch | hexyl | 12,398.73 | 8,493.57 | 1.46× |
| Repeat tests | hexyl | 253.83 | 195.86 | 1.30× |

Both tools passed 50 tests on each hexyl test run. An unchanged command uses the same directory as the one immediately before it. The check after a dev build follows the first two builds. We also introduced a type error, checked for Cargo exit code 101 and Rust error E0308 at the inserted line, restored the source and checked again.

## Running the programs

We kept the release executables from the first pair. The [program harness](../../scripts/apple/programs.py) warms each task once, then shuffles tasks and tool order with a fixed seed. Every pair runs again in reverse. Each row is the median of 24 launches per compiler, including process startup. The [raw log](programs.jsonl) records nanoseconds and both output hashes. Positive changes mean a longer wait.

| Workload | Stock, ms | Scint, ms | Change |
|---|---:|---:|---:|
| ripgrep · alt | 53.13 | 63.96 | +20.4% |
| just · summary | 37.45 | 40.70 | +8.7% |
| just · dry-run | 38.46 | 42.09 | +9.4% |
| ripgrep · unicode | 102.36 | 112.61 | +10.0% |
| hexyl · hexdump | 10.50 | 12.20 | +16.1% |
| just · dump | 52.30 | 59.35 | +13.5% |
| ripgrep · literal | 39.13 | 43.77 | +11.9% |
| ripgrep · regex | 58.29 | 61.17 | +4.9% |
| just · list | 49.05 | 54.77 | +11.7% |

These short runs can pick up noise on a shared host. Treat small differences as estimates. The speed of a clean build tells you little about the speed of the resulting program.

### File size

We measured the files Cargo produced without an extra stripping step.

| Executable | Stock, MiB | Scint, MiB | Change |
|---|---:|---:|---:|
| hexyl | 0.954 | 1.629 | +70.7% |
| ripgrep | 5.611 | 7.094 | +26.4% |
| just | 5.428 | 9.358 | +72.4% |

## Compatibility checks

Both compilers passed the same **1,946 release tests** across five projects. The harness compared the sorted list of test names and their passing or ignored status for hexyl (7), ripgrep (958), just (650), bstr (46), pest (285). See [release-tests.jsonl](release-tests.jsonl). For ripgrep the run includes workspace library and binary tests except grep-pcre2. The other four use library tests. Each suite ran once per tool with a single test thread.

We also ran [two pairs on seven more projects](ecosystem.jsonl) on a separate runner. We checked that bstr and pest produced their libraries and compared the other programs’ help output. These samples exercise more of the ecosystem. They carry no weight in the three-project result above.

| Project | Release, s | Dev, s | Check, s |
|---|---:|---:|---:|
| bstr | 1.32 / 0.52 (2.53×) | 0.86 / 0.43 (1.98×) | 0.86 / 0.31 (2.73×) |
| pest | 49.61 / 17.88 (2.77×) | 23.18 / 14.45 (1.60×) | 20.71 / 10.67 (1.94×) |
| hyperfine | 29.88 / 9.76 (3.06×) | 16.03 / 7.76 (2.07×) | 12.94 / 6.79 (1.91×) |
| StyLua | 47.70 / 14.15 (3.37×) | 22.66 / 12.41 (1.83×) | 16.73 / 7.76 (2.16×) |
| tokei | 38.75 / 16.36 (2.37×) | 22.27 / 13.64 (1.63×) | 20.09 / 12.67 (1.59×) |
| mdBook | 70.97 / 22.33 (3.18×) | 32.13 / 19.61 (1.64×) | 22.69 / 15.26 (1.49×) |
| dufs | 60.48 / 17.87 (3.39×) | 28.98 / 15.42 (1.88×) | 18.56 / 12.59 (1.47×) |

This is an early ARM64 preview. These checks cover specific crates and inputs. Unsupported inline assembly can still stop a build. Keep your usual toolchain for production and compare your own tests before relying on a result.

## Reproduce it

The [Apple Silicon workflow](../../.github/workflows/apple-silicon.yml) benchmarked [Scint 3866416](https://github.com/hridaya423/scint/commit/38664167d715d2cd8bec5928daa8a8accefe6bf2) on 2 January 2027. The main comparison ran on macOS with 3 logical CPUs and eight Cargo jobs. Both tools ran on that runner. The patched compiler reports `2f211a9a`. [Build metadata](build.json) includes its full ID, the source revision, and the checksums of the archive, file manifest and installer.

The timing run finished and saved its samples. A later workspace test expected the local incremental build setting on a CI runner. Cargo turns that setting off on CI. We fixed the test to cover both environments and [reran the workspace and diagnostic checks](https://github.com/hridaya423/scint/actions/runs/53225605185) after verifying the checksums of both original archives. All 91 diagnostic cases matched stock.

The [harness](../../scripts/apple/compare.py) checks the [project revisions and lockfiles](../v0.1.0/projects.json). It pins hexyl separately and sets line tables for hexyl’s dev build and no debug information for its dependencies. Both tools use the same settings. We enabled `grammar-extras` on pest. We downloaded sources in advance, then timed whole `cargo +toolchain` commands with `--frozen -j8`. Each cold command started in a fresh home with a shared source registry, an empty build cache and an empty target directory. We left the operating system’s file cache alone. Stock went first in even-numbered rounds, starting at zero. Scint went first in odd-numbered rounds.

Build speed is the geometric mean of stock time divided by Scint time, using each project’s medians. The size and runtime changes use Scint divided by stock, then subtract one from the geometric mean. Each project or task has equal weight.

Check the published files from the repository root. Python 3.11 or later needs no extra packages.

```sh
python3 benchmarks/apple-silicon/verify.py
```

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
