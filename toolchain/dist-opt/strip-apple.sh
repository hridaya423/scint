#!/bin/sh
set -eu
[ "$#" -eq 2 ] || exit 2
case "$1" in
  --strip-debug) exec /usr/bin/strip -S "$2" ;;
  --discard-all) exec /usr/bin/strip -x "$2" ;;
  --strip-all)   exec /usr/bin/strip "$2" ;;
  *) exit 2 ;;
esac
