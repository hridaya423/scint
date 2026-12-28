#!/bin/bash
# Audit the command certificate of a release package on older C libraries: every file
# that a traced Cargo looks at must be in its certificate.
# Runs as root on x86-64 Linux with a network. Usage: test-old-glibc.sh TOOLCHAIN [CASE...]
# RELEASES="focal jammy" (glibc 2.31 and 2.35), STOCK=1.100.0, KEEP=folder for the root systems
set -euo pipefail
toolchain=${1:?usage: $0 TOOLCHAIN [CASE...]}; shift
(( $# )) || set -- audit
stock=${STOCK:-1.100.0}
script=$(readlink -f "$(dirname "$0")/test-command-certificate.sh")
ours_root=$(realpath "$(rustup run "$toolchain" rustc --print sysroot)")
stock_root=$(realpath "$(rustup run "$stock" rustc --print sysroot)")
keep=${KEEP:-$(mktemp -d "${TMPDIR:-/tmp}/scint-glibc.XXXXXX")}
mkdir -p "$keep"

check() (
    release=$1; shift
    case $release in focal) version=20.04.5 number=20.04;; jammy) version=22.04.5 number=22.04;; *) echo "unknown $release" >&2; exit 2;; esac
    root=$keep/$release
    if [[ ! -e $root/ready ]]; then
        mkdir -p "$root"
        curl -fsSL "https://cdimage.ubuntu.com/ubuntu-base/releases/$number/release/ubuntu-base-$version-base-amd64.tar.gz" | tar xz -C "$root"
        cp -L /etc/resolv.conf "$root/etc/resolv.conf"
    fi
    # A private mount namespace: nothing stays mounted when this ends.
    unshare --mount --propagation private bash -euo pipefail -s -- "$root" "$ours_root" "$stock_root" "$script" "$@" <<'INNER'
root=$1 ours=$2 stock=$3 script=$4; shift 4
mount --rbind /dev "$root/dev"; mount -t proc proc "$root/proc"; mount -t sysfs sysfs "$root/sys"
mkdir -p "$root/ours" "$root/stock" "$root/work"
mount --bind "$ours" "$root/ours"; mount --bind "$stock" "$root/stock"
cp "$script" "$root/work/test.sh"
# The script asks rustup only for the folders of the two toolchains.
printf '#!/bin/sh\n[ "$2" = ours ] && echo /ours || echo /stock\n' > "$root/usr/local/bin/rustup"
chmod +x "$root/usr/local/bin/rustup"
run() { chroot "$root" /usr/bin/env -i HOME=/root PATH=/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin LANG=C.UTF-8 TMPDIR=/work "$@"; }
[[ -e $root/ready ]] || {
    run apt-get update -qq
    run env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends gcc libc6-dev python3 strace procps git ca-certificates
    touch "$root/ready"
} >"$root/setup.log" 2>&1 || { tail -5 "$root/setup.log" >&2; exit 1; }
run ldd --version | sed -n 1p
run bash /work/test.sh ours "$@"
INNER
)

failed=0
for release in ${RELEASES:-focal jammy}; do
    check "$release" "$@" || { echo "FAIL $toolchain on $release"; failed=1; }
done
[[ -n ${KEEP:-} ]] || rm -rf --one-file-system "$keep"
exit $failed
