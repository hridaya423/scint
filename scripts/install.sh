#!/bin/sh
# install.sh install PACKAGE.tar.gz [SHA256] | off | on | status | clean | remove
# Scint for one user: no root, no build. SCINT_HOME defaults to ~/.scint.
set -eu

home=${SCINT_HOME:-$HOME/.scint}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
line=". \"$home/env\" # scint"

die() { echo "scint: $*" >&2; exit 1; }
find_rustup() {
    command -v rustup 2>/dev/null || { [ -x "$cargo_home/bin/rustup" ] && echo "$cargo_home/bin/rustup"; }
}
profiles() {
    echo "$HOME/.profile"
    for f in "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.zshenv"; do
        if [ -f "$f" ]; then echo "$f"; fi
    done
}
drop_line() {
    [ -f "$1" ] && grep -q '# scint$' "$1" || return 0
    sed '/# scint$/d' "$1" >"$1.scint-tmp"
    cat "$1.scint-tmp" >"$1"
    rm "$1.scint-tmp"
}

install_package() {
    archive=$1
    [ -f "$archive" ] || die "no such file: $archive"
    [ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || die "this package is for Linux x86-64"
    want=${2:-}
    if [ -z "$want" ] && [ -f "$archive.sha256" ]; then want=$(cut -d' ' -f1 <"$archive.sha256"); fi
    [ -n "$want" ] || die "give the package's SHA-256, or put $archive.sha256 beside it"
    got=$(sha256sum "$archive" | cut -d' ' -f1)
    [ "$got" = "$want" ] || die "the package does not match its SHA-256 (got $got)"
    command -v cc >/dev/null 2>&1 || echo "scint: no C compiler found; as with stock Rust, linking needs one" >&2

    version=$home/versions/$(echo "$got" | cut -c1-12)
    mkdir -p "$home/versions" "$home/bin"
    if [ ! -d "$version" ]; then
        rm -rf "$version.part"
        mkdir "$version.part"
        tar -xzf "$archive" -C "$version.part" --strip-components=1
        (cd "$version.part" && sha256sum --quiet -c FILES.sha256)
        mv "$version.part" "$version"
    fi
    "$version/toolchain/bin/cargo" --version >/dev/null || die "the package does not run on this system"
    ln -sfn "versions/${version##*/}" "$home/current.new"
    mv -T "$home/current.new" "$home/current"

    write_shim >"$home/bin/cargo.new"
    chmod 755 "$home/bin/cargo.new"
    mv "$home/bin/cargo.new" "$home/bin/cargo"
    [ "$0" -ef "$home/bin/scint-setup" ] || install -m 755 "$0" "$home/bin/scint-setup"
    cat >"$home/env" <<EOF
case ":\$PATH:" in *":$home/bin:"*) PATH=\$(printf %s ":\$PATH:" | sed "s|:$home/bin:|:|g; s|^:||; s|:\$||") ;; esac
export PATH="$home/bin:\$PATH"
EOF
    if rustup=$(find_rustup); then
        "$rustup" toolchain link scint "$home/current/toolchain"
    fi
    profiles | while IFS= read -r f; do
        drop_line "$f"
        printf '%s\n' "$line" >>"$f"
    done
    if [ -n "${GITHUB_PATH:-}" ]; then echo "$home/bin" >>"$GITHUB_PATH"; fi
    rm -f "$home/off"
    cat <<EOF
Installed $("$version/toolchain/bin/cargo" --version) (Scint, Linux x86-64) in $version
Open a new shell, or run:  . "$home/env"
Then \`cargo build\` uses Scint. Projects that pin another Rust version keep that version.
Back to stock: scint-setup off (one command only: SCINT=0 cargo build). Remove: scint-setup remove
Disk: $(du -sh "$home" | cut -f1) here, and build caches in $cargo_home/scint-* (clear them: scint-setup clean)
EOF
}

write_shim() {
    cat <<'SHIM'
#!/bin/sh
# Runs Scint's Cargo where stock would have run the default stable toolchain, else the next cargo on PATH.
home=${0%/bin/cargo}
next=
old_ifs=$IFS
IFS=:
for d in $PATH; do
    if [ -x "$d/cargo" ] && ! [ "$d/cargo" -ef "$0" ]; then next=$d/cargo; break; fi
done
IFS=$old_ifs

stock() {
    [ -n "$next" ] && exec "$next" "$@"
    echo "cargo: no stock Cargo on PATH; Scint is switched off or does not apply here" >&2
    exit 127
}

[ -e "$home/off" ] || [ "${SCINT:-1}" = 0 ] && stock "$@"
tc=$home/current/toolchain
chosen=
case ${1-} in
    +scint) chosen=1; shift ;;
    +*) stock "$@" ;;
esac
case ${RUSTUP_TOOLCHAIN-} in
    '') ;;
    scint) chosen=1 ;;
    *) [ -n "$chosen" ] || stock "$@" ;;
esac

# Scint ships no Miri, and only its own targets.
supported() { [ -d "$tc/lib/rustlib/$1" ] || [ "$1" = host-tuple ]; }
previous=
for a in "$@"; do
    case $previous in --target) supported "$a" || stock "$@" ;; esac
    case $a in
        --) break ;;
        --target=*) supported "${a#--target=}" || stock "$@" ;;
        miri) stock "$@" ;;
    esac
    previous=$a
done
[ -z "${CARGO_BUILD_TARGET-}" ] || supported "$CARGO_BUILD_TARGET" || stock "$@"
config_supported() {
    [ -f "$1" ] || return 0
    while IFS= read -r l || [ -n "$l" ]; do
        case $l in
            'target '*=*|target=*|'build.target '*=*|build.target=*)
                v=${l#*=}; v=${v#*[\"\']}; v=${v%%[\"\']*}
                supported "$v" || return 1 ;;
        esac
    done <"$1"
}

# A toolchain file that asks for stable or 1.100 is not a pin to another version.
same_version() {
    [ -f "$1" ] || return 0
    while IFS= read -r l || [ -n "$l" ]; do
        case $l in
            ''|'#'*|'[toolchain]'|components*|profile*|targets*|' '*|']'*) ;;
            channel*=*) v=${l#*=}; v=${v#*[\"\']}; v=${v%%[\"\']*}
                case $v in stable|1.100|1.100.0) ;; *) return 1 ;; esac ;;
            stable|1.100|1.100.0) ;;
            *) return 1 ;;
        esac
    done <"$1"
}

d=$PWD
pin=
while :; do
    # rustup takes the nearest file only.
    if [ -z "$chosen$pin" ]; then
        for f in "$d/rust-toolchain" "$d/rust-toolchain.toml"; do
            [ -f "$f" ] || continue
            same_version "$f" || stock "$@"
            pin=1
            break
        done
    fi
    config_supported "$d/.cargo/config.toml" && config_supported "$d/.cargo/config" || stock "$@"
    [ -n "$d" ] || break
    d=${d%/*}
done
config_supported "${CARGO_HOME:-$HOME/.cargo}/config.toml" || stock "$@"

# Without rustup there is nothing to pin or override.
if [ -z "$next" ] || ! [ -x "${next%/cargo}/rustup" ]; then
    PATH=$tc/bin:$PATH
    export PATH
    exec "$tc/bin/cargo" "$@"
fi
if [ -z "$chosen$pin" ]; then
    default= overrides= table=
    settings=${RUSTUP_HOME:-$HOME/.rustup}/settings.toml
    if [ -f "$settings" ]; then
        while IFS= read -r l || [ -n "$l" ]; do
            case $l in
                'default_toolchain = '*) default=${l#*\"}; default=${default%\"} ;;
                '[overrides]') table=1 ;;
                '['*) table= ;;
                ?*) [ -z "$table" ] || overrides=1 ;;
            esac
        done <"$settings"
    fi
    case $default in stable|stable-*|1.100|1.100-*|1.100.0*) ;; *) stock "$@" ;; esac
    if [ -n "$overrides" ]; then
        case $("${next%/cargo}/rustup" show active-toolchain 2>/dev/null) in
            *'(default)'*) ;;
            *) stock "$@" ;;
        esac
    fi
fi
RUSTUP_TOOLCHAIN=scint exec "$next" "$@"
SHIM
}

case ${1:-} in
    install) [ $# -ge 2 ] || die "usage: install.sh install PACKAGE.tar.gz [SHA256]"; install_package "$2" "${3:-}" ;;
    off) [ -d "$home" ] || die "not installed"; : >"$home/off"; echo "cargo now runs stock. Back: scint-setup on" ;;
    on) [ -d "$home" ] || die "not installed"; rm -f "$home/off"; echo "cargo now runs Scint" ;;
    clean) rm -rf "$cargo_home"/scint-*; echo "Scint's build caches are cleared" ;;
    status)
        [ -d "$home" ] || die "not installed"
        if [ -e "$home/off" ]; then echo off; else echo on; fi
        "$home/current/toolchain/bin/cargo" --version
        du -sh "$home" "$cargo_home"/scint-* 2>/dev/null || true ;;
    remove)
        if rustup=$(find_rustup) && "$rustup" toolchain list | grep -q '^scint\b'; then "$rustup" toolchain uninstall scint; fi
        profiles | while IFS= read -r f; do drop_line "$f"; done
        rm -rf "$home" "$cargo_home"/scint-*
        echo "Scint is removed. Open a new shell. target/ folders are left; stock Cargo uses them as usual." ;;
    *) sed -n 2,3p "$0"; exit 2 ;;
esac
