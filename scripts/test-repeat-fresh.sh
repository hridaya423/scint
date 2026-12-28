#!/bin/bash
# A repeated build without an edit must compile nothing that stock Cargo leaves alone.
# Builds each project with stock and with TOOLCHAIN, repeats twice, then edits a source file of
# the program and builds again, then builds with another -j, PATH and LD_LIBRARY_PATH. Names every unit that is Fresh on stock and compiled again by TOOLCHAIN.
# Usage: test-repeat-fresh.sh TOOLCHAIN [PROJECT_DIR...]    without projects: small crates with inline assembly, C and LTO
# STOCK=1.100.0  MODES="build test release lto-fat lto-thin check"  LIMIT=1500 (seconds for one Cargo command)  LOGS=DIR keeps the output
set -euo pipefail
export LC_ALL=C
toolchain=${1:?usage: $0 TOOLCHAIN [PROJECT_DIR...]}
shift
stock=${STOCK:-1.100.0} limit=${LIMIT:-1500}
read -ra modes <<<"${MODES:-build test release lto-fat lto-thin}"
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-repeat.XXXXXX")
source=
trap '[ -z "$source" ] || [ ! -e "$work/original" ] || cp "$work/original" "$source"; rm -rf "$work"' EXIT
logs=${LOGS:-$work/logs}
mkdir -p "$logs"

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
identify "$stock" "$toolchain"

# With LTO: a static C library, a variable from a build script, and edits of each. Every step
# compiles at most as many crates as stock, and the program prints the same.
lto_cases() {
    cat >"$work/lto.py" <<'PY'
import os,re,shutil,subprocess,sys,time
from concurrent.futures import ThreadPoolExecutor
ROOT,NEW,STOCK=sys.argv[1:]
def put(p,s):
    os.makedirs(os.path.dirname(p),exist_ok=True);open(p,'w').write(s)
def project(S,lto):
    put(S+'/Cargo.toml',f'[workspace]\nmembers=["native","vars","plain"]\n[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nnative={{path="native"}}\nvars={{path="vars"}}\nplain={{path="plain"}}\n[profile.release]\nlto={lto}\n')
    for n in ('native','vars','plain'):put(f'{S}/{n}/Cargo.toml',f'[package]\nname="{n}"\nversion="0.1.0"\nedition="2021"\n'+('[dependencies]\nnative={path="../native"}\n' if n=='plain' else ''))
    put(S+'/native/build.rs','''use std::{env,process::Command};fn main(){let o=env::var("OUT_DIR").unwrap();println!("cargo:rerun-if-changed=c.c");
assert!(Command::new("cc").args(["-O2","-fPIC","-c","c.c","-o"]).arg(format!("{o}/c.o")).status().unwrap().success());let _=std::fs::remove_file(format!("{o}/libc211.a"));
assert!(Command::new("ar").arg("crs").arg(format!("{o}/libc211.a")).arg(format!("{o}/c.o")).status().unwrap().success());println!("cargo:rustc-link-search=native={o}");println!("cargo:rustc-link-lib=static=c211");}''')
    put(S+'/native/c.c','int c211(void){return 1;}\n');put(S+'/native/src/lib.rs','extern "C"{fn c211()->i32;}\npub fn get()->i32{unsafe{c211()}}\n')
    put(S+'/vars/build.rs','fn main(){println!("cargo:rerun-if-changed=v.txt");println!("cargo:rustc-env=V211={}",std::fs::read_to_string("v.txt").unwrap().trim());}');put(S+'/vars/v.txt','one')
    put(S+'/vars/src/lib.rs','pub fn get()->&\'static str{env!("V211")}\n')
    put(S+'/plain/src/lib.rs','pub fn get()->i32{native::get()*10}\n')
    main(S,0)
def main(S,k):put(S+'/src/main.rs',f'fn main(){{println!("{{}} {{}} {{}} {k}",native::get(),vars::get(),plain::get())}}\n#[test] fn t(){{assert!(native::get()>0)}}\n')
def case(lto,name,args,env):
    bad=[];res={}
    for tc in (STOCK,NEW):
        R=f'{ROOT}/{lto.strip(chr(34))}-{name}-{"new" if tc==NEW else "stock"}';S=R+'/ws';project(S,lto);os.makedirs(R+'/home')
        e={**os.environ,'CARGO_HOME':R+'/home','CARGO_TARGET_DIR':R+'/target','CARGO_NET_OFFLINE':'true',**env}
        def step(label,change=None):
            time.sleep(1.1)
            if change:put(S+'/'+change[0],change[1]) if change[0] else main(S,change[1])
            q=subprocess.run(['cargo','+'+tc,*args],cwd=S,env=e,capture_output=True,text=True)
            if q.returncode:sys.exit(f'{lto} {name} {label}: '+q.stderr[-1500:])
            exe=[os.path.join(d,'app') for d,_,fs in os.walk(R+'/target') if d.endswith('/release') and 'app' in fs]
            out=subprocess.run([exe[0]],capture_output=True,text=True).stdout.strip() if exe else q.returncode
            res.setdefault(label,[]).append((len(re.findall(r'^ *Compiling',re.sub(r'\x1b\[[0-9;]*m','',q.stderr),re.M)),out))
        step('first build');step('no change');step('edit main',(None,1));step('no change 2');step('edit C',('native/c.c','int c211(void){return 22;}\n'));step('edit variable',('vars/v.txt','two'));step('no change 3')
    lines=[]
    for label,((sn,so),(nn,no)) in res.items():
        ok=no==so and nn<=sn;bad+=[] if ok else [label];lines.append(f'  {label:14} crates compiled: stock {sn}, new {nn}; output {no!r}'+('' if ok else f' WRONG, stock {so!r}'))
    return f'lto={lto} {name}: '+('ok' if not bad else 'FAIL '+', '.join(bad))+'\n'+'\n'.join(lines),bad
cases=[(l,*c) for l in ('true','"thin"') for c in (('build',['build','--release'],{}),('test',['test','--release'],{}),('rustflags',['build','--release'],{'RUSTFLAGS':'-Ctarget-cpu=x86-64-v2'}),('target',['build','--release','--target','x86_64-unknown-linux-gnu'],{}))]
with ThreadPoolExecutor(8) as p:r=list(p.map(lambda c:case(*c),cases))
print('\n'.join(x for x,_ in r));n=sum(bool(b) for _,b in r);print('cases failed',n,'of',len(r));sys.exit(bool(n))
PY
    mkdir -p "$work/lto"
    env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u RUSTC_WRAPPER -u RUSTC_WORKSPACE_WRAPPER -u CARGO_INCREMENTAL \
        python3 -I "$work/lto.py" "$work/lto" "$toolchain" "$stock"
}

compared=0 skipped=0 failed=0
if [ $# = 0 ]; then
    lto_cases && compared=1 || failed=1
    mkdir -p "$work/asm/src" "$work/asm/dep/src"
    printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\ndep={path="dep"}\n' >"$work/asm/Cargo.toml"
    printf '[package]\nname="dep"\nversion="0.1.0"\nedition="2021"\n' >"$work/asm/dep/Cargo.toml"
    cat >"$work/asm/dep/src/lib.rs" <<'R'
//! The conditional moves of the cmov crate, which sha-crypt and dufs inline.
#[cfg(target_arch = "x86_64")]
#[inline]
pub fn select(condition: u8, mut old: u64, new: u64) -> u64 {
    unsafe {
        core::arch::asm!("test {0}, {0}", "cmovnz {1:r}, {2:r}", in(reg_byte) condition,
            inlateout(reg) old, in(reg) new, options(pure, nomem, nostack));
    }
    old
}
#[cfg(target_arch = "aarch64")]
#[inline]
pub fn select(condition: u8, mut old: u64, new: u64) -> u64 {
    unsafe {
        core::arch::asm!("cmp {0:w}, 0", "csel {1:x}, {2:x}, {1:x}, NE", in(reg) condition as u32,
            inlateout(reg) old, in(reg) new, options(pure, nomem, nostack));
    }
    old
}
R
    echo 'fn main() { println!("{}", dep::select(std::env::args().count() as u8, 1, 2)); }' >"$work/asm/src/main.rs"
    set -- "$work/asm"
fi

# The packages that a verbose Cargo did not leave alone.
stale() { sed -nE 's/^ *(Dirty|Compiling|Checking) ([^ ]+ v[^ :]+).*/\2/p' "$1" | sort -u; }
# The file with the main function: the package's default one, or the first other program.
program() {
    (cd "$1" && cargo "+$stock" metadata --no-deps --offline --format-version 1 2>/dev/null) | python3 -I -c '
import json, sys
packages = json.load(sys.stdin)
members = packages.get("workspace_default_members") or packages["workspace_members"]
targets = [t for p in packages["packages"] if p["id"] in members for t in p["targets"]]
found = [t["src_path"] for kind in ("bin", "lib") for t in targets if kind in t["kind"]]
print(found[0] if found else "")'
}
for project; do
    name=$(basename "$project")
    source=$(program "$project")
    for mode in "${modes[@]}"; do
        case $mode in
            build) args=(build -v) ;;
            test) args=(test --no-run -v) ;;
            release) args=(build --release -v) ;;
            lto-fat) args=(build --release -v --config 'profile.release.lto="fat"' --config profile.release.codegen-units=1) ;;
            lto-thin) args=(build --release -v --config 'profile.release.lto="thin"' --config profile.release.codegen-units=1) ;;
            check) args=(check -v) ;;
            *) echo "unknown mode $mode" >&2; exit 2 ;;
        esac
        ok=1
        for arm in "$stock" "$toolchain"; do
            [ -z "$source" ] || cp -p "$source" "$work/original"
            for turn in 1 2 3 4 5 6 7; do
                [ $turn != 3 ] || sleep 2
                if [ $turn = 4 ]; then
                    [ -n "$source" ] || continue
                    printf '\n#[allow(dead_code)]\nfn scint_repeat_edit() {}\n' >>"$source"
                fi
                log=$logs/$name.$mode.$arm.$turn
                extra=()
                case $turn in
                    6) extra=("PATH=$work/no-tools:$PATH") ;;
                    7) extra=("LD_LIBRARY_PATH=$work/no-libraries${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}") ;;
                esac
                jobs=()
                [ $turn != 5 ] || jobs=(-j 3)
                if ! (cd "$project" && env "${extra[@]}" CARGO_TARGET_DIR=$work/target-$arm timeout -k 10 "$limit" cargo "+$arm" "${args[@]}" "${jobs[@]}") >"$log" 2>&1; then
                    echo "NOT BUILT $name $mode with $arm: $(grep -m1 -E '^error' "$log" || tail -1 "$log")"
                    # Only a project that stock cannot build is outside this comparison.
                    [ "$arm" = "$stock" ] || failed=$((failed + 1))
                    ok=0
                    break
                fi
            done
            [ -z "$source" ] || cp "$work/original" "$source"
            [ $ok = 1 ] || break
        done
        if [ $ok = 0 ]; then skipped=$((skipped + 1)); continue; fi
        fresh=$(grep -cE '^ *Fresh ' "$logs/$name.$mode.$stock.3" || true)
        [ "$fresh" -gt 0 ] || { echo "NOT COMPARED $name $mode: stock left nothing alone"; skipped=$((skipped + 1)); continue; }
        compared=$((compared + 1)) bad=0
        for turn in 2 3 4 5 6 7; do
            [ -e "$logs/$name.$mode.$stock.$turn" ] || continue
            what="repeat $((turn - 1))"
            case $turn in
                4) what="edit of ${source##*/}" ;;
                5) what="-j 3" ;;
                6) what="another PATH" ;;
                7) what="another LD_LIBRARY_PATH" ;;
            esac
            extra=$(comm -13 <(stale "$logs/$name.$mode.$stock.$turn") <(stale "$logs/$name.$mode.$toolchain.$turn"))
            [ -n "$extra" ] || continue
            bad=1
            while read -r unit; do
                reason=$(grep -F "Dirty $unit" "$logs/$name.$mode.$toolchain.$turn" | head -1 | sed 's/^[^:]*: //' || true)
                echo "FAIL $name $mode, $what: $unit compiled again: $reason"
            done <<<"$extra"
        done
        failed=$((failed + bad))
        [ $bad = 1 ] || echo "ok $name $mode: $fresh units left alone"
    done
    rm -rf "$work"/target-* "$work/original"
done
echo "$compared compared, $skipped not compared, $failed failed"
[ "$failed" = 0 ] && [ "$compared" -gt 0 ]
