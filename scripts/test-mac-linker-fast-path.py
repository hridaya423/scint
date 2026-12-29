#!/usr/bin/env python3
"""Validate the macOS linker fast-path patch and its guard logic without rebuilding rustc.

The patch is applied to the pinned pre-image files under scripts/fixtures/mac-link,
which are the files produced by toolchain/patches/v1/rustc.patch for the three
files the macOS patch touches. The resulting blob hashes are checked against the
index lines in the patch. On macOS the standalone guard harness in
scripts/mac-linker-guards.rs is compiled and run to exercise the guarded clang,
SDK and default-library dedup decisions and every fallback path.
"""
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PATCH = ROOT / "toolchain/patches/v1/rustc-macos.patch"
APFS_PATCH = ROOT / "toolchain/patches/v1/native/rustc-apfs.patch"
TREES = ROOT / "toolchain/patches/v1/TREES"
FIXTURES = ROOT / "scripts/fixtures/mac-link"
GUARDS_RS = ROOT / "scripts/mac-linker-guards.rs"

EXPECTED_FILES = {
    "compiler/rustc_codegen_ssa/src/back/command.rs",
    "compiler/rustc_codegen_ssa/src/back/link.rs",
    "src/librustdoc/doctest/cache.rs",
}


def patch_files(text):
    files = [m.group(2) for m in re.finditer(r"^diff --git a/(.*?) b/(.*?)\s*$", text, re.M)]
    if not files:
        files = [m.group(2) for m in re.finditer(r"^--- a/(.*?)\n\+\+\+ b/(.*?)\s*$", text, re.M)]
    return files


def patch_index_hashes(text):
    hashes = {}
    for section in re.split(r"(?=^diff --git )", text, flags=re.M):
        match = re.match(r"diff --git a/(.*?) b/(.*?)\s*$", section, re.M)
        if not match:
            continue
        index = re.search(r"^index ([0-9a-f]+)\.\.([0-9a-f]+)", section, re.M)
        if index:
            hashes[match.group(2)] = (index.group(1), index.group(2))
    return hashes


def git_hash_object(path):
    return subprocess.check_output(["git", "hash-object", str(path)], text=True).strip()


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def check_patch():
    text = PATCH.read_text()
    files = patch_files(text)
    require(set(files) == EXPECTED_FILES, f"unexpected patch files: {sorted(set(files))}")
    require(len(files) == len(EXPECTED_FILES), "duplicate file sections in rustc-macos.patch")

    apfs_files = set(patch_files(APFS_PATCH.read_text()))
    overlap = set(files) & apfs_files
    require(not overlap, f"rustc-macos.patch overlaps rustc-apfs.patch: {sorted(overlap)}")

    for symbol in (
        "fast_apple_cc_program",
        "fast_apple_sdk_root",
        "apple_sdk_version",
        "dir_may_shadow_apple_system_lib",
        "apple_system_lib_exec_args",
        "maybe_dedup_apple_system_libs",
        "set_exec_program",
        "set_exec_args",
        "command_for_exec",
    ):
        require(symbol in text, f"rustc-macos.patch is missing {symbol}")
    require("+        u32::from(mask)" in text, "doctest umask change is missing")

    index_hashes = patch_index_hashes(text)
    require(set(index_hashes) == EXPECTED_FILES, "missing index lines in rustc-macos.patch")

    with tempfile.TemporaryDirectory(prefix="scint-mac-link-") as tmp:
        tmp = Path(tmp)
        for rel in sorted(EXPECTED_FILES):
            source = FIXTURES / rel
            require(source.is_file(), f"missing fixture {source}")
            destination = tmp / rel
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, destination)
            pre, _ = index_hashes[rel]
            actual = git_hash_object(destination)
            require(
                actual.startswith(pre),
                f"fixture {rel} is {actual}, patch expects pre-image {pre}",
            )

        subprocess.run(["git", "apply", "--check", str(PATCH)], cwd=tmp, check=True)
        subprocess.run(["git", "apply", str(PATCH)], cwd=tmp, check=True)

        for rel in sorted(EXPECTED_FILES):
            _, post = index_hashes[rel]
            actual = git_hash_object(tmp / rel)
            require(
                actual.startswith(post),
                f"patched {rel} is {actual}, patch expects post-image {post}",
            )

        command_rs = (tmp / "compiler/rustc_codegen_ssa/src/back/command.rs").read_text()
        link_rs = (tmp / "compiler/rustc_codegen_ssa/src/back/link.rs").read_text()
        cache_rs = (tmp / "src/librustdoc/doctest/cache.rs").read_text()

        require("exec_program: Option<OsString>" in command_rs, "missing hidden exec program")
        require("exec_args: Option<Vec<OsString>>" in command_rs, "missing hidden exec args")
        require(
            "self.command_with_program(None, None)" in command_rs,
            "visible command must ignore hidden exec program/args",
        )
        require(
            "self.command_with_program(self.exec_program.as_deref(), self.exec_args.as_deref())"
            in command_rs,
            "command_for_exec must use hidden exec program/args",
        )
        require(
            "ret.args(exec_args.unwrap_or(&self.args));" in command_rs,
            "hidden exec args must not replace visible args",
        )
        require(
            "pub(crate) fn take_args(&mut self) -> Vec<OsString> {\n        self.exec_args = None;"
            in command_rs,
            "take_args must clear hidden exec args for response-file fallback",
        )
        require("pub(crate) fn get_env(&self, key: &OsStr) -> Option<&OsStr>" in command_rs,
                "missing Command::get_env")

        require("fn fast_apple_cc_program(" in link_rs, "missing fast_apple_cc_program")
        require("fn fast_apple_sdk_root(" in link_rs, "missing fast_apple_sdk_root")
        require("fn maybe_dedup_apple_system_libs(" in link_rs,
                "missing maybe_dedup_apple_system_libs")
        require(
            "if let Some(fast_apple_cc) = fast_apple_cc_program(sess, &cmd, &linker_path, flavor)"
            in link_rs,
            "fast_apple_cc_program call site is missing",
        )
        require(
            "cmd.set_exec_program(fast_apple_cc.into_os_string());" in link_rs,
            "cc fast path must only set the hidden exec program",
        )
        require(
            "if let Some(sdkroot) = fast_apple_sdk_root(sess)" in link_rs,
            "fast_apple_sdk_root call site is missing",
        )
        require(
            link_rs.index("if let Some(sdkroot) = fast_apple_sdk_root(sess)")
            < link_rs.index("apple::get_sdk_root(sess)"),
            "fast_apple_sdk_root must run before the stock xcrun fallback",
        )
        require(
            "maybe_dedup_apple_system_libs(cmd, sess, flavor, crate_type);" in link_rs,
            "dedup call site is missing",
        )
        require(
            "command.set_exec_args(exec_args);" in link_rs,
            "dedup must only set hidden exec args",
        )
        dedup_start = link_rs.index("fn maybe_dedup_apple_system_libs(")
        dedup_end = link_rs.index("\n#[cfg(not(target_os = \"macos\"))]\nfn maybe_dedup_apple_system_libs(",
                                  dedup_start)
        dedup_body = link_rs[dedup_start:dedup_end]
        require("set_exec_args" in dedup_body, "dedup does not set hidden exec args")
        require("set_exec_program" not in dedup_body, "dedup must not change the program")
        require("take_args" not in dedup_body, "dedup must not consume visible args")
        require("sess.crt_static(Some(crate_type))" in dedup_body,
                "dedup must reject crt-static")
        require("!sess.opts.cg.link_args.is_empty()" in dedup_body,
                "dedup must reject explicit link args")
        require("env::var_os(\"TOOLCHAINS\").is_some()" in dedup_body,
                "dedup must reject TOOLCHAINS")
        require("env::var_os(\"SDKROOT\").is_some()" in link_rs,
                "SDK fast path must reject explicit SDKROOT")
        require("u32::from(mask)" in cache_rs, "patched doctest umask change is missing")

        rustc = find_rustc(required=False)
        if rustc is not None:
            env = dict(os.environ, RUSTC_BOOTSTRAP="1")
            for rel in (
                "compiler/rustc_codegen_ssa/src/back/command.rs",
                "compiler/rustc_codegen_ssa/src/back/link.rs",
            ):
                subprocess.run(
                    [*rustc, "--edition=2024", "-Zunpretty=ast-tree", str(tmp / rel)],
                    check=True,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                    env=env,
                )
            print("PASS patched Rust files parse with rustc -Zunpretty=ast-tree")

    trees = dict(line.split() for line in TREES.read_text().splitlines() if line.strip())
    require("rustc-macos-loader" in trees, "TREES is missing rustc-macos-loader")
    require(re.fullmatch(r"[0-9a-f]{40}", trees["rustc-macos-loader"]),
            "rustc-macos-loader is not a full tree hash")
    print(f"PASS rustc-macos.patch applies to pinned pre-images and keeps visible command unchanged")
    print(f"  rustc-macos-loader {trees['rustc-macos-loader']}")


def find_rustc(required=True):
    for candidate in (["rustc", "+1.100.0"], ["rustc"]):
        try:
            subprocess.run(
                [*candidate, "-V"],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            return candidate
        except (OSError, subprocess.CalledProcessError):
            continue
    if required:
        raise RuntimeError("rustc not found")
    return None


def check_guards():
    if platform.system() != "Darwin":
        print("SKIP guard harness requires macOS")
        return
    rustc = find_rustc()
    with tempfile.TemporaryDirectory(prefix="scint-mac-guards-") as tmp:
        exe = Path(tmp) / "mac-linker-guards"
        subprocess.run(
            [*rustc, "--edition=2021", str(GUARDS_RS), "-o", str(exe)],
            check=True,
        )
        result = subprocess.run([str(exe)], check=True, text=True, capture_output=True)
        print(result.stdout, end="")
        if result.stderr:
            print(result.stderr, end="", file=sys.stderr)
        require("ALL GUARD CHECKS PASSED" in result.stdout,
                "guard harness did not report success")


def main():
    check_patch()
    check_guards()
    print("PASS mac linker fast-path checks")


if __name__ == "__main__":
    main()
