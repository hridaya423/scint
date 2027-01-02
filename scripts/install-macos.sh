#!/bin/sh
# Install the Apple Silicon preview alongside the user's existing Rust toolchains.
set -eu
(
    fail() { printf 'Scint: %s\n' "$*" >&2; exit 1; }
    [ "$(uname -sm)" = "Darwin arm64" ] || fail "Open a native Apple Silicon terminal on macOS."
    for tool in rustup curl tar shasum xcrun; do
        command -v "$tool" >/dev/null || fail "Install $tool first."
    done
    xcrun --find clang >/dev/null && xcrun --sdk macosx --show-sdk-path >/dev/null ||
        fail "Install the Xcode Command Line Tools with xcode-select --install."

    name=scint-0.1.0
    package="$name-aarch64-apple-darwin.tar.gz"
    url="https://github.com/hridaya423/scint/releases/download/v0.1.0/$package"
    digest='e1b18acb7fa25cb3b3bd8f3a5698fc9ef269bb14195c0d952e80197220f304ed'
    manifest='1d7c645b42f2d15e50903a8f49a9f3bef38f719e9db001eac3c9d65c2d954b6e'
    build=5f867dc8
    root="${XDG_DATA_HOME:-"$HOME/.local/share"}/scint"
    base="$root/0.1.0-aarch64-apple-darwin"
    dest="$base-$build"
    old="$base-2f211a9a"
    rustup_home=$(rustup show home)
    link="$rustup_home/toolchains/$name"

    check_link() {
        if [ -e "$link" ] || [ -L "$link" ]; then
            if [ -L "$link" ]; then
                [ "$link" -ef "$dest/toolchain" ] && return
                # Only upgrade the original Mac preview. Leave the old files available for rollback.
                if [ ! -L "$old" ] && [ ! -L "$old/toolchain" ] && [ "$link" -ef "$old/toolchain" ] &&
                    (cd "$old" && printf '%s  FILES.sha256\n' '37affce3a200c8d7c24017cb341a6b53f512a2c7b5fe4722148e67381bff4a96' | shasum -a 256 -s -c -); then
                    return
                fi
            fi
            fail "Another toolchain already uses $name. Check it with rustup toolchain list -v."
        fi
    }
    verify() (
        cd "$dest"
        printf '%s  FILES.sha256\n' "$manifest" | shasum -a 256 -s -c - || fail "File list mismatch."
        shasum -a 256 -s -c FILES.sha256 || fail "Installed files do not match the preview."
        toolchain/bin/rustc -V
        toolchain/bin/cargo -V
    )

    check_link
    [ ! -L "$dest" ] || fail "$dest is a symbolic link."
    if [ -e "$dest" ]; then
        verify
    else
        mkdir -p "$root"
        tmp=$(mktemp -d "$root/.install.XXXXXXXX")
        trap 'rm -rf -- "$tmp"' EXIT
        trap 'exit 1' HUP INT TERM
        curl --proto '=https' --proto-redir '=https' -fL --retry 2 -o "$tmp/$package" "$url"
        (cd "$tmp" && printf '%s  %s\n' "$digest" "$package" | shasum -a 256 -s -c -) ||
            fail "Archive checksum mismatch."
        mkdir "$dest" || fail "Could not create $dest."
        trap 'rm -rf -- "$tmp" "$dest"' EXIT
        tar -xzf "$tmp/$package" -C "$dest" --strip-components=1
        verify
        trap 'rm -rf -- "$tmp"' EXIT
    fi
    check_link
    if [ ! "$link" -ef "$dest/toolchain" ]; then
        rustup toolchain link "$name" "$dest/toolchain"
    fi
    printf 'Scint v0.1.0 for Apple Silicon (%s) is ready. Try cargo +%s check in a Rust project.\n' "$build" "$name"
)
