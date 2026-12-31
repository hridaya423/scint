#!/bin/sh
# GCC collect2 searches for both GNU aliases on every link, even on targets
# that never run them. Defer its four searches until an actual invocation.
case ${0##*/} in
    gnm) tool=nm ;;
    gstrip) tool=strip ;;
    *) exit 127 ;;
esac
for name in "g$tool" "$tool"; do
    # Empty components in either list mean the current directory, including
    # a trailing colon. An unset variable contributes no directories.
    for search in "${COMPILER_PATH+$COMPILER_PATH:}" "${PATH+$PATH:}"; do
        while [ -n "$search" ]; do
            dir=${search%%:*}
            search=${search#*:}
            program=${dir:-.}/$name
            case $program in -*) program=./$program ;; esac
            if [ -f "$program" ] && [ -x "$program" ] && ! [ "$program" -ef "$0" ]; then
                exec "$program" "$@"
            fi
        done
    done
done
printf 'Scint: could not find g%s or %s\n' "$tool" "$tool" >&2
exit 127
