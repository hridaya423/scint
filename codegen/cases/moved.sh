#!/bin/bash
# A folder that was renamed must still use its own library, also when another copy took its old name.
set -eu
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; t=$(cd "$t" && pwd -P); src=$(cd "$(dirname "$0")/.." && pwd)
command -v sha256sum >/dev/null || { echo "needs sha256sum: nothing was tested"; exit 1; }
mkdir -p "$t/bin"; printf '#!/bin/sh\ncat "$FILL_SO"\n' >"$t/bin/cargo"; chmod +x "$t/bin/cargo"
make() { mkdir -p "$t/$1/fill/target/release"; cp "$src/cargo.sh" "$t/$1/"; printf %s "$2" >"$t/$1/fill/target/release/libfill.so"; }
use() { (cd "$t"; PATH=$t/bin:$PATH bash "$t/$1/cargo.sh" build); }
make next old; [ "$(use next)" = old ]
mv "$t/next" "$t/before"; make next new; [ "$(use next)" = new ]
got=$(use before); [ "$got" = old ] || { echo "WRONG: the renamed copy ran the library '$got'"; exit 1; }
echo "a renamed copy keeps its library"
