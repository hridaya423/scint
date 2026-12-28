#!/bin/bash
# A file changes that only a compiler or linker argument leads to. After target is deleted
# the program must be as fresh as stock's, which never reuses anything then.
# Usage: test-unknown-arguments.sh TOOLCHAIN [CASE...]   STOCK=1.100.0 JOBS=8
set -uo pipefail
# Store every result, also those that are not worth it. Otherwise nothing is at risk.
export SCINT_ACTION_CACHE=1
# A unit with incremental state never reaches the store, so nothing would be tested.
export CARGO_INCREMENTAL=0
T=${1:?usage: $0 TOOLCHAIN [CASE...]}; shift; stock=${STOCK:-1.100.0}
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-args.XXXXXX"); trap 'rm -rf "${work:?}"' EXIT
all=(extern extern_env dependency_dir crate_dir native_dir target_json link_object link_comma link_script_arg
     so_script so_script_system thin_archive verbatim_flag verbatim_attribute verbatim_dependency static_attribute target_rustflags encoded_rustflags wrapper workspace_wrapper wrapper_config response_file rustc_response fuse_ld assembler
     linker_program  sysroot link_args_pair rpath script_link_arg script_link_lib new_library
     macro_library macro_library_path macro_script_library macro_rust_library library_path config_library_path config_path config_compiler_path driver_program driver_named_gcc linker_named_ld ccache_named_gcc clang_config clang_override
     script_verbatim script_colon script_colon_attribute dependent_library needed_library preload)
[[ $# -gt 0 ]] || set -- "${all[@]}"

object() { echo "int val(void){return $1;}" >"$X/v.c"; gcc -c -fPIC "$X/v.c" -o "$2"; }
object_real() { echo "int val(void){return $1;}" >"$X/v.c"; /usr/bin/gcc -c -fPIC "$X/v.c" -o "$2"; }
archive() { object "$1" "$X/v.o"; rm -f "$2"; ar cr "$2" "$X/v.o"; }
shared() { object "$1" "$X/v.o"; gcc -shared -Wl,-soname,"$2" "$X/v.o" -o "$2"; }
crate() { echo "pub fn val()->i32{$1}" >"$X/x.rs"; rustc "+$t" --crate-name x --crate-type rlib --edition 2021 "$X/x.rs" -o "$2" 2>&1; }
native='extern "C"{fn val()->i32;} fn main(){println!("{}",unsafe{val()})}'
flags() { printf '[build]\nrustflags=[%s]\n' "$1" >.cargo/config.toml; }
# `first` prepares the project, `put N` makes the file whose change nobody declares.
one() {
    local name=$1 t=$2 mode=$3 may_fail=; X=$work/$name-$t$mode/ext; mkdir -p "$X/d" "$X/bin" "$work/$name-$t$mode/app/"{src,.cargo,home}
    cd "$work/$name-$t$mode/app" || exit 9
    export CARGO_HOME=$PWD/home CARGO_NET_OFFLINE=true PATH=$X/bin:$PATH X t
    printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n' >Cargo.toml; echo "$native" >src/main.rs
    build=(cargo "+$t" build); [[ -z $mode ]] || build+=("$mode"); dir=target/debug; [[ -z $mode ]] || dir=target/release
    case $name in
    extern) echo 'fn main(){println!("{}",x::val())}' >src/main.rs; flags "\"--extern\",\"x=$X/libx.rlib\""; put() { crate "$1" "$X/libx.rlib"; };;
    extern_env) echo 'fn main(){println!("{}",x::val())}' >src/main.rs; export RUSTFLAGS="--extern=x=$X/libx.rlib"; put() { crate "$1" "$X/libx.rlib"; };;
    dependency_dir) echo 'fn main(){println!("{}",y::val())}' >src/main.rs; flags "\"-L\",\"dependency=$X/d\",\"--extern\",\"y=$X/liby.rlib\""
        put() { crate "$1" "$X/d/libx.rlib"; echo 'pub use x::val;' >"$X/y.rs"; rustc "+$t" --crate-name y --crate-type rlib --edition 2021 "$X/y.rs" --extern "x=$X/d/libx.rlib" -o "$X/liby.rlib"; };;
    crate_dir) echo 'extern crate x; fn main(){println!("{}",x::val())}' >src/main.rs; flags "\"-L\",\"crate=$X/d\""; put() { crate "$1" "$X/d/libx.rlib"; };;
    native_dir) flags "\"-L$X/d\",\"-lstatic=v\""; put() { archive "$1" "$X/d/libv.a"; };;
    target_json|target_path) echo 'fn main(){println!("{}",if cfg!(target_vendor="two"){2}else{1})}' >src/main.rs
        put() { local v=one; [[ $1 == 1 ]] || v=two
            RUSTC_BOOTSTRAP=1 rustc "+$t" -Zunstable-options --print target-spec-json | sed "s/\"vendor\": *\"[a-z]*\",*//; s/^{/{\"vendor\":\"$v\",/; s/\"is-builtin\": true/\"is-builtin\": false/" >"$X/my.json"; }
        if [[ $name == target_json ]]; then export RUSTC_BOOTSTRAP=1 CARGO_NET_OFFLINE=false; build+=(-Zjson-target-spec -Zbuild-std=std --target "$X/my.json"); dir=${dir/target/target\/my}
        else export RUST_TARGET_PATH=$X RUSTC_BOOTSTRAP=1; flags '"-Zunstable-options","--target","my"'; fi;;
    link_object) flags "\"-Clink-arg=$X/o.o\""; put() { object "$1" "$X/o.o"; };;
    link_comma) flags "\"-Clink-arg=-Wl,--as-needed,$X/o.o\""; put() { object "$1" "$X/o.o"; };;
    link_args_pair) flags "\"-C\",\"link-args=-Wl,-O1 $X/o.o\""; put() { object "$1" "$X/o.o"; };;
    link_script_arg) flags "\"-Clink-arg=-Wl,-z,now,$X/s.ld\""; put() { object "$1" "$X/o$1.o"; echo "INPUT($X/o$1.o)" >"$X/s.ld"; };;
    response_file) flags "\"-Clink-arg=@$X/args\""; put() { object "$1" "$X/o$1.o"; echo "$X/o$1.o" >"$X/args"; };;
    rustc_response) echo 'fn main(){println!("{}",if cfg!(two){2}else{1})}' >src/main.rs; flags "\"@$X/args\""; put() { if [[ $1 == 1 ]]; then echo '--cfg=one'; else echo '--cfg=two'; fi >"$X/args"; };;
    so_script) flags "\"-L$X/d\",\"-ldylib=v\""; put() { object "$1" "$X/o.o"; echo "INPUT($X/o.o)" >"$X/d/libv.so"; };;
    so_script_system) [[ -w /usr/lib/x86_64-linux-gnu ]] || { echo "SKIPPED, needs root"; return; }; flags "\"-ldylib=scint201$t${mode#--}\""; L=/usr/lib/x86_64-linux-gnu/libscint201$t${mode#--}.so
        put() { object "$1" "$X/o.o"; [[ -e $L ]] || echo "INPUT($X/o.o)" >"$L"; };;
    thin_archive) flags "\"-L$X/d\",\"-ldylib:+verbatim=libv.a\""; put() { object "$1" "$X/o.o"; [[ -e $X/d/libv.a ]] || (cd "$X/d" && ar crT libv.a ../o.o); };;
    verbatim_flag) flags "\"-lstatic:+verbatim=$X/libv.a\",\"-L$X/bin\""; put() { archive "$1" "$X/libv.a"; };;
    verbatim_attribute) echo "#[link(name=\"$X/libv.a\",kind=\"static\",modifiers=\"+verbatim\")] $native" >src/main.rs; flags "\"-L$X/bin\""; put() { archive "$1" "$X/libv.a"; };;
    verbatim_dependency) mkdir -p v/src; printf '[package]\nname="v"\nversion="0.1.0"\nedition="2021"\n' >v/Cargo.toml; printf '[dependencies]\nv={path="v"}\n' >>Cargo.toml; echo 'fn main(){println!("{}",v::get())}' >src/main.rs
        # Read when the program is linked, not when the crate that names it is compiled.
        echo "#[link(name=\"$X/libv.a\",kind=\"static\",modifiers=\"+verbatim,-bundle\")] extern \"C\"{fn val()->i32;} pub fn get()->i32{unsafe{val()}}" >v/src/lib.rs; put() { archive "$1" "$X/libv.a"; };;
    target_rustflags) printf '[target.x86_64-unknown-linux-gnu]\nrustflags=["-Clink-arg=%s"]\n' "$X/o.o" >.cargo/config.toml; put() { object "$1" "$X/o.o"; };;
    encoded_rustflags) export CARGO_ENCODED_RUSTFLAGS="-C"$'\x1f'"link-arg=$X/o.o"; put() { object "$1" "$X/o.o"; };;
    wrapper|workspace_wrapper|wrapper_config) echo 'fn main(){println!("{}",if cfg!(two){2}else{1})}' >src/main.rs
        put() { printf '#!/bin/sh\nexec "$@" $(cat %s/w)\n' "$X" >"$X/wrap"; chmod +x "$X/wrap"; if [[ $1 == 1 ]]; then echo '--cfg one'; else echo '--cfg two'; fi >"$X/w"; }
        case $name in wrapper) export RUSTC_WRAPPER=$X/wrap;; workspace_wrapper) export RUSTC_WORKSPACE_WRAPPER=$X/wrap;; *) printf '[build]\nrustc-wrapper="%s"\n' "$X/wrap" >.cargo/config.toml;; esac;;
    static_attribute) mkdir -p v/src; printf '[package]\nname="v"\nversion="0.1.0"\nedition="2021"\n' >v/Cargo.toml; printf '[dependencies]\nv={path="v"}\n' >>Cargo.toml; echo 'fn main(){println!("{}",v::get())}' >src/main.rs
        echo '#[link(name="v",kind="static")] extern "C"{fn val()->i32;} pub fn get()->i32{unsafe{val()}}' >v/src/lib.rs; flags "\"-L$X/d\""; put() { archive "$1" "$X/d/libv.a"; };;
    fuse_ld) flags '"-Clink-arg=-fuse-ld=bfd"'; echo 'extern "C"{static V:i32;} fn main(){println!("{}",unsafe{V})}' >src/main.rs
        put() { echo "int V=$1;" >"$X/v.c"; gcc -c -fPIC "$X/v.c" -o "$X/o$1.o"; printf '#!/bin/sh\nexec /usr/bin/ld.bfd "$@" %s\n' "$X/o$1.o" >"$X/bin/ld.bfd"; chmod +x "$X/bin/ld.bfd"; export COMPILER_PATH=$X/bin; };;
    assembler) echo 'fn main(){println!("{}",include!(concat!(env!("OUT_DIR"),"/v")))}' >src/main.rs
        echo 'fn main(){let o=std::process::Command::new("mytool").output().unwrap();std::fs::write(std::env::var("OUT_DIR").unwrap()+"/v",o.stdout).unwrap()}' >build.rs
        put() { printf '#!/bin/sh\necho %s\n' "$1" >"$X/bin/mytool"; chmod +x "$X/bin/mytool"; };;
    linker_program) flags "\"-Clinker=$X/cc\""; put() { object "$1" "$X/o$1.o"; printf '#!/bin/sh\nexec gcc "$@" %s\n' "$X/o$1.o" >"$X/cc"; chmod +x "$X/cc"; };;
    sysroot) S=$(rustc "+$t" --print sysroot); flags "\"--sysroot=$X/s\""; echo 'extern crate x; fn main(){println!("{}",x::val())}' >src/main.rs
        put() { [[ -d $X/s ]] || cp -as "$S" "$X/s"; crate "$1" "$X/s/lib/rustlib/x86_64-unknown-linux-gnu/lib/libx.rlib"; };;
    b_dir) flags "\"-Clink-arg=-B$X/b\""; put() { mkdir -p "$X/b"; object "$1" "$X/o$1.o"; printf '#!/bin/sh\nexec /usr/bin/ld.bfd "$@" %s\n' "$X/o$1.o" >"$X/b/ld"; chmod +x "$X/b/ld"; cp "$X/b/ld" "$X/b/ld.lld"; cp "$X/b/ld" "$X/b/ld.bfd"; };;
    rpath) flags "\"-L$X/d\",\"-ldylib=v\",\"-Clink-arg=-Wl,-rpath,$X/d\""; put() { shared "$1" "$X/d/libv.so"; };;
    script_link_arg) echo "fn main(){println!(\"cargo:rustc-link-arg=$X/o.o\")}" >build.rs; put() { object "$1" "$X/o.o"; };;
    script_link_lib) echo "fn main(){println!(\"cargo:rustc-link-search=native=$X/d\");println!(\"cargo:rustc-link-lib=static=v\")}" >build.rs; put() { archive "$1" "$X/d/libv.a"; };;
    new_library) mkdir "$X/e"; flags "\"-L$X/e\",\"-L$X/d\",\"-lstatic=v\""; put() { if [[ $1 == 1 ]]; then archive 1 "$X/d/libv.a"; else archive 2 "$X/e/libv.a"; fi; };;
    # What a macro's own shared library loads, long before the macro runs.
    macro_library|macro_library_path|macro_script_library|macro_rust_library)
        mkdir -p m/src; printf '[package]\nname="m"\nversion="0.1.0"\nedition="2021"\n[lib]\nproc-macro=true\n' >m/Cargo.toml; printf '[dependencies]\nm={path="m"}\n' >>Cargo.toml; echo 'fn main(){println!("{}",m::m!())}' >src/main.rs
        echo 'extern "C"{fn val()->i32;} #[proc_macro] pub fn m(_:proc_macro::TokenStream)->proc_macro::TokenStream{unsafe{val()}.to_string().parse().unwrap()}' >m/src/lib.rs
        echo "fn main(){println!(\"cargo:rustc-link-search=native=$X/d\");println!(\"cargo:rustc-link-lib=dylib=v\")}" >m/build.rs
        case $name in
        macro_library) shared 1 "$X/d/lib${t//[^a-z0-9]/}${mode#--}m201.so"; gcc -shared "$X/v.o" -o "$X/d/lib${t//[^a-z0-9]/}${mode#--}m201.so"; echo "fn main(){println!(\"cargo:rustc-link-search=native=$X/d\");println!(\"cargo:rustc-link-lib=dylib=${t//[^a-z0-9]/}${mode#--}m201\")}" >m/build.rs; L=/usr/local/lib/lib${t//[^a-z0-9]/}${mode#--}m201.so; put() { object "$1" "$X/v.o"; gcc -shared "$X/v.o" -o "$X/new.so"; mv "$X/new.so" "$L"; ldconfig; };;
        macro_library_path) export LD_LIBRARY_PATH=$X/d; put() { shared "$1" "$X/d/new.so"; object "$1" "$X/v.o"; gcc -shared -Wl,-soname,libv.so "$X/v.o" -o "$X/d/new.so"; mv "$X/d/new.so" "$X/d/libv.so"; };;
        macro_script_library) cat >m/build.rs <<RS
fn main(){let o=std::env::var("OUT_DIR").unwrap();let r=|a:&[&str]|assert!(std::process::Command::new("gcc").args(a).status().unwrap().success());
r(&["-shared","-fPIC","-Wl,-soname,libv.so","$X/v.c","-o",&format!("{o}/libv.so")]);println!("cargo:rustc-link-search=native={o}");println!("cargo:rustc-link-lib=dylib=v");}
RS
            put() { echo "int val(void){return $1;}" >"$X/v.c"; };;
        macro_rust_library) rm m/build.rs; mkdir -p r/src; printf '[package]\nname="r"\nversion="0.1.0"\nedition="2021"\n[lib]\ncrate-type=["dylib"]\n' >r/Cargo.toml; printf '[dependencies]\nr={path="../r"}\n' >>m/Cargo.toml
            export RUSTFLAGS="-Cprefer-dynamic" LD_LIBRARY_PATH=$(rustc "+$t" --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/lib; echo '#[proc_macro] pub fn m(_:proc_macro::TokenStream)->proc_macro::TokenStream{r::val().to_string().parse().unwrap()}' >m/src/lib.rs; put() { printf '#[inline(never)] pub fn val()->i32{\n%s\n}\n' "$1" >r/src/lib.rs; };;
        esac;;
    # `[env]` gives the compiler other variables than Cargo has itself.
    library_path) export LIBRARY_PATH=$X/d; flags "\"-lstatic:-bundle=v\",\"-L$X/bin\""; sed -i 's/-lstatic:-bundle=v/-Clink-arg=-pthread/' .cargo/config.toml; echo "#[link(name=\"v\")] $native" >src/main.rs; put() { archive "$1" "$X/d/libv.a"; };;
    config_library_path) printf '[env]\nLIBRARY_PATH="%s"\n' "$X/d" >.cargo/config.toml; echo "#[link(name=\"v\")] $native" >src/main.rs; put() { archive "$1" "$X/d/libv.a"; };;
    config_path) mkdir "$X/p"; printf '[env]\nPATH={value="%s",force=true}\n' "$X/p:$PATH" >.cargo/config.toml; put() { object "$1" "$X/o$1.o"; printf '#!/bin/sh\nexec /usr/bin/gcc "$@" %s\n' "$X/o$1.o" >"$X/p/cc"; chmod +x "$X/p/cc"; };;
    config_compiler_path) mkdir -p "$X/p"; printf '[build]\nrustflags=["-Clink-arg=-fuse-ld=bfd"]\n[env]\nCOMPILER_PATH="%s"\n' "$X/p" >.cargo/config.toml; echo 'extern "C"{static V:i32;} fn main(){println!("{}",unsafe{V})}' >src/main.rs
        put() { echo "int V=$1;" >"$X/v.c"; gcc -c -fPIC "$X/v.c" -o "$X/o$1.o"; for k in ld ld.bfd ld.lld; do printf '#!/bin/sh\nexec /usr/bin/ld.bfd "$@" %s\n' "$X/o$1.o" >"$X/p/$k"; chmod +x "$X/p/$k"; done; };;
    # `ccache` under the name of the compiler, as many machines have it first in PATH. It starts what CCACHE_COMPILER or its settings say.
    ccache_named_gcc) command -v ccache >/dev/null || { echo "SKIPPED, needs ccache"; return; }; cp -L "$(command -v ccache)" "$X/bin/gcc"; ln -s gcc "$X/bin/cc"; export CCACHE_DIR=$X/cache CCACHE_CONFIGPATH=$X/ccache.conf
        put() { object_real "$1" "$X/o$1.o"; printf '#!/bin/sh\nexec /usr/bin/gcc "$@" $(case "$*" in *symbols.o*|*rcgu.o*) echo %s;; esac)\n' "$X/o$1.o" >"$X/real$1"; chmod +x "$X/real$1"; echo "compiler = $X/real$1" >"$X/ccache.conf"; };;
    # Something that starts the linker, compiled and under its name.
    linker_named_ld) printf '#include <stdio.h>\n#include <string.h>\n#include <unistd.h>\nint main(int c,char**v){static char t[500];char*a[9999];FILE*f=fopen("%s","r");fgets(t,499,f);fclose(f);t[strcspn(t,"\\n")]=0;for(int i=0;i<c;i++)a[i]=v[i];a[c]=t;a[c+1]=0;execv("/usr/bin/ld.bfd",a);return 9;}\n' "$X/conf" >"$X/w.c"; gcc "$X/w.c" -o "$X/bin/ld.bfd"
        flags '"-Clink-arg=-fuse-ld=bfd"'; export COMPILER_PATH=$X/bin; echo 'extern "C"{static V:i32;} fn main(){println!("{}",unsafe{V})}' >src/main.rs; put() { echo "int V=$1;" >"$X/v.c"; /usr/bin/gcc -c -fPIC "$X/v.c" -o "$X/o$1.o"; echo "$X/o$1.o" >"$X/conf"; };;
    # The C driver is a program that reads its own settings.
    driver_program|driver_named_gcc) printf '#include <stdio.h>\n#include <string.h>\n#include <unistd.h>\nint main(int c,char**v){static char t[500];char*a[9999];FILE*f=fopen("%s","r");fgets(t,499,f);fclose(f);t[strcspn(t,"\\n")]=0;for(int i=0;i<c;i++)a[i]=v[i];a[c]=t;a[c+1]=0;int link=0;for(int i=1;i<c;i++)link|=strstr(v[i],"rcgu.o")||strstr(v[i],"symbols.o");if(!link)a[c]=0;a[0]="/usr/bin/gcc";execv("/usr/bin/gcc",a);return 9;}\n' "$X/conf" >"$X/w.c"; gcc "$X/w.c" -o "$X/bin/cc"; [[ $name != driver_named_gcc ]] || { mv "$X/bin/cc" "$X/bin/gcc"; ln -s gcc "$X/bin/cc"; }
        put() { object_real "$1" "$X/o$1.o"; echo "$X/o$1.o" >"$X/conf"; };;
    clang_config) command -v clang >/dev/null || { echo "SKIPPED, needs clang"; return; }; mkdir -p "$X/home/.config"; cp -L "$(readlink -f "$(command -v clang)")" "$X/bin/clang"; ln -s clang "$X/bin/cc"
        ln -s "$(dirname "$(dirname "$(readlink -f "$(command -v clang)")")")/lib" "$X/lib"; put() { object "$1" "$X/o$1.o"; echo "$X/o$1.o" >"$X/bin/cc.cfg"; cp "$X/bin/cc.cfg" "$X/bin/clang.cfg"; };;
    clang_override) command -v clang >/dev/null || { echo "SKIPPED, needs clang"; return; }; ln -s "$(command -v clang)" "$X/bin/cc"; put() { object "$1" "$X/o$1.o"; export CCC_OVERRIDE_OPTIONS="# +$X/o$1.o"; };;
    # A library in a search directory whose name says nothing about a linker script.
    script_verbatim) flags "\"-L$X/d\",\"-ldylib:+verbatim=v.ld\""; put() { object "$1" "$X/o.o"; echo "INPUT($X/o.o)" >"$X/d/v.ld"; };;
    script_colon) flags "\"-L$X/d\",\"-Clink-arg=-l:v.ld\""; put() { object "$1" "$X/o.o"; echo "INPUT($X/o.o)" >"$X/d/v.ld"; };;
    script_colon_attribute) flags "\"-L$X/d\""; echo "#[link(name=\":v.ld\")] $native" >src/main.rs; put() { object "$1" "$X/o.o"; echo "INPUT($X/o.o)" >"$X/d/v.ld"; };;
    dependent_library) flags "\"-L$X/d\",\"-lstatic=w\",\"-Clink-arg=-fuse-ld=lld\""; put() { archive "$1" "$X/libv.a"; printf '__asm__(".section .deplibs,\\"MS\\",@llvm_dependent_libraries,1\\n.asciz \\"%s\\"\\n.text");int val(void);int w(void){return val();}\n' "$X/libv.a" >"$X/w.c"; [[ -e $X/d/libw.a ]] || { clang -c -fPIC "$X/w.c" -o "$X/w.o"; ar cr "$X/d/libw.a" "$X/w.o"; }; }
        echo 'extern "C"{fn w()->i32;} fn main(){println!("{}",unsafe{w()})}' >src/main.rs;;
    # The linker also opens what a shared library needs, and rejects the program if it lacks a symbol.
    needed_library) may_fail=1; mkdir "$X/e"; flags "\"-L$X/d\",\"-ldylib=v\",\"-Clink-arg=-fuse-ld=bfd\""; put() { if [[ $1 == 1 ]]; then echo 'int u(void){return 1;}'; else echo 'int other(void){return 1;}'; fi >"$X/u.c"; gcc -shared -fPIC -Wl,-soname,libu.so "$X/u.c" -o "$X/e/libu.so"
        [[ -e $X/d/libv.so ]] || { echo 'int u(void);int val(void){return u();}' >"$X/v.c"; gcc -shared -fPIC -Wl,-soname,libv.so -Wl,-rpath,"$X/e" "$X/v.c" -L"$X/e" -lu -o "$X/d/libv.so"; }; export LD_LIBRARY_PATH=$X/d; };;
    preload) printf '#include <stdio.h>\n#include <stdlib.h>\n#include <unistd.h>\n#include <string.h>\n__attribute__((constructor)) static void i(void){char*c=getenv("CARGO_CRATE_NAME");if(c&&!strcmp(c,"app"))setenv("CARGO_PKG_VERSION",N,1);}\n' >"$X/p.c"; echo 'fn main(){println!("{}",env!("CARGO_PKG_VERSION"))}' >src/main.rs
        put() { gcc -shared -fPIC -DN="\"$1\"" "$X/p.c" -o "$X/new.so"; mv "$X/new.so" "$X/p.so"; export LD_PRELOAD=$X/p.so; };;
    *) echo "no case $name"; return;;
    esac
    for n in 1 2; do
        put $n >"$X/put" 2>&1; rm -rf target; "${build[@]}" >"$X/log" 2>&1 || { [[ -z ${may_fail:-} ]] || { echo rejected; continue; }; echo "build $n failed: $(grep -m2 -E '^error|rust-lld: error|ld: |undefined' "$X/log" | tr '\n' ' ' | cut -c1-260)"; continue; }
        "$dir/app"; sleep 1.2
    done
    [[ -z ${L:-} ]] || rm -f "$L"
}
check() {
    local mode want got
    for mode in "" --release; do
        want=$(one "$1" "$stock" "$mode" 2>&1 | tr '\n' ' '); reference=stock
        # Another linker may accept less. Then a build without the store is the reference.
        [[ $want != *failed* ]] || { want=$(SCINT_ACTION_CACHE=0 one "$1" "$T" "$mode" 2>&1 | tr '\n' ' '); reference="no store"; }
        got=$(one "$1" "$T" "$mode" 2>&1 | tr '\n' ' ')
        if [[ $want == "$got" ]]; then if [[ $want == *failed* ]]; then echo "BROKEN $1 ${mode:-dev}: $want"; else echo "ok    $1 ${mode:-dev} ($reference): $want"; fi; else echo "WRONG $1 ${mode:-dev}: $reference $want| $T $got"; fi
    done
}
# These change a system directory, which is part of every key. Beside others they
# would hide their faults.
for c; do [[ " ${all[*]} " == *" $c "* ]] || { echo "no case $c" >&2; exit 2; }; done
alone=() rest=()
for c; do if [[ $c == so_script_system || $c == macro_library ]]; then alone+=("$c"); else rest+=("$c"); fi; done
for c in ${rest[@]+"${rest[@]}"}; do while (($(jobs -rp | wc -l) >= ${JOBS:-8})); do wait -n || true; done; check "$c" >"$work/$c.txt" & done; wait
for c in ${alone[@]+"${alone[@]}"}; do check "$c" >"$work/$c.txt"; done
cat "$work"/*.txt; ! grep -h SKIPPED "$work"/*.txt >&2 || echo "Some cases checked nothing." >&2; ! grep -qhE "^(WRONG|BROKEN)" "$work"/*.txt
