"""Share one pinned native backend between the standalone rustc and rustdoc."""

import hashlib
from pathlib import Path
import re
import shutil

ROOT = Path(__file__).resolve().parents[2]


def generator(rust):
    source = ROOT / "codegen"
    digest = hashlib.sha256()
    for file in sorted(source.glob("*/src/**/*.rs"), key=Path.as_posix):
        digest.update(file.read_bytes())
    key = digest.hexdigest()[:16]
    pins = dict(line.split() for line in (ROOT / "toolchain/patches/v1/TREES").read_text().splitlines())
    if key != pins["codegen"]:
        raise SystemExit(f"Generator sources differ from TREES ({key})")
    dest = rust.parent / "in-tree"
    shutil.copytree(source, dest, ignore=shutil.ignore_patterns(".git", "target", "cases"))
    # The driver already depends on the backend. Link the same rlibs into both.
    lib = dest / "fill/src/lib.rs"
    body = lib.read_text().replace("extern crate rustc_driver;\n", "")
    deps = re.findall(r"^extern crate (rustc_\w+);", body, re.M)
    manifest = dest / "fill/Cargo.toml"
    text = manifest.read_text().replace('crate-type = ["dylib"]', 'crate-type = ["rlib"]')
    for name in deps:
        if name != "rustc_codegen_llvm":
            text += f'\n[dependencies.{name}]\npath = "../../rust/compiler/{name}"\n'
    manifest.write_text(text)
    # Scint's file-read classifier lives at the end of asm.rs in this pinned
    # revision. It depends only on the front end and rustc_codegen_ssa.
    asm = (rust / "compiler/rustc_codegen_llvm/src/asm.rs").read_text()
    shared = asm[asm.index("pub(crate) fn relink_inputs(") :]
    lib.with_name("relink.rs").write_text(
        """use rustc_ast::InlineAsmTemplatePiece;
use rustc_codegen_ssa::base::{MonoAsm, has_untracked_relink_inputs};
use rustc_hir::{self as hir, def_id::LOCAL_CRATE};
use rustc_middle::mir::{InlineAsmOperand, RelinkInputs, TerminatorKind};
use rustc_middle::ty::{self, Instance, Ty, TyCtxt};
use rustc_structures::{CrateType, NativeLibKind};
use rustc_target::spec::TargetTuple;
"""
        + shared
    )
    lib.write_text(body + "\nmod relink;\n")
    native = lib.with_name("native.rs")
    hook = "        partition(p);"
    if native.read_text().count(hook) != 1:
        raise SystemExit("Unexpected native provider setup")
    native.write_text(
        native.read_text().replace(
            hook, "        p.queries.ohm_relink_inputs = relink::relink_inputs;\n" + hook
        )
    )
    return key
