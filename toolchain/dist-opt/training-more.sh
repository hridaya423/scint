# Sourced by build-pgo-bolt-scint.sh. What a user also runs on each training project: doc, doctests, Clippy first
# and again, a check that ends with a type error, and builds with the parallel front end.
# Needs $here, $compiler, $work, $jobs, $name, $edit and $extra.
more_commands() {
    local bin=${compiler%/rustc} dir=$1 threads spec
    local -x RUSTDOC=$bin/rustdoc
    with() { local incremental=$1 cargo=$2; shift 2
        RUSTC="$compiler" RUSTC_WRAPPER='' CARGO_INCREMENTAL=$incremental SCINT_SHARED_CACHE=0 \
            "$cargo" "$@" --locked -j "$jobs" --target-dir "$work/more-target"; }
    stock() { cargo +1.100.0 "$@"; }
    rm -rf "$work/more-target"
    (cd "$dir" && with 0 "$(rustup which --toolchain 1.100.0 cargo)" doc --no-deps $extra) || echo "training failed: $name doc"
    # fd is a program without a library; three doctests of cargo fail with stock Rust too.
    [[ $name == fd || $name == cargo ]] || (cd "$dir" && with 0 "$(rustup which --toolchain 1.100.0 cargo)" test --doc $extra) || echo "training failed: $name test --doc"
    for spec in 1 2; do
        (cd "$dir" && CARGO=$(rustup which --toolchain 1.100.0 cargo) with 1 "$bin/cargo-clippy" clippy $extra) || echo "training failed: $name clippy"
        printf '\n#[allow(dead_code)]\nfn scint_training_clippy_%s() {}\n' "$spec" >>"$dir/$edit"
    done
    for threads in "4 build" "4 build --release" "8 check" "8 build"; do
        read -r threads spec <<<"$threads"
        rm -rf "$work/more-target"
        (cd "$dir" && SCINT_FRONTEND_THREADS=$threads with 0 "$(rustup which --toolchain 1.100.0 cargo)" $spec $extra) || echo "training failed: $name $spec at $threads threads"
    done
    # This edit must be last. Every later compile of the project would see the type error.
    printf '\n#[allow(dead_code)]\nfn scint_training_error() -> u32 { "no number" }\n' >>"$dir/$edit"
    (cd "$dir" && with 0 "$(rustup which --toolchain 1.100.0 cargo)" check $extra) >"$work/error.log" 2>&1 || :
    grep -q E0308 "$work/error.log" || echo "training failed: $name check with an error"
    rm -rf "$work/more-target"
}
# Doctests in editions 2021 and 2024 on two crates without dependencies.
more_doctests() {
    local bin=${compiler%/rustc} dir=$work/doctests crate
    mkdir -p "$dir" && python3 "$here/make-doctest-crates.py" "$dir"
    for crate in doc2021 doc2024; do
        (cd "$dir/$crate" && RUSTC=$compiler RUSTDOC=$bin/rustdoc CARGO_TARGET_DIR=$dir/target cargo +1.100.0 test --doc >"$dir/$crate.log" 2>&1 &&
            grep -q '48 passed' "$dir/$crate.log") || echo "training failed: $crate"
    done
    rm -rf "$dir"
}
