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
    name=scint-0.1.0
    package="scint-$version-x86_64-unknown-linux-gnu.tar.gz"
    url="https://github.com/hridaya423/scint/releases/download/v$version/$package"
    digest='6cbdae05cb72bf78e3cb1bfa07a52c83d1ca5aea9fe6c0fc53cdfffc492850e9'
    root="${XDG_DATA_HOME:-"$HOME/.local/share"}/scint"
    dest="$root/$version-x86_64-unknown-linux-gnu"
    link="$(rustup show home)/toolchains/$name"
    if [ -e "$link" ] || [ -L "$link" ]; then
        fail "The $name toolchain already exists. Check it with cargo +$name -V."
    fi
    mkdir -p "$root"
    [ ! -e "$dest" ] && [ ! -L "$dest" ] || fail "$dest already exists."
    tmp=$(mktemp -d "$root/.install.XXXXXXXX")
    trap 'rm -rf -- "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    curl --proto '=https' --proto-redir '=https' -fL --retry 2 -o "$tmp/$package" "$url"
    (
        cd "$tmp"
        printf '%s  %s\n' "$digest" "$package" | sha256sum -c -
        mkdir payload
        tar xzf "$package" -C payload --strip-components=1
        cd payload
        sha256sum -c --quiet FILES.sha256
        toolchain/bin/rustc -V
        toolchain/bin/cargo -V
    )
    mv -Tn "$tmp/payload" "$dest"
    [ ! -d "$tmp/payload" ] || fail "Another installation created $dest."
    rustup toolchain link "$name" "$dest/toolchain"
    printf 'Try cargo +%s check in a Rust project.\n' "$name"
)
