#!/usr/bin/env bash
# Compare the standalone compiler's token capture and macro lookup with pinned rustc.
set -euo pipefail
compiler=$(realpath "${1:?pass the standalone toolchain directory}/bin/rustc")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export RUSTUP_TOOLCHAIN=1.100.0
cat >probe.rs <<'RS'
extern crate proc_macro;
use proc_macro::{TokenStream, TokenTree};

fn visit(input: TokenStream, out: &mut String) {
    use std::fmt::Write;
    for t in input {
        let s = t.span();
        write!(out, "{}:{}-{}:{} ", s.start().line(), s.start().column(), s.end().line(), s.end().column()).unwrap();
        match t {
            TokenTree::Group(g) => {
                write!(out, "{:?}(", g.delimiter()).unwrap();
                visit(g.stream(), out);
                out.push(')');
            }
            TokenTree::Punct(p) => write!(out, "{}{:?}", p.as_char(), p.spacing()).unwrap(),
            _ => write!(out, "{t}").unwrap(),
        }
    }
}

#[proc_macro_attribute]
pub fn capture(_: TokenStream, item: TokenStream) -> TokenStream {
    let mut out = String::new();
    visit(item, &mut out);
    format!("const CAPTURE: &str = {out:?};").parse().unwrap()
}
RS
cat >case.in <<'RS'
#![recursion_limit="1024"]
macro_rules! value { () => { 7 } }
const OLD: i32 = value!();
macro_rules! install {
    () => {
        macro_rules! installed { () => { 11 } }
    };
}
install!();
macro_rules! value { () => { installed!() } }
macro_rules! invoke {
    ($e:expr) => {
        #[probe::capture]
        /// outer "## doc
        fn before() {
            wrapper! { /// nested
                struct X;
                inner!([@DEPTH@], $e => right);
            }
            end!();
        }
    };
}
invoke!(1 + 2);
fn main() {
    assert_eq!((OLD, value!()), (7, 11));
    assert!(CAPTURE.contains("doc") && CAPTURE.contains("right") && CAPTURE.contains("end"));
    println!("{CAPTURE}");
}
RS
for tool in rustc "$compiler"; do
    "$tool" --edition=2021 --crate-type=proc-macro probe.rs -o libprobe.so
    for depth in 0 31 32 129; do
        inner=arg
        for ((i=0; i<depth; ++i)); do inner="($inner)"; done
        sed "s/@DEPTH@/$inner/" case.in >main.rs
        "$tool" --edition=2024 main.rs --extern probe=libprobe.so -o app
        if [[ "$tool" == rustc ]]; then ./app >"stock-$depth"; else ./app | cmp "stock-$depth" -; fi
    done
done
sed '/^macro_rules! value .*installed/d; s/macro_rules! installed/macro_rules! value/' main.rs >ambiguous.rs
for tool in rustc "$compiler"; do
    if "$tool" --edition=2024 ambiguous.rs --extern probe=libprobe.so 2>errors; then exit 1; fi
    grep -q "error\[E0659\]" errors
done
echo 'Macro lookup, tokens, spacing, spans and delimiters match'
