#!/usr/bin/env bash
set -euo pipefail
tc=${1:?supply a rustup toolchain name}
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
export CARGO_TARGET_DIR=$root/target CARGO_LOG=cargo::compiler=info
mkdir -p src producer/src
printf '[package]\nname="consumer"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nproducer={path="producer"}\n' >Cargo.toml
printf '[package]\nname="producer"\nversion="0.1.0"\nedition="2024"\n' >producer/Cargo.toml
echo 'pub fn value() -> usize { 1 }' >producer/src/lib.rs
echo 'pub fn read() -> usize { producer::value() }' >src/lib.rs
cargo "+$tc" generate-lockfile --offline
check() {
    cargo "+$tc" check -v --offline --locked --message-format=json >"$1.json" 2>"$1.err"
}
check cold
check hot
echo 'pub fn value() -> usize { 2 }' >producer/src/lib.rs
check private
echo 'pub fn value() -> bool { true }' >producer/src/lib.rs
if check public; then exit 1; fi
grep -q E0308 public.json
status=0
python3 - <<'PY' || status=$?
import json, re
for step in ('cold','hot','private','public'):
    log=open(step+'.err').read()
    submitted=set(re.findall(r'Running .*?--crate-name (\w+)', log))
    artifacts={x['target']['name']:x['fresh'] for x in map(json.loads,open(step+'.json')) if x['reason']=='compiler-artifact'}
    print(step, sorted(submitted), artifacts, flush=True)
    assert artifacts.keys()==({'producer'} if step=='public' else {'producer','consumer'})
    if step=='public': assert submitted=={'producer','consumer'}
    if step=='private': assert 'producer' in submitted
    if step=='cold': assert len(submitted)==2
    if step=='hot': assert not submitted
    for name,fresh in artifacts.items():
        # Stock compiles the consumer after a private edit and says fresh=false. Ours skips the compile and says the same.
        assert fresh == (name not in submitted and step != 'private'), (step, name, fresh, sorted(submitted))
PY

mkdir -p bridge/src m/src
echo 'bridge={path="bridge"}' >>Cargo.toml
printf '[package]\nname="bridge"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nm={path="../m"}\n' >bridge/Cargo.toml
printf '[package]\nname="m"\nversion="0.1.0"\nedition="2024"\n[lib]\nproc-macro=true\n' >m/Cargo.toml
echo 'pub use m::value;' >bridge/src/lib.rs
cat >m/src/lib.rs <<'RS'
extern crate proc_macro;
#[proc_macro]
pub fn value(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    std::fs::read_to_string("hidden").unwrap().parse().unwrap()
}
RS
cat >producer/build.rs <<'RS'
fn main() {
    println!("cargo::rerun-if-changed=input");
    std::fs::copy("input", "../hidden").unwrap();
}
RS
echo 'const _: bool = producer::value();' >src/lib.rs
echo 'const _: [(); 1] = [(); bridge::value!()];' >>src/lib.rs
echo 'pub const fn value() -> bool { true }' >producer/src/lib.rs
cargo "+$tc" generate-lockfile --offline
echo 1 >producer/input
check before_macro
test "$(cat hidden)" = 1
echo 2 >producer/input
if check after_macro; then
    echo 'Missed a changed input read by a re-exported macro' >&2
    test "$(cat hidden)" = 2
    grep -E 'Running .*--crate-name |cutoff' after_macro.err | cut -c1-220 >&2
    cargo "+$tc" clean --offline --locked -p consumer
    if check forced; then exit 1; fi
    grep -q E0308 forced.json
    echo 'Forced compilation rejected the same tree with E0308' >&2
    exit 1
fi
test "$(cat hidden)" = 2
grep -q 'Running .*--crate-name consumer ' after_macro.err
grep -q E0308 after_macro.json
exit "$status"
