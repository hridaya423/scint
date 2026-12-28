#!/bin/bash
# test-rlib-use.sh STOCK OURS [WORKDIR]: another tool takes a library's path from Cargo's JSON and gives it to rustc.
# The first four columns must equal stock's. The last gives the library to stock's rustc of the same version:
# E0514 is expected there, because rustc accepts only libraries whose version string (with commit hash) is its own.
set -u; stock=$1; ours=$2; W=$(mktemp -d "${3:-${TMPDIR:-/tmp}}/rlib-use.XXXXXX"); trap 'rm -rf "$W"' EXIT; cd "$W"
mkdir -p app/src; printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nitoa="1"\nregex="1"\n' > app/Cargo.toml
echo 'pub fn show(n: u32) -> String { itoa::Buffer::new().format(n).to_owned() + if regex::Regex::new("1").unwrap().is_match("1") { "y" } else { "n" } } pub fn make<T: Default>() -> T { T::default() }' > app/src/lib.rs
echo 'fn main() { let n: u32 = app::make(); println!("{}", app::show(n)); }' > app/app.rs
echo 'fn main() { println!("{}", itoa::Buffer::new().format(7)); }' > app/itoa.rs
echo 'fn main() { println!("{}", regex::Regex::new("a+").unwrap().is_match("caat")); }' > app/regex.rs
cargo +$stock generate-lockfile --manifest-path app/Cargo.toml ${OFFLINE:+--offline} 2>/dev/null
fail=0
for profile in "" --release; do for tc in $stock $ours; do
  cargo +$tc build $profile --manifest-path app/Cargo.toml --target-dir t-$tc --message-format=json 2>/dev/null > json || { echo "$tc build failed"; exit 1; }
  for name in app itoa regex; do
    lib=$(python3 -c 'import json,sys
for l in open("json"):
    d=json.loads(l)
    if d.get("reason")=="compiler-artifact" and d["target"]["name"]==sys.argv[1]: print(next(f for f in d["filenames"] if f.endswith(".rlib")))' $name)
    dirs=$(python3 -c 'import json,os
print(" ".join(sorted({"-Ldependency="+os.path.dirname(f) for l in open("json") for f in json.loads(l).get("filenames",[]) if f.endswith((".rlib",".rmeta",".so"))})))')
    rm -rf copy; mkdir copy; cp "$lib" copy/lib$name.rlib
    try() { rustc +$1 --edition 2021 app/$name.rs --extern $name=$2 $3 -o out.bin > err 2>&1; r=$?; [ $r = 0 ] && ./out.bin | head -c 20 || grep -m1 -o 'only metadata stub\|E0[0-9]*\|error: [^`]*' err; }
    row="path: $(try $tc "$lib" "") | path and -L: $(try $tc "$lib" "$dirs") | copied: $(try $tc copy/lib$name.rlib "") | copied and -L: $(try $tc copy/lib$name.rlib "$dirs") | stock rustc: $(try $stock copy/lib$name.rlib "$dirs")"
    if [ $tc = $stock ]; then declare "want_$name=$row"; echo "stock $name $profile  $row"; else v=want_$name; s=same; w=${!v}; [ "${w%| stock rustc*}" = "${row%| stock rustc*}" ] || { s=DIFFERENT; fail=1; }; echo "ours  $name $profile  $row  $s"; fi
  done; done; done
exit $fail
