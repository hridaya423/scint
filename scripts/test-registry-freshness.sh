#!/usr/bin/env bash
set -euo pipefail
export SCINT_TARGET_SEED=0
tmp=$(mktemp -d)
cd "$tmp"
export CARGO_HOME=$tmp/home
mkdir -p reg/pr/ob probeenv-1.0.0/src .cargo src
printf '[package]\nname="probeenv"\nversion="1.0.0"\nedition="2021"\n' >probeenv-1.0.0/Cargo.toml
echo 'include!(concat!(env!("OUT_DIR"),"/gen.rs"));' >probeenv-1.0.0/src/lib.rs
echo 'fn main(){std::fs::write(std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("gen.rs"),format!("pub fn value()->String{{{:?}.into()}}",std::env::var("PROBE_VAR").unwrap())).unwrap();}' >probeenv-1.0.0/build.rs
tar czf reg/pkg.crate probeenv-1.0.0
sum=$(sha256sum reg/pkg.crate | cut -d' ' -f1)
printf '{"name":"probeenv","vers":"1.0.0","deps":[],"cksum":"%s","features":{},"yanked":false}\n' "$sum" >reg/pr/ob/probeenv
python3 -c 'import http.server as h
s=h.ThreadingHTTPServer(("127.0.0.1",0),h.SimpleHTTPRequestHandler)
open("reg/config.json","w").write(f"""{{"dl":"http://127.0.0.1:{s.server_port}/reg/pkg.crate?{{crate}}"}}""")
open("port","w").write(str(s.server_port))
s.serve_forever()' >server.log 2>&1 &
pid=$!
trap 'kill "$pid"; rm -rf "$tmp"' EXIT
for _ in {1..100}; do [[ -s port ]] && break; sleep .02; done
printf '[registries.testreg]\nindex="sparse+http://127.0.0.1:%s/reg/"\n' "$(cat port)" >.cargo/config.toml
printf '[package]\nname="demo"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nprobeenv={version="1",registry="testreg"}\n' >Cargo.toml
echo 'fn main(){println!("{}",probeenv::value())}' >src/main.rs
if (( !$# )); then set -- 1.100.0 scint; fi
for tool in "$@"; do
    for v in A B; do
        PROBE_VAR=$v cargo "+$tool" build --target-dir "$tool-$v"
        actual=$("$tool-$v/debug/demo")
        echo "$tool expected=$v actual=$actual"
        [[ $actual == "$v" ]]
    done
done
