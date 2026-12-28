#!/usr/bin/env bash
# usage: add-stock-files.sh PACKAGE.tar.gz BUILD_STAGE2 STOCK_SYSROOT OUT.tar.gz DOCS.tar.gz
# The HTML documentation is its own archive, unpacked over the first, as rustup's rust-docs component is.
# Adds the files of stock's default components that the package lacks. Compiled ones (the proc macro server,
# the sanitizer runtimes) come from our own build; documentation, man pages and completions are stock's.
set -euo pipefail
export LC_ALL=C
package=$(realpath "$1") stage2=$(realpath "$2") stock=$3 out=$(realpath -m "$4") docs=$(realpath -m "$5")
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
tar xzf "$package" -C "$work"
name=$(ls "$work"); t=$work/$name/toolchain; host=x86_64-unknown-linux-gnu
install -Dm755 "$stage2-tools-bin/rust-analyzer-proc-macro-srv" "$t/libexec/rust-analyzer-proc-macro-srv"
for f in "$stage2/lib/rustlib/$host/lib/"librustc-stable_rt.*.a; do install -m644 "$f" "$t/lib/rustlib/$host/lib/"; done
(cd "$stock" && cp --parents -a etc/bash_completion.d/cargo etc/target-spec-json-schema.json share/zsh/site-functions/_cargo share/man/man1/*.1 "$t")
(cd "$stock" && cp --parents -a share/doc/cargo share/doc/clippy share/doc/rustfmt share/doc/rust "$t")
cd "$work/$name"
archive() { find "$@" -print0 | sort -z | tar --no-recursion --null -T - --mtime=@0 --owner=0 --group=0 --numeric-owner --mode='u+rwX,go+rX,go-w' -cf - | gzip -n -1; }
mkdir -p "$work/docs/$name/toolchain/share/doc/rust"
mv "$t/share/doc/rust/html" "$work/docs/$name/toolchain/share/doc/rust/"
(cd "$work/docs/$name" && find . -type f -print0 | sort -z | xargs -0 sha256sum >../manifest && mv ../manifest FILES-docs.sha256)
(cd "$work/docs" && archive "$name") >"$docs"
echo "added after the build: rust-analyzer-proc-macro-srv and sanitizer runtimes (our sources), docs, man pages and completions from stock 1.100.0" >>BUILD-INFO
test -z "$(find . -type l -print -quit)"
find . -type f ! -name FILES.sha256 -print0 | sort -z | xargs -0 sha256sum >../manifest
mv ../manifest FILES.sha256
cd ..
archive "$name" >"$out"
sha256sum "$out" "$docs"
