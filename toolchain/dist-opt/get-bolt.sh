#!/usr/bin/env bash
# usage: get-bolt.sh DIRECTORY   (bin/llvm-bolt, bin/merge-fdata, lib/libbolt_rt_instr.a)
# BOLT 22 from apt.llvm.org's packages for Ubuntu 24.04. Its programs run with that release's own C library, so
# they work on the glibc 2.17 machine the package is built on.
set -euo pipefail
out=$(realpath -m "${1:?directory}")
[[ -x $out/bin/llvm-bolt ]] && { "$out/bin/llvm-bolt" --version | head -3; exit 0; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
root=$out/root
mkdir -p "$root" "$out/bin" "$out/lib"
base=https://cdimage.ubuntu.com/ubuntu-base/releases/24.04/release/
file=$(curl -sSf "$base" | grep -oE 'ubuntu-base-24.04[.0-9]*-base-amd64.tar.gz' | sort -uV | tail -1)
curl -sSf --retry 3 "$base$file" | tar xz --no-same-owner -C "$root"
# Package index entries: name of the package, then its file in the archive.
index() { curl -sSfL --retry 3 "$1" | gzip -dc | awk '$1 == "Package:" {p=$2} $1 == "Filename:" {print p, $2}'; }
fetch() { # ARCHIVE_ROOT INDEX PACKAGE...
    local repo=$1 idx=$2 p path; shift 2
    index "$repo/$idx" >"$work/index"
    for p in "$@"; do
        path=$(awk -v p="$p" '$1 == p {print $2}' "$work/index" | sort -V | tail -1)
        [[ -n $path ]] || { echo "no package $p" >&2; exit 1; }
        curl -sSfL --retry 3 -o "$work/p.deb" "$repo/$path"
        python3 - "$work/p.deb" "$work" <<'PY'
import sys
data = open(sys.argv[1], 'rb').read()
assert data[:8] == b'!<arch>\n'
i = 8
while i < len(data):
    name, size = data[i:i+16].decode().strip().rstrip('/'), int(data[i+48:i+58])
    if name.startswith('data.tar'):
        open(f'{sys.argv[2]}/{name}', 'wb').write(data[i+60:i+60+size])
    i += 60 + size + (size & 1)
PY
        case $(ls "$work"/data.tar.*) in
            *.zst) python3 -m pip install -q zstandard >/dev/null 2>&1 || :
                   if command -v zstd >/dev/null; then zstd -dc "$work"/data.tar.zst; else python3 -c 'import sys,zstandard; zstandard.ZstdDecompressor().copy_stream(sys.stdin.buffer, sys.stdout.buffer)' <"$work"/data.tar.zst; fi | tar x --no-same-owner -C "$root" ;;
            *) tar xf "$work"/data.tar.* --no-same-owner -C "$root" ;;
        esac
        rm -f "$work"/data.tar.* "$work/p.deb"
    done
}
fetch https://apt.llvm.org/noble dists/llvm-toolchain-noble-22/main/binary-amd64/Packages.gz bolt-22 libbolt-22-dev
fetch http://archive.ubuntu.com/ubuntu dists/noble/universe/binary-amd64/Packages.gz libz3-4
for tool in llvm-bolt merge-fdata; do
    cat >"$out/bin/$tool" <<WRAP
#!/bin/sh
exec $root/lib64/ld-linux-x86-64.so.2 --library-path $root/usr/lib/x86_64-linux-gnu:$root/lib/x86_64-linux-gnu $root/usr/lib/llvm-22/bin/$tool "\$@"
WRAP
    chmod 755 "$out/bin/$tool"
done
cp "$root/usr/lib/llvm-22/lib/libbolt_rt_instr.a" "$out/lib/"
"$out/bin/llvm-bolt" --version | head -3
