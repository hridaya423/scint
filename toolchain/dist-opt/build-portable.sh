#!/usr/bin/env bash
# usage: build-portable.sh NEW_WORK_DIRECTORY ; as root in quay.io/pypa/manylinux2014_x86_64 (glibc 2.17).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export HOME=/root
ln -sf "$(ls -d /opt/python/cp312-cp312/bin/python3)" /usr/local/bin/python3
[[ -x /root/.cargo/bin/rustup ]] ||
    curl -sSf --retry 3 https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.100.0 -c rust-src
# Stock's libLLVM uses the new libstdc++ string ABI, which CentOS 7's compilers cannot produce. conda-forge's gcc
# does, against a glibc 2.17 sysroot, and its static libstdc++ goes into rustc_driver.
if [[ ! -x /root/cc/bin/x86_64-conda-linux-gnu-g++ || ! -x /root/cc/bin/ninja ]]; then
    curl -sSfL --retry 3 https://micro.mamba.pm/api/micromamba/linux-64/latest | tar -xj -C /root bin/micromamba
    /root/bin/micromamba create -y -q -p /root/cc -c conda-forge gxx_linux-64=14 gcc_linux-64=14 sysroot_linux-64=2.17 libstdcxx-devel_linux-64=14 ninja
fi
# libLLVM loads zlib, which the sysroot lacks.
sysroot=/root/cc/x86_64-conda-linux-gnu/sysroot
cp -L /usr/lib64/libz.so.1 $sysroot/usr/lib64/ && ln -sf libz.so.1 $sysroot/usr/lib64/libz.so
# Profile training compiles projects that use OpenSSL, and CentOS 7's 1.0.2 is too old for openssl-sys. The
# package's own OpenSSL is vendored, which ignores OPENSSL_DIR.
[[ -e /root/ssl/include/openssl/ssl.h ]] || /root/bin/micromamba create -y -q -p /root/ssl -c conda-forge openssl=3
export OPENSSL_DIR=/root/ssl
bash "$here/get-bolt.sh" /root/bolt
export LLVM_BOLT=/root/bolt/bin/llvm-bolt MERGE_FDATA=/root/bolt/bin/merge-fdata BOLT_RUNTIME=/root/bolt/lib/libbolt_rt_instr.a
rm -rf /root/ccbin && mkdir -p /root/ccbin
# BOLT needs functions in one piece and the driver's relocations. Only the driver keeps them: a flag given to
# rustc for every crate would change every crate's hash.
for tool in gcc:gcc cc:gcc g++:g++ c++:g++; do
    printf '#!/bin/bash\nexec /root/cc/bin/x86_64-conda-linux-gnu-%s -fno-reorder-blocks-and-partition "$@"\n' "${tool#*:}" >/root/ccbin/${tool%:*}
    chmod 755 /root/ccbin/${tool%:*}
done
for tool in ar ranlib; do ln -sf /root/cc/bin/x86_64-conda-linux-gnu-$tool /root/ccbin/$tool; done
ln -sf /root/cc/bin/ninja /root/ccbin/ninja
export PATH=/root/ccbin:/root/.cargo/bin:$PATH CC=/root/ccbin/cc CXX=/root/ccbin/c++
cc --version | head -1
# The distribution has no lld. Stock Rust's own runs on glibc 2.17.
lld=$(rustc +1.100.0 --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/ld.lld
cat >/usr/local/bin/ld.lld <<LLD
#!/bin/bash
for a in "\$@"; do case \$a in *librustc_driver*.so) exec $lld --emit-relocs "\$@";; esac; done
for a in "\$@"; do case \$a in @*) grep -qE 'librustc_driver[^ ]*\.so' "\${a#@}" 2>/dev/null && exec $lld --emit-relocs "\$@";; esac; done
exec -a ld.lld $lld "\$@"
LLD
chmod 755 /usr/local/bin/ld.lld
ld.lld --version
JOBS=${JOBS:-$(nproc)} bash "$here/build-linux.sh" "${1:?new work directory}"
