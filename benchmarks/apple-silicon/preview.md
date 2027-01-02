# Apple Silicon preview, 2 January 2027

If you installed Scint on a Mac before this update, rerun the [Mac installer](../../scripts/install-macos.sh). The first preview could make Apple’s linker abort while linking a Rust library. This build fixes that crash. The version still reads `0.1.0`, so check the compiler hash.

```sh
curl -fsSL https://github.com/hridaya423/scint/releases/download/v0.1.0/install-macos.sh | sh
rustc +scint-0.1.0 -vV
```

Look for `commit-hash: 5f867dc8e9e6df5bc94169a850308257bc334456`. Start with a fresh target directory to avoid mixing compiler artifacts.

```sh
CARGO_TARGET_DIR=target/scint-5f867dc8 cargo +scint-0.1.0 test
CARGO_TARGET_DIR=target/scint-5f867dc8 cargo +scint-0.1.0 build --release
```

Run plain `cargo` to use your usual toolchain again. Scint still uses rustc for Rust’s language rules and Cargo for the build. The Mac compiler emits ARM64 machine code and Mach-O object files directly. Apple’s linker produces the final executable.

## What changed

| Area | What you can expect |
|---|---|
| Linking | A library can contain machine code and an extra copy of its intermediate representation for link-time optimization. We now place the code first. That keeps the addresses in the unwind records aligned with the functions they describe. The old layout could crash Apple’s linker even with LTO off. |
| Calls and branches | A use in an unreachable block could give a live value a register that the allocator had never reserved. The compiler now uses a stack slot when it can’t prove the register is available. Jump tables follow the library’s own setting even when its caller uses the opposite setting. |
| Debugging | A folded arithmetic operation keeps its source location. Global variables in Mach-O debug information use their final object addresses. |
| Apple instructions | The backend keeps more loop inputs in registers, uses immediate comparisons where possible and emits fewer calls for short memory copies. It uses LSE atomics when the target enables them. The verifier checks NEON shift counts and vector widths. |
| Compiler work | Functions keep their fingerprints until a symbol they reference changes. The optimizer reuses facts across adjacent blocks and looks up instruction operand counts. Type caches reject obvious misses before reading the type itself. The first query-cache buckets each start at 1,024 entries and grow as needed. |
| Startup | The compiler skips unused dynamic libraries and locates its own installation through the Mach-O header. |

## What we checked

The [build and program results](README.md) cover ten projects. We timed each compiler on the same runner within a comparison. The three main projects and seven additional projects ran in separate jobs with different sample counts. We report them separately.

The [Apple workflow](https://github.com/hridaya423/scint/actions/runs/53265233363) also exercises the C calling convention, unwinding, vector instructions, atomics, procedural macro invalidation, diagnostics and failed builds followed by repairs. The [ARM64 tests](../../codegen/object/tests/arm64.rs) compare generated code with the interpreter, including memory writes and callback arguments.

On a physical M4 Pro we linked the [two-function test library](../../codegen/cases/shipped/switches.rs) with default settings and with LTO explicitly disabled. We also tested all six combinations of library jump tables on or off and caller LTO off, thin or fat. Each caller requested the opposite jump-table setting. All results matched stock Rust. The [test harness](../../scripts/apple/check.sh) inspects the generated instructions too.

The [installer test](../../scripts/test-macos-preview.sh) uses an isolated rustup home. It checks a clean install, a second run without a network connection and a conflict with another toolchain. It also builds a sample, runs its documentation test, introduces a type error and checks the repaired binary. Supply the original Mac archive as the second argument to test an upgrade, a changed manifest and a damaged download.

From the repository root, with the published Mac archive in your current directory, run the following command.

```sh
bash scripts/test-macos-preview.sh scint-0.1.0-aarch64-apple-darwin.tar.gz
```

## What’s still open

- **Runtime and size.** A shorter build can produce a larger or slower executable. Check the [individual workloads](README.md#running-the-programs), especially Unicode search and Just, before adopting the preview for a project.
- **Compatibility.** Some inline assembly remains unsupported. A successful build covers only the code paths, features and target settings you exercised. Keep stock Rust available for production.
- **Debug information.** Apple’s verifier can warn about an empty list of children in a debug entry. A separate fix passed local tests after we froze this build. It is outside this archive.
- **Scheduling.** Starting more work early helped hexyl but slowed Just on the same Mac. We left that policy out. We also held back experiments with branch layout, reuse across similar functions, metadata decoding and type normalization until they have end-to-end evidence.

For a discrepancy, [open an issue](https://github.com/hridaya423/scint/issues) with your Mac model, macOS version, both `rustc -vV` outputs, the command and the smallest reproducer you can share. A build failure, a wrong result and a performance regression each need different evidence. For a slowdown, include whether the target directory was empty and how many Cargo jobs ran.

## Verify or roll back

The [build record](build.json) pins the [source](https://github.com/hridaya423/scint/commit/dccc0f4cee28d0c71ded25ddeb2fe0615c9a7599), compiler, backend, archive, manifest and installer. The original `v0.1.0` tag and Linux downloads are unchanged. The Mac files have ad hoc signatures and no Apple notarization.

From a directory containing the [archive and checksum](https://github.com/hridaya423/scint/releases/tag/v0.1.0), check both the downloaded checksum and the digest pinned in the build record.

```sh
shasum -a 256 -c scint-0.1.0-aarch64-apple-darwin.tar.gz.sha256
shasum -a 256 scint-0.1.0-aarch64-apple-darwin.tar.gz
```

The new installer recognizes the original preview by its directory and manifest. It switches the rustup link only after it verifies the replacement. If another toolchain owns the name, inspect `rustup toolchain list -v` before proceeding.

To reproduce an issue with the earlier compiler after an upgrade, link its saved files under a separate, unused name. This leaves the current preview in place.

```sh
old="${XDG_DATA_HOME:-$HOME/.local/share}/scint/0.1.0-aarch64-apple-darwin-2f211a9a"
(cd "$old" && shasum -a 256 -s -c FILES.sha256) &&
  rustup toolchain link scint-before-update "$old/toolchain"
rustc +scint-before-update -vV
```
