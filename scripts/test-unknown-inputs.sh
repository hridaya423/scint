#!/bin/bash
# An input that nobody declared changes: a file read by a build script, a macro, the assembler or
# the linker, or a tool that one of them runs. The result must be at least as fresh as stock's.
# Usage: test-unknown-inputs.sh TOOLCHAIN [CASE...]    STOCK=1.100.0  JOBS=8  VERBOSE=1  PROFILES="dev release lto-fat lto-thin"
set -euo pipefail
# Cargo neither stores nor restores a unit it compiles incrementally, so dev cases need this.
export CARGO_INCREMENTAL=0
toolchain=${1:?usage: $0 TOOLCHAIN [CASE...]}
shift
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-unknown.XXXXXX")
trap 'rm -rf "$work" 2>/dev/null || { sleep 2; rm -rf "$work"; }' EXIT
# Says which programs really run. The compiler itself is in librustc_driver, bin/rustc only starts it.
identify() {
    local root file
    for name; do
        root=$(rustc "+$name" --print sysroot)
        echo "$name: $(rustc "+$name" -V), $(cargo "+$name" -V), in $(realpath "$root")"
        for file in "$root"/bin/cargo "$root"/bin/rustc "$root"/lib/librustc_driver-*; do
            [ ! -f "$file" ] || echo "  $(sha256sum "$file" | cut -c1-16) ${file##*/}"
        done
    done
}
identify "${STOCK:-1.100.0}" "$toolchain"
python3 -I - "$work" "${STOCK:-1.100.0}" "$toolchain" "${JOBS:-8}" "${VERBOSE:-0}" "${PROFILES:-dev release lto-fat lto-thin}" "$@" <<'PYTHON'
import concurrent.futures, os, pathlib, shutil, subprocess, sys, time, traceback
work, stock, ours, jobs, verbose, profiles, *wanted = sys.argv[1:]
work = pathlib.Path(work)

def run(*args, **options):
    done = subprocess.run([str(a) for a in args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True, timeout=300, **options)
    if done.returncode:
        raise RuntimeError(f"{args[0]} {args[1:4]} exits {done.returncode}\n{done.stdout[-1500:]}")
    return done.stdout

class Project:
    """A program that prints 1 or 2, taken from a file in `ext`, outside the package."""
    def __init__(self, base, toolchain, profile):
        self.toolchain, self.release = toolchain, profile != "dev"
        self.app, self.ext = base / "app", base / "ext"
        self.ext.mkdir(parents=True)
        (self.ext / "bin").mkdir()
        self.write("Cargo.toml", '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n')
        self.write("src/main.rs", 'fn main(){println!("{}",env!("VAL"))}\n')
        self.env = {**os.environ, "CARGO_HOME": str(base / "home"), "CARGO_NET_OFFLINE": "true",
                    "PATH": f"{self.ext}/bin:{os.environ['PATH']}"}
        self.env.pop("CARGO_TARGET_DIR", None)
        if profile.startswith("lto"):
            self.env.update(CARGO_PROFILE_RELEASE_LTO=profile[4:], CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1")
        (base / "home").mkdir()

    def write(self, name, text, mode=None):
        path = self.app / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        if mode:
            path.chmod(mode)

    def build(self):
        run("cargo", f"+{self.toolchain}", "build", *(["--release"] if self.release else []), cwd=self.app, env=self.env)
        return run(self.app / "target" / ("release" if self.release else "debug") / "app").strip()

    def dependency(self, name, lib, manifest="", build=None):
        self.write(f"{name}/Cargo.toml", f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n{manifest}')
        self.write(f"{name}/src/lib.rs", lib)
        if build:
            self.write(f"{name}/build.rs", build)
        with open(self.app / "Cargo.toml", "a") as file:
            if "[dependencies]" not in (self.app / "Cargo.toml").read_text():
                file.write("[dependencies]\n")
            file.write(f'{name}={{path="{name}"}}\n')

    def script(self, path, text):
        # A new file, because a running one cannot be written.
        new = path.with_name(path.name + ".new")
        new.write_text("#!/bin/sh\n" + text)
        new.chmod(0o755)
        new.rename(path)

    def native(self, value, kind):
        """`value()` as an object, archive or shared library."""
        source, obj = self.ext / "value.c", self.ext / "value.o"
        source.write_text(f"int value(void) {{ return {value}; }}\n")
        run("cc", "-fPIC", "-c", source, "-o", obj)
        if kind == "archive":
            (self.ext / "libvalue.a").unlink(missing_ok=True)
            run("ar", "crs", self.ext / "libvalue.a", obj)
        if kind == "shared":
            run("cc", "-shared", obj, "-o", self.ext / "libvalue.so")

NATIVE_MAIN = 'extern "C"{fn value()->i32;} fn main(){println!("{}",unsafe{value()})}\n'
READ = 'std::fs::read_to_string("{}").unwrap().trim()'

# Each case prepares a project and returns the function that sets the undeclared input.
def text_file(p, name="value.txt"):
    return lambda value: (p.ext / name).write_text(f"{value}\n")

def build_script_file(p):
    p.write("build.rs", 'fn main(){println!("cargo:rustc-env=VAL={}",%s)}' % READ.format(p.ext / "value.txt"))
    return text_file(p)

def build_script_file_with_rerun(p):
    """It declares something else, so Cargo no longer watches the package."""
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-env=VAL={}",%s)}'
            % READ.format(p.ext / "value.txt"))
    return text_file(p)

def build_script_package_file(p):
    p.write("build.rs", 'fn main(){println!("cargo:rustc-env=VAL={}",%s)}' % READ.format("value.txt"))
    return lambda value: p.write("value.txt", f"{value}\n")

def build_script_generates(p):
    p.write("build.rs", 'fn main(){let o=std::env::var("OUT_DIR").unwrap();println!("cargo:rerun-if-changed=build.rs");'
            'std::fs::write(format!("{o}/g.rs"),format!("const V:&str=\\"{}\\";",%s)).unwrap()}' % READ.format(p.ext / "value.txt"))
    p.write("src/main.rs", 'include!(concat!(env!("OUT_DIR"),"/g.rs"));fn main(){println!("{V}")}')
    return text_file(p)

def build_script_variable(p):
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-env=VAL={}",std::env::var("SOME_VALUE").unwrap())}')
    return lambda value: p.env.update(SOME_VALUE=str(value))

def tool_in_path(p):
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");let o=std::process::Command::new("mytool").output().unwrap();'
            'println!("cargo:rustc-env=VAL={}",String::from_utf8(o.stdout).unwrap().trim())}')
    return lambda value: p.script(p.ext / "bin/mytool", f"echo {value}\n")

def tool_order_in_path(p):
    tool_in_path(p)
    p.script(p.ext / "bin/mytool", "echo 1\n")
    (p.ext / "first").mkdir()
    def change(value):
        (p.ext / "first/mytool").unlink(missing_ok=True)
        p.env["PATH"] = f"{p.ext}/first:{p.ext}/bin:{os.environ['PATH']}"
        if value == 2:
            p.script(p.ext / "first/mytool", "echo 2\n")
    return change

def macro_using(p, code):
    p.dependency("mac", "extern crate proc_macro;use proc_macro::TokenStream;"
                 "#[proc_macro] pub fn value(_:TokenStream)->TokenStream{let v={%s};format!(\"{:?}\",v).parse().unwrap()}" % code,
                 "[lib]\nproc-macro=true\n")
    # In a library too: a dependency has other rules than the program.
    p.dependency("user", "pub const V:&str=mac::value!();", '[dependencies]\nmac={path="../mac"}\n')
    p.write("src/main.rs", 'fn main(){let own=mac::value!();assert_eq!(own,user::V,"program and library disagree");println!("{own}")}')

def macro_file(p):
    macro_using(p, READ.format(p.ext / "value.txt") + ".to_string()")
    return text_file(p)

def macro_directory(p):
    (p.ext / "list").mkdir()
    macro_using(p, 'std::fs::read_dir("%s").unwrap().count().to_string()' % (p.ext / "list"))
    def change(value):
        for name in ("a", "b"):
            (p.ext / "list" / name).unlink(missing_ok=True)
        for name in ("a", "b")[:value]:
            (p.ext / "list" / name).write_text("")
    return change

def macro_missing_file(p):
    macro_using(p, 'if std::path::Path::new("%s").exists(){"2"}else{"1"}.to_string()' % (p.ext / "flag"))
    return lambda value: (p.ext / "flag").write_text("") if value == 2 else (p.ext / "flag").unlink(missing_ok=True)

def macro_process(p):
    macro_using(p, 'let o=std::process::Command::new("mytool").output().unwrap();String::from_utf8(o.stdout).unwrap().trim().to_string()')
    return lambda value: p.script(p.ext / "bin/mytool", f"echo {value}\n")

def macro_variable(p):
    macro_using(p, 'std::env::var("SOME_VALUE").unwrap()')
    return lambda value: p.env.update(SOME_VALUE=str(value))

def include_by_variable(p):
    p.env["DATA_DIR"] = str(p.ext)
    p.write("src/main.rs", 'fn main(){println!("{}",include_bytes!(concat!(env!("DATA_DIR"),"/value.txt"))[0] as char)}')
    return text_file(p)

def include_other_directory(p):
    for value in (1, 2):
        (p.ext / str(value)).mkdir()
        (p.ext / str(value) / "value.txt").write_text(f"{value}")
    p.write("src/main.rs", 'fn main(){println!("{}",include_bytes!(concat!(env!("DATA_DIR"),"/value.txt"))[0] as char)}')
    return lambda value: p.env.update(DATA_DIR=str(p.ext / str(value)))

def assembler(p, line, name="blob"):
    p.dependency("dep", 'core::arch::global_asm!(".pushsection .rodata",".globl BYTES","BYTES:",%s,".popsection");'
                 'extern "C"{static BYTES:u8;} #[inline] pub fn get()->char{unsafe{*std::ptr::addr_of!(BYTES) as char}}' % line)
    p.write("src/main.rs", 'fn main(){println!("{}",dep::get())}')

def asm_incbin(p):
    assembler(p, r'".incbin \"%s\""' % (p.ext / "blob"))
    return text_file(p, "blob")

def asm_include(p):
    assembler(p, r'".include \"%s\""' % (p.ext / "blob"))
    return lambda value: (p.ext / "blob").write_text(f".byte {48 + value}\n")

def asm_macro(p):
    assembler(p, r'"take"')
    lib = p.app / "dep/src/lib.rs"
    lib.write_text(r'core::arch::global_asm!(".macro take",".incbin \"%s\"",".endm");' % (p.ext / "blob") + "\n" + lib.read_text())
    return text_file(p, "blob")

def asm_same_line(p):
    assembler(p, r'".p2align 0; .incbin \"%s\""' % (p.ext / "blob"))
    return text_file(p, "blob")

def asm_after_prefix(p):
    # LLVM reads another statement after this prefix, which itself is one byte.
    assembler(p, r'".byte 0", "data16 .incbin \"%s\""' % (p.ext / "blob"))
    lib = p.app / "dep/src/lib.rs"
    lib.write_text(lib.read_text().replace("*std::ptr::addr_of!(BYTES)", "*std::ptr::addr_of!(BYTES).add(2)"))
    return text_file(p, "blob")

def asm_inline(p):
    p.dependency("dep", r'''#[inline] pub fn get()->char{let v:u64;unsafe{core::arch::asm!("lea {0}, [rip + 2f]", ".pushsection .rodata", "2: .incbin \"%s\"", ".popsection", out(reg) v);*(v as *const u8) as char}}''' % (p.ext / "blob"))
    p.write("src/main.rs", 'fn main(){println!("{}",dep::get())}')
    return text_file(p, "blob")

def native_archive(p):
    p.write("src/main.rs", NATIVE_MAIN)
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s");println!("cargo:rustc-link-lib=static=value")}' % p.ext)
    return lambda value: p.native(value, "archive")

def native_archive_in_library(p):
    p.dependency("nat", 'extern "C"{fn value()->i32;} pub fn get()->i32{unsafe{value()}}',
                 build='fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s");println!("cargo:rustc-link-lib=static=value")}' % p.ext)
    p.write("src/main.rs", 'fn main(){println!("{}",nat::get())}')
    return lambda value: p.native(value, "archive")

def native_archive_from_flags(p):
    p.write("src/main.rs", '#[link(name="value",kind="static")] ' + NATIVE_MAIN)
    p.write(".cargo/config.toml", f'[build]\nrustflags=["-Lnative={p.ext}"]\n')
    return lambda value: p.native(value, "archive")

def native_archive_by_path(p):
    p.dependency("nat", '#[link(name="%s/libvalue.a",kind="static",modifiers="+verbatim")] extern "C"{fn value()->i32;} pub fn get()->i32{unsafe{value()}}' % p.ext,
                 # rustc looks for a path only while it goes through a search directory.
                 build='fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s/bin")}' % p.ext)
    p.write("src/main.rs", 'fn main(){println!("{}",nat::get())}')
    return lambda value: p.native(value, "archive")

def written_by_macro(p, name, modifiers):
    """The attribute comes from a macro, so the library's own sources do not show it.
    The search directory itself never changes, because Cargo looks at the files right in it."""
    p.dependency("mac", '#[macro_export] macro_rules! library{()=>{#[link(name="%s",kind="static",modifiers="+verbatim%s")] extern "C"{fn value()->i32;}}}' % (name, modifiers))
    p.dependency("nat", 'mac::library!(); pub fn get()->i32{unsafe{value()}}', '[dependencies]\nmac={path="../mac"}\n',
                 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s/bin")}' % p.ext)
    p.write("src/main.rs", 'fn main(){println!("{}",nat::get())}')

def native_archive_by_path_from_macro(p):
    written_by_macro(p, f"{p.ext}/libvalue.a", "")
    return lambda value: p.native(value, "archive")

def native_archive_by_path_from_registry_macro(p):
    """The macro belongs to a crate from a registry, whose sources Cargo never checks again."""
    written_by_macro(p, f"{p.ext}/libvalue.a", "")
    (p.app / "mac").rename(p.ext / "registry-mac")
    (p.ext / "registry").mkdir()
    (p.ext / "registry-mac").rename(p.ext / "registry/mac-0.1.0")
    (p.ext / "registry/mac-0.1.0/.cargo-checksum.json").write_text('{"files":{},"package":"%s"}' % ("0" * 64))
    p.write(".cargo/config.toml", f'[source.crates-io]\nreplace-with="local"\n[source.local]\ndirectory="{p.ext}/registry"\n')
    for name in ("Cargo.toml", "nat/Cargo.toml"):
        text = (p.app / name).read_text()
        p.write(name, text.replace('mac={path="mac"}\n', "").replace('mac={path="../mac"}', 'mac="0.1.0"'))
    return lambda value: p.native(value, "archive")

def native_archive_in_subdirectory(p, modifiers=""):
    (p.ext / "bin/sub").mkdir()
    written_by_macro(p, "sub/libvalue.a", modifiers)
    def change(value):
        p.native(value, "archive")
        (p.ext / "libvalue.a").replace(p.ext / "bin/sub/libvalue.a")
    return change

def native_archive_in_subdirectory_at_link(p):
    """The library's own rlib has no copy, so only the program's link reads the file."""
    return native_archive_in_subdirectory(p, ",-bundle")

def native_archive_by_path_included(p):
    native_archive_by_path(p)
    lib = p.app / "nat/src/lib.rs"
    text = lib.read_text()
    p.write("nat/src/link.inc", text[:text.index("}") + 1])
    lib.write_text('include!("link.inc");' + text[text.index("}") + 1:])
    return lambda value: p.native(value, "archive")

def native_archive_by_path_generated(p):
    text = '#[link(name=\\"%s/libvalue.a\\",kind=\\"static\\",modifiers=\\"+verb{}\\")] extern \\"C\\"{{fn value()->i32;}}' % p.ext
    p.dependency("nat", 'include!(concat!(env!("OUT_DIR"),"/link.rs")); pub fn get()->i32{unsafe{value()}}',
                 build='fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s/bin");'
                       'std::fs::write(std::env::var("OUT_DIR").unwrap()+"/link.rs",format!("%s","atim")).unwrap()}' % (p.ext, text))
    p.write("src/main.rs", 'fn main(){println!("{}",nat::get())}')
    return lambda value: p.native(value, "archive")

def by_path(p, name, kind="static", modifiers="+verbatim", search=None, levels=1, there="libvalue.a"):
    """A library that `#[link]` names with a path. `there` is where the file really is.
    Without `search` only the linker knows a directory, so rustc cannot look the file up. The linker
    joins even an absolute path to a search directory, so it needs one that ends up at the root."""
    if not search:
        p.write(".cargo/config.toml", '[build]\nrustflags=["-Clink-arg=-L%s"]\n' % ("/" if name.startswith("/") else p.ext))
    link = '#[link(name="%s",kind="%s"%s)] extern "C"{fn value()->i32;} pub fn get()->i32{unsafe{value()}}' % (
        name, kind, f',modifiers="{modifiers}"' if modifiers else "")
    build = 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s")}' % search if search else None
    p.dependency("nat", link, build=build)
    for level in range(1, levels):
        p.dependency(f"up{level}", "pub use %s::get;" % (f"up{level - 1}" if level > 1 else "nat"),
                     '[dependencies]\n%s={path="../%s"}\n' % ((f"up{level - 1}" if level > 1 else "nat",) * 2))
    last = f"up{levels - 1}" if levels > 1 else "nat"
    manifest = (p.app / "Cargo.toml").read_text()
    p.write("Cargo.toml", manifest[:manifest.index("[dependencies]")] + '[dependencies]\n%s={path="%s"}\n' % (last, last))
    p.write("src/main.rs", 'fn main(){println!("{}",%s::get())}' % last)
    (p.ext / there).parent.mkdir(parents=True, exist_ok=True)
    def change(value):
        p.native(value, "archive" if kind == "static" else "shared")
        made = p.ext / ("libvalue.a" if kind == "static" else "libvalue.so")
        if made != p.ext / there:
            made.replace(p.ext / there)
    return change

def path_absolute_bundled(p): return by_path(p, f"{p.ext}/libvalue.a", search="/")
def path_absolute_at_link(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle")
def path_absolute_with_search(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle", search="/")
def path_relative(p): return by_path(p, "sub/libvalue.a", modifiers="+verbatim,-bundle", search=p.ext, there="sub/libvalue.a")
def path_relative_link_argument(p): return by_path(p, "sub/libvalue.a", modifiers="+verbatim,-bundle", there="sub/libvalue.a")
def path_relative_not_verbatim(p): return by_path(p, "/value", modifiers="-bundle", search=p.ext, there="lib/value.a")
def path_whole_archive(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle,+whole-archive")
def path_whole_archive_with_search(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle,+whole-archive", search="/")
def path_two_levels_with_search(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle", search="/", levels=3)
def path_with_spaces_with_search(p): return by_path(p, f"{p.ext}/a b/libvalue.a", modifiers="+verbatim,-bundle", search="/", there="a b/libvalue.a")

def path_absolute_other_linker(p):
    """Some linkers open an absolute path at once, so no command has a search directory."""
    change = by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle")
    p.script(p.ext / "bin/mylinker", 'for a; do shift; case $a in -l:/*) a=${a#-l:};; esac; set -- "$@" "$a"; done\nexec cc "$@"\n')
    p.write(".cargo/config.toml", "".join(f'[target.{a}-unknown-linux-gnu]\nlinker="{p.ext}/bin/mylinker"\n' for a in ("x86_64", "aarch64")))
    return change
def path_with_spaces(p): return by_path(p, f"{p.ext}/a b/libvalue.a", modifiers="+verbatim,-bundle", there="a b/libvalue.a")
def path_two_levels(p): return by_path(p, f"{p.ext}/libvalue.a", modifiers="+verbatim,-bundle", levels=3)
def path_two_levels_relative(p): return by_path(p, "sub/libvalue.a", modifiers="+verbatim,-bundle", search=p.ext, levels=3, there="sub/libvalue.a")

def path_through_symlink(p):
    """The link stays, the file behind it changes."""
    (p.ext / "alias").symlink_to(p.ext / "real")
    return by_path(p, f"{p.ext}/alias/libvalue.a", modifiers="+verbatim,-bundle", search="/", there="real/libvalue.a")

def path_symlink_moves(p):
    """The link points to another file, and that file is newer than the build."""
    change = by_path(p, f"{p.ext}/now.a", modifiers="+verbatim,-bundle", search="/", there="made.a")
    def move(value):
        change(value)
        (p.ext / "made.a").replace(p.ext / f"{value}.a")
        (p.ext / "now.a").unlink(missing_ok=True)
        (p.ext / "now.a").symlink_to(p.ext / f"{value}.a")
    return move

def path_dylib(p):
    """The program must take a value from the library while it links, or no result depends on it."""
    p.dependency("nat", '#[link(name="sub/libvalue.so",kind="dylib",modifiers="+verbatim")] extern "C"{fn value()->i32;} pub fn get()->i32{unsafe{value()}}',
                 build='fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s")}' % p.ext)
    p.write("src/main.rs", 'fn main(){println!("{}",nat::get())}')
    (p.ext / "sub").mkdir()
    for value in (1, 2):
        p.native(value, "object")
        run("ar", "crs", p.ext / f"lib{value}.a", p.ext / "value.o")
    return lambda value: (p.ext / "sub/libvalue.so").write_text(f"INPUT({p.ext}/lib{value}.a)\n")

def link_argument_object(p):
    p.write("src/main.rs", NATIVE_MAIN)
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-arg=%s")}' % (p.ext / "value.o"))
    return lambda value: p.native(value, "object")

def linker_script(p):
    """A text file that names the object to link, as system libraries do."""
    p.write("src/main.rs", NATIVE_MAIN)
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-link-search=native=%s");println!("cargo:rustc-link-lib=dylib=value")}' % p.ext)
    for value in (1, 2):
        p.native(value, "object")
        run("ar", "crs", p.ext / f"lib{value}.a", p.ext / "value.o")
    return lambda value: (p.ext / "libvalue.so").write_text(f"INPUT({p.ext}/lib{value}.a)\n")

def linker_response_file(p):
    p.write("src/main.rs", NATIVE_MAIN)
    p.write(".cargo/config.toml", f'[target.x86_64-unknown-linux-gnu]\nrustflags=["-Clink-arg=@{p.ext}/args"]\n[target.aarch64-unknown-linux-gnu]\nrustflags=["-Clink-arg=@{p.ext}/args"]\n')
    for value in (1, 2):
        p.native(value, "object")
        (p.ext / "value.o").rename(p.ext / f"{value}.o")
    return lambda value: (p.ext / "args").write_text(f"{p.ext}/{value}.o\n")

def linker_program(p):
    p.write("src/main.rs", NATIVE_MAIN)
    p.write(".cargo/config.toml", "".join(f'[target.{a}-unknown-linux-gnu]\nlinker="{p.ext}/bin/mylinker"\n' for a in ("x86_64", "aarch64")))
    for value in (1, 2):
        p.native(value, "object")
        (p.ext / "value.o").rename(p.ext / f"{value}.o")
    return lambda value: p.script(p.ext / "bin/mylinker", f'exec cc "$@" {p.ext}/{value}.o\n')

# The environment changes. A build script or macro that declares a variable must see its new value
# at once, and a deleted target folder must not return with results of the old environment.
def two_paths(p, variable="PATH"):
    old = p.env.get(variable)
    for value in (1, 2):
        (p.ext / f"env{value}").mkdir()
    return lambda value: p.env.update({variable: f"{p.ext}/env{value}" + (f":{old}" if old else "")})

ENV_VALUE = 'if std::env::var("%s").unwrap().contains("/env2"){"2"}else{"1"}'

def path_declared(p, variable="PATH"):
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-env-changed=%s");println!("cargo:rustc-env=VAL={}",%s)}' % (variable, ENV_VALUE % variable))
    return two_paths(p, variable)

def library_path_declared(p):
    return path_declared(p, "LD_LIBRARY_PATH")

def path_declared_in_library(p):
    p.dependency("dep", 'pub const V:&str=env!("VAL");',
                 build='fn main(){println!("cargo:rerun-if-env-changed=PATH");println!("cargo:rustc-env=VAL={}",%s)}' % (ENV_VALUE % "PATH"))
    p.write("src/main.rs", 'fn main(){println!("{}",dep::V)}')
    return two_paths(p)

def path_undeclared(p):
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-changed=build.rs");println!("cargo:rustc-env=VAL={}",%s)}' % (ENV_VALUE % "PATH"))
    return two_paths(p)

def path_in_macro(p, variable="PATH"):
    macro_using(p, ENV_VALUE % variable + ".to_string()")
    return two_paths(p, variable)

def library_path_in_macro(p):
    return path_in_macro(p, "LD_LIBRARY_PATH")

def path_by_env(p):
    p.write("src/main.rs", 'fn main(){println!("{}",if env!("PATH").contains("/env2"){2}else{1})}')
    return two_paths(p)

def library_path_by_option_env(p):
    p.write("src/main.rs", 'fn main(){println!("{}",if option_env!("LD_LIBRARY_PATH").unwrap().contains("/env2"){2}else{1})}')
    return two_paths(p, "LD_LIBRARY_PATH")

def option_env_appears(p):
    p.env.pop("SOME_VALUE", None)
    p.write("src/main.rs", 'fn main(){println!("{}",option_env!("SOME_VALUE").unwrap_or("1"))}')
    return lambda value: p.env.update(SOME_VALUE="2") if value == 2 else p.env.pop("SOME_VALUE", None)

def other_cc(p):
    p.write("src/main.rs", NATIVE_MAIN)
    p.write("build.rs", 'use std::process::Command;fn main(){println!("cargo:rerun-if-env-changed=CC");let o=std::env::var("OUT_DIR").unwrap();'
            'assert!(Command::new(std::env::var("CC").unwrap()).args(["-c","v.c","-o"]).arg(format!("{o}/v.o")).status().unwrap().success());'
            'let _=std::fs::remove_file(format!("{o}/libv.a"));assert!(Command::new("ar").arg("crs").arg(format!("{o}/libv.a")).arg(format!("{o}/v.o")).status().unwrap().success());'
            'println!("cargo:rustc-link-search=native={o}");println!("cargo:rustc-link-lib=static=v")}')
    p.write("v.c", "int value(void){return VALUE;}\n")
    for value in (1, 2):
        p.script(p.ext / f"bin/cc{value}", f'exec cc -DVALUE={value} "$@"\n')
    return lambda value: p.env.update(CC=f"{p.ext}/bin/cc{value}")

def other_linker_in_path(p):
    """`cc` itself is another program in the new PATH."""
    p.write("src/main.rs", NATIVE_MAIN)
    change = two_paths(p)
    real = shutil.which("cc")
    for value in (1, 2):
        p.native(value, "object")
        (p.ext / "value.o").rename(p.ext / f"{value}.o")
        p.script(p.ext / f"env{value}/cc", f'exec {real} "$@" {p.ext}/{value}.o\n')
    return change

def tool_library_path(p):
    """The build script's own program loads another library."""
    for value in (1, 2):
        (p.ext / f"env{value}").mkdir()
        p.native(value, "shared")
        shutil.copy(p.ext / "libvalue.so", p.ext / f"env{value}/libvalue.so")
    (p.ext / "tool.c").write_text('#include <stdio.h>\nint value(void);int main(void){printf("%d",value());}\n')
    run("cc", p.ext / "tool.c", "-o", p.ext / "bin/mytool", f"-L{p.ext}/env1", "-lvalue")
    p.write("build.rs", 'fn main(){println!("cargo:rerun-if-env-changed=LD_LIBRARY_PATH");let o=std::process::Command::new("mytool").output().unwrap();'
            'println!("cargo:rustc-env=VAL={}",String::from_utf8(o.stdout).unwrap())}')
    old = p.env.get("LD_LIBRARY_PATH")
    return lambda value: p.env.update(LD_LIBRARY_PATH=f"{p.ext}/env{value}" + (f":{old}" if old else ""))

def extern_library(p):
    """An --extern library, which only RUSTFLAGS names."""
    p.write("src/main.rs", 'extern crate outside; fn main(){println!("{}",outside::get())}')
    p.write(".cargo/config.toml", f'[build]\nrustflags=["--extern=outside={p.ext}/liboutside.rlib"]\n')
    return lambda value: outside(p, "outside", f"pub fn get()->i32{{{value}}}")

def outside(p, name, text, *args):
    (p.ext / f"{name}.rs").write_text(text)
    run("rustc", f"+{p.toolchain}", "--edition=2021", "--crate-type=rlib", "-Cembed-bitcode=yes", f"--crate-name={name}",
        f"--out-dir={p.ext}", p.ext / f"{name}.rs", *args, env=p.env)

def library_directory(p):
    """The -L directory of such a library's own dependency."""
    (p.ext / "deps").mkdir()
    p.write("src/main.rs", 'extern crate outside; fn main(){println!("{}",outside::get())}')
    p.write(".cargo/config.toml", f'[build]\nrustflags=["--extern=outside={p.ext}/liboutside.rlib","-Ldependency={p.ext}/deps"]\n')
    def change(value):
        outside(p, "inner", f"pub fn get()->i32{{{value}}}")
        (p.ext / "libinner.rlib").replace(p.ext / "deps/libinner.rlib")
        outside(p, "outside", "pub fn get()->i32{inner::get()}", f"--extern=inner={p.ext}/deps/libinner.rlib")
    return change

CASES = {f.__name__: f for f in (
    build_script_file, build_script_file_with_rerun, build_script_package_file, build_script_generates, build_script_variable,
    tool_in_path, tool_order_in_path, macro_file, macro_directory, macro_missing_file, macro_process, macro_variable,
    include_by_variable, include_other_directory, asm_incbin, asm_include, asm_macro, asm_same_line, asm_after_prefix, asm_inline,
    native_archive, native_archive_in_library, native_archive_from_flags, native_archive_by_path, native_archive_by_path_from_macro, native_archive_by_path_from_registry_macro,
    native_archive_by_path_included, native_archive_by_path_generated, native_archive_in_subdirectory,
    native_archive_in_subdirectory_at_link,
    path_absolute_bundled, path_absolute_at_link, path_absolute_with_search, path_relative, path_relative_link_argument, path_relative_not_verbatim, path_whole_archive,
    path_whole_archive_with_search, path_two_levels_with_search, path_with_spaces_with_search, path_absolute_other_linker, path_with_spaces, path_two_levels, path_two_levels_relative, path_through_symlink, path_symlink_moves, path_dylib,
    link_argument_object, linker_script,
    linker_response_file, linker_program, extern_library, library_directory,
    path_declared, library_path_declared, path_declared_in_library, path_undeclared, path_in_macro, library_path_in_macro,
    path_by_env, library_path_by_option_env, option_env_appears, other_cc, other_linker_in_path, tool_library_path)}
if os.uname().machine != "x86_64":
    for name in ("asm_after_prefix", "asm_inline"):
        del CASES[name]

STEPS = ["first", "repeat", "again", "target deleted", "changed back, target deleted"]
def answers(name, toolchain, profile):
    p = Project(work / name / profile / ("stock" if toolchain == stock else "ours"), toolchain, profile)
    change = CASES[name](p)
    change(1)
    seen = [p.build()]
    time.sleep(1.2)  # Results are stored after the command.
    change(2)
    seen.append(p.build())
    seen.append(p.build())
    shutil.rmtree(p.app / "target")
    # A stored result of the first state must not answer for the second.
    seen.append(p.build())
    time.sleep(1.2)
    shutil.rmtree(p.app / "target")
    change(1)
    seen.append(p.build())
    return seen

def compare(name, profile):
    label = f"{name} {profile}"
    try:
        theirs, mine = answers(name, stock, profile), answers(name, ours, profile)
    except Exception as error:
        if verbose == "1":
            traceback.print_exc()
        return [f"BROKEN {label}: {error}"]
    right = ["1", "2", "2", "2", "1"]
    if theirs[0] != "1" or theirs[3:] != right[3:]:
        return [f"BROKEN {label}: stock itself answers {theirs}"]
    if verbose == "1":
        print(f"  {label}: stock {theirs} ours {mine}", flush=True)
    return [f"FAIL {label}, {step}: {m}, stock {t}, right {r}"
            for step, t, m, r in zip(STEPS, theirs, mine, right) if m != r and (t == r or m != t)]

unknown = set(wanted) - set(CASES)
if unknown:
    sys.exit(f"unknown cases: {sorted(unknown)}")
todo = [(name, profile) for name in wanted or CASES for profile in profiles.split()]
with concurrent.futures.ThreadPoolExecutor(int(jobs)) as pool:
    results = list(pool.map(lambda job: compare(*job), todo))
for lines in results:
    print(*lines, sep="\n", end="\n" if lines else "")
print(f"{len(todo)} cases, {sum(bool(r) for r in results)} wrong")
sys.exit(any(results))
PYTHON
