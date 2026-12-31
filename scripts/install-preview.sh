#!/bin/sh
# Download a pinned Linux preview without touching the user's default toolchain.
set -eu
(
    fail() { printf 'Scint: %s\n' "$*" >&2; exit 1; }
    [ "$(uname -sm)" = "Linux x86_64" ] || fail "v0.1.0 needs x86-64 Linux or WSL 2."
    for cmd in rustup cc curl sha256sum tar; do
        command -v "$cmd" >/dev/null || fail "Install $cmd first."
    done
    version=0.1.0
    name=scint-$version
    package="scint-$version-x86_64-unknown-linux-gnu.tar.gz"
    url="https://github.com/hridaya423/scint/releases/download/v$version/$package"
    digest='4cce6cad50c397696a2d8d9e25c13cc738edd1ffee399292c77f25b1ef0357fe'
    manifest='06e3d2586677e7ce95c1bd09a58ca0fda68f49ee9bfded9e23da7d0897007c9d'
    build=8202312f
    root="${XDG_DATA_HOME:-"$HOME/.local/share"}/scint"
    old="$root/$version-x86_64-unknown-linux-gnu"
    dest="$old-$build"
    rustup_home=$(rustup show home)
    link="$rustup_home/toolchains/$name"

    # Only switch a rustup link created by this installer. Keep the original files for rollback.
    matches_install() {
        [ "$link" -ef "$1/toolchain" ] &&
            (cd "$1" && printf '%s  FILES.sha256\n' "$2" | sha256sum --quiet -c -)
    }
    check_link() {
        if [ -e "$link" ] || [ -L "$link" ]; then
            if [ -L "$link" ]; then
                [ "$link" -ef "$dest/toolchain" ] && return
                matches_install "$old-37763b0b" 'e749706b7c765a473c30909c2a3d4c68c11b7382cecb1f549b6554560a7f9ff5' && return
                matches_install "$old-cd621c13" '00d16166d0babb098a0d6ea3e93ad1bdee560b8fd1900e19484f844602384a24' && return
                matches_install "$old" '6647eee764a2360448aae98c3453aeae7f79bac3c3ebd26b102ce793117cc6b3' && return
            fi
            fail "Another toolchain already uses $name. Check it with rustup toolchain list -v."
        fi
    }
    verify() (
        cd "$1"
        printf '%s  FILES.sha256\n' "$manifest" | sha256sum --quiet -c -
        sha256sum -c --quiet FILES.sha256
        toolchain/bin/rustc -V
        toolchain/bin/cargo -V
    )
    check_link
    mkdir -p "$root"
    [ ! -L "$dest" ] || fail "$dest is a symbolic link."
    if [ -e "$dest" ]; then
        verify "$dest"
    else
        tmp=$(mktemp -d "$root/.install.XXXXXXXX")
        trap 'rm -rf -- "$tmp"' EXIT
        trap 'exit 1' HUP INT TERM
        curl --proto '=https' --proto-redir '=https' -fL --retry 2 -o "$tmp/$package" "$url"
        (
            cd "$tmp"
            printf '%s  %s\n' "$digest" "$package" | sha256sum -c -
            mkdir payload
            tar xzf "$package" -C payload --strip-components=1
            verify payload
        )
        mv -Tn "$tmp/payload" "$dest"
        [ ! -d "$tmp/payload" ] || fail "Another installation created $dest."
    fi
    check_link
    if [ ! "$link" -ef "$dest/toolchain" ]; then
        rustup toolchain link "$name" "$dest/toolchain"
    fi
    printf 'Scint v%s (%s) is ready. Try cargo +%s check in a Rust project.\n' "$version" "$build" "$name"
)
