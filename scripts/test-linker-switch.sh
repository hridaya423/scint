#!/usr/bin/env bash
# A system library is switched while a build runs and switched back later. Every
# program, procedural macro and build script that is built afterwards must be linked
# with the library that the linker finds then, exactly as without the store. When
# nothing is switched, they must come from the store.
#
# Usage: scripts/test-linker-switch.sh TOOLCHAIN [link|double|parent]...
# SCINT_TEST_DIR puts the libraries and the project on another filesystem.
# Needs root on a machine that may be changed, one run at a time: it writes to the system's library directory.
set -euo pipefail
[[ ${SCINT_TEST_MAY_CHANGE_SYSTEM:-} == 1 && $(id -u) == 0 ]] || { echo "set SCINT_TEST_MAY_CHANGE_SYSTEM=1 and run as root in a container"; exit 2; }
toolchain=$1; shift
(($#)) || set -- link double parent
system=$(dirname "$(cc -print-file-name=libc.so)"); system=$(cd "$system" && pwd -P)
failed=0 root=
cleanup() {
  [[ -n $root ]] || return 0
  rm -rf "$root"; rm -f "$system/lib$lib.so" "$system/lib$lib.so.1" "$system/lib$lib.so.2" "$system/$lib.real"; root=
}
trap cleanup EXIT

prepare() {
  root=$(mktemp -d "${SCINT_TEST_DIR:-/opt}/scint-switch.XXXXXX"); lib=sw$(basename "$root" | tr -dc a-zA-Z0-9)
  for v in 1 2; do
    mkdir -p "$root/v$v/cur"; echo "int foo(void){return $v;}" > "$root/foo.c"
    cc -shared -fPIC -Wl,-soname,"lib$lib.so.$v" -o "$root/v$v/cur/lib$lib.so" "$root/foo.c"
    cp "$root/v$v/cur/lib$lib.so" "$system/lib$lib.so.$v"
  done
  # Two copies of a build script can ask for the same switch.
  local lock="exec 9> $root/lock; flock 9"
  case $1 in
    link) ln -s "$root/v1/cur/lib$lib.so" "$system/lib$lib.so"
      printf '%s; ln -sfn %s/v$1/cur/lib%s.so %s/lib%s.so\n' "$lock" "$root" "$lib" "$system" "$lib" ;;
    double) ln -s "$root/v1/cur/lib$lib.so" "$root/alternative"
      ln -s "$root/alternative" "$system/$lib.real"; ln -s "$lib.real" "$system/lib$lib.so"
      printf '%s; ln -sfn %s/v$1/cur/lib%s.so %s/alternative\n' "$lock" "$root" "$lib" "$root" ;;
    parent) mv "$root/v1" "$root/now"; ln -s "$root/now/cur/lib$lib.so" "$system/lib$lib.so"
      printf 'cd %s; %s; if [ $1 = 2 ]; then [ ! -e v2 ] || { mv now v1; mv v2 now; }; else [ ! -e v1 ] || { mv now v2; mv v1 now; }; fi\n' "$root" "$lock" ;;
  esac > "$root/switch"
  w=$root/w; mkdir -p "$w"/{s,m,b,e,p}/src
  # `s` switches before the others are linked, `e` can switch back after them.
  printf '[workspace]\nresolver="2"\nmembers=["s","m","b","e","p"]\n' > "$w/Cargo.toml"
  local package='[package]\nversion="0.1.0"\nedition="2021"\n'
  printf "${package}name=\"s\"\n" > "$w/s/Cargo.toml"
  printf "${package}name=\"m\"\n[lib]\nproc-macro=true\n[dependencies]\ns={path=\"../s\"}\n" > "$w/m/Cargo.toml"
  printf "${package}name=\"b\"\n[build-dependencies]\ns={path=\"../s\"}\n" > "$w/b/Cargo.toml"
  printf "${package}name=\"e\"\n[build-dependencies]\nm={path=\"../m\"}\nb={path=\"../b\"}\n" > "$w/e/Cargo.toml"
  printf "${package}name=\"p\"\n[dependencies]\ns={path=\"../s\"}\n" > "$w/p/Cargo.toml"
  run() { printf 'fn main(){if std::path::Path::new("%s").exists(){assert!(std::process::Command::new("sh").args(["%s/switch","%s"]).status().unwrap().success())}}\n' "$root/$1" "$root" "$2"; }
  run before 2 > "$w/s/build.rs"; run back 1 > "$w/e/build.rs"
  echo 'pub fn s(){}' > "$w/s/src/lib.rs"; echo > "$w/b/src/lib.rs"; echo > "$w/e/src/lib.rs"
  local foreign="#[link(name=\"$lib\")] extern \"C\"{fn foo()->i32;}"
  echo "$foreign #[proc_macro] pub fn m(_:proc_macro::TokenStream)->proc_macro::TokenStream{unsafe{foo()}.to_string().parse().unwrap()}" > "$w/m/src/lib.rs"
  echo "$foreign fn main(){println!(\"cargo:rustc-env=B={}\",unsafe{foo()})}" > "$w/b/build.rs"
  # Long enough to be caught between the lookup and the link.
  { echo "$foreign"; for i in $(seq 150); do echo "fn f$i(x:u64)->String{let mut v:Vec<u64>=(0..x).map(|k|k*$i).collect();v.sort_by_key(|a|a%$((i+3)));v.iter().map(|a|format!(\"{a}$i\")).collect()}"; done
    echo 'fn main(){println!("{}",unsafe{foo()});'; for i in $(seq 150); do echo "println!(\"{}\",f$i(3));"; done; echo '}'; } > "$w/p/src/main.rs"
}

build() { (cd "$w" && rm -rf target && CARGO_INCREMENTAL=0 CARGO_HOME=$root/home cargo "+$toolchain" build --offline "$@" 2> "$root/log") || { cat "$root/log"; exit 1; }; }
# The library that each of the three was linked with.
linked() {
  local file name
  for name in p libm build_script_build; do
    while read -r file; do
      if readelf -d "$file" 2>/dev/null | grep -o "\[lib$lib.so.[12]\]" | sed "s/.*so\.\(.\).*/$name=\1/"; then :; fi
    done < <(find "$w/target/." -type f \( -name "$name" -o -name "$name-*" -o -name "$name.so" -o -name "build-script-build" \) -perm -u+x 2>/dev/null)
  done | sort -u | tr '\n' ' '
}

for kind; do for profile in release dev; do for when in before undone during first quiet; do
  # An unoptimized build is too short to be stored by default.
  [[ $when != quiet || $profile == release ]] || continue
  prepare "$kind"; stored=
  export SCINT_ACTION_CACHE=1 SCINT_ACTION_TRACE=1; now=1
  case $when in
    before) touch "$root/before"; build --profile "$profile"; during=$(linked); sh "$root/switch" 1 ;;
    undone) touch "$root/before" "$root/back"; build --profile "$profile"; during=$(linked) ;;
    during)
      build --profile "$profile" & job=$!
      until grep -qs "action miss p " "$root/log"; do kill -0 $job 2>/dev/null || break; done
      sh "$root/switch" 2; wait $job; during=$(linked); sh "$root/switch" 1 ;;
    first|quiet)
      # Default settings and nothing known about the toolchain. The digests are taken long
      # after the programs were linked, and only if the build is long enough.
      unset SCINT_ACTION_CACHE; sleep 3; [[ $when == quiet ]] || now=2
      for i in $(seq 6); do mkdir -p "$w/w$i/src"; sed 's/#\[link.*foo()->i32;}//;s/unsafe{foo()}/0/' "$w/p/src/main.rs" > "$w/w$i/src/one.rs"
        { for k in 1 2; do echo "#[path=\"one.rs\"] pub mod m$k;"; done; echo 'fn main(){'; for k in 1 2; do echo "m$k::main();"; done; echo '}'; } > "$w/w$i/src/main.rs"
        sed -i 's/^fn main/pub fn main/' "$w/w$i/src/one.rs"; printf "[package]\nversion=\"0.1.0\"\nedition=\"2021\"\nname=\"w$i\"\n" > "$w/w$i/Cargo.toml"; done
      sed -i 's/"p"\]/"p","w*"]/' "$w/Cargo.toml"
      build --profile "$profile" & job=$!
      until [[ $(linked) == *build_script_build=1*libm=1*p=1* ]]; do kill -0 $job 2>/dev/null || break; done
      [[ $when == quiet ]] || sh "$root/switch" 2
      wait $job; during=$(linked); stored=$(grep -c "action stored" "$root/log" || true) ;;
  esac
  rm -f "$root/before" "$root/back"; sleep 0.1
  build --profile "$profile"; reused=$(linked); hits=$(grep -c "action hit" "$root/log" || true); programs=$(grep -c "action hit \(p \|m \|w\|b build\)" "$root/log" || true)
  export SCINT_ACTION_CACHE=0 SCINT_SHARED_CACHE=0
  build --profile "$profile"; clean=$(linked); unset SCINT_SHARED_CACHE
  verdict=right; [[ $reused == "$clean" && -n $clean ]] || { verdict=WRONG; failed=1; }
  [[ $clean == *=$now* && $clean != *=$((3 - now))* ]] || { verdict=VOID; failed=1; }
  # Without a switch the store must still work.
  [[ $when != quiet || $programs -ge 1 ]] || { verdict=UNUSED; failed=1; }
  echo "$verdict $kind $profile $when: during [$during]${stored:+ ($stored stored)} rebuilt [$reused] ($hits reused) clean [$clean]"
  cleanup
done; done; done
exit $failed
